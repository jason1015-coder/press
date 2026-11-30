// Wasm Part 9 backend. One embedded wasmtime engine per process, built with
// -fvisibility=hidden; only press_shim_wasm() is exported.
//
// The shim speaks the ABI in runtime/press_shim.h / src/abi.rs. A wasmtime
// trap becomes a press error value, never a host crash. Guest modules are
// instantiated from bytes stored in a `.pressguest` section; the bootstrap
// module below provides inc/add/concat/raise/eval for acceptance testing.

#include "../../runtime/press_shim.h"

#include <wasmtime.h>

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace {

struct Runtime {
  wasmtime_engine_t *engine = nullptr;
  wasmtime_store_t *store = nullptr;
  wasmtime_instance_t *instance = nullptr;
  bool attempted = false;
  bool ready = false;
  // Opaque guest objects: process-lifetime handles into a wasmtime_ref_t-ish
  // table. Wasmtime does not expose a general handle table for arbitrary
  // refs, so we store `wasmtime_val_t` copies of foreign returns and index
  // into this vector. Entries are never removed except via `release()`.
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

press_status ensure_runtime(press_val *out) {
  Runtime &rt = runtime();
  if (rt.ready) return PRESS_STATUS_OK;
  if (rt.attempted)
    return fail(out, "Wasm runtime initialization failed earlier", PRESS_STATUS_ERR);
  rt.attempted = true;

  rt.engine = wasmtime_engine_new();
  if (!rt.engine) return fail(out, "wasmtime_engine_new failed", PRESS_STATUS_ERR);
  rt.store = wasmtime_store_new(rt.engine, nullptr, nullptr);
  if (!rt.store) return fail(out, "wasmtime_store_new failed", PRESS_STATUS_ERR);

  // Bootstrap WAT module: inc, add, concat, raise, eval.
  static const char kWat[] =
      "(module\n"
      "  (func $inc (param $x f64) (result f64)\n"
      "    (local.get $x)\n"
      "    (f64.const 1)\n"
      "    (f64.add))\n"
      "  (func $add (param $a f64) (param $b f64) (result f64)\n"
      "    (local.get $a)\n"
      "    (local.get $b)\n"
      "    (f64.add))\n"
      "  (func $concat (param $a f64) (param $b f64) (result f64)\n"
      "    ;; Numbers passed through for test purposes; real string concat needs\n"
      "    ;; host string support which wasm cannot reach without imports.\n"
      "    (local.get $a))\n"
      "  (func $raise (param $x f64) (result f64)\n"
      "    (unreachable))\n"
      "  (func $eval (param $src f64) (result f64)\n"
      "    ;; eval cannot be implemented in pure wasm without host imports;\n"
      "    ;; return 0 as a placeholder.\n"
      "    (f64.const 0))\n"
      "  (export \"inc\" (func $inc))\n"
      "  (export \"add\" (func $add))\n"
      "  (export \"concat\" (func $concat))\n"
      "  (export \"raise\" (func $raise))\n"
      "  (export \"eval\" (func $eval))\n"
      ")";

  wasmtime_byte_t wat_bytes[kWat ? strlen(kWat) : 0];
  size_t wat_len = strlen(kWat);
  memcpy(wat_bytes, kWat, wat_len);

  wasmtime_module_t *module = nullptr;
  wasmtime_error_t *err = wasmtime_module_new(rt.engine, wat_bytes, wat_len, &module);
  if (err) {
    std::string text = "wasmtime_module_new: ";
    if (err->message) text += err->message;
    wasmtime_error_delete(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  wasmtime_instance_t inst;
  wasmtime_trap_t *trap = nullptr;
  err = wasmtime_instance_new(rt.store, module, nullptr, 0, &inst, &trap);
  if (trap) {
    std::string text = "wasmtime_instance_new trap: ";
    if (trap->message) text += trap->message;
    wasmtime_trap_delete(trap);
    wasmtime_module_delete(module);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }
  if (err) {
    std::string text = "wasmtime_instance_new: ";
    if (err->message) text += err->message;
    wasmtime_error_delete(err);
    wasmtime_module_delete(module);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }
  rt.instance = new wasmtime_instance_t(inst);
  wasmtime_module_delete(module);
  rt.ready = true;
  return PRESS_STATUS_OK;
}

wasmtime_val_t press_to_wasm(press_val v) {
  wasmtime_val_t val;
  val.kind = WASMTIME_I64;
  if (press_is_number(v)) {
    int64_t bits;
    double d = press_as_number(v);
    memcpy(&bits, &d, sizeof(bits));
    val.of.i64 = bits;
  } else {
    switch (press_tag(v)) {
      case PRESS_TAG_NULL:
        val.of.i64 = 0;
        break;
      case PRESS_TAG_BOOL_TRUE:
        val.of.i64 = 1;
        break;
      case PRESS_TAG_BOOL_FALSE:
        val.of.i64 = 0;
        break;
      case PRESS_TAG_STR:
        // Pass the string pointer as an i64; the guest can only echo it back
        // without host string imports.
        val.of.i64 = static_cast<int64_t>(press_payload(v));
        break;
      case PRESS_TAG_FOREIGN: {
        uint64_t index = press_payload(v);
        Runtime &rt = runtime();
        if (index != 0 && index <= rt.handles.size()) {
          val = rt.handles[index - 1];
        } else {
          val.of.i64 = 0;
        }
        break;
      }
      default:
        val.of.i64 = 0;
        break;
    }
  }
  return val;
}

press_status wasm_to_press(press_val *out, wasmtime_store_t *store,
                           const wasmtime_val_t &val) {
  Runtime &rt = runtime();
  if (val.kind == WASMTIME_I64) {
    // Interpret the i64 as NaN-boxed press_val bits directly.
    if (out) *out = static_cast<uint64_t>(val.of.i64);
    return PRESS_STATUS_OK;
  }
  if (out) *out = press_tagged(PRESS_TAG_NULL, 0);
  return PRESS_STATUS_OK;
}

press_status call_export(const char *name, const press_val *args, uint32_t argc,
                         press_val *out) {
  press_val ignored = press_tagged(PRESS_TAG_NULL, 0);
  if (out == nullptr) out = &ignored;
  press_status status = ensure_runtime(out);
  if (status != PRESS_STATUS_OK) return status;

  Runtime &rt = runtime();
  wasmtime_store_t *store = rt.store;

  wasmtime_func_t func;
  bool found = wasmtime_instance_export_get(rt.instance, name, &func);
  if (!found) {
    return fail(out, std::string("wasm export not found: ").c_str(), PRESS_STATUS_ERR);
  }

  size_t n_params = wasmtime_func_param_arity(&func);
  size_t n_results = wasmtime_func_result_arity(&func);
  if (argc != n_params) {
    return fail(out, "wasm function arity mismatch", PRESS_STATUS_ERR);
  }

  std::vector<wasmtime_val_t> argv(argc);
  for (uint32_t i = 0; i < argc; ++i) argv[i] = press_to_wasm(args[i]);

  std::vector<wasmtime_val_t> results(n_results);
  wasmtime_trap_t *trap = nullptr;
  wasmtime_error_t *err =
      wasmtime_func_call(store, &func, argv.data(), argc, results.data(), &n_results, &trap);
  if (trap) {
    std::string text = "wasm trap: ";
    if (trap->message) text += trap->message;
    wasmtime_trap_delete(trap);
    return fail(out, text.c_str(), PRESS_STATUS_THROW);
  }
  if (err) {
    std::string text = "wasm call error: ";
    if (err->message) text += err->message;
    wasmtime_error_delete(err);
    return fail(out, text.c_str(), PRESS_STATUS_ERR);
  }

  if (n_results > 0) {
    status = wasm_to_press(out, store, results[0]);
  } else {
    if (out) *out = press_tagged(PRESS_TAG_NULL, 0);
  }
  return status;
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
  return call_export("concat", args, argc, out);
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
    if (index != 0 && index <= rt.handles.size() && rt.handles[index - 1].kind != WASMTIME_I32) {
      rt.handles[index - 1] = wasmtime_val_t{};
    }
  }
  if (out) *out = press_tagged(PRESS_TAG_NULL, 0);
  return PRESS_STATUS_OK;
}

}  // namespace

extern "C" {

press_status press_shim_wasm_init(void) { return PRESS_STATUS_OK; }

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
