# Press Pong

A Pong game written in [press](https://github.com/jason/press). The window, drawing and keyboard come from Python's
`pygame`, imported with `steal()`; the game logic is press.

```pressl
steal( pygame @ python )

def box(screen, r, g, b, x, y, w, h)(
  pygame.draw.rect(screen, tuple(r, g, b)@python, tuple(x, y, w, h)@python)@python
)

let(screen = window(), st = state(12)@python;
  ( seed(st), loop((alive_now()))( frame(screen, st) ), print("Press Pong closed") )
)
```

## Play

```bash
cd example
../target/release/rho build
./press
```

`W`/`S` or `Up`/`Down` move the left paddle; the right paddle is played by the computer. First to nothing in
particular - the score bars at the top just keep counting.

## What `rho build` does

1. scans `pressSRC/*.pressl` for `steal( lib @ language )` and records them in `rho.list`
2. installs each library into the `pressCACHE/<language>/` sandbox (`pip install --target pressCACHE/python pygame`)
3. writes `press_rt.c` (the C side of the foreign-call bridge), with the Python bridge script compiled into it
4. compiles the press sources to LLVM IR, runs `llc`, and links with `gcc press.s press_rt.c -o press`

If the build host has Python headers and a shared `libpython`, `rho build` links CPython and every `...@python` call runs
in-process through the C API: no interpreter process, no pipes, and no `python3` needed to run the game. Without libpython
the same embedded script is started once as `python3 -u -c <script>`; either way calls travel as `CALL name receiver argc args...`,
the bridge imports the module, calls it, and returns the result, and a failing import is reported instead of aborting the binary.

## How the game keeps its state

press bindings are single-assignment values, so the mutable game state lives in a bridge cell:

- `state(12)@python` creates a list of twelve numbers
- `get(st, i)@python` reads cell `i`
- `set(st, i, v)@python` writes it

The loop condition is a foreign call (`alive()@python`), which pumps pygame's event queue and returns `False` on
`QUIT`, so the press `loop` re-checks it every frame. Cell layout:

| index | meaning            | index | meaning               |
| ----- | ------------------ | ----- | --------------------- |
| 0     | left paddle y      | 5     | left score            |
| 1     | ball x             | 6     | right score           |
| 2     | ball y             | 7     | right paddle y        |
| 3     | ball vx            | 8     | paddle direction      |
| 4     | ball vy            | 9     | right paddle direction|

## Press syntax used here

- `steal( pygame @ python )` - declare the dependency, inside the parens.
- `func(args)@python` - call Python. A dotted name resolves inside the module (`pygame.draw.rect`); if the head is a
  press binding (`obj.method(x)@python`) that value is passed as the receiver.
- `(a, b, c)` - a block: run each expression in order, yield the last. Used for loop, `def` and `let` bodies.
- `if(cond)(then)else(other)`, `loop(cond)(body)`, `let(name = value; body)`, `def name(params)(body)`.
- `#` comments, and statements may span several lines while parens are open.

## Headless runs

CI has no display, so it sets:

```bash
SDL_VIDEODRIVER=dummy PRESS_PONG_LIMIT_MS=500 ./press
```

`PRESS_PONG_LIMIT_MS` caps how long `alive()` reports `True`, which ends the press loop. Set
`PRESS_BRIDGE_TRACE=1` to print every bridge call to stderr.

## Platforms

Linux and macOS work through the CI workflows (`llc` + `gcc`/`clang` + Python with a pygame wheel). Windows is not
supported yet: `rho build` runs install commands through `sh` and links the generated assembly with a `gcc`-style
driver.
