use press::ecosystem::{LanguageDef, RhoEntry, RhoList};
use press::rho_scan::collect_steals_from_text;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        print_usage();
        return;
    }
    match args[1].as_str() {
        "help" => cmd_help(),
        "build" => cmd_build(),
        "index" => cmd_index(),
        "sandbox" => cmd_sandbox(&args[2..]),
        "get" => cmd_get(&args[2..]),
        _ => {
            eprintln!("Unknown command: {}", args[1]);
            print_usage();
            std::process::exit(1);
        }
    }
}

fn print_usage() {
    println!("rho - package tool for press");
    println!();
    println!("Usage:");
    println!("  rho help            Show this help");
    println!(
        "  rho build           Generate rho.list, install deps into pressCACHE sandbox, LLVM-build"
    );
    println!("  rho index           Write pressINDEX/<lang>/<lib>.json member lists");
    println!("  rho sandbox <lang>  Print the sandbox path for a language");
    println!("  rho get <lib>@<lang>[ \"custom cmd\"]  Record a dependency (deprecated in favor of rho build)");
}

fn cmd_help() {
    print_usage();
}

fn project_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Scan every `.pressl` file anywhere under the project root for
/// `steal{ lib @ lang ["custom"] }` forms and return a consolidated list.
fn scan_pressl_files(root: &Path) -> Result<Vec<RhoEntry>, String> {
    let press_files = find_pressl_files(root)?;
    let mut entries = Vec::new();
    for path in &press_files {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {}", path.display(), e))?;
        let file_entries = collect_steals_from_text(&text)?;
        entries.extend(file_entries);
    }
    Ok(entries)
}

fn find_pressl_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    walk_dir(root, &mut out)?;
    Ok(out)
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let read =
        fs::read_dir(dir).map_err(|e| format!("cannot read dir {}: {}", dir.display(), e))?;
    for entry in read {
        let entry = entry.map_err(|e| format!("dir entry error: {}", e))?;
        let path = entry.path();
        if path.is_dir() {
            walk_dir(&path, out)?;
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(".pressl") {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn write_rho_list(root: &Path, entries: &[RhoEntry]) -> Result<RhoList, String> {
    let mut list = RhoList::new();
    for e in entries {
        list.add(e.language.clone(), e.library.clone(), e.command.clone());
    }
    let path = root.join("rho.list");
    let text = serde_json::to_string_pretty(&list)
        .map_err(|e| format!("failed to serialize rho.list: {}", e))?;
    fs::write(&path, text).map_err(|e| format!("failed to write rho.list: {}", e))?;
    Ok(list)
}

fn load_rho_list(root: &Path) -> Result<RhoList, String> {
    let path = root.join("rho.list");
    if !path.exists() {
        return Ok(RhoList::new());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("failed to read rho.list: {}", e))?;
    serde_json::from_str(&text).map_err(|e| format!("failed to parse rho.list: {}", e))
}

fn cmd_build() {
    if let Err(e) = run_build() {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

fn run_build() -> Result<(), String> {
    let root = project_root();
    let sandbox = RhoList::sandbox_dir(&root);
    fs::create_dir_all(&sandbox).map_err(|e| format!("failed to create pressCACHE/: {}", e))?;

    let entries = scan_pressl_files(&root)?;
    let list = write_rho_list(&root, &entries)?;

    if list.languages.is_empty() {
        println!("No dependencies recorded. Building press sources directly with LLVM.");
    } else {
        println!(
            "Installing {} language ecosystem(s) into pressCACHE/ sandbox...",
            list.languages.len()
        );
        list.languages
            .par_iter()
            .try_for_each(|(lang, vec)| install_language_sandbox(&root, lang, vec))?;
    }

    let shims = collect_shims(&list)?;
    let out = build_with_llvm(&root, &shims)?;
    println!("Build successful: {}", out.display());
    Ok(())
}

/// Create the pressCACHE layout and per-language sandbox dirs for all
/// available and customizable language flags up front.

fn install_language_sandbox(root: &Path, lang: &str, entries: &[RhoEntry]) -> Result<(), String> {
    let def = match press::ecosystem::resolve_language(lang) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Warning: skipping unknown language '{}': {}", lang, e);
            return Ok(());
        }
    };
    let lang_sandbox = RhoList::language_sandbox(root, lang);
    fs::create_dir_all(&lang_sandbox)
        .map_err(|e| format!("failed to create sandbox for {}: {}", lang, e))?;

    // Check tool presence when the language declares one.
    if let Some(check_cmd) = &def.tool_check {
        let status = Command::new("sh")
            .arg("-c")
            .arg(check_cmd)
            .status()
            .map_err(|e| format!("failed to run tool check for {}: {}", lang, e))?;
        if !status.success() {
            return Err(format!(
                "language '{}' requires the host toolchain to be present; run `{}` to verify",
                lang, check_cmd
            ));
        }
    }

    for e in entries {
        install_entry(&lang_sandbox, &def, e)?;
    }
    Ok(())
}

fn install_entry(sandbox: &Path, def: &LanguageDef, entry: &RhoEntry) -> Result<(), String> {
    let lib = &entry.library;
    let lang = &entry.language;

    // Custom command takes precedence over the language's auto install template.
    if let Some(cmd) = &entry.command {
        let status = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .status()
            .map_err(|io_err| {
                format!(
                    "failed to run custom command for {}@{}: {}",
                    lib, lang, io_err
                )
            })?;
        if !status.success() {
            return Err(format!(
                "custom command failed for {}@{}: {}",
                lib, lang, cmd
            ));
        }
        println!("  custom install for {}@{}: {}", lib, lang, cmd);
        return Ok(());
    }

    if let Some(install_cmd) = def.install_command(lib, sandbox) {
        let status = Command::new("sh")
            .arg("-c")
            .arg(&install_cmd)
            .status()
            .map_err(|io_err| format!("failed to run install for {}@{}: {}", lib, lang, io_err))?;
        if !status.success() {
            return Err(format!(
                "install command failed for {}@{}: {}",
                lib, lang, install_cmd
            ));
        }
        println!("  installed {}@{} into sandbox", lib, lang);
        return Ok(());
    }

    // No auto install path available. Record-only for manual ecosystems.
    println!(
        "  recorded {}@{} (no auto install path; install manually into the sandbox)",
        lib, lang
    );
    Ok(())
}

/// Shims needed by the languages present in `rho.list`, deduplicated by
/// exported getter symbol. Aliases (`js`, `node`) map to the same shim.
fn collect_shims(list: &RhoList) -> Result<Vec<(String, LanguageDef)>, String> {
    let mut seen = HashSet::new();
    let mut shims = Vec::new();
    for lang in list.languages.keys() {
        let def = press::ecosystem::resolve_language(lang)?;
        let Some(file) = def.shim.as_deref() else {
            continue;
        };
        let Some(getter) = press::abi::shim_symbol_for(file) else {
            continue;
        };
        if def.shim_src.is_none() {
            eprintln!(
                "Warning: language '{}' declares shim {} but no shim_src; its foreign calls will report an error",
                def.key, getter
            );
            continue;
        }
        if seen.insert(getter.clone()) {
            shims.push((getter, def));
        }
    }
    Ok(shims)
}

/// Registry paths are relative to the press checkout, not to the project
/// being built. Walk up from the executable and the cwd to find them.
fn locate_shim_source(root: &Path, relative: &str) -> Option<PathBuf> {
    let rel = Path::new(relative);
    let mut bases = vec![root.to_path_buf()];
    if let Ok(cwd) = std::env::current_dir() {
        bases.extend(cwd.ancestors().take(5).map(Path::to_path_buf));
    }
    if let Ok(exe) = std::env::current_exe() {
        bases.extend(exe.ancestors().take(5).map(Path::to_path_buf));
    }
    bases
        .into_iter()
        .map(|base| base.join(rel))
        .find(|path| path.is_file())
}

/// A JDK that can embed a JVM: JNI headers plus the `libjvm` server library.
fn valid_java_home(path: &Path) -> bool {
    path.join("include/jni.h").is_file() && path.join("lib/server/libjvm.so").is_file()
}

/// Find a usable JDK when `JAVA_HOME` is not exported. Distro JDKs live under
/// `/usr/lib/jvm`; IDE-bundled runtimes (used in CI here) live under `/opt`.
fn detect_java_home() -> Option<PathBuf> {
    if let Ok(out) = Command::new("sh")
        .arg("-c")
        .arg("command -v javac")
        .output()
    {
        let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if path.is_file() {
            if let Ok(canonical) = fs::canonicalize(path) {
                if let Some(home) = canonical.parent().and_then(Path::parent) {
                    if valid_java_home(home) {
                        return Some(home.to_path_buf());
                    }
                }
            }
        }
    }

    let mut candidates = Vec::new();
    for dir in [Path::new("/usr/lib/jvm"), Path::new("/opt")] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    candidates.push(path.clone());
                    candidates.push(path.join("jbr"));
                }
            }
        }
    }
    // Prefer the newest-looking path when several runtimes are installed.
    candidates.sort();
    candidates.reverse();
    candidates.into_iter().find(|p| valid_java_home(p))
}

/// Directories where a distro installs runtime shared objects.
const LIB_DIRS: [&str; 5] = [
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/usr/lib64",
    "/usr/lib",
    "/usr/local/lib",
];

/// Find a linkable shared object starting with `prefix` (`libruby`,
/// `liblua5.4`). An unversioned `.so` dev symlink is preferred; otherwise the
/// newest versioned file is passed to the linker directly, so a missing `-dev`
/// symlink is not fatal.
fn find_shared_library(prefix: &str) -> Option<PathBuf> {
    let mut names: Vec<PathBuf> = Vec::new();
    for dir in LIB_DIRS {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            // Exclude C++ wrapper libraries (e.g. liblua5.4-c++.so) which do
            // not export the C ABI symbols the shim links against.
            if name.starts_with(prefix)
                && name.contains(".so")
                && !name.contains("c++")
                && !name.contains("++")
                && path.is_file()
            {
                names.push(path);
            }
        }
    }
    names.sort();
    names
        .iter()
        .find(|p| p.to_string_lossy().ends_with(".so"))
        .cloned()
        .or_else(|| names.pop())
}

/// Ruby development files: the versioned header directory plus the shared
/// library. Returns `(cflags, ldflags)`.
fn detect_ruby_flags() -> Option<(String, String)> {
    let mut headers: Vec<PathBuf> = Vec::new();
    for root in ["/usr/include", "/usr/local/include"] {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir()
                && name.starts_with("ruby-")
                && (path.join("ruby.h").is_file() || path.join("ruby/ruby.h").is_file())
            {
                headers.push(path);
            }
        }
    }
    headers.sort();
    let header = headers.pop()?;
    let mut cflags = format!("-I{}", header.display());
    // Debian/Ubuntu keep the arch-specific `ruby/config.h` in a multiarch
    // directory (e.g. /usr/include/x86_64-linux-gnu/ruby-3.3.0), not a
    // subdirectory of the header dir. Search a couple of levels deep under
    // the standard include roots for any directory that ships ruby/config.h.
    let mut config_dirs: Vec<PathBuf> = Vec::new();
    for root in ["/usr/include", "/usr/local/include"] {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if path.join("ruby/config.h").is_file() {
                config_dirs.push(path.clone());
            }
            if let Ok(subentries) = fs::read_dir(&path) {
                for sub in subentries.flatten() {
                    let subpath = sub.path();
                    if subpath.is_dir() && subpath.join("ruby/config.h").is_file() {
                        config_dirs.push(subpath);
                    }
                }
            }
        }
    }
    config_dirs.sort();
    config_dirs.dedup();
    for dir in config_dirs {
        cflags.push_str(&format!(" -I{}", dir.display()));
    }
    // Also cover the legacy layout where config.h lives in a subdir.
    if let Ok(entries) = fs::read_dir(&header) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("ruby/config.h").is_file() {
                cflags.push_str(&format!(" -I{}", path.display()));
            }
        }
    }
    let lib = find_shared_library("libruby")?;
    Some((cflags, lib.display().to_string()))
}

/// Lua development files: the newest installed `lua5.x` header directory and
/// the matching library. Returns `(cflags, ldflags)`.
fn detect_lua_flags() -> Option<(String, String)> {
    let mut headers: Vec<(String, PathBuf)> = Vec::new();
    for root in ["/usr/include", "/usr/local/include"] {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() && name.starts_with("lua5.") && path.join("lua.h").is_file() {
                headers.push((name, path));
            }
        }
    }
    headers.sort();
    let (name, header) = headers.pop()?;
    let lib = find_shared_library(&format!("lib{}", name))?;
    let mut cflags = format!("-I{}", header.display());
    // Debian/Ubuntu may keep a multiarch luaconf include dir.
    for root in ["/usr/include/x86_64-linux-gnu", "/usr/include/aarch64-linux-gnu", "/usr/include/arm-linux-gnueabihf", "/usr/local/include"] {
        let p = Path::new(root).join(format!("{}-deb-multiarch.h", name));
        if p.is_file() {
            cflags.push_str(&format!(" -I{}", root));
            break;
        }
    }
    Some((cflags, lib.display().to_string()))
}

/// Wasmtime development files: the `wasmtime.h` header and `libwasmtime`
/// shared library. Returns `(cflags, ldflags)`.
fn detect_wasm_flags() -> Option<(String, String)> {
    let mut header: Option<PathBuf> = None;
    for root in ["/usr/include", "/usr/local/include"] {
        let path = Path::new(root).join("wasmtime.h");
        if path.is_file() {
            header = Some(path);
            break;
        }
        let dir = Path::new(root).join("wasmtime");
        if dir.is_dir() && dir.join("wasmtime.h").is_file() {
            header = Some(dir);
            break;
        }
    }
    let header = header?;
    let lib = find_shared_library("libwasmtime")?;
    let cflags = if header.file_name().as_deref() == Some(std::ffi::OsStr::new("wasmtime.h")) {
        format!("-I{}", header.parent().unwrap().display())
    } else {
        format!("-I{}", header.display())
    };
    Some((cflags, lib.display().to_string()))
}

/// Expand `$VAR` / `${VAR}` in shim compiler and linker flags. This lets one
/// registry entry work with any JDK / Ruby / Lua location; a shim with no
/// development files is a build error, not a runtime discovery.
fn expand_env_vars(text: &str) -> Result<String, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && chars[i + 1] == '{' {
            let rest: String = chars[i + 2..].iter().collect();
            let end = rest
                .find('}')
                .ok_or_else(|| "unterminated ${VAR} in shim flags".to_string())?;
            let name = &rest[..end];
            out.push_str(&lookup_shim_var(name)?);
            i += 2 + end + 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
            end += 1;
        }
        if end == start {
            out.push('$');
            i += 1;
        } else {
            let name: String = chars[start..end].iter().collect();
            out.push_str(&lookup_shim_var(&name)?);
            i = end;
        }
    }
    Ok(out)
}

fn lookup_shim_var(name: &str) -> Result<String, String> {
    if let Ok(value) = std::env::var(name) {
        return Ok(value);
    }
    match name {
        "JAVA_HOME" => {
            if let Some(home) = detect_java_home() {
                return Ok(home.display().to_string());
            }
            Err(format!(
                "shim flags reference ${} but it is not set and no usable JDK was found",
                name
            ))
        }
        "RUBY_CFLAGS" | "RUBY_LDFLAGS" => {
            let (cflags, ldflags) = detect_ruby_flags().ok_or_else(|| {
                format!(
                    "shim flags reference ${} but no Ruby development files were found \
                     (install ruby-dev / ruby-devel)",
                    name
                )
            })?;
            Ok(if name == "RUBY_CFLAGS" { cflags } else { ldflags })
        }
        "LUA_CFLAGS" | "LUA_LDFLAGS" => {
            let (cflags, ldflags) = detect_lua_flags().ok_or_else(|| {
                format!(
                    "shim flags reference ${} but no Lua development files were found \
                     (install liblua5.4-dev / lua-devel)",
                    name
                )
            })?;
            Ok(if name == "LUA_CFLAGS" { cflags } else { ldflags })
        }
        "WASMTIME_CFLAGS" | "WASMTIME_LDFLAGS" => {
            let (cflags, ldflags) = detect_wasm_flags().ok_or_else(|| {
                format!(
                    "shim flags reference ${} but no Wasmtime development files were found \
                     (install libwasmtime-dev / wasmtime)",
                    name
                )
            })?;
            Ok(if name == "WASMTIME_CFLAGS" { cflags } else { ldflags })
        }
        _ => Err(format!("shim flags reference ${} but it is not set", name)),
    }
}

/// Whether `rho` is running on macOS, whose toolchain differs from the distro
/// layout the registry flags are written for: it has no non-PIE link mode and
/// it links C++ objects against libc++ instead of libstdc++.
fn host_is_macos() -> bool {
    cfg!(target_os = "macos")
}

/// Translate registry flags written for the Linux layout into the macOS
/// equivalent (`-lstdc++` -> `-lc++`). Every other flag is passed through.
fn platform_shim_flags(flags: &str) -> String {
    if host_is_macos() {
        flags
            .split_whitespace()
            .map(|flag| if flag == "-lstdc++" { "-lc++" } else { flag })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        flags.to_string()
    }
}

/// Compile one shim to a localized object file. Only its getter stays global;
/// everything else is hidden and localized so two shims cannot collide.
fn build_shim(root: &Path, getter: &str, def: &LanguageDef) -> Result<PathBuf, String> {
    let relative = def.shim_src.as_deref().ok_or_else(|| {
        format!("language '{}' declares shim {} but no shim_src", def.key, getter)
    })?;
    let source = locate_shim_source(root, relative).ok_or_else(|| {
        format!(
            "shim source {} not found (looked near {} and the press checkout)",
            relative,
            root.display()
        )
    })?;
    let out_dir = RhoList::sandbox_dir(root).join("shims");
    fs::create_dir_all(&out_dir).map_err(|e| format!("cannot create {}: {}", out_dir.display(), e))?;
    let object = out_dir.join(format!("{}.o", getter));

    let cxx = def
        .shim_cxxflags
        .as_deref()
        .unwrap_or("-std=c++17 -O2 -fPIC -fvisibility=hidden");
    let cxx = platform_shim_flags(&expand_env_vars(cxx)?);
    let mut cmd = Command::new("g++");
    cmd.args(cxx.split_whitespace())
        .arg("-c")
        .arg(&source)
        .arg("-o")
        .arg(&object);
    let status = cmd
        .status()
        .map_err(|e| format!("g++ invocation failed for {}: {}", getter, e))?;
    if !status.success() {
        return Err(format!("shim {} failed to compile", getter));
    }

    // Localize hidden symbols when the binutils tool is present; the getter
    // keeps default visibility so the weak reference in the IR resolves.
    if let Ok(status) = Command::new("objcopy")
        .arg("--localize-hidden")
        .arg(&object)
        .status()
    {
        if !status.success() {
            return Err(format!("objcopy --localize-hidden failed for {}", getter));
        }
    }
    println!("  built shim {} -> {}", getter, object.display());
    Ok(object)
}

fn build_with_llvm(root: &Path, shims: &[(String, LanguageDef)]) -> Result<PathBuf, String> {
    // Find a single entry point: pressSRC/main.pressl, otherwise main.pressl.
    let candidates = [root.join("pressSRC/main.pressl"), root.join("main.pressl")];
    let entry = candidates.iter().find(|p| p.exists()).ok_or_else(|| {
        "no entry point found (expected pressSRC/main.pressl or main.pressl)".to_string()
    })?;

    let source = std::fs::read_to_string(entry)
        .map_err(|e| format!("failed to read {}: {}", entry.display(), e))?;

    // Compile the press source to LLVM IR using the press codegen backend.
    let ctx = inkwell::context::Context::create();
    let mut cg = press::codegen::Codegen::new(&ctx);
    cg.compile_entry(&source)
        .map_err(|e| format!("codegen error: {}", e))?;

    let ll = root.join("press.ll");
    cg.module()
        .print_to_file(&ll)
        .map_err(|e| format!("failed to write press.ll: {}", e))?;

    let o = root.join("press.o");
    let out = root.join("press");

    // `llc` defaults to the static relocation model, while gcc/clang on Linux
    // produce PIE executables by default; linking the two fails with
    // "relocation R_X86_64_32 ... can not be used when making a PIE object".
    // Linux therefore links with `-no-pie` below, which works with the static
    // model. macOS only produces PIE executables, so it needs position
    // independent code and the default (PIC) relocation model.
    // `-filetype=obj` produces a native object file directly, skipping the
    // intermediate assembly step (Part 10 build graph).
    let relocation = if host_is_macos() {
        "-relocation-model=pic"
    } else {
        "-relocation-model=static"
    };
    let llc = Command::new("llc")
        .args([
            "-O2",
            relocation,
            "-filetype=obj",
            ll.to_str().unwrap(),
            "-o",
            o.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| format!("llc invocation failed (is llc on PATH?): {}", e))?;

    if !llc.success() {
        return Err("LLVM IR -> object failed (llc not found)".to_string());
    }

    let mut objects = Vec::new();
    objects.push(o.clone());
    let mut ldflags = Vec::new();
    for (getter, def) in shims {
        objects.push(build_shim(root, getter, def)?);
        if let Some(flags) = &def.shim_ldflags {
            let flags = platform_shim_flags(&expand_env_vars(flags)?);
            ldflags.extend(flags.split_whitespace().map(str::to_string));
        }
    }

    // Some distros build gcc with PIE enabled by default; `-no-pie` keeps the
    // link working on both PIE-default and non-PIE-default toolchains. Apple's
    // linker has no non-PIE mode and rejects the flag, so it is skipped there.
    let mut link_args = vec!["-O2", "-pthread"];
    if !host_is_macos() {
        link_args.push("-no-pie");
    }
    let gcc = Command::new("gcc")
        .args(&objects)
        .arg("-o")
        .arg(out.to_str().unwrap())
        .args(&link_args)
        .args(&ldflags)
        .args(&ldflags)
        .status()
        .map_err(|e| format!("linker invocation failed (is gcc/cc on PATH?): {}", e))?;

    if !gcc.success() {
        return Err("assembly -> executable failed (gcc not found or link failed)".to_string());
    }

    Ok(out)
}

fn cmd_index() {
    if let Err(e) = run_index() {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

/// Write `pressINDEX/<lang>/<lib>.json` for every steal/use in the project.
/// Member lists come from each language's `index` template when one exists
/// (Part 8 registry); otherwise the file records the binding with an empty
/// member list so the resolver treats that library's members as unknown
/// rather than empty.
fn run_index() -> Result<(), String> {
    let root = project_root();
    let entries = scan_pressl_files(&root)?;
    let dir = root.join("pressINDEX");
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create pressINDEX/: {}", e))?;
    let mut seen = std::collections::BTreeSet::new();
    for e in &entries {
        if !seen.insert((e.language.clone(), e.library.clone())) {
            continue;
        }
        let lang_dir = dir.join(&e.language);
        fs::create_dir_all(&lang_dir)
            .map_err(|e| format!("failed to create {}: {}", lang_dir.display(), e))?;
        let path = lang_dir.join(format!("{}.json", e.library));
        // Never overwrite hand-curated member lists.
        if path.exists() {
            continue;
        }
        let doc = serde_json::json!({
            "library": e.library,
            "language": e.language,
            "members": [],
        });
        let text = serde_json::to_string_pretty(&doc)
            .map_err(|e| format!("failed to serialize index: {}", e))?;
        fs::write(&path, text).map_err(|e| format!("failed to write {}: {}", path.display(), e))?;
        println!("indexed {}@{}", e.library, e.language);
    }
    Ok(())
}

fn cmd_sandbox(args: &[String]) {
    if args.is_empty() {
        eprintln!("Usage: rho sandbox <language>");
        std::process::exit(1);
    }
    let root = project_root();
    let lang = &args[0];
    let path = RhoList::language_sandbox(&root, lang);
    println!("{}", path.display());
}

fn cmd_get(args: &[String]) {
    if let Err(e) = run_get(args) {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

fn run_get(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("Please specify a library in format <library>@<language>".to_string());
    }
    let spec = &args[0];
    let parts: Vec<&str> = spec.split('@').collect();
    if parts.len() != 2 {
        return Err("Invalid format. Use <library>@<language>".to_string());
    }
    let library = parts[0];
    let language = parts[1].to_lowercase();

    let _def = press::ecosystem::resolve_language(&language)?;

    // Map the old "press" keyword to a no-op acknowledgment.
    if language == "press" {
        println!(
            "steal() recorded for {} (press subset acknowledges the dependency)",
            library
        );
        return Ok(());
    }

    // Write into rho.list grouped by language.
    let root = project_root();
    let mut list = load_rho_list(&root).unwrap_or_else(|e| {
        eprintln!("Warning: could not load existing rho.list: {}", e);
        RhoList::new()
    });
    list.add(language.clone(), library.to_string(), None);
    let path = root.join("rho.list");
    let text = serde_json::to_string_pretty(&list)
        .map_err(|e| format!("failed to serialize rho.list: {}", e))?;
    fs::write(&path, text).map_err(|e| format!("failed to write rho.list: {}", e))?;

    println!(
        "Recorded {}@{} in rho.list. Run `rho build` to install and compile.",
        library, language
    );
    Ok(())
}
