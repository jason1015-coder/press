// bench_compile.rs — compile a press .pressl source to LLVM IR using the press codegen.
// Used by bench/run.sh to produce press.ll from fixture sources.
use press::codegen::Codegen;
use inkwell::context::Context;
use std::env;
use std::fs;
use std::process;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: bench_compile <source.pressl> <output.ll>");
        process::exit(1);
    }
    let src = fs::read_to_string(&args[1]).expect("cannot read source");
    let ctx = Context::create();
    let mut cg = Codegen::new(&ctx);
    cg.compile_entry(&src).expect("compile_entry failed");
    cg.module().print_to_file(&args[2]).expect("failed to write LL");
}
