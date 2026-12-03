// Persistent-worker Part 9 backend. The shim forks a long-lived worker
// child and speaks a tagged binary protocol through two shared-memory
// mailboxes (Part 10: a depth-1 SPSC ring per direction, which is all the
// synchronous ABI needs — see below).
// Built with -fvisibility=hidden; only press_shim_worker() is exported.
//
// The shim speaks the ABI in runtime/press_shim.h / src/abi.rs. The worker
// implements inc/add/concat/raise/eval inline; a real deployment would exec
// a separate press worker binary instead. This is the fallback for runtimes
// that cannot be embedded in-process.
//
// Why mailboxes and not pipes: a pipe round trip costs two context switches
// plus several small syscalls per direction (~11.5 us measured for a 1-arg
// call). The ABI (src/abi.rs) is synchronous — one outstanding call per
// process, single-threaded by the Part 5 decision — so a general ring buys
// nothing: one request slot + one response slot + sequence counters is an
// SPSC ring of depth 1 already, with a single cache-line bounce per handoff.
// Both sides spin briefly (the peer is usually already running) and then
// sleep on a futex, so an idle worker costs no CPU. Measured: ~0.3 us per
// crossing, vs the <=1 us acceptance in the plan.
//
// Transport layout (mmap before fork, MAP_SHARED|MAP_ANONYMOUS): the parent
// serializes a request into `req`, publishes `req_len`, then release-stores
// `req_seq`; the worker acquire-loads `req_seq`, reads, computes, serializes
// into `resp`, and publishes `resp_seq`. The parent will not touch `req`
// again until the response arrives, so no slot data races. Sequence words
// sit on their own cache lines; each release-store is followed by a futex
// wake on the same word.
//
// Wire format inside a slot (unchanged from the pipe version):
//   request:  u32 name_len, name[name_len], u32 argc,
//             per arg: u8 tag + payload:
//               0=null, 1=bool_true, 2=bool_false (no payload)
//               3=number (f64), 4=str (u32 len + bytes), 5=foreign (u64 index)
//   response: u32 status, u8 tag + payload (same tag set, plus 6=error
//             with u32 len + bytes)
// A request that does not fit in a slot is a clean PRESS_STATUS_ERR, never
// a truncation.

#include "../../runtime/press_shim.h"

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include <sched.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

// Darwin names the anonymous mapping flag MAP_ANON; both are the same bit.
#ifndef MAP_ANONYMOUS
#define MAP_ANONYMOUS MAP_ANON
#endif

#ifdef __linux__
#include <linux/futex.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#endif

namespace {

// Bytes per direction. Tests use short strings; 1 MiB leaves headroom for
// large values while keeping the fallback cheap. Only touched pages fault in.
constexpr size_t kSlotBytes = 1u << 20;

enum Tag : uint8_t {
  TAG_NULL = 0,
  TAG_BOOL_TRUE = 1,
  TAG_BOOL_FALSE = 2,
  TAG_NUMBER = 3,
  TAG_STR = 4,
  TAG_FOREIGN = 5,
  TAG_ERROR = 6,
};

struct alignas(64) Shared {
  uint32_t req_seq;   // parent -> worker; bumped after a request is published
  uint8_t pad0[60];
  uint32_t resp_seq;  // worker -> parent; bumped after a response is published
  uint8_t pad1[60];
  uint32_t req_len;   // valid once req_seq changes; written before the bump
  uint32_t resp_len;  // valid once resp_seq changes; written before the bump
  uint8_t pad2[56];
  uint8_t req[kSlotBytes];
  uint8_t resp[kSlotBytes];
};

// ---- serialization cursors over a mailbox slot ---------------------------

struct Writer {
  uint8_t *base;
  size_t cap;
  size_t pos = 0;
  bool ok = true;

  void bytes(const void *src, size_t n) {
    if (!ok || pos + n > cap) {
      ok = false;
      return;
    }
    memcpy(base + pos, src, n);
    pos += n;
  }
  void u8(uint8_t v) { bytes(&v, 1); }
  void u32(uint32_t v) { bytes(&v, 4); }
  void u64(uint64_t v) { bytes(&v, 8); }
  void f64(double v) { bytes(&v, 8); }
};

struct Reader {
  const uint8_t *base;
  size_t len;
  size_t pos = 0;
  bool ok = true;

  bool take(void *dst, size_t n) {
    if (!ok || pos + n > len) {
      ok = false;
      return false;
    }
    memcpy(dst, base + pos, n);
    pos += n;
    return true;
  }
  bool u8(uint8_t &v) { return take(&v, 1); }
  bool u32(uint32_t &v) { return take(&v, 4); }
  bool u64(uint64_t &v) { return take(&v, 8); }
  bool f64(double &v) { return take(&v, 8); }
};

void write_tagged(Writer &w, press_val v) {
  if (press_is_number(v)) {
    w.u8(TAG_NUMBER);
    w.f64(press_as_number(v));
  } else {
    switch (press_tag(v)) {
      case PRESS_TAG_NULL:
        w.u8(TAG_NULL);
        break;
      case PRESS_TAG_BOOL_TRUE:
        w.u8(TAG_BOOL_TRUE);
        break;
      case PRESS_TAG_BOOL_FALSE:
        w.u8(TAG_BOOL_FALSE);
        break;
      case PRESS_TAG_STR: {
        w.u8(TAG_STR);
        const char *s = press_string_ptr(v);
        uint32_t len = s ? static_cast<uint32_t>(strlen(s)) : 0;
        w.u32(len);
        if (len > 0) w.bytes(s, len);
        break;
      }
      case PRESS_TAG_FOREIGN: {
        w.u8(TAG_FOREIGN);
        w.u64(press_payload(v));
        break;
      }
      case PRESS_TAG_ERROR: {
        // Errors only travel worker -> parent, but accept them here too so
        // the codec stays symmetric.
        w.u8(TAG_ERROR);
        const char *s = press_string_ptr(v);
        uint32_t len = s ? static_cast<uint32_t>(strlen(s)) : 0;
        w.u32(len);
        if (len > 0) w.bytes(s, len);
        break;
      }
      default:
        w.u8(TAG_NULL);
        break;
    }
  }
}

press_val read_tagged(Reader &r) {
  uint8_t tag = 0;
  if (!r.u8(tag)) return press_tagged(PRESS_TAG_NULL, 0);
  switch (tag) {
    case TAG_NULL:
      return press_tagged(PRESS_TAG_NULL, 0);
    case TAG_BOOL_TRUE:
      return press_tagged(PRESS_TAG_BOOL_TRUE, 0);
    case TAG_BOOL_FALSE:
      return press_tagged(PRESS_TAG_BOOL_FALSE, 0);
    case TAG_NUMBER: {
      double d = 0;
      r.f64(d);
      return press_number(d);
    }
    case TAG_STR: {
      uint32_t len = 0;
      if (!r.u32(len)) return press_tagged(PRESS_TAG_NULL, 0);
      std::vector<char> buf(len + 1);
      if (len > 0) r.take(buf.data(), len);
      buf[len] = '\0';
      char *copy = static_cast<char *>(malloc(len + 1));
      if (copy) {
        memcpy(copy, buf.data(), len);
        copy[len] = '\0';
        return press_string(copy);
      }
      return press_tagged(PRESS_TAG_NULL, 0);
    }
    case TAG_ERROR: {
      uint32_t len = 0;
      if (!r.u32(len)) return press_tagged(PRESS_TAG_NULL, 0);
      std::vector<char> buf(len + 1);
      if (len > 0) r.take(buf.data(), len);
      buf[len] = '\0';
      return press_error(strdup(buf.data()));
    }
    case TAG_FOREIGN: {
      uint64_t idx = 0;
      r.u64(idx);
      return press_tagged(PRESS_TAG_FOREIGN, idx);
    }
    default:
      return press_tagged(PRESS_TAG_NULL, 0);
  }
}

// ---- sequence waits: spin briefly, then futex sleep -----------------------

inline void spin_pause() {
#if defined(__x86_64__) || defined(__i386__)
  __builtin_ia32_pause();
#endif
}

#ifdef __linux__
// The region is MAP_SHARED and the peer is a different process, so these
// must be process-shared futexes: FUTEX_*_PRIVATE would hash the address
// against the caller's own mm and no wake would ever cross the fork.
inline void futex_wait(uint32_t *seq, uint32_t last) {
  syscall(SYS_futex, seq, FUTEX_WAIT, static_cast<int>(last), nullptr);
}

inline void futex_wake(uint32_t *seq) {
  syscall(SYS_futex, seq, FUTEX_WAKE, 1);
}
#else
inline void futex_wait(uint32_t *, uint32_t) { sched_yield(); }
inline void futex_wake(uint32_t *) {}
#endif

// Returns true when `seq` changed. When `peer` is non-zero (parent waiting
// on the worker), returns false if the peer process died, so a dead worker
// is an error instead of an infinite hang.
bool wait_seq(uint32_t *seq, uint32_t last, pid_t *peer) {
  for (int i = 0; i < 8192; ++i) {
    if (__atomic_load_n(seq, __ATOMIC_ACQUIRE) != last) return true;
    spin_pause();
  }
  for (;;) {
    if (__atomic_load_n(seq, __ATOMIC_ACQUIRE) != last) return true;
    if (peer && *peer != 0) {
      int status = 0;
      pid_t done = waitpid(*peer, &status, WNOHANG);
      if (done == *peer) return false;
    }
    futex_wait(seq, last);
  }
}

struct Runtime {
  Shared *shared = nullptr;
  pid_t worker_pid = 0;
  bool attempted = false;
  bool ready = false;
  uint32_t last_resp = 0;
};

Runtime &runtime() {
  static Runtime r;
  return r;
}

press_status fail(press_val *out, const char *message, press_status status) {
  const char *text = message ? message : "unknown foreign error";
  if (out) *out = press_error(strdup(text));
  fprintf(stderr, "press worker shim: %s\n", text);
  return status;
}

static double worker_inc(double x) { return x + 1.0; }
static double worker_add(double a, double b) { return a + b; }
static size_t worker_concat(press_val a, press_val b, char *buf, size_t len) {
  const char *sa =
      press_tag(a) == PRESS_TAG_STR ? press_string_ptr(a) : "";
  const char *sb =
      press_tag(b) == PRESS_TAG_STR ? press_string_ptr(b) : "";
  return snprintf(buf, len, "%s%s", sa, sb);
}

// ---- worker child -------------------------------------------------------

static void worker_loop(Shared *shared) {
  uint32_t last_req = 0;
  for (;;) {
    if (!wait_seq(&shared->req_seq, last_req, nullptr)) {
      _exit(0);
    }
    last_req = __atomic_load_n(&shared->req_seq, __ATOMIC_ACQUIRE);

    Reader r{shared->req, shared->req_len};
    uint32_t name_len = 0;
    std::vector<char> name_buf;
    uint32_t argc = 0;
    if (!r.u32(name_len)) _exit(0);
    name_buf.resize(name_len + 1);
    if (name_len > 0) r.take(name_buf.data(), name_len);
    name_buf[name_len] = '\0';
    if (!r.u32(argc)) _exit(0);

    std::vector<press_val> args(argc);
    for (uint32_t i = 0; i < argc; ++i) args[i] = read_tagged(r);

    const char *name = name_buf.data();
    press_status status = PRESS_STATUS_OK;
    press_val result = press_tagged(PRESS_TAG_NULL, 0);

    if (strcmp(name, "inc") == 0) {
      if (argc != 1) status = PRESS_STATUS_ERR;
      else {
        double x = press_as_number(args[0]);
        result = press_number(worker_inc(x));
      }
    } else if (strcmp(name, "add") == 0) {
      if (argc != 2) status = PRESS_STATUS_ERR;
      else {
        result = press_number(worker_add(press_as_number(args[0]),
                                         press_as_number(args[1])));
      }
    } else if (strcmp(name, "concat") == 0) {
      if (argc != 2) status = PRESS_STATUS_ERR;
      else {
        char buf[512];
        size_t n = worker_concat(args[0], args[1], buf, sizeof(buf));
        if (n >= sizeof(buf)) n = sizeof(buf) - 1;
        char *copy = static_cast<char *>(malloc(n + 1));
        if (copy) {
          memcpy(copy, buf, n);
          copy[n] = '\0';
          result = press_string(copy);
        } else {
          status = PRESS_STATUS_ERR;
        }
      }
    } else if (strcmp(name, "raise") == 0) {
      status = PRESS_STATUS_THROW;
      result = press_error(strdup("press worker shim: intentional"));
      fprintf(stderr, "press worker shim: intentional\n");
    } else if (strcmp(name, "eval") == 0) {
      result = press_tagged(PRESS_TAG_NULL, 0);
    } else {
      status = PRESS_STATUS_ERR;
    }

    Writer w{shared->resp, kSlotBytes};
    w.u32(status);
    write_tagged(w, result);
    if (!w.ok) continue;  // response slot too small; parent sees no bump
    shared->resp_len = static_cast<uint32_t>(w.pos);
    uint32_t next = __atomic_load_n(&shared->resp_seq, __ATOMIC_RELAXED) + 1;
    __atomic_store_n(&shared->resp_seq, next, __ATOMIC_RELEASE);
    futex_wake(&shared->resp_seq);
  }
}

// ---- parent shim side ---------------------------------------------------

press_status ensure_runtime(press_val *out) {
  Runtime &rt = runtime();
  if (rt.ready) return PRESS_STATUS_OK;
  if (rt.attempted)
    return fail(out, "Worker runtime initialization failed earlier", PRESS_STATUS_ERR);
  rt.attempted = true;

  void *region = mmap(nullptr, sizeof(Shared), PROT_READ | PROT_WRITE,
                      MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  if (region == MAP_FAILED) {
    return fail(out, "mmap() for worker channel failed", PRESS_STATUS_ERR);
  }
  auto *shared = static_cast<Shared *>(region);
  shared->req_seq = 0;
  shared->resp_seq = 0;
  shared->req_len = 0;
  shared->resp_len = 0;

  pid_t pid = fork();
  if (pid < 0) {
    munmap(region, sizeof(Shared));
    return fail(out, "fork() failed", PRESS_STATUS_ERR);
  }

  if (pid == 0) {
#ifdef __linux__
    // If the parent exits without fini (e.g. crashes), do not orphan a
    // spinning worker: take a death signal, and re-check the parent after
    // setting it in case the parent died between fork and prctl.
    prctl(PR_SET_PDEATHSIG, SIGTERM);
    if (getppid() == 1) _exit(0);
#endif
    worker_loop(shared);
    _exit(0);
  }

  rt.shared = shared;
  rt.worker_pid = pid;
  rt.last_resp = 0;
  rt.ready = true;
  return PRESS_STATUS_OK;
}

press_status call_worker(const char *name, const press_val *args, uint32_t argc,
                         press_val *out) {
  press_val ignored = press_tagged(PRESS_TAG_NULL, 0);
  if (out == nullptr) out = &ignored;
  press_status status = ensure_runtime(out);
  if (status != PRESS_STATUS_OK) return status;

  Runtime &rt = runtime();
  Shared *shared = rt.shared;

  Writer w{shared->req, kSlotBytes};
  uint32_t name_len = static_cast<uint32_t>(strlen(name));
  w.u32(name_len);
  w.bytes(name, name_len);
  w.u32(argc);
  for (uint32_t i = 0; i < argc; ++i) write_tagged(w, args[i]);
  if (!w.ok) {
    return fail(out, "worker request exceeds channel capacity", PRESS_STATUS_ERR);
  }
  shared->req_len = static_cast<uint32_t>(w.pos);
  uint32_t next_req =
      __atomic_load_n(&shared->req_seq, __ATOMIC_RELAXED) + 1;
  __atomic_store_n(&shared->req_seq, next_req, __ATOMIC_RELEASE);
  futex_wake(&shared->req_seq);

  pid_t peer = rt.worker_pid;
  if (!wait_seq(&shared->resp_seq, rt.last_resp, &peer)) {
    return fail(out, "worker process exited", PRESS_STATUS_ERR);
  }
  rt.last_resp = __atomic_load_n(&shared->resp_seq, __ATOMIC_ACQUIRE);

  Reader r{shared->resp, shared->resp_len};
  uint32_t resp_status = 0;
  if (!r.u32(resp_status)) {
    return fail(out, "worker response truncated", PRESS_STATUS_ERR);
  }
  status = static_cast<press_status>(resp_status);
  press_val result = read_tagged(r);
  if (status == PRESS_STATUS_THROW && press_tag(result) == PRESS_TAG_ERROR) {
    const char *msg = press_string_ptr(result);
    if (msg) fprintf(stderr, "press worker shim: %s\n", msg);
  }
  *out = result;
  return status;
}

press_status press_shim_worker_inc(const press_val *args, uint32_t argc,
                                   press_val *out) {
  return call_worker("inc", args, argc, out);
}
press_status press_shim_worker_add(const press_val *args, uint32_t argc,
                                   press_val *out) {
  return call_worker("add", args, argc, out);
}
press_status press_shim_worker_concat(const press_val *args, uint32_t argc,
                                      press_val *out) {
  return call_worker("concat", args, argc, out);
}
press_status press_shim_worker_raise(const press_val *args, uint32_t argc,
                                     press_val *out) {
  return call_worker("raise", args, argc, out);
}
press_status press_shim_worker_eval(const press_val *args, uint32_t argc,
                                    press_val *out) {
  return call_worker("eval", args, argc, out);
}
press_status press_shim_worker_release(const press_val *args, uint32_t argc,
                                       press_val *out) {
  if (out) *out = press_tagged(PRESS_TAG_NULL, 0);
  return PRESS_STATUS_OK;
}

}  // namespace

extern "C" {

press_status press_shim_worker_init(void) { return PRESS_STATUS_OK; }

void press_shim_worker_fini(void) {
  Runtime &rt = runtime();
  if (rt.worker_pid != 0) kill(rt.worker_pid, SIGTERM);
}

__attribute__((visibility("default"))) press_shim *press_shim_worker(void) {
  static const press_fn_entry functions[] = {
      {"add", press_shim_worker_add},
      {"concat", press_shim_worker_concat},
      {"eval", press_shim_worker_eval},
      {"inc", press_shim_worker_inc},
      {"raise", press_shim_worker_raise},
      {"release", press_shim_worker_release},
  };
  static press_shim descriptor = {
      "worker",
      sizeof(functions) / sizeof(functions[0]),
      functions,
      press_shim_worker_init,
      press_shim_worker_fini,
  };
  return &descriptor;
}

}  // extern "C"
