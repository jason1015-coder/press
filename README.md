# press

press is a small LLVM-compiled language with a package tool (`rho`) for recording and installing dependencies from other language ecosystems into a per-project sandbox. A REPL (`presslang`) is also available for ad-hoc evaluation of the expression subset.

## Binaries

| Binary | Purpose |
|--------|---------|
| `presslang` | REPL for ad-hoc evaluation of the press expression subset (interpreter) |
| `rho` | Package tool: `rho deps`, `rho build`, `rho sandbox` |

Both binaries are built from this workspace.

## Quick start

Build the release binaries:

```bash
cargo build --release
```

Run the REPL:

```bash
./target/release/presslang
```

Compile a project with dependencies:

```bash
mkdir -p pressSRC
cat > pressSRC/main.pressl <<'EOF'
steal( requests @ python )
steal( std @ js )
steal( lib @ c "git clone https://example.com/lib.git" )
EOF
./target/release/rho build
```

`rho build` scans every `.pressl` file in the project, generates `rho.list` from the `steal()` forms it finds, installs each language and library into a sandbox under `pressCACHE/`, and then builds the project through LLVM. On success it prints the executable path; on failure it prints the error and exits non-zero.

It also writes the runtime that backs foreign calls: `press_rt.c` next to the sources, with the Python bridge script compiled into it. When the build host has Python headers and a shared `libpython`, CPython is linked into the executable and `@python` calls run in-process; otherwise the same embedded script is handed to an external interpreter at run time (`PRESS_PYTHON`, `python3` or `python`). Either way there is no `press_bridge.py` file to find or lose.

## Language syntax

The expression subset is small:

### Values

- Numbers: `42`, `3.14`, `-7`
- Strings: `"hello"`, `"line\nbreak"`
- Booleans: `true`, `false`
- Null: `null`

### Bindings

```
let( x = 3; x )
let( a, b = 5; a )
let( x = 1, y = 2; (print(x), print(y), x + y) )
```

The form is `let( bindings; body )` where bindings are separated by `,` and `;` starts the body. A binding can be `name = default` or just `name`.

### Blocks and comments

A parenthesised group with several expressions is a block: it runs them in order and yields the last one. This is how `let`, `def`, `if` and `loop` bodies sequence more than one step:

```
def frame(st)(
  (
    put(st, 0, 1),   # first step
    put(st, 1, 2)
  )
)
```

`#` starts a comment. A statement may span several lines while its parentheses are open; one expression per statement otherwise.

### Conditionals

```
if (1) ( 42 )
if (0) ( 1 ) else ( 2 )
if (x < 3) ( print("small") ) else ( (print("big"), print(x)) )
```

The condition is a full expression in parentheses (calls, comparisons, blocks). The then-block and else-block are in parentheses, and either may be a `( ... )` sequence.

### Loops

```
loop (0) ( 42 )                       // zero iterations, returns null
loop (alive()@python) ( frame() )     // a game loop driven by Python
```

The condition is a full expression and is re-evaluated every iteration, so a foreign call such as `alive()` can end the loop. A falsy condition stops the loop, which returns null. press bindings are single-assignment, so state that changes per iteration lives in a bridge cell (`set(cell, i, v)@python`) rather than in an `update`.

### Functions

```
def f(x) ( x )
f(2)
def add(a, b) ( a )
add(1, 2)
```

`def name(params) ( body )` defines a function. Calls use `name(arg1, arg2, ...)`. Each call evaluates the body in a fresh scope where params are bound to the argument values. The body may be a multi-line `( ... )` block, and returning a parameter is safe (the value is retained before the parameters are released).

### Imports (steal)

```
steal( requests @ python )
steal( lib @ c "git clone https://example.com/lib.git" )
```

The only accepted form is `steal( library @ language ["custom command"] )` — with the `@ language` (and optional custom command) inside the parens. The `steal( library ) @ language` form (with `@ language` outside the parens) is no longer supported and is rejected.

A custom command is an optional quoted string after the language:

```
steal( lib @ c "git clone https://example.com/lib.git" )
steal( lib2 @ c "sudo apt install -y libfoo-dev" )
```

When a custom command is present it is used instead of the language's built-in install template for that entry.

### Foreign calls

Calling into a stolen library uses `function(args)@language`:

```
pygame.init()@python
pygame.display.set_caption("Press Pong")@python
pygame.draw.rect(screen, tuple(14, 14, 22)@python, tuple(0, 0, 640, 480)@python)@python
```

- A dotted name is resolved inside the module: `pygame.draw.rect` calls `pygame.draw.rect`.
- If the head of the name is a press binding, that value is passed as the receiver: with `screen` bound, `screen.convert()@python` is `screen.convert()`.
- The bridge is built into the executable. When `libpython` was available at build time, `rho build` links CPython and `press_foreign` calls the bridge in-process through the C API — no interpreter process, no pipes, and no `python3` needed at run time. Without libpython the embedded script is started once as `python3 -u -c <script>` and spoken to over a pipe. A failing import or call is reported on stderr and returns an error string instead of crashing.
- press has one numeric type (a double). The bridge retries a call with whole numbers narrowed to `int` when a library insists on integers (`pygame.time.delay(16)`, pixel rects).

For pygame-style loops, the bridge also provides a few intrinsics so press code can drive them: `state(n)` (a mutable list cell), `tuple(...)`, `len(x)`, `get(cell, i)`, `set(cell, i, v)`, `key(code)`, `alive()` (pumps events, `false` on `QUIT` or when `PRESS_PONG_LIMIT_MS` has elapsed) and `envnum(name, default)`.

## What it does

- Press code names libraries from other ecosystems with `steal()`.
- `rho deps` scans every `.pressl` file in the project for `steal()` forms, writes `rho.list` grouped by language, and prints the dependency list.
- `rho build` generates `rho.list` from `.pressl` files, installs each language and its libraries into a per-project sandbox under `pressCACHE/<language>/`, and then builds the project through LLVM. It returns the executable path on success, or an error on failure.
- `rho sandbox <language>` prints the sandbox path for a language.
- Foreign calls (`f(x)@lang`) are compiled as calls into `press_foreign`, which is defined by the generated `press_rt.c` and forwards to the bridge compiled into it (in-process CPython when it was linked, otherwise an external interpreter). The `pressCACHE/<language>/` sandbox stays on `sys.path` for installed packages.
- `rho get <library>@<language>` is kept for compatibility and records the dependency in `rho.list` (deprecated in favor of `rho build`/`rho deps`).

## Project layout

- `main.pressl` — entry point when `pressSRC/main.pressl` does not exist.
- `pressSRC/` — directory that holds `.pressl` source files.
- `rho.list` — auto-generated project record. Each entry is `{"language": "...", "library": "...", "command": null or "..."}`, grouped by language.
- `pressCACHE/` — per-project sandbox, gitignored. Each language gets its own subdirectory under it; `pressCACHE/python` holds the packages `pip` installed for the bridge to import (the bridge itself is inside the executable).
- `press_rt.c` — generated by `rho build`, gitignored. The C half of the foreign-call bridge; it is compiled and linked together with `press.s`.

## Example: Press Pong

`example/` is a playable Pong game: `steal( pygame @ python )` opens a window, the press `loop` is driven by `alive()@python`, and paddle/ball state lives in a `state(12)@python` cell read and written with `get`/`set`.

```bash
cargo build --release
cd example
../target/release/rho build
./press            # W/S or Up/Down move the left paddle
```

`rho build` installs pygame into `example/pressCACHE/python` for you. Headless runs (CI) use `SDL_VIDEODRIVER=dummy PRESS_PONG_LIMIT_MS=500 ./press`; `PRESS_BRIDGE_TRACE=1` logs every bridge call to stderr. See [example/README.md](example/README.md) for the cell layout and the syntax used.

## Supported ecosystems

The registry in `src/ecosystem.rs` covers these languages today:

| Language | Manager | Install |
|----------|---------|--------|
| Python | pip | Auto (`pip3 install --target ...`) |
| JavaScript | npm | Auto (`npm install --prefix ...`) |
| TypeScript | npm | Auto (`npm install --save-dev ...`) |
| Rust | cargo | Auto (`cargo add`) |
| Go | go | Auto (`go get`) |
| C | cc/clang | Custom commands only |
| C++ | g++/clang++ | Custom commands only |
| Swift | swift | Custom commands only |
| PHP | composer | Custom commands only |
| Java | javac | Custom commands only |
| Scala | sbt | Custom commands only |
| Kotlin | kotlinc | Custom commands only |
| F# | dotnet | Custom commands only |
| F | fsharp | Custom commands only |
| C# | dotnet | Custom commands only |

Every language is treated equally: each has a sandbox directory under `pressCACHE/`, and `rho build` installs its dependencies there through the language's package manager or a custom command. Languages without a built-in install template (C, C++, Swift, PHP, Java, Scala, Kotlin, F#, F, C#) rely on custom commands in `steal()`.

## Source layout

- `src/main.rs` — presslang REPL (expression subset)
- `src/rho.rs` — `rho` binary (`deps`, `build`, `sandbox`, `get`)
- `src/codegen.rs` — press-to-LLVM compiler backend (`compile_entry`, expressions, runtime intrinsics)
- `src/pybridge.rs` — the foreign-call runtime written by `rho build` (`press_rt.c`, with the Python bridge compiled in) plus the libpython detection that lets `rho build` embed CPython
- `src/ecosystem.rs` — language registry, `rho.list` types, sandbox paths
- `src/parser.rs` — expression parser including `steal()` and `@language` suffixes
- `src/eval.rs` — interpreter for the REPL
- `src/expr.rs` — expression/ value types
- `src/lib.rs` — library root

## Building

### From source

```bash
cargo build --release
```

This produces `target/release/presslang` and `target/release/rho`.

### Requirements for `rho build`

`rho build` requires LLVM/Clang toolchain (`clang`, `llc`, `gcc`) and the host toolchains for the languages used in the project (pip, npm, cargo, go, ... as needed). When a required toolchain is missing, `rho build` reports which command to verify.

Python is the ecosystem with a working call path today, so a program using `@python` needs `python3` (with `pip`) at build time. When that Python also ships headers and a shared `libpython` (the `python3-dev` package, or most standalone installs), `rho build` links CPython into the executable and nothing Python is needed at run time; without it, the executable starts `python3` from `PATH` (or `PRESS_PYTHON`). Building this repository also needs LLVM 21 development files, found through `LLVM_SYS_211_PREFIX` or `llvm-config` on `PATH`.

### Release .deb package (Ubuntu)

The build workflow produces a `.deb` package on tagged releases:

```bash
# Trigger a release build
git tag v0.1.0
git push origin v0.1.0
```

The `build.yml` workflow runs on tag pushes and produces:

- `presslang` and `rho` release binaries (artifact: `press-binaries`)
- A `.deb` package (artifact: `presslang-deb`)

To install the `.deb` on Ubuntu:

```bash
sudo dpkg -i presslang.deb
```

Or with `apt`:

```bash
sudo apt install ./presslang.deb
```

The package installs `presslang` and `rho` into `/usr/bin`.

### CI workflows

- `build-compiler-rho.yml` builds `presslang` and `rho` on Ubuntu and macOS (installing LLVM 21), smoke-tests `rho build`, and uploads them as `press-binaries-<os>`. It is also callable as a reusable workflow.
- `build-example.yml` calls the above, downloads those binaries, installs pygame under Python 3.12, builds `example/` with the freshly built `rho`, runs the game headless (`SDL_VIDEODRIVER=dummy`, `PRESS_PONG_LIMIT_MS=500`), and uploads `press-pong-<os>`.
- `build.yml` produces the release binaries and the Ubuntu `.deb` on tag pushes.
- `test.yml` runs `cargo check --all-targets`, `cargo fmt --check`, `cargo clippy --all-targets` and `cargo test` on `ubuntu-latest` and `macos-latest`. It is wired for the `main` branch (this repository's default branch is `master`), and its fmt/clippy steps are non-blocking.

## Running tests

```bash
cargo test
```

The integration tests are:

- `tests/repl_test.rs` — the REPL end-to-end: `def`, `let`, `if` with and without `else`, `loop`, `steal` recording, literals.
- `tests/parser_eval_test.rs` — parser forms and evaluation: blocks, comments, multi-line statements, operator precedence, foreign-call suffixes, negation.
- `tests/codegen_test.rs` — IR emission, including that `f(x)@python` becomes a `press_foreign` call.

## Status

press now has a real compiler backend (`src/codegen.rs`): press source becomes LLVM IR directly, `llc` turns that into assembly, and `gcc` links it with the generated runtime. `@python` calls are live rather than stubbed.

What works today:

- values, `let`, `def`, `if`/`else`, `loop`, `print`, arithmetic and comparisons
- `(a, b, c)` blocks that sequence expressions, `#` comments, and statements spanning several lines
- `steal( lib @ lang )` installing into `pressCACHE/<lang>/`, and `func(args)@python` calls into embedded CPython (or an external interpreter when libpython was not available at build time)

Still missing: per-ecosystem call bridges for everything except Python (the other languages are install-only), and mutation of press bindings (`update` is single-assignment, so game state is kept in a bridge cell).

## License

MIT
