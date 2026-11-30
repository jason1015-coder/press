// Wasm Part 9 backend. One embedded wasmtime engine per process, built with
// -fvisibility=hidden; only press_shim_wasm() is exported.
//
// The shim speaks the ABI in runtime/press_shim.h / src/abi.rs. A wasmtime
// trap becomes a press error value, never a host crash. The bootstrap module
// below provides inc/add/raise/eval for acceptance testing; it imports one
// host function, `press_raise`, purely so a guest `raise()` can produce a trap
// with a message (wasm has no way to carry trap text on its own).
//
// Values cross as i64 press_val bits unless the guest signature says f64, in
// which case the shim unboxes/boxes the number at the boundary. `concat` is
// implemented on the host because a wasm guest cannot allocate press strings
// without a shared allocator; real guest modules would export their own
// string entry points over linear memory.

#include "../../runtime/press_shim.h"

#include <wasmtime.h>
#include <wasmtime/wat.h>

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace {

struct Runtime {
  wasm_engine_t *engine = nullptr;
  wasmtime_store_t *store = nullptr;
  wasmtime_context_t *context = nullptr;
  wasmtime_instance_t instance = {};
  bool have_instance = false;
  bool attempted = false;
  bool ready = false;
  // Opaque guest objects: process-lifetime handles into a vector of
  // `wasmtime_val_t` copies. Entries are never removed except via `release()`.
  std::vector<wasmtime_val_t> handles;
};

Runtime &runtime() {
  static Runtime r;
  return r;
}

press_status fail(press_val *out, const char *message, press_status status) {
  const char *text = message ? message : "unknown foreign error";
  if (out) *out = press_error(strdup(text));
  fprintf(stderr, "press wasm shim: %s\n", text);
  return status;
}

std::string byte_vec_to_string(const wasm_byte_vec_t &vec) {
  return std::string(vec.data, vec.size);
}

std::string error_text(wasmtime_error_t *err) {
  wasm_name_t message;
  wasmtime_error_message(err, &message);
  std::string text = byte_vec_to_string(message);
  wasm_byte_vec_delete(&message);
  wasmtime_error_delete(err);
  return text;
}

std::string trap_text(wasm_trap_t *trap) {
  wasm_message_t message;
  wasm_trap_message(trap, &message);
  std::string text = byte_vec_to_string(message);
  wasm_byte_vec_delete(&message);
  wasm_trap_delete(trap);
  return text;
}

// Host import: raise a trap whose message names the guest's intent, so the
// press side sees a normal error value with a useful message.
wasm_trap_t *press_raise_callback(void *, wasmtime_caller_t *,
                                  const wasmtime_val_t *, size_t,
                                  wasmtime_val_t *, size_t) {
  static const char kMessage[] = "press wasm shim: intentional";
  return wasmtime_trap_new(kMessage, sizeof(kMessage) - 1);
}

const char kWat[] =
    "(module\n"
    "  (import \"env\" \"press_raise\" (func $press_raise))\n"
    "  (func $inc (param $x f64) (result f64)\n"
    "    (f64.add (local.get $x) (f64.const 1)))\n"
    "  (func $add (param $a f64) (param $b f64) (result f64)\n"
    "    (f64.add (local.get $a) (local.get $b)))\n"
    "  (func $raise\n"
    "    (call $press_raise)\n"
    "    (unreachable))\n"
    "  (func $eval (param $src i64) (result f64)\n"
    "    ;; eval cannot be implemented in pure wasm without host imports.\n"
    "    (f64.const 0))\n"
    "  (export \"inc\" (func $inc))\n"
    "  (export \"add\" (func $add))\n"
    "  (export \"raise\" (func $raise))\n"
    "  (export \"eval\" (func $eval))\n"
    ")\n";

press_status ensure_runtime(press_val *out) {
  Runtime &rt = runtime();
  if (rt.ready) return PRESS_STATUS_OK;
  if (rt.attempted)
    return fail(out, "Wasm runtime initialization failed earlier", PRESS_STATUS_ERR);
  rt.attempted = true;

  rt.engine = wasm_engine_new();
  if (!rt.engine) return fail(out, "wasm_engine_new failed", PRESS_STATUS_ERR);
  rt.store = wasmtime_store_new(rt.engine, nullptr, nullptr);
  if (!rt.store) return fail(out, "wasmtime_store_new failed", PRESS_STATUS_ERR);
  rt.context = wasmtime_store_context(rt.store);
  if (!rt.context) return fail(out, "wasmtime_store_context failed", PRESS_STATUS_ERR);

  wasm_byte_vec_t wasm;
  wasmtime_error_t *err = wasmtime_wat2wasm(kWat, strlen(kWat), &wasm);
  if (err) {
    std::string text = "wasmtime_wat2wasm: " + error_text(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  wasmtime_module_t *module = nullptr;
  err = wasmtime_module_new(rt.engine,
                            reinterpret_cast<const uint8_t *>(wasm.data),
                            wasm.size, &module);
  wasm_byte_vec_delete(&wasm);
  if (err) {
    std::string text = "wasmtime_module_new: " + error_text(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  wasm_functype_t *raise_ty = wasm_functype_new_0_0();
  wasmtime_func_t raise_func;
  wasmtime_func_new(rt.context, raise_ty, press_raise_callback, nullptr, nullptr,
                    &raise_func);
  wasm_functype_delete(raise_ty);

  wasmtime_extern_t import;
  import.kind = WASMTIME_EXTERN_FUNC;
  import.of.func = raise_func;

  wasm_trap_t *trap = nullptr;
  err = wasmtime_instance_new(rt.context, module, &import, 1, &rt.instance, &trap);
  wasmtime_module_delete(module);
  if (trap) {
    std::string text = "wasmtime_instance_new trap: " + trap_text(trap);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }
  if (err) {
    std::string text = "wasmtime_instance_new: " + error_text(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  rt.have_instance = true;
  rt.ready = true;
  return PRESS_STATUS_OK;
}

wasmtime_val_t press_to_wasm(press_val v, wasm_valkind_t kind) {
  wasmtime_val_t val = {};
  if (kind == WASM_F64) {
    val.kind = WASMTIME_F64;
    val.of.f64 = press_is_number(v) ? press_as_number(v) : 0.0;
    return val;
  }
  val.kind = WASMTIME_I64;
  val.of.i64 = static_cast<int64_t>(v);
  return val;
}

press_val wasm_to_press(const wasmtime_val_t &val) {
  if (val.kind == WASMTIME_F64) return press_number(val.of.f64);
  if (val.kind == WASMTIME_I64) return static_cast<uint64_t>(val.of.i64);
  return press_tagged(PRESS_TAG_NULL, 0);
}

press_status call_export(const char *name, const press_val *args, uint32_t argc,
                         press_val *out) {
  press_val ignored = press_tagged(PRESS_TAG_NULL, 0);
  if (out == nullptr) out = &ignored;
  press_status status = ensure_runtime(out);
  if (status != PRESS_STATUS_OK) return status;

  Runtime &rt = runtime();
  wasmtime_extern_t item;
  if (!wasmtime_instance_export_get(rt.context, &rt.instance, name, strlen(name),
                                    &item)) {
    std::string text = std::string("wasm export not found: ") + name;
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }
  if (item.kind != WASMTIME_EXTERN_FUNC) {
    wasmtime_extern_delete(&item);
    std::string text = std::string("wasm export is not a function: ") + name;
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }
  wasmtime_func_t func = item.of.func;
  wasmtime_extern_delete(&item);

  // `wasmtime_func_type` returns a borrowed type; the store owns it.
  const wasm_functype_t *ty = wasmtime_func_type(rt.context, &func);
  if (!ty) return fail(out, "wasmtime_func_type failed", PRESS_STATUS_ERR);
  const wasm_valtype_vec_t *params = wasm_functype_params(ty);
  const wasm_valtype_vec_t *results = wasm_functype_results(ty);
  if (argc != params->size)
    return fail(out, "wasm function arity mismatch", PRESS_STATUS_ERR);

  std::vector<wasmtime_val_t> argv(argc);
  for (uint32_t i = 0; i < argc; ++i)
    argv[i] = press_to_wasm(args[i], wasm_valtype_kind(params->data[i]));

  std::vector<wasmtime_val_t> out_vals(results->size);

  wasm_trap_t *trap = nullptr;
  wasmtime_error_t *err =
      wasmtime_func_call(rt.context, &func, argv.data(), argc, out_vals.data(),
                         out_vals.size(), &trap);
  if (trap) {
    std::string text = "wasm trap: " + trap_text(trap);
    return fail(out, text.c_str(), PRESS_STATUS_THROW);
  }
  if (err) {
    std::string text = "wasm call error: " + error_text(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  *out = out_vals.empty() ? press_tagged(PRESS_TAG_NULL, 0)
                          : wasm_to_press(out_vals[0]);
  return PRESS_STATUS_OK;
}

press_status press_shim_wasm_inc(const press_val *args, uint32_t argc,
                                 press_val *out) {
  return call_export("inc", args, argc, out);
}
press_status press_shim_wasm_add(const press_val *args, uint32_t argc,
                                 press_val *out) {
  return call_export("add", args, argc, out);
}
press_status press_shim_wasm_concat(const press_val *args, uint32_t argc,
                                    press_val *out) {
  if (argc != 2)
    return fail(out, "concat() takes 2 args", PRESS_STATUS_ERR);
  if (press_tag(args[0]) != PRESS_TAG_STR || press_tag(args[1]) != PRESS_TAG_STR)
    return fail(out, "concat() expects strings", PRESS_STATUS_ERR);
  std::string joined =
      std::string(press_string_ptr(args[0])) + press_string_ptr(args[1]);
  if (out) *out = press_string(strdup(joined.c_str()));
  return PRESS_STATUS_OK;
}
press_status press_shim_wasm_raise(const press_val *args, uint32_t argc,
                                   press_val *out) {
  return call_export("raise", args, argc, out);
}
press_status press_shim_wasm_eval(const press_val *args, uint32_t argc,
                                  press_val *out) {
  return call_export("eval", args, argc, out);
}
press_status press_shim_wasm_release(const press_val *args, uint32_t argc,
                                     press_val *out) {
  if (argc == 1 && press_tag(args[0]) == PRESS_TAG_FOREIGN) {
    uint64_t index = press_payload(args[0]);
    Runtime &rt = runtime();
    if (index != 0 && index <= rt.handles.size()) {
      rt.handles[index - 1] = wasmtime_val_t{};
    }
  }
  if (out) *out = press_tagged(PRESS_TAG_NULL, 0);
  return PRESS_STATUS_OK;
}

}  // namespace

extern "C" {

press_status press_shim_wasm_init(void) { return ensure_runtime(nullptr); }

void press_shim_wasm_fini(void) {
  // Process-lifetime engine (Part 5 decision): no teardown.
}

__attribute__((visibility("default"))) press_shim *press_shim_wasm(void) {
  static const press_fn_entry functions[] = {
      {"add", press_shim_wasm_add},
      {"concat", press_shim_wasm_concat},
      {"eval", press_shim_wasm_eval},
      {"inc", press_shim_wasm_inc},
      {"raise", press_shim_wasm_raise},
      {"release", press_shim_wasm_release},
  };
  static press_shim descriptor = {
      "wasm",
      sizeof(functions) / sizeof(functions[0]),
      functions,
      press_shim_wasm_init,
      press_shim_wasm_fini,
  };
  return &descriptor;
}

}  // extern "C"
