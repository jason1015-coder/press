use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    // Point llvm-sys/inkwell at LLVM 21.1.
    env::set_var("LLVM_SYS_2110_PREFIX", "/usr/lib/llvm-21");
    println!("cargo:rerun-if-env-changed=LLVM_SYS_2110_PREFIX");
    // Ensure the shared library can be found at runtime for the test binaries.
    println!("cargo:rustc-env=LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu");
    // The distro LLVM build only ships LLVMPolly/LLVMPollyISL as shared
    // libraries, while llvm-sys links against them as static libs. Provide
    // trivial static dummy archives so those link requests succeed. The press
    // backend does not depend on Polly and neither does any current target.
    let out_dir = Path::new("target").join("llvm_dummy");
    fs::create_dir_all(&out_dir).ok();
    for lib in ["libPolly.a", "libPollyISL.a"] {
        let lib_path = out_dir.join(lib);
        if !lib_path.exists() {
            let status = Command::new("ar")
                .args(["cr", lib_path.to_str().unwrap(), "/dev/null"])
                .status()
                .expect(&format!("failed to create dummy {lib}"));
            if !status.success() {
                panic!("could not create dummy {lib}");
            }
        }
    }

    // llvm-sys pulls in `zstd` as a system library, but the distro only ships
    // the runtime `libzstd.so.1` (no `libzstd.so` dev symlink). Create the
    // symlink in the dummy dir so the final link can resolve `-lzstd`.
    for candidate in [
        "/lib/x86_64-linux-gnu/libzstd.so.1",
        "/usr/lib/x86_64-linux-gnu/libzstd.so.1",
    ] {
        let src = Path::new(candidate);
        if src.exists() {
            let dst = out_dir.join("libzstd.so");
            if !dst.exists() {
                let _ = std::os::unix::fs::symlink(src, &dst);
            }
            break;
        }
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rerun-if-changed={}", out_dir.display());
}
