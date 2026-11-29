mod ecosystem;

use ecosystem::{LanguageDef, RhoEntry, RhoList};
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
        "init" => cmd_init().expect("rho init failed"),
        "build" => cmd_build(),
        "deps" => cmd_deps(),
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
    println!("  rho deps            Scan .pressl files and print rho.list deps");
    println!(
        "  rho build           Generate rho.list, install deps into pressCACHE sandbox, LLVM-build"
    );
    println!("  rho sandbox <lang>  Print the sandbox path for a language");
    println!("  rho get <lib>@<lang>[ \"custom cmd\"]  Record a dependency (deprecated in favor of rho build)");
    println!("  rho init            Initialize pressCACHE/ sandbox layout for all language flags");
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
        let file_entries = extract_steal_entries(&text)?;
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

/// Very small extraction of `steal{ ... }` forms from text.
/// Only the inline form `steal{ lib @ lang ["cmd"] }` is accepted.
/// A `@ language` after the closing brace is rejected.
fn extract_steal_entries(text: &str) -> Result<Vec<RhoEntry>, String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("steal{") {
        let after = &rest[start + 5..];
        if !after.starts_with("{") {
            rest = &rest[start + 5..];
            continue;
        }
        let inner = &after[1..];
        let brace_end = match inner.find('}') {
            Some(i) => i,
            None => {
                rest = &rest[start + 5..];
                continue;
            }
        };
        let brace_content = inner[..brace_end].trim();
        // Reject text after the closing brace on the same line — the outside-brace
        // form is not allowed. Text on later lines is the rest of the program, not
        // part of this `steal{}` form.
        let after_brace_text = inner[brace_end + 1..]
            .split('\n')
            .next()
            .unwrap_or("")
            .trim();
        if !after_brace_text.is_empty() {
            return Err(
                "Expected `}}` to end steal{{}} — extra text after braces is not allowed; `@ language` must be inside the braces, e.g. steal{{ lib @ python }}".to_string(),
            );
        }
        let entry = parse_steal_inner(brace_content)?;
        out.push(entry);
        rest = &after[brace_end + 1..];
    }
    Ok(out)
}

/// Parse the interior of a `steal{}` that uses the inline form:
/// `steal{ lib @ lang ["cmd"] }`.
fn parse_steal_inner(inside: &str) -> Result<RhoEntry, String> {
    let at = inside.find('@');
    let (lib, after_at) = match at {
        Some(idx) => (inside[..idx].trim().to_string(), Some(&inside[idx + 1..])),
        None => (inside.trim().to_string(), None),
    };
    let (lang, command) = match after_at {
        Some(after_at) if !after_at.is_empty() => {
            let (l, c) = parse_lang_and_command(after_at)?;
            (l, c)
        }
        _ => {
            return Err("steal{} missing `@ language` — e.g. steal{ lib @ python }".to_string());
        }
    };
    if lib.is_empty() || lang.is_empty() {
        return Err("steal{} missing library or language".to_string());
    }
    Ok(RhoEntry {
        language: lang,
        library: lib,
        command,
    })
}

fn parse_lang_and_command(rest: &str) -> Result<(String, Option<String>), String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Err("steal{} missing language".to_string());
    }
    let lang_end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    let lang = rest[..lang_end].trim().to_string();
    if lang.is_empty() {
        return Err("steal{} missing language".to_string());
    }
    let after_lang = rest[lang_end..].trim_start();
    let command = if let Some(first) = after_lang.chars().next() {
        if first == '"' {
            let close = after_lang[1..]
                .find('"')
                .ok_or("unclosed quote in steal{}")?
                + 1;
            Some(after_lang[1..close].to_string())
        } else {
            None
        }
    } else {
        None
    };
    Ok((lang, command))
}

/// Write rho.list from entries, grouped by language.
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

/// Load an existing rho.list if present.
fn load_rho_list(root: &Path) -> Result<RhoList, String> {
    let path = root.join("rho.list");
    if !path.exists() {
        return Ok(RhoList::new());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("failed to read rho.list: {}", e))?;
    serde_json::from_str(&text).map_err(|e| format!("failed to parse rho.list: {}", e))
}

fn cmd_deps() {
    let root = project_root();
    let entries = match scan_pressl_files(&root) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("Error scanning .pressl files: {}", e);
            std::process::exit(1);
        }
    };
    if entries.is_empty() {
        println!("No steal{{}} dependencies found in .pressl files.");
        return;
    }
    let list = match write_rho_list(&root, &entries) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Error writing rho.list: {}", e);
            std::process::exit(1);
        }
    };
    println!(
        "rho.list written with {} language(s) and {} dependency entr/ies.",
        list.languages.len(),
        entries.len()
    );
    for (lang, vec) in &list.languages {
        println!("{}:", lang);
        for e in vec {
            let extra = if let Some(cmd) = &e.command {
                format!("  (custom: {})", cmd)
            } else {
                String::new()
            };
            println!("  - {}@{} {}", e.library, lang, extra);
        }
    }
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

    // 1. Generate rho.list from .pressl files.
    let entries = scan_pressl_files(&root)?;
    let list = write_rho_list(&root, &entries)?;

    if list.languages.is_empty() {
        println!("No dependencies recorded. Building press sources directly with LLVM.");
    } else {
        println!(
            "Installing {} language ecosystem(s) into pressCACHE/ sandbox...",
            list.languages.len()
        );
        for (lang, vec) in &list.languages {
            install_language_sandbox(&root, lang, vec)?;
        }
    }

    // 2. LLVM build.
    let out = build_with_llvm(&root)?;
    println!("Build successful: {}", out.display());
    Ok(())
}

/// Create the pressCACHE layout and per-language sandbox dirs for all
/// available and customizable language flags up front.
fn cmd_init() -> Result<(), String> {
    let root = project_root();
    let sandbox = RhoList::sandbox_dir(&root);
    fs::create_dir_all(&sandbox).map_err(|e| format!("failed to create pressCACHE/: {}", e))?;

    let languages = ecosystem::environment_languages();
    // Also create a sandbox dir for the open/custom language slot, because the
    // standard allows any non-conflicting @lang flag.
    let lang_names: Vec<String> = languages.iter().map(|l| l.key.clone()).collect();
    for lang in &lang_names {
        let lang_sandbox = RhoList::language_sandbox(&root, lang);
        fs::create_dir_all(&lang_sandbox)
            .map_err(|e| format!("failed to create sandbox for {}: {}", lang, e))?;
    }

    // The standard treats @lang as open-ended, so also ensure a reserved
    // `custom` sandbox exists for user-defined languages that do not yet have
    // a built-in key.
    let custom_sandbox = RhoList::language_sandbox(&root, "custom");
    fs::create_dir_all(&custom_sandbox)
        .map_err(|e| format!("failed to create sandbox for custom: {}", e))?;

    println!("pressCACHE/ sandbox layout initialized with {} language dir(s)", lang_names.len() + 1);
    for lang in &lang_names {
        println!("  {} -> {}", lang, RhoList::language_sandbox(&root, lang).display());
    }
    println!("  custom -> {}", custom_sandbox.display());
    Ok(())
}

fn install_language_sandbox(root: &Path, lang: &str, entries: &[RhoEntry]) -> Result<(), String> {
    let def = match ecosystem::resolve_language(lang) {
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

fn build_with_llvm(root: &Path) -> Result<PathBuf, String> {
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
    cg.compile_entry(&source).map_err(|e| format!("codegen error: {}", e))?;

    let ll = root.join("press.ll");
    cg.module().print_to_file(&ll).map_err(|e| format!("failed to write press.ll: {}", e))?;

    let s = root.join("press.s");
    let out = root.join("press");

    // `llc` defaults to the static relocation model, while gcc/clang on both
    // Linux and macOS produce PIE executables by default; linking the two
    // fails with "relocation R_X86_64_32 ... can not be used when making a PIE
    // object". Emit position independent code so the assembly links either way.
    let llc = Command::new("llc")
        .args([
            "-O2",
            "-relocation-model=pic",
            ll.to_str().unwrap(),
            "-o",
            s.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| format!("llc invocation failed (is llc on PATH?): {}", e))?;

    if !llc.success() {
        return Err("LLVM IR -> assembly failed (llc not found)".to_string());
    }

    let gcc = Command::new("gcc")
        .args([s.to_str().unwrap(), "-o", out.to_str().unwrap(), "-O2"])
        .status()
        .map_err(|e| format!("linker invocation failed (is gcc/cc on PATH?): {}", e))?;

    if !gcc.success() {
        return Err("assembly -> executable failed (gcc not found or link failed)".to_string());
    }

    Ok(out)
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

    let _def = ecosystem::resolve_language(&language)?;

    // Map the old "press" keyword to a no-op acknowledgment.
    if language == "press" {
        println!(
            "steal{{}} recorded for {} (press subset acknowledges the dependency)",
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
