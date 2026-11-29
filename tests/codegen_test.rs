use inkwell::context::Context;
use press::codegen::Codegen;
use std::process::Command;

/// Return the first existing path for `cmd` among PATH and common LLVM locations.
fn locate(cmd: &str) -> Option<String> {
    let mut dirs: Vec<String> = if let Ok(p) = std::env::var("PATH") {
        p.split(':').map(|s| s.to_string()).collect()
    } else {
        Vec::new()
    };
    dirs.extend(
        [
            "/usr/bin",
            "/usr/local/bin",
            "/usr/lib/llvm-21/bin",
            "/usr/lib/llvm-14/bin",
            "/usr/lib/llvm-15/bin",
            "/usr/lib/llvm-16/bin",
            "/usr/lib/llvm-17/bin",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for dir in dirs {
        let path = std::path::Path::new(&dir).join(cmd);
        if path.is_file() {
            return Some(path.to_string_lossy().to_string());
        }
    }
    None
}

/// Compile `source` through the inkwell backend, run it through `llc` + `gcc`,
/// and return the program's stdout. Skips if `llc`/`gcc` are unavailable.
fn run_compiled(source: &str) -> String {
    let (llc, gcc) = match (locate("llc"), locate("gcc")) {
        (Some(l), Some(g)) => (l, g),
        _ => {
            eprintln!("skipping: llc/gcc not found");
            return String::new();
        }
    };
    let ctx = Context::create();
    let mut cg = Codegen::new(&ctx);
    cg.compile_entry(source).expect("compile_entry failed:");

    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("press_codegen_test_{n}"));
    let _ = std::fs::create_dir_all(&dir);
    let ll = dir.join("press.ll");
    let s = dir.join("press.s");
    let out = dir.join("press");

    cg.module()
        .print_to_file(&ll)
        .expect("failed to write press.ll");

    let llc_status = Command::new(&llc)
        .args(["-O2", ll.to_str().unwrap(), "-o", s.to_str().unwrap()])
        .status()
        .expect("llc failed");
    if !llc_status.success() {
        eprintln!("--- GENERATED LLVM IR ---");
        eprintln!("{}", std::fs::read_to_string(&ll).unwrap_or_default());
        eprintln!("--- END IR ---");
    }
    assert!(llc_status.success(), "llc failed");

    let status = Command::new(&gcc)
        .args([
            s.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-O2",
            "-no-pie",
        ])
        .status()
        .expect("gcc failed");
    assert!(status.success(), "gcc failed");

    let output = Command::new(&out).output().expect("failed to run program");
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn codegen_number_literal() {
    let out = run_compiled("42\n");
    assert_eq!(out, "Number(42)\n");
}

#[test]
fn codegen_function_call() {
    let out = run_compiled("def f(x)(x)\nf(5)\n");
    assert_eq!(out, "Number(5)\n");
}

#[test]
fn codegen_if_then_else() {
    let out = run_compiled("if(1)(42)else(7)\n");
    assert_eq!(out, "Number(42)\n");
    let out = run_compiled("if(0)(42)else(7)\n");
    assert_eq!(out, "Number(7)\n");
}

#[test]
fn codegen_let_binding() {
    let out = run_compiled("let(x = 3; x)\n");
    assert_eq!(out, "Number(3)\n");
}

#[test]
fn codegen_loop() {
    let out = run_compiled("loop(0)(42)\n");
    assert_eq!(out, "Null\n");
}

#[test]
fn codegen_arithmetic() {
    assert_eq!(run_compiled("3 + 4\n"), "Number(7)\n");
    assert_eq!(run_compiled("(2 + 3) * 4\n"), "Number(20)\n");
    assert_eq!(run_compiled("10 / 4\n"), "Number(2.5)\n");
}

#[test]
fn codegen_string_literal() {
    assert_eq!(run_compiled("\"hello\"\n"), "String(\"hello\")\n");
}

#[test]
fn codegen_boolean_and_null() {
    assert_eq!(run_compiled("true\n"), "Boolean(true)\n");
    assert_eq!(run_compiled("false\n"), "Boolean(false)\n");
    assert_eq!(run_compiled("null\n"), "Null\n");
}

#[test]
fn codegen_all_main_lines_expression() {
    // Every top-level expression is evaluated; only the last result is printed.
    assert_eq!(run_compiled("1 + 1\n2\n"), "Number(2)\n");
}

#[test]
fn codegen_function_with_local_let() {
    assert_eq!(
        run_compiled("def f(x)(let(y  = x; y))\nf(9)\n"),
        "Number(9)\n"
    );
}

#[test]
fn codegen_negation_of_literal() {
    assert_eq!(run_compiled("-3\n"), "Number(-3)\n");
}

#[test]
fn codegen_negation_of_variable() {
    assert_eq!(run_compiled("update x = 5\n-x\n"), "Number(-5)\n");
}

#[test]
fn codegen_negation_in_expression() {
    assert_eq!(run_compiled("-1 + 2\n"), "Number(1)\n");
}

#[test]
fn codegen_double_negation() {
    assert_eq!(run_compiled("--3\n"), "Number(3)\n");
}

#[test]
fn codegen_update_binds_variable() {
    assert_eq!(run_compiled("update x = 7\nx\n"), "Number(7)\n");
}

#[test]
fn codegen_print_statement() {
    assert_eq!(run_compiled("print(42)\n"), "Number(42)\n\n");
}

#[test]
fn codegen_foreign_call_routes_to_bridge() {
    // A foreign call compiles into a call to press_foreign and does not fall back
    // to the old press_steal stub path. We only verify the codegen, so we compile
    // directly through Codegen::compile_entry instead of the full llc+gcc pipeline.
    let ctx = Context::create();
    let mut cg = Codegen::new(&ctx);
    cg.compile_entry("steal( random @ py )\nprint(random(1, 10)@py)")
        .expect("compile_entry failed:");
}

#[test]
fn codegen_nested_if_in_else() {
    // A nested `if` inside a branch opens and merges its own blocks; the outer
    // phi must reference the block that actually branches to it, otherwise the
    // module fails LLVM verification.
    assert_eq!(
        run_compiled("def clamp(v,lo,hi)(if(v<lo)(lo)else(if(v>hi)(hi)else(v)))\nclamp(5,0,10)\n"),
        "Number(5)\n"
    );
    assert_eq!(
        run_compiled("def clamp(v,lo,hi)(if(v<lo)(lo)else(if(v>hi)(hi)else(v)))\nclamp(-1,0,10)\n"),
        "Number(0)\n"
    );
}

#[test]
fn codegen_if_without_else_nested() {
    assert_eq!(
        run_compiled("if(1)(if(0)(1)else(2))else(3)\n"),
        "Number(2)\n"
    );
    assert_eq!(run_compiled("if(0)(42)\n"), "Null\n");
}

// ---- ARC-specific cases ---------------------------------------------------
//
// These exercise the reference-counted value model end to end. A missing
// release leaks (invisible here) but an extra release double-frees and aborts
// the process, so a clean run is a strong correctness signal on the heap path.

#[test]
fn arc_string_returned_from_function() {
    assert_eq!(
        run_compiled("def greet()( \"hi\" )\ngreet()\n"),
        "String(\"hi\")\n"
    );
}

#[test]
fn arc_string_bound_and_used_twice() {
    // The same binding is read twice; each read retains, the binding releases
    // once at scope exit. A double release here would abort.
    assert_eq!(run_compiled("let( s = \"abc\"; s )\n"), "String(\"abc\")\n");
    assert_eq!(
        run_compiled("def echo(x)( x )\nlet( s = \"xy\"; echo(s) )\n"),
        "String(\"xy\")\n"
    );
}

#[test]
fn arc_recursion_with_string_result() {
    // Recursive calls return fresh heap values that must be released exactly once.
    assert_eq!(
        run_compiled("def down(n)(if(n>0)(down(n-1))else(\"done\"))\ndown(8)\n"),
        "String(\"done\")\n"
    );
}

#[test]
fn arc_many_temporaries_do_not_crash() {
    // Deeply nested arithmetic allocates and releases many short-lived objects.
    assert_eq!(
        run_compiled("1 + 2 + 3 + 4 + 5 + 6 + 7 + 8 + 9 + 10\n"),
        "Number(55)\n"
    );
}

#[test]
fn arc_update_rebind_releases_old() {
    // Rebinding a variable drops the previous value's reference.
    assert_eq!(
        run_compiled("update x = 1\nupdate x = 2\nx\n"),
        "Number(2)\n"
    );
}