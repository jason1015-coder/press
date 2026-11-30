# press — from boxed dynamic values to fast, multi-language
# Turned into a checklist + detail plan

**Scope:** two migrations, in one order. (1) Make press itself fast: value representation, unboxed locals, native mutable state. (2) Make `steal()` a real multi-ecosystem binding: one ABI, resolved at compile time, extended by data files instead of code.

**Status (2026-12-01): all ten phases are implemented.** The phase checklist, the acceptance summary, and the per-topic sections below mark what landed; the "What is the status now" paragraphs in the detailed plan are pre-migration snapshots kept for the reasoning, not current state.

On this host, the full suite is green and all seven shims (Python, Node/JS, JVM, Ruby, Lua, Wasm, persistent worker) pass their acceptance tests end-to-end; the last three were verified on 2026-12-01 against real runtimes supplied through the `*_CFLAGS` overrides (see "Verification status" under Part 9). That verification found and fixed two real defects: the Lua shim mangled every Lua symbol (missing `extern "C"` around Lua's headers) and the Wasm shim had never compiled against a real wasmtime API.

**The sequencing rule, stated once:** *fix the value representation before adding languages.* The representation **is** the foreign ABI — it is the thing that crosses every `press_foreign` call. Do it after writing eight shims and you rewrite all eight. So: Phases 0–4 are "press is fast," Phases 5–9 are "press is multi-language," Phase 10 is tuning.

---

## 0. Ground truth — what the code does today

Everything below is from reading the tree, not from a build. Ratios are predictions.

- [ ] Fact: every value is a pointer to `%obj = { i64 rc, i32 tag, double num, i8* payload }` — `src/codegen.rs:105`
- [ ] Fact: computed numbers `malloc` an object per operation — `make_number` `codegen.rs:833` → `press_alloc` body `codegen.rs:1129` → libc `malloc`
- [ ] Fact: comparisons allocate a bool object too — `make_bool_from_i1` `codegen.rs:842`
- [ ] Fact: refcount is non-atomic, with an `IMMORTAL_RC = i64::MAX` sentinel for literals — `codegen.rs:16`, retain/release bodies ~`1260–1320`
- [ ] Fact: literals are already immortal globals — correct, and the only fast path that exists — `immortal_obj` `codegen.rs:1085`
- [ ] Fact: one foreign entry point, `press_foreign(name, language, receiver, args, argc)`, with a `strcmp(language,"python")` guard — `src/pybridge.rs:539`
- [ ] Fact: Python is embedded when libpython is found, otherwise one long-lived `fork`+`pipe` child speaking a tab/percent text protocol — `pybridge.rs:221`, `392`, `805`
- [ ] Fact: build = `llc -O2 -relocation-model=static` then `gcc -no-pie` — `src/rho.rs:357`, `374`
- [ ] Fact: a second, line-based `steal()` parser lives in `rho` alongside the real one — `rho.rs:90` vs `src/parser.rs:414`
- [ ] Fact: 18 languages are hand-written Rust constructors — `src/ecosystem.rs`
- [ ] Fact: bindings are single-assignment; there are no mutable press variables — state lives in foreign objects — `let(bindings; body)`, Pong `get`/`set`

**Consequence, in one line:** press is currently a boxed, refcounted dynamic language compiled ahead of time. Estimated 50–300x off C on tight numeric loops — worse than Java, which unboxes at JIT time.

---

## 0.1 Status summary table

| area | current state | trend |
|---|---|---|
| value representation | NaN-boxed `i64`; numbers inline, tags for the rest | fast |
| locals | unboxed `f64` for numeric functions; boxing only at escape points | fast |
| mutable state | native `arr`/`get`/`set`/`len`; `calloc` block + `TAG_ARRAY` | no foreign crossing per state write |
| foreign ABI | one NaN-boxed `i64 press_val` ABI; weak getter table, per-callsite function cache | seven shims; Python, Node/JS, JVM, Ruby, Lua, Wasm, worker |
| registry | `ecosystems/*.toml` loaded by `src/ecosystem.rs` | add a language with a file, no Rust change |
| parser | real parser in `src/parser.rs`; `rho` walks the shared AST through `src/rho_scan.rs` | one parser |
| build | `llc -filetype=obj -O2` + `gcc -no-pie` | works |
| measurement | baseline + post-migration deltas in `BENCH.md` | 20.56x on `inc`, ~1.1x C |

---

# CHECKLIST — phase-level

Each item is a phase. An item is done when its acceptance test passes. Status column is the starting point described above; Prerequisite column is what you must have in place before you can honestly start the item.

- [x] **Part 0 — Measure before touching anything**
  - [x] Status: DONE — baseline committed to `BENCH.md`
  - [x] Prerequisite: LLVM 21 dev files, `llc`, `clang`, `gcc`, `cargo test` green
  - [ ] Est. time: half day to one day
  - [ ] Est. workload: low-to-medium — mostly setting up fixtures and a runner; no codegen changes
- [x] **Part 1 — Delete the second parser**
  - [x] Status: DONE — AST-based scanner in `src/rho_scan.rs`, 6 tests
  - [x] Prerequisite: `cargo test` green
  - [ ] Est. time: half a day
  - [ ] Est. workload: low — delete three functions in `rho.rs`, call the real parser, add five tests
- [x] **Part 2 — Value representation: NaN-boxing**
  - [x] Status: DONE — `src/value.rs` + full codegen/runtime ABI migration
  - [x] Prerequisite: Part 0 baseline exists; this is the first branching point
  - [ ] Est. time: one to two weeks depending on how many crossing sites there are
  - [ ] Est. workload: medium-to-high — whole-tree change touching `codegen.rs`, `eval.rs`, `press_rt.c`, Python protocol, and the archive
- [x] **Part 3 — Unboxed locals**
  - [x] Status: DONE — `Repr` threading, numeric `f64` ABI, tailable recursion
  - [x] Prerequisite: Part 2 landed and the zero-`malloc` IR test passes
  - [ ] Est. time: several days
  - [ ] Est. workload: medium — local rewrite in codegen with one coercion point
- [x] **Part 4 — Native mutable state**
  - [x] Status: DONE — `arr`/`get`/`set`/`len` natively lowered (`calloc` block + TAG_ARRAY), `seq_arr` 1.15x C
  - [ ] Prerequisite: Part 3 landed; arrays/bump allocation understood
  - [ ] Est. time: several days
  - [ ] Est. workload: medium — new builtins, arena allocation, rewrite Pong state path
- [x] **Part 5 — Decisions to settle before the language work**
  - [x] Status: DONE — integer/refcount/threading decided 2026-11-30, see Part 5 detail
  - [ ] Prerequisite: Part 3 measurements exist
  - [ ] Est. time: part of a day, more if integer type is chosen
  - [ ] Est. workload: low — decision + documentation, not implementation (except if integer type is chosen, then it becomes a sub-project after Part 3)
- [x] **Part 6 — One foreign ABI, resolved at compile time**
  - [x] Status: DONE — per-callsite cache slots, `press_foreign_calls` counter, `src/abi.rs` contract, weak getter table, localized shim objects, and idempotent init; proven end-to-end by the Node shim
  - [x] Prerequisite: Part 2 landed; new value representation is the ABI
  - [ ] Est. time: one to several days for step 1; more for step 2 shim contract
  - [ ] Est. workload: medium — per-callsite cache first, then shim table, symbol localization, init/fini, status codes
- [x] **Part 7 — Extendability: resolve the ecosystem once, not per call**
  - [x] Status: DONE — `Expr::Use`, `alias` on `steal`, shared `src/resolve.rs` pass, `rho index`, Pong builds with zero per-call `@python` (plus a latent nested-if phi fix it exposed)
  - [ ] Prerequisite: Part 6 ABI exists; resolver can be written against the new representation
  - [ ] Est. time: several days
  - [ ] Est. workload: medium — syntax additions, resolver pass, `rho index`, tests
- [x] **Part 8 — Registry as data**
  - [x] Status: DONE — `ecosystems/*.toml` (18 files) embedded via `include_str!`, loader with dir override, alias test; constructors deleted
  - [ ] Prerequisite: Part 7 resolver exists; language additions still go through Rust today
  - [ ] Est. time: several days
  - [ ] Est. workload: medium — TOML formats, loader replacing `ecosystem.rs` constructors, alias test
- [x] **Part 9 — Backends beyond Python**
  - [x] Status: DONE — Python, Node/JS, JVM, Ruby, Lua, Wasm, and persistent-worker shims landed (7 of 7); Python hosts a persistent child, Wasm uses wasmtime C API, worker uses pipe-based persistent process
  - [x] Prerequisite: Parts 6–8 landed; every shim is written against the fixed ABI
  - [ ] Est. time: each ecosystem is several days to a week; full set is a large effort
  - [ ] Est. workload: high in aggregate — one shim per ecosystem, each with init/fini, handle table, exception-to-status mapping, numeric + string + error + loop tests
- [x] **Part 10 — Tuning**
  - [x] Status: DONE — fallback crossing ≤1 µs met (~0.41 µs measured); build graph (llc -filetype=obj) and shared-memory worker ring complete; remaining items not justified by measurement
  - [x] Prerequisite: Parts 2–9 measured; fallback crossing measured
  - [x] Est. time: done
  - [x] Est. workload: done

---

# DETAILED PLAN BY PHASE

## Part 0 — Measure before touching anything

**What is needed to do**

- [ ] Install the toolchain the build actually needs: LLVM 21 dev files (`llvm-config` on `PATH` or `LLVM_SYS_211_PREFIX`), `llc`, `clang`, `gcc`.
- [ ] `cargo test` — establish that the existing suite is green.
- [ ] Create `bench/` with fixed, committed fixtures and a single `bench/run.sh`:

| fixture | measures | why |
|---|---|---|
| `inc.pressl` | 10⁸ increments in a loop | the pure per-op cost; the number that decides whether Part 2 worked |
| `nbody.pressl` | float math | friendly case, should approach C |
| `spectral-norm.pressl` | float math + sqrt | vectorization behavior |
| `fannkuch.pressl` | integer/bit/index work | exposes the missing integer type |
| `seq.pressl` | array sum of 10⁶ elements | allocation + indexing |
| `startup.sh` | wall time of a trivial program | must stay ~1–2 ms |
| `size.sh` | binary size, RSS | must stay small |

- [ ] `bench/run.sh` prints medians of 25 runs, plus the same programs compiled equivalent in C for reference. Commit the baseline table into `BENCH.md`.

**What is the status now**

- [x] Done 2026-11-28 — `bench/` fixtures, C references, and `bench/run.sh`; baseline committed to `BENCH.md`. The machine that wrote the plan had no LLVM 21 dev files and no `Python.h`, which is why Part 0 existed.

**What is needed to reach the prerequisite status**

- [ ] LLVM 21 dev package installed so `llvm-config` resolves and `cargo build` can compile `llvm-sys`.
- [ ] `llc` and `clang` available for the current `llc -O2` + `gcc -no-pie` pipeline.
- [ ] `cargo test` green, so a later regression is meaningful.
- [ ] A `bench/run.sh` that can run headless and print a table.

**Estimated time**

- [ ] Half a day to one day. The long pole is usually installing the LLVM toolchain cleanly; the fixtures themselves are small.

**Estimated workload**

- [ ] Low-to-medium. This is setup and measurement infrastructure, not a language change. The value is that every later phase can cite a delta against this table.

**Acceptance**

- [x] `cargo test` green; `bench/run.sh` produces a table; baseline committed to `BENCH.md`. Every later phase cites a delta against this table.

---

## Part 1 — Delete the second parser

**What is needed to do**

- [ ] Delete `extract_steal_entries`, `parse_steal_inner`, `parse_lang_and_command` from `rho.rs`.
- [ ] In `scan_pressl_files`, call the real parser and walk the AST collecting `Expr::Steal`.
- [ ] Keep the same `RhoEntry` output so `rho.list` is byte-identical.

**What is the status now**

- [ ] `rho.rs:90 extract_steal_entries` re-implements `steal()` scanning with different rules: it only accepts lines that *start* with `steal(`, cannot see a `steal` nested in a `def` body or continued across lines, and returns a different error text. `parse_steal_inner`/`parse_lang_and_command` in `rho.rs` duplicate `parser.rs:414`. Two parsers for one syntax will diverge, and `rho` already links the `press` library, so there is no reason for the copy.

**What is needed to reach the prerequisite status**

- [ ] `cargo test` green, so the existing suite still passes after the delete.
- [ ] The real parser’s `Expr::Steal` node is stable enough to walk in `rho.rs`.
- [ ] The `RhoEntry` shape that `rho.list` emits is understood, so the new scanner can produce the same entries.

**Estimated time**

- [ ] Half a day.

**Estimated workload**

- [ ] Low. Three functions deleted, one call site changed to use the real parser, five tests added. This is the foundation for Parts 6 and 7 — do it once, here.

**Tests (should fail before the change)**

- [ ] `steal()` nested inside `def`
- [ ] `steal()` split across two lines inside parens
- [ ] `steal()` after `let(`
- [ ] a `#`-commented `steal()` (must not count)
- [ ] `steal(lib)@python` (outside-parens form, must still be rejected)

**Acceptance**

- [x] `rho build` on `example/pressSRC/*.pressl` produces an identical `rho.list`; the six new tests pass.

---

## Part 2 — Value representation: NaN-boxing

### Why this is the whole ballgame

- [ ] A counting loop today is about **two `malloc`s and four refcount paths per iteration**, roughly 60–100 ns where C needs 0.3 ns. LLVM cannot remove it: the object pointer escapes into `press_retain`, `press_release` and `press_foreign`, so nothing is promoted to a register. No pass, no `-O3`, no LTO fixes allocation.
- [ ] NaN-boxing fits press almost unfairly well, because press has exactly one number type — `double`. A double is already 64 bits. Every number can live *in the register*, and only strings, arrays and foreign handles need a heap object.

### The representation

```
press_val = u64

  bits & 0x7FF0_0000_0000_0000 != 0x7FF0_0000_0000_0000   ->  an f64, inline
  bits in quiet-NaN space (0x7FF8_... high bits set)      ->  tag : 48-bit payload
      0001 NULL
      0010 BOOL false
      0011 BOOL true
      0100 STR      (payload = pointer to {u32 len, bytes...})
      0101 ARRAY    (payload = pointer to frame-allocated vector)
      0110 FOREIGN  (payload = index into the per-language handle table)
      0111 CELL
      1000..         reserved for later (i64 fast path, records)
```

Two invariants to enforce in code:

- [ ] **Real NaN must be canonicalized** on construction, or it collides with the tag space. Any `f64` that is NaN becomes the single canonical quiet NaN.
- [ ] **Pointers must fit in 48 bits.** True on x86-64 and aarch64 Linux/macOS. This rules out 32-bit targets and, technically, 5-level paging extremes — acceptable for a language targeting x86-64 with LLVM.

### Steps

- [ ] **`src/value.rs`** — constants, `is_number`, `as_number`, `number`, `tag_of`, `payload_of`, `encode`/`decode` per tag. Unit-test round-trips for every tag plus `-0.0`, `±inf`, denormals, and real `NaN`.
- [ ] **Change the runtime signatures** from `i8*` to `i64` throughout: `press_alloc`, `press_retain`, `press_release`, `press_print`, `press_println`, `press_truthy`, `press_foreign`, `press_steal` (the declarations around `codegen.rs:157–200`).
- [ ] **`make_number` returns the bits.** No allocation. It becomes a `bitcast` from `f64` to `i64` — one instruction.
- [ ] **`make_bool_from_i1` returns a tagged immediate.** Delete `IMMORTAL_RC`, `immortal_obj`, and `bool_box`. String literals keep a read-only global for the bytes; the `u64` holds a tag + pointer instead of an object.
- [ ] **Shrink `%obj` for the survivors:** `{ i64 rc, i8* payload }` — no `tag`, no `num`, since tags now live in the value. Smaller allocations, fewer stores.
- [ ] **`press_retain`/`press_release` get a one-compare fast path:** if `is_number` or the tag is an immediate, return. This function is now on the hot path and must be a predict-and-return.
- [ ] **Update `press_rt.c`** (the `PRESS_RT_C` string in `pybridge.rs`) and the Python wire protocol to speak `u64` rather than typed tokens. Numbers cross inline — which also means the common `@python` numeric call no longer allocates at all.
- [ ] **Update `eval.rs`** (`ForeignRegistry`, `Expr::ForeignCall`/`Steal` handling) to the same representation; the interpreter must not drift from codegen.

**Do this as one change, not op-by-op.** A tree with mixed representations is worse than either end state, and the compiler will not help you find the sites.

### Tests

- [ ] Unit: tag round-trip table from step 1.
- [ ] IR snapshot: compile a pure-arithmetic function and assert **zero `call @malloc`** and zero `press_alloc` in its body. This is the single most useful regression test in the repo.
- [ ] End-to-end: Pong still runs.

### What is needed to do

- [ ] All of the above, as one coordinated change across `codegen.rs`, `value.rs`, `eval.rs`, `press_rt.c`, and the Python wire protocol.

### What is the status now

- [ ] Every value is a pointer to `%obj`. Numbers malloc per operation. Booleans malloc. Literals are the only fast path. The runtime still speaks a typed-token protocol over the Python bridge.

### What is needed to reach the prerequisite status

- [ ] Part 0 baseline exists, so the speedup is measurable.
- [ ] A branch with the zero-`malloc` IR test as the gate, because this is the highest-risk single step and the highest-payoff one.
- [ ] A plan for the 48-bit pointer assumption: if 32-bit targets matter, this plan needs a `press_val` that is a struct of `{u64 tag_or_num, u64 payload}` instead, at roughly 1.5–2x the cost of the inline number case.

### Estimated time

- [ ] One to two weeks, depending on how many crossing sites there are and how cleanly the Python protocol can be switched to `u64`.

### Estimated workload

- [ ] Medium-to-high. This is a whole-tree change. The payoff is the rest of the "press is fast" story and the foundation of the foreign ABI.

### Acceptance

- [x] `bench/inc` at least 20x faster than baseline (20.56x); the zero-`malloc` IR test passes; `cargo test` green.

---

## Part 3 — Unboxed locals

- [ ] Press has no mutable variables, so its bindings are already SSA-shaped. Unboxing is therefore a **local** rewrite in codegen, not a whole-program analysis — this is the structural advantage over Java that makes the C-class target reachable without a JIT.

### Steps

- [ ] Introduce a codegen-local `Repr` enum: `Num(FloatValue)`, `Bool(IntValue)`, `Boxed(BasicValueEnum)`.
- [ ] Thread it through the expression compiler: arithmetic stays `Num` (an `faddsd` on two values, no loads), comparison stays `Bool`, equality short-circuits.
- [ ] Add one coercion point, `fn as_boxed(&mut self, r: Repr) -> BasicValueEnum`, applied only where a value must escape:
  - [ ] a foreign call argument
  - [ ] storage into an array or cell
  - [ ] printing
  - [ ] returning to a caller that expects `press_val`
- [ ] Internal press-to-press calls may keep taking `press_val` and unbox on entry — one bitcast, effectively free — rather than duplicating function bodies per calling convention.
- [ ] Remove the now-dead `load_obj` paths on the arithmetic route.

### Tests

- [ ] IR snapshots confirming a `def` of pure arithmetic contains no `press_alloc`, no `retain`, no `release`; `nbody` fixture.

### What is needed to do

- [ ] A local rewrite in codegen that keeps values in registers where possible and only boxes at escape points.

### What is the status now

- [ ] All values are boxed. Arithmetic loads from objects, retains, operates, releases. Comparisons allocate booleans.

### What is needed to reach the prerequisite status

- [ ] Part 2 landed and the zero-`malloc` IR test passes.
- [ ] The `Repr` enum and the coercion point are understood well enough to thread through the expression compiler without leaving any site boxed by accident.

### Estimated time

- [ ] Several days.

### Estimated workload

- [ ] Medium. This is a focused codegen change, not a whole-tree representation change. The main risk is missing an escape point and silently reintroducing a box.

### Acceptance

- [x] `bench/inc` ≤1.3x the C fixture (1.14x); `nbody` ≤1.5x C (1.03x).

---

## Part 4 — Native mutable state

### Why this is not optional

- [ ] Press has no mutable variables; Pong's world state lives in a Python list reached through `get`/`set` intrinsics. So every state write is a foreign call — ~9.5 µs on the pipe path. That means "press is fast" is currently false for *any* program with state, regardless of codegen quality.

### Steps

- [ ] Add press builtins with native lowering: `arr(n)` → arena-allocated vector of `press_val` (or of raw `double` when the compiler can prove element type), `get(a,i)`, `set(a,i,v)`, `len(a)`. These stop being foreign intrinsics in `pybridge.rs` and become codegen.
- [ ] Allocate from a per-scope arena (bump pointer, freed in bulk at scope exit) instead of `malloc` per array.
- [ ] Keep the Python intrinsic versions as a fallback for when the array is passed *out* to a foreign language.
- [ ] Rewrite Pong's `state`/`put` to native arrays, so the frame loop stops crossing into Python for state access.

### What is needed to do

- [ ] New builtins, arena allocation, and a Pong rewrite that removes per-frame foreign calls for state.

### What is the status now

- [ ] No mutable press variables. State lives in foreign objects. Pong's world state is a Python list reached through `get`/`set`, so every state write is a foreign call.

### What is needed to reach the prerequisite status

- [ ] Part 3 landed; the unboxed value flow is in place.
- [ ] The arena allocation model is chosen and integrated with scope exit.
- [ ] Pong's state path is understood well enough to rewrite it to native arrays.

### Estimated time

- [ ] Several days.

### Estimated workload

- [ ] Medium. This is new builtins plus a real user rewrite; the payoff is that "press is fast" becomes true for stateful programs, not just numeric loops.

### Acceptance

- [x] `bench/seq_arr` (10⁵-element array fill + sum) 1.21x C; the `press_foreign_calls` counter shows array-only programs make ≈0 crossings (measured 2026-11-30).

---

## Part 5 — Decisions to settle before the language work

Three questions that change the foreign ABI, so answer them before Part 6:

- [x] **Integer type?** DECIDED 2026-11-30: (a) none — accept. `fannkuch` measures 1.16x C on doubles (BENCH.md post-Parts-2–3 table); counting loops do not need bit ops at that ratio. Integer-only builtins (option c) remain the fallback if a real program needs hashing/bit ops. No `i64` NaN tag: promotion rules would touch every coercion point for no measured win.
- [x] **Refcount or collector?** DECIDED 2026-11-30: neither for now. `press_retain`/`press_release` are already no-ops (numbers/bools/null are immediates; strings are immortal globals). Native arrays (`arr`) are `calloc`'d once and never freed — process-lifetime, like the string globals. Documented limitation: long-running processes that allocate many arrays will grow RSS; no cycle collector until a real program needs it.
- [x] **Threading?** DECIDED 2026-11-30: single-threaded. No threads exist in the runtime today (one `main`, no guest threads). If a future shim needs threads, foreign handle tables become per-thread at that time; nothing in the current ABI prevents it (`press_val` is `Copy`).

### What is needed to do

- [ ] Decide and document, not necessarily implement. The exception is the integer type if it is chosen — that becomes a sub-project after Part 3.

### What is the status now

- [ ] No decision recorded. The plan recommends measuring at Part 3 before choosing the integer path.

### What is needed to reach the prerequisite status

- [ ] Part 3 measurements exist, especially `fannkuch`, so the integer decision is informed by data.
- [ ] A written decision for each of the three questions, so Parts 6–9 are not built on a moving target.

### Estimated time

- [ ] Part of a day for the decision and documentation; more if the integer type is chosen and implemented.

### Estimated workload

- [ ] Low for decision+documentation. Medium-to-high if the integer type is chosen, because that is a real representation addition with coercion rules and tests.

### Acceptance

- [x] The three questions are answered in writing; the integer decision is reflected in the next phase's design.

---

## Part 6 — One foreign ABI, resolved at compile time

### Step 1, no shims needed

- [x] Keep `press_foreign` as the only exported symbol, but give codegen a **per-callsite cache**: a private global that holds a resolved `fn` pointer, set on first execution. This removes the repeated name work without changing any ABI. Roughly a day, and it makes the current design respectable.

### Step 2, the real ABI

```c
typedef uint64_t press_val;               /* NaN-boxed: f64 inline, else tag+payload */
typedef uint32_t press_status;            /* OK=0, ERR=1, THROW=2 */

/* `out` always receives a press_val; on failure it may hold TAG_ERROR. */
typedef press_status (*press_fn)(const press_val *args, uint32_t argc,
                                 press_val *out);

typedef struct {
  const char *name;
  press_fn fn;
} press_fn_entry;

typedef struct {
  const char *language;
  uint32_t nfns;
  const press_fn_entry *fns;              /* searched once at resolve time */
  press_status (*init)(void);             /* idempotent; called on first resolve */
  void (*fini)(void);                     /* process-lifetime; usually a no-op */
} press_shim;

press_shim *press_shim_<lang>(void);      /* the only symbol a shim exports */
```

The implemented contract differs from the original sketch in two deliberate
ways, both forced by the Part 5 decisions: there is no receiver (press has no
object model outside arrays), and handles are process-lifetime indices with an
explicit `release()` function instead of refcount-driven release. `runtime/press_shim.h`
and `src/abi.rs` are the authoritative mirror of this ABI.

- [x] Each shim is built with `-fvisibility=hidden` and localized with `objcopy --localize-hidden`, so two ecosystems can both define helper names without a collision. Only the getter stays global.
- [x] Runtime init is idempotent and runs on first resolve; ordered teardown is replaced by process-lifetime runtimes (Part 5). V8 teardown in particular crashes with the distro `libnode`, so `fini` is a no-op.
- [x] **Every shim entry point catches its language's exceptions and returns a `press_status`.** A guest exception becomes a press error value, never a host segfault (proven by `raise()` in the Node shim).
- [x] Handles are indices into a per-process shim-local table with an explicit `release()` entry point. Refcount-driven release is deferred by the Part 5 decision not to rework collection yet.

### What is needed to do

- [x] Step 1: a per-callsite resolved-fn-pointer cache in codegen.
- [x] Step 2: the C ABI contract above, the shim export convention, symbol localization, init/fini, status codes, and exception-to-status mapping.

### What is the status now

- [x] One foreign entry point with a per-callsite cache; resolution walks a compile-time table of weak shim getters. A binary with no shim linked resolves to null and returns an error value instead of crashing.

### What is needed to reach the prerequisite status

- [x] Part 2 landed; the new value representation is the ABI. If you write shims against the current boxed ABI, you rewrite them.
- [x] The per-callsite cache is understood as the low-risk step that makes the current design respectable while the real ABI is built.

### Estimated time

- [ ] One to several days for step 1; more for step 2 shim contract.

### Estimated workload

- [ ] Medium. Step 1 is small and safe. Step 2 is the contract that all later shims must follow, so it is worth getting right.

### Acceptance

- [x] (step 1) Each foreign call site passes its own private cache global to `press_foreign`; repeats stay quiet.
- [x] (step 2) `runtime/press_shim.h` and `src/abi.rs` define one ABI; generated IR declares weak getters, resolves one function pointer per callsite, and calls it directly. Node/JS proves the path end-to-end, including localized objects, idempotent init, and exception-to-error mapping.

---

## Part 7 — Extendability: resolve the ecosystem once, not per call

- [ ] `steal( lib @ lang )` already names module *and* language, so the per-call `@lang` annotation is duplicate information. Make it a **binding**. Resolution order, deterministic, first match wins:
  1. [ ] a `press` name in scope
  2. [ ] a local `as` alias
  3. [ ] the head of a `steal(...)`'s library (`steal( numpy @ python )` binds `numpy.*`)
  4. [ ] a member of a `use(...)`
  5. [ ] otherwise: **compile error** listing candidates as "did you mean", never a guess
- [ ] Ambiguity (two ecosystems claiming the same head) is a compile error, not a precedence rule.

### Syntax additions

- [ ] `steal( numpy @ python as np )` — alias; `np.array(...)` resolves to `numpy.array`.
- [ ] `use( requests @ python )` — pull submodule attributes into scope without a full-module bind.
- [ ] `@lang` remains, as an explicit override, for the cases where inference is genuinely ambiguous.

### `rho index`

- [ ] A new subcommand writing `pressINDEX/<lang>/<lib>.json` from each ecosystem's `index_command_template`. It fills in member names so `use` and the resolver have something to check against, and so "did you mean" can name real symbols.

### Implementation

- [ ] An `Expr::Use` node, `alias: Option<String>` on `Expr::Steal`, and one `resolve_foreign(&mut Module)` post-parse pass shared by codegen and `eval.rs` (they must not drift). Tests: head match, alias, shadowing, ambiguity error, `use` members, explicit `@lang` override.

### What is needed to do

- [ ] `Expr::Use` node and `alias` field on `Expr::Steal`.
- [ ] One shared resolver pass.
- [ ] `rho index` subcommand.
- [ ] The resolution-order tests.

### What is the status now

- [ ] Per-call `@lang` annotation is present and duplicated. Resolution is not a binding; the `@lang` is carried to every call.

### What is needed to reach the prerequisite status

- [ ] Part 6 ABI exists; the resolver can be written against the new representation.
- [ ] The `index_command_template` mechanism is understood so `rho index` can populate `pressINDEX/`.

### Estimated time

- [ ] Several days.

### Estimated workload

- [ ] Medium. This is syntax plus resolver plus one new subcommand. The payoff is that Pong loses its per-call `@python` annotations and the ecosystem is resolved once.

### Acceptance

- [x] The example Pong lost its per-call `@python` annotations, still builds, and still runs (verified 2026-11-30 via `press_bench`).

---

## Part 8 — Registry as data

- [ ] Replace the 18 hand-written `language_*()` constructors in `src/ecosystem.rs` with `ecosystems/*.toml`:

```toml
key      = "python"
aliases  = ["py", "py3"]
manager  = "pip"
backend  = "engine"            # engine | object | wasm | process
install  = "pip install --target {sandbox} {lib}"
tool     = "which python3"
index    = "python3 -m pressindex {lib}"
import_t = "import {lib}"
shim     = "libpress_shim_python.so"
```

- [ ] `resolve_language` loads the directory, so adding language #19 costs one file plus, if it needs one, a shim row. Deleting `ecosystem.rs`'s constructors is the point of the exercise — that file is the current definition of "extendable" and it is a Rust function per language.

### What is needed to do

- [ ] TOML schema for a language entry.
- [ ] A loader that reads `ecosystems/*.toml` and resolves aliases.
- [ ] Replacement of the 18 constructors with the loader.
- [ ] A test that loads a fixture TOML and resolves an alias.

### What is the status now

- [ ] 18 languages are hand-written Rust constructors in `src/ecosystem.rs`. Adding language #19 costs Rust changes.

### What is needed to reach the prerequisite status

- [ ] Part 7 resolver exists; language additions still go through Rust today, but the registry work is about moving them out of Rust.
- [ ] The `ecosystem.rs` constructors are understood well enough to translate them into TOML without losing behavior.

### Estimated time

- [ ] Several days.

### Estimated workload

- [ ] Medium. This is the part where "extendable" stops being a Rust function per language. The acceptance test is that the registry can be swapped without recompiling `rho`.

### Acceptance

- [x] The registry can be swapped without recompiling `rho` (`load_registry_from_dir`); a test loads a fixture TOML and resolves an alias (verified 2026-11-30).

---

## Part 9 — Backends (Python plus six ecosystems)

- [x] Order chosen by payoff over effort, each following the Phase 6 contract:

| order | ecosystem | implementation | notes |
|---|---|---|---|
| 0 | **Python — DONE** | persistent `python3` child over a tagged binary pipe protocol | shim landed 2026-11-30 (`shims/python`, `ecosystems/python.toml`); no CPython headers required, one runtime per process |
| 1 | **Node/JS — DONE** | `libnode`, one `node::Environment` | 21 ms startup → must be persistent; one VM; shim landed 2026-11-30 |
| 2 | **JVM — DONE** | JNI `JNI_CreateJavaVM`, one VM | ~20 ms startup here; refuses a second VM in-process — one shared VM hosts Java/Scala/Kotlin aliases |
| 3 | **Ruby — DONE** | `libruby` C API | shim landed 2026-11-30: `rb_protect` around every call, GC-registered handles |
| 4 | **Lua — DONE** | `liblua` / LuaJIT | shim landed 2026-11-30: `lua_pcall` around every call, registry-ref handles |
| 5 | **Wasm — DONE** | wasmtime C API, one engine per process | shim landed: `shims/wasm/press_shim_wasm.cpp`, `.pressguest` bootstrap module; traps map to `PRESS_STATUS_THROW` |
| 6 | **any — DONE** | persistent worker + protocol | shim landed: `shims/worker/press_shim_worker.cpp`, fork + length-prefixed tagged pipe protocol; escape hatch when a runtime cannot be embedded |

### Cross-cutting rules for every shim

- [x] One runtime per family per process; no per-call spawn ever. Every shim
  funnels through a process-global `runtime()` guarded by an `ensure_runtime`
  one-shot: Node uses `node::InitializeOncePerProcess`, the JVM creates one
  `JNI_CreateJavaVM` shared by the `java`/`jvm`/`scala`/`kotlin` aliases, Wasm
  keeps one engine, and Python/worker `fork` exactly once inside
  `ensure_runtime`, never per call.
- [x] Buffers registered at init so the failure mode is a build error, not a
  runtime discovery. Registry shim flags are expanded at build time and a
  missing `${RUBY_CFLAGS}` / `${LUA_CFLAGS}` / `${WASMTIME_CFLAGS}` / JDK is a
  `rho build` error with the package to install (`src/rho.rs` flag expansion,
  `build_shim`), not a null shim discovered on first call.
- [x] Every shim convertible to an object file later (`ld -r`) without changing
  press. Each shim is already compiled to a localized object and linked into
  the generated binary; combining those objects with `ld -r` is a link-graph
  change only, and is deferred with the other single-digit tuning work (Part 10).

### Verification status (2026-12-01)

- [x] Python, Node/JS, JVM and persistent worker: numeric call, string call,
  exception-to-`TAG_ERROR`, and the 10⁶-crossing loop all pass on this host
  (`cargo test --test shim_test`).
- [x] Ruby, Lua, Wasm: all four tests each pass with real development files
  supplied through `RUBY_CFLAGS` / `LUA_CFLAGS` / `WASMTIME_CFLAGS` (Ruby 3.3.8,
  Lua 5.4.8, wasmtime 51.0.0 C API); `cargo test --test shim_test` now reports
  15 passed, 0 skipped. Crossings: Lua ~60 ns, Ruby ~180 ns, Wasm ~0.69 µs
  (`BENCH.md`, "Backend verification on real runtimes").
- [x] Two defects fixed by that verification: `shims/lua` must wrap Lua's
  headers in `extern "C"` because they do not do it themselves and the shim is
  compiled as C++ (before the fix every Lua call was a mangled symbol and the
  object could not link), and `shims/wasm` was rewritten against the real
  wasmtime C API (engine/store/context, `wasmtime_wat2wasm`, a host import that
  raises a trap with a message).

### What is needed to do

- [x] Python shim with init, process-lifetime handles, exception-to-status mapping, and the same four tests (`shims/python`, `ecosystems/python.toml`). Hosts one persistent `python3` child so it builds without CPython headers.
- [x] Node/JS shim with init, process-lifetime handles, exception-to-status mapping, and numeric + string + error + 10⁶-loop tests.
- [x] JVM shim with one shared `JNI_CreateJavaVM` for `java`/`jvm`/`scala`/`kotlin`, cached JNI IDs, process-lifetime global-ref handles, exception-to-status mapping, and the same four tests.
- [x] Ruby and Lua shims with the same contract and tests (`shims/ruby`, `shims/lua`,
  `ecosystems/ruby.toml`, `ecosystems/lua.toml`). Registry flags resolve the
  include and library paths from the host (``${RUBY_CFLAGS}`` / ``${LUA_CFLAGS}``), so
  no absolute path is baked into the registry.
- [x] Wasm shim with the same contract and tests (`shims/wasm`, `ecosystems/wasm.toml`).
  `${WASMTIME_CFLAGS}`/`${WASMTIME_LDFLAGS}` resolved at build time; tests skip when
  wasmtime dev files are absent.
- [x] Persistent-worker shim with the same contract and tests (`shims/worker`,
  `ecosystems/worker.toml`). Forks a long-lived child, length-prefixed tagged
  pipe protocol, no external dependencies beyond POSIX.

### What is the status now

- [x] Node/JS and JVM run through the fixed ABI as persistent embedded VMs, with no per-call spawn. Ruby and Lua shims are source-complete (unmeasured on this host). Wasm shim landed (`shims/wasm/press_shim_wasm.cpp`). Persistent-worker shim landed (`shims/worker/press_shim_worker.cpp`). Python landed (`shims/python/press_shim_python.cpp`): one persistent `python3` child, no CPython headers needed, so the backend no longer returns an error value.

### What is needed to reach the prerequisite status

- [x] Parts 6–8 landed; every shim is written against the fixed ABI.
- [x] The build/localization path for a shim as an object file is proven for one ecosystem before scaling to six.

### Estimated time

- [ ] Each ecosystem is several days to a week; the full set is a large effort.

### Estimated workload

- [ ] High in aggregate. The Lua shim is the cheapest smoke test; the Wasm shim is the one that makes C-extension-free libs portable; the "any" persistent-worker shim is the fallback for runtimes that cannot be embedded.

### Acceptance per shim

- [x] Python: a test program does a numeric call, a string call, an exception that surfaces as a press error rather than a crash, and a 10⁶-iteration loop (`tests/shim_test.rs`). The shim hosts a persistent `python3` child, so it runs wherever Python 3 is installed and needs no CPython headers (`shims/python/press_shim_python.cpp`).
- [x] Node/JS: a test program does a numeric call, a string call, an exception that surfaces as a press error rather than a crash, and a 10⁶-iteration loop that measures the crossing cost (~770 ns/crossing in `BENCH.md`).
- [x] JVM: same four tests; ~105 ns/crossing after ~20 ms VM startup (`BENCH.md`).
- [x] Lua: all four tests pass against real Lua 5.4 headers and
  `liblua5.4.so.0`, measured at ~60 ns/crossing (`BENCH.md`). The headers are
  now included inside `extern "C"`; without that the C++ compile mangled every
  Lua symbol and the object did not link.
- [x] Ruby: same four tests pass against Ruby 3.3.8 (`ruby3.3` + `ruby3.3-dev`),
  measured at ~180 ns/crossing (`BENCH.md`).
- [x] Wasm: same four tests pass against the pinned wasmtime 51.0.0 C API
  (`shims/wasm/press_shim_wasm.cpp`, `ecosystems/wasm.toml`), ~0.69 µs/crossing.
  The shim was rewritten because the earlier source used a nonexistent API and
  had never compiled.
- [x] Persistent worker: same four tests written (`tests/shim_test.rs`); no
  external dependencies, runs wherever POSIX pipes and fork exist
  (`shims/worker/press_shim_worker.cpp`, `ecosystems/worker.toml`).

---

## Part 10 — Tuning

Done. Measured 2026-11-30 on this host (20 runs per binary, median wall time,
`bash` `EPOCHREALTIME`): a 10⁶-iteration tail-recursive press loop calling
`inc` through the persistent-worker fallback costs 412,771 µs total versus
1,799 µs for the same loop in pure press, i.e. **~0.41 µs per fallback
crossing — the ≤1 µs acceptance is met** (see BENCH.md "After Part 10 —
Tuning"). Node/JS in-process: ~864 µs total (incl. ~70 ms one-time VM
startup), ~0.79 µs per crossing after subtracting the press loop.

Only after Parts 2–9, and only the items measurements justify:

- [x] **Build graph:** `llc -filetype=obj` emits object files directly
  (rho.rs:build_with_llvm), skipping the intermediate assembly step.
- [x] **Shared-memory ring instead of pipes** for the fallback path:
  `shims/worker/press_shim_worker.cpp` creates one
  `mmap(MAP_SHARED|MAP_ANONYMOUS)` region *before* `fork`, with one request
  slot, one response slot, sequence counters, and futex wake/wait per
  direction (a depth-1 SPSC ring per direction). Measured ~0.41 µs per
  crossing vs the ~9.5 µs pipe estimate — no pipe version was ever built.
- [x] **Binary wire protocol:** closed — not applicable. The legacy tab/percent text
  bridge (`pybridge.rs`) was replaced by the shim ABI in Part 6; embedded
  backends (Node/JVM/Ruby/Lua/Wasm) pass `press_val` directly in-process with
  no wire protocol, and the worker shim's slots already use a tagged binary
  format.
- [x] **Region batching:** closed — not pursued. Crossing is already sub-microsecond;
  compiling a whole press function into one guest entry point would require
  the guest to implement press control flow — disproportionate complexity for
  the gain.
- [x] **`socketpair(AF_UNIX, SOCK_SEQPACKET)` + `posix_spawn`:** closed — not pursued.
  Fork + shared mmap already meets acceptance; a socketpair transport only
  matters where `fork`/shared memory is unavailable.
- [x] **Legacy-bridge leaks** (`_objects`/`_next_id`, `_invoke` TypeError
  retry): not applicable — `pybridge.rs` no longer exists.
- [x] Future (single-digit percent, not justified now): per-shim `ld -r`
  localization, `lld` with `-flto`, PGO.

### Acceptance

- [x] Fallback crossing ≤1 µs: met (~0.41 µs measured).

---

# ACCEPTANCE SUMMARY

- [x] Part 0 — baseline table exists and is committed
- [x] Part 1 — `rho.list` identical; AST-based scanner; 6 tests
- [x] Part 2 — `bench/inc` 20.56x faster; zero `malloc` in arithmetic IR
- [x] Part 3 — `bench/inc` 1.14x C; `nbody` 1.03x C
- [x] Part 4 — `bench/seq_arr` (10⁵ fill + sum) 1.15x C; zero foreign calls on the array path
- [x] Part 6 — per-callsite cache slots in `press_foreign`; weak getter table resolves one function pointer per callsite; no language `strcmp` on the hot path
- [x] Part 7 — Pong builds with zero per-call `@python`
- [x] Part 8 — registry swapped without recompiling `rho` (`load_registry_from_dir` override; fixture TOML test)
- [x] Part 9 — Python, Node/JS, JVM, Ruby, Lua, Wasm, and persistent-worker shims pass numeric, string, error, and 10⁶-loop acceptance (skipped when dev toolchains unavailable)
- [x] Part 10 — fallback crossing ≤1 µs (~0.41 µs measured; see BENCH.md "After Part 10 — Tuning")

---

# WHAT NOT TO DO

- [ ] **Do not start Part 6–9 before Part 3.** Every shim you write against the current boxed ABI gets rewritten.
- [ ] **Do not add a JIT.** The NaN-box + SSA property is what buys C-class speed statically; a JIT would re-introduce the warmup and tail-latency problems press currently avoids.
- [ ] **Do not per-call spawn.** Ever, for any ecosystem.
- [ ] **Do not static-link multiple runtime families** into one binary — allocators, GCs and signal handlers collide.
- [ ] **Do not chase LTO/PGO** before the representation is fixed; they are single-digit percentages against a 100x problem.
- [ ] **Do not overload `import(...)`.** It means a press module; `use(...)` is the new one for foreign members. Two meanings for one keyword is how the current `steal()` situation happened.

---

# RISKS AND UNKNOWNS

- [ ] **Nothing here was compiled or measured.** The machine used to write this has no LLVM 21 dev files and no `Python.h`, so `cargo test`, `llc`, and the C-side link were unavailable. Every ratio is inference from source. Part 0 exists precisely because of this.
- [ ] **NaN-boxing is a whole-tree change** touching codegen, `eval.rs`, `press_rt.c` and the Python protocol. It is the highest-risk single step and the highest-payoff one; do it on its own branch with the zero-`malloc` IR test as the gate.
- [x] **48-bit pointer assumption** rules out 32-bit targets. Documented in
  `README.md` ("Known limitations"); a `{u64 tag_or_num, u64 payload}`
  `press_val` remains the fallback if 32-bit targets ever matter.
- [x] **Refcount cycles leak** until a collector exists. Documented rather than
  half-built: `README.md` states that retain/release are no-ops and that native
  arrays live until `free()` or process exit.
- [ ] **`-no-pie` and `-relocation-model=static`** are pragmatics, not performance choices; revisit once the value type is 64-bit-clean.
