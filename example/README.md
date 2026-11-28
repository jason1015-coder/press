# Press Pong

A Pong game written in [press](https://github.com/jason/press), with the graphics and input handled by importing Python's `pygame` through `steal{}`.

This example shows how press code can:

- declare an external library with `steal { pygame @ python }`
- call into the installed Python library with the `@python` foreign-call syntax
- implement the game loop, state, and rendering using the press expression subset

## What "Press Pong" demonstrates

- `steal{}` declares a dependency from another ecosystem (here, Python).
- Foreign calls use `function(args)@language`, for example `pygame@python`, `screen.fill(black)@python`, and `clock.tick(clock, fps)@python`.
- The rest of the program is normal press: bindings, functions, conditionals, and the loop form.

### Press syntax notes used in this example

- `steal { pygame @ python }` — declare the Python `pygame` dependency inside the braces, with the language tag inside `{}`.
- `pygame_import = pygame@python` — obtain the installed library reference.
- `pygame_import.display.set_mode([...])@python` — call into Python through press.
- `if (...) { ... }` — press conditionals.
- `def name(params) { body }` — press function definitions.
- `loop (running) { ... }` — press loop form.

## Prerequisites

You need a working press toolchain built from this repository:

- `presslang` and `rho` (built with `cargo build --release`)
- LLVM/Clang toolchain (`llc`, `gcc/clang`) for the final link step
- Python 3 with `pygame` available to `pip`

On the CI workflows below, the required toolchains are installed explicitly for each platform.

## Build

From inside the `example/` directory:

```bash
./target/release/rho build
```

`rho build`:

1. scans `pressSRC/*.pressl` for `steal{}` forms
2. writes `rho.list`
3. installs the declared Python dependency into the `pressCACHE/python/` sandbox
4. builds the press sources through LLVM and links the result

On success, the executable path is printed.

## Run

The built executable is `press` (or the path printed by `rho build`).

Run it from the `example/` directory so the relative sandbox layout is available:

```bash
./press
```

Or, if you built elsewhere, use the path printed by `rho build`.

## Platforms

This example is intended to build and run on:

- **Windows**
- **macOS**
- **Linux**

What differs by platform:

- Python/pip availability
- the C linker and LLVM tools used by `rho build`
- the exact install commands used to place `pygame` into the press sandbox

The project-level CI already builds press on Ubuntu and macOS. The example workflow below extends that to include a Windows run by checking that the press sources parse and compile through the same path the project uses.

## File layout

```text
example/
  pressSRC/
    main.pressl        # press source for the Pong game
  .gitignore           # ignores pressCACHE/ for this example
  README.md
```

## Notes on the `steal{}` form

The `steal{}` form used here is the inline form supported by press:

```pressl
steal { pygame @ python }
```

The language tag lives inside the braces. The old `steal{ ... } @ language` form is not used here and is rejected by the parser.

## Why Python and pygame

pygame is used because it gives a small, self-contained way to show:

- window creation
- event handling
- rectangle rendering
- a game loop with a frame clock

It also exercises the press Python integration path without requiring a separate graphics library or a custom C build step.

## Status

This is an example of press usage, not a production game. The press side expresses game state and control flow; the pygame side provides the rendering and input bridge through `@python` foreign calls.
