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
steal{ requests @ python }
steal{ std } @ js
steal{ lib @ c "git clone https://example.com/lib.git" }
EOF
./target/release/rho build
```

`rho build` scans every `.pressl` file in the project, generates `rho.list` from the `steal{}` forms it finds, installs each language and library into a sandbox under `pressCACHE/`, and then builds the project through LLVM. On success it prints the executable path; on failure it prints the error and exits non-zero.

## Language syntax

The expression subset is small:

### Values

- Numbers: `42`, `3.14`, `-7`
- Strings: `"hello"`, `"line\nbreak"`
- Booleans: `true`, `false`
- Null: `null`

### Bindings

```
let { x = 3; x }
let { a, b = 5; a }
```

The form is `let { bindings; body }` where bindings are separated by `;` and the last expression is the body. A binding can be `name = default` or just `name`.

### Conditionals

```
if (1) { 42 }
if (0) { 1 } else { 2 }
```

The condition is in parentheses. The then-block and else-block are in braces.

### Loops

```
loop (0) { 42 }   // zero iterations, returns null
loop (1) { 42 }   // infinite loop (condition 1 is always truthy)
```

The loop evaluates the condition each iteration. If the condition is falsy, the loop stops and returns null.

### Functions

```
def f(x) { x }
f(2)
def add(a, b) { a }
add(1, 2)
```

`def name(params) { body }` defines a function. Calls use `name(arg1, arg2, ...)`. Each call evaluates the body in a fresh scope where params are bound to the argument values.

### Imports (steal)

```
steal { requests @ python }
steal { lib @ c "git clone https://example.com/lib.git" }
```

The only accepted form is `steal { library @ language ["custom command"] }` — with the `@ language` (and optional custom command) inside the braces. The `steal { library } @ language` form (with `@ language` outside the braces) is no longer supported and is rejected.

A custom command is an optional quoted string after the language:

```
steal { lib @ c "git clone https://example.com/lib.git" }
steal { lib2 @ c "sudo apt install -y libfoo-dev" }
```

When a custom command is present it is used instead of the language's built-in install template for that entry.

## What it does

- Press code names libraries from other ecosystems with `steal{}`.
- `rho deps` scans every `.pressl` file in the project for `steal{}` forms, writes `rho.list` grouped by language, and prints the dependency list.
- `rho build` generates `rho.list` from `.pressl` files, installs each language and its libraries into a per-project sandbox under `pressCACHE/<language>/`, and then builds the project through LLVM. It returns the executable path on success, or an error on failure.
- `rho sandbox <language>` prints the sandbox path for a language.
- `rho get <library>@<language>` is kept for compatibility and records the dependency in `rho.list` (deprecated in favor of `rho build`/`rho deps`).

## Project layout

- `main.pressl` — entry point when `pressSRC/main.pressl` does not exist.
- `pressSRC/` — directory that holds `.pressl` source files.
- `rho.list` — auto-generated project record. Each entry is `{"language": "...", "library": "...", "command": null or "..."}`, grouped by language.
- `pressCACHE/` — per-project sandbox, gitignored. Each language gets its own subdirectory under it.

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

Every language is treated equally: each has a sandbox directory under `pressCACHE/`, and `rho build` installs its dependencies there through the language's package manager or a custom command. Languages without a built-in install template (C, C++, Swift, PHP, Java, Scala, Kotlin, F#, F, C#) rely on custom commands in `steal{}`.

## Source layout

- `src/main.rs` — presslang REPL (expression subset)
- `src/rho.rs` — `rho` binary (`deps`, `build`, `sandbox`, `get`)
- `src/ecosystem.rs` — language registry, `rho.list` types, sandbox paths
- `src/parser.rs` — expression parser including `steal{}`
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

### CI test workflow

The `test.yml` workflow runs on every push and pull request. It:

- Checks the build with `cargo check --all-targets`
- Runs `cargo fmt --check`
- Runs `cargo clippy --all-targets`
- Runs `cargo test`

It runs on `ubuntu-latest` and `macos-latest`.

## Running tests

```bash
cargo test
```

The integration tests live in `tests/repl_test.rs` and exercise the REPL end-to-end:

- `def` with body storage and function calls
- `let` with bindings and body
- `if` with and without `else`
- `loop` with zero iterations
- `steal` import recording
- literals: numbers, strings, booleans, null

## Status

Press is now compiled through LLVM via `rho build`. The ecosystem side spans many languages, each with its own per-project sandbox under `pressCACHE/`. Per-ecosystem install behavior, compilation, and linking are still being fleshed out: the LLVM path treats the `.pressl` entry point as the front-end input and requires clang/llc/gcc, and a real press-to-LLVM compiler would replace that bridge.

## License

MIT
