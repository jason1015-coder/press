mod ecosystem;
mod pybridge;

use ecosystem::{LanguageDef, RhoEntry, RhoList};
use rayon::prelude::*;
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

/// Very small extraction of `steal( ... )` forms from text.
/// Only the inline form `steal( lib @ lang ["cmd"] )` is accepted.
/// A `@ language` after the closing paren is rejected.
fn extract_steal_entries(text: &str) -> Result<Vec<RhoEntry>, String> {
    let mut out = Vec::new();
    // Only real statements count: comment lines that mention `steal(...)` in
    // prose must not be mistaken for dependencies.
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("steal(") {
            continue;
        }
        let after_open = &line["steal(".len()..];
        let paren_end = match after_open.find(')') {
            Some(i) => i,
            None => return Err("Expected `)` to end steal()".to_string()),
        };
        let paren_content = after_open[..paren_end].trim();
        let after_paren_text = after_open[paren_end + 1..].trim();
        if !after_paren_text.is_empty() {
            return Err(
                "Expected `)` to end steal() — extra text after parens is not allowed; `@ language` must be inside the parens, e.g. steal( lib @ python )".to_string(),
            );
        }
        out.push(parse_steal_inner(paren_content)?);
    }
    Ok(out)
}

/// Parse the interior of a `steal()` that uses the inline form:
/// `steal( lib @ lang ["cmd"] )`.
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
            return Err("steal() missing `@ language` — e.g. steal( lib @ python )".to_string());
        }
    };
    if lib.is_empty() || lang.is_empty() {
        return Err("steal() missing library or language".to_string());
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
        return Err("steal() missing language".to_string());
    }
    let lang_end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    let lang = rest[..lang_end].trim().to_string();
    if lang.is_empty() {
        return Err("steal() missing language".to_string());
    }
    let after_lang = rest[lang_end..].trim_start();
    let command = if let Some(first) = after_lang.chars().next() {
        if first == '"' {
            let close = after_lang[1..]
                .find('"')
                .ok_or("unclosed quote in steal()")?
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

    let uses_python = entries.iter().any(|e| e.language.starts_with("python"));
    let out = build_with_llvm(&root, uses_python)?;
    println!("Build successful: {}", out.display());
    Ok(())
}

/// Create the pressCACHE layout and per-language sandbox dirs for all
/// available and customizable language flags up front.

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

fn build_with_llvm(root: &Path, uses_python: bool) -> Result<PathBuf, String> {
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

    let s = root.join("press.s");
    let out = root.join("press");

    // The C runtime that backs `func(args)@lang`. The Python bridge script is
    // compiled into it; when this host can link libpython, `@python` calls run
    // in-process through the CPython C API instead of starting an interpreter.
    let python = if uses_python {
        pybridge::detect_python_embed()
    } else {
        None
    };
    match &python {
        Some(found) => println!("  linking @python calls against {}", found.summary),
        None if uses_python => println!(
            "  no embeddable libpython found; @python will start an external interpreter at run time"
        ),
        None => {}
    }
    let runtime = pybridge::write_runtime(root, python.as_ref())?;

    // `llc` defaults to the static relocation model, while gcc/clang on both
    // Linux and macOS produce PIE executables by default; linking the two
    // fails with "relocation R_X86_64_32 ... can not be used when making a PIE
    // object". Emit position independent code so the assembly links either way.
    let llc = Command::new("llc")
        .args([
            "-O2",
            "-relocation-model=static",
            ll.to_str().unwrap(),
            "-o",
            s.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| format!("llc invocation failed (is llc on PATH?): {}", e))?;

    if !llc.success() {
        return Err("LLVM IR -> assembly failed (llc not found)".to_string());
    }

    // Some distros build gcc with PIE enabled by default; `-no-pie` keeps the
    // link working on both PIE-default and non-PIE-default toolchains.
    let link = |embed: Option<&pybridge::PythonBuild>| -> Result<(), String> {
        let mut command = Command::new("gcc");
        command.args([
            s.to_str().unwrap(),
            runtime.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-O2",
            "-no-pie",
            "-lm",
        ]);
        if let Some(found) = embed {
            command.arg("-DPRESS_EMBED_PYTHON");
            command.arg(format!("-I{}", found.include_dir.display()));
            command.args(&found.link_args);
        }
        let linked = command
            .output()
            .map_err(|e| format!("linker invocation failed (is gcc/cc on PATH?): {}", e))?;
        if linked.status.success() {
            return Ok(());
        }
        Err(String::from_utf8_lossy(&linked.stderr).trim().to_string())
    };

    // If libpython cannot be linked, the same runtime still works by starting
    // an external interpreter, so a failed embed is not a failed build.
    if let Some(found) = &python {
        if let Err(error) = link(Some(found)) {
            println!("  linking libpython failed; falling back to an external interpreter");
            println!("  {}", error.lines().next().unwrap_or(error.as_str()));
            link(None).map_err(|fallback| {
                format!(
                    "assembly -> executable failed (gcc not found or link failed): {}",
                    fallback
                )
            })?;
        }
    } else {
        link(None).map_err(|error| {
            format!(
                "assembly -> executable failed (gcc not found or link failed): {}",
                error
            )
        })?;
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
