use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// `llvm-sys` (and through it `inkwell`) locates LLVM 21 while *it* is built,
/// through `LLVM_SYS_211_PREFIX` or an `llvm-config` on `PATH`. A crate build
/// script cannot export environment variables into another crate's build
/// script, so the prefix has to come from the caller's environment:
///
/// ```text
/// LLVM_SYS_211_PREFIX=/usr/lib/llvm-21 cargo build --release
/// ```
///
/// The variable name is `LLVM_SYS_<major>_PREFIX` where `<major>` is the
/// `llvm-sys` package major version (211 for LLVM 21.1). The CI workflow sets
/// it per platform, and the README lists the common locations.
fn main() {
    println!("cargo:rerun-if-env-changed=LLVM_SYS_211_PREFIX");
    // Ensure the shared LLVM library can be found at runtime for the test
    // binaries on the distro layout.
    println!("cargo:rustc-env=LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu");

    let out_dir = Path::new("target").join("llvm_dummy");
    fs::create_dir_all(&out_dir).ok();

    // The distro LLVM build only ships LLVMPolly/LLVMPollyISL as shared
    // libraries, while llvm-sys links against them as static libs. Provide
    // empty static archives so those link requests succeed. Nothing in the
    // press backend depends on Polly; when real archives are present
    // (apt.llvm.org `libpolly-21-dev`, upstream release tarballs) they are used
    // instead and no shims are needed.
    if !llvm_lib_has_polly() {
        for lib in ["libPolly.a", "libPollyISL.a"] {
            make_empty_archive(&out_dir.join(lib));
        }
    }

    // llvm-sys pulls in `zstd` as a system library, but the distro only ships
    // the runtime `libzstd.so.1` (no `libzstd.so` dev symlink). Create the
    // symlink in the dummy dir so the final link can resolve `-lzstd`.
    #[cfg(unix)]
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

/// Whether the LLVM pointed to by `LLVM_SYS_211_PREFIX` ships a static Polly
/// archive of its own.
fn llvm_lib_has_polly() -> bool {
    env::var_os("LLVM_SYS_211_PREFIX")
        .map(PathBuf::from)
        .map(|prefix| prefix.join("lib").join("libPolly.a").exists())
        .unwrap_or(false)
}

/// Write an `ar` archive with no members. An archive with no members is only
/// the global magic header, which keeps the linker quiet (a `/dev/null`
/// member is reported as a malformed archive member).
fn make_empty_archive(path: &Path) {
    if path.exists() {
        return;
    }
    let _ = fs::write(path, b"!<arch>\n");
}
