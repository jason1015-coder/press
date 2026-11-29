use serde::{Deserialize, Serialize};
use std::path::Path;

/// A language known to the press ecosystem.
///
/// Every language is treated equally: it has an optional package manager,
/// an install command that can be run inside the project sandbox, and an
/// optional per-entry custom command override that `steal{ lib @ lang "cmd" }`
/// can provide.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageDef {
    pub key: String,
    pub name: String,

    /// Optional package manager label (pip, npm, cargo, go, ...).
    pub manager: Option<String>,

    /// Command to run to install *one* dependency into the sandbox for this
    /// language. `{lib}` is replaced with the library name. This is used for
    /// auto-managed ecosystems (pip install, npm install, cargo add, ...).
    pub install_command_template: Option<String>,

    /// Whether the language toolchain is required to exist on the host at all.
    /// If `Some`, `rho build` will refuse when the tool is missing.
    pub tool_check: Option<String>,
}

impl LanguageDef {
    pub fn by_key<'a>(languages: &'a [LanguageDef], key: &'a str) -> Option<&'a LanguageDef> {
        languages.iter().find(|l| l.key == key)
    }

    /// Command to install one library into a sandbox directory for this
    /// language. `{lib}` and `{sandbox}` are substituted.
    pub fn install_command(&self, lib: &str, sandbox: &Path) -> Option<String> {
        let tmpl = self.install_command_template.as_ref()?;
        let sandbox = sandbox.display().to_string();
        Some(tmpl.replace("{lib}", lib).replace("{sandbox}", &sandbox))
    }
}

/// All known language ecosystems.
pub fn environment_languages() -> Vec<LanguageDef> {
    vec![
        language_python(),
        language_python_binary(),
        language_python_wheel(),
        language_javascript(),
        language_typescript(),
        language_rust(),
        language_go(),
        language_c(),
        language_cpp(),
        language_swift(),
        language_php(),
        language_java(),
        language_scala(),
        language_kotlin(),
        language_fsharp(),
        language_f(),
        language_csharp(),
        language_custom(),
    ]
}

fn language_python() -> LanguageDef {
    LanguageDef {
        key: "python".into(),
        name: "Python".into(),
        manager: Some("pip".into()),
        install_command_template: Some("pip3 install --target {sandbox}/python {lib}".into()),
        tool_check: Some("python3 -m pip --version".into()),
    }
}

fn language_python_binary() -> LanguageDef {
    LanguageDef {
        key: "python-binary".into(),
        name: "Python (binary wheel)".into(),
        manager: Some("pip".into()),
        install_command_template: Some(
            "pip3 install --target {sandbox}/python --only-binary :all: {lib}".into(),
        ),
        tool_check: Some("python3 -m pip --version".into()),
    }
}

fn language_python_wheel() -> LanguageDef {
    LanguageDef {
        key: "python-wheel".into(),
        name: "Python (wheel)".into(),
        manager: Some("pip".into()),
        install_command_template: Some(
            "pip3 install --target {sandbox}/python --only-binary pygame {lib}".into(),
        ),
        tool_check: Some("python3 -m pip --version".into()),
    }
}

fn language_javascript() -> LanguageDef {
    LanguageDef {
        key: "javascript".into(),
        name: "JavaScript".into(),
        manager: Some("npm".into()),
        install_command_template: Some("npm install --prefix {sandbox}/javascript {lib}".into()),
        tool_check: Some("npm --version".into()),
    }
}

fn language_typescript() -> LanguageDef {
    LanguageDef {
        key: "typescript".into(),
        name: "TypeScript".into(),
        manager: Some("npm".into()),
        install_command_template: Some(
            "npm install --prefix {sandbox}/typescript --save-dev {lib}".into(),
        ),
        tool_check: Some("npm --version".into()),
    }
}

fn language_rust() -> LanguageDef {
    LanguageDef {
        key: "rust".into(),
        name: "Rust".into(),
        manager: Some("cargo".into()),
        install_command_template: Some("cargo add {lib}".into()),
        tool_check: Some("cargo --version".into()),
    }
}

fn language_go() -> LanguageDef {
    LanguageDef {
        key: "go".into(),
        name: "Go".into(),
        manager: Some("go".into()),
        install_command_template: Some("go get {lib}".into()),
        tool_check: Some("go version".into()),
    }
}

fn language_c() -> LanguageDef {
    LanguageDef {
        key: "c".into(),
        name: "C".into(),
        manager: None,
        // C/C++ have no package-manager form here; custom commands cover e.g.
        // `steal{ lib @ c "git clone ..." }`.
        install_command_template: None,
        tool_check: Some("which cc || which clang".into()),
    }
}

fn language_cpp() -> LanguageDef {
    LanguageDef {
        key: "cpp".into(),
        name: "C++".into(),
        manager: None,
        install_command_template: None,
        tool_check: Some("which g++ || which clang++".into()),
    }
}

fn language_swift() -> LanguageDef {
    LanguageDef {
        key: "swift".into(),
        name: "Swift".into(),
        manager: Some("swift".into()),
        install_command_template: None,
        tool_check: Some("which swift".into()),
    }
}

fn language_php() -> LanguageDef {
    LanguageDef {
        key: "php".into(),
        name: "PHP".into(),
        manager: Some("composer".into()),
        install_command_template: None,
        tool_check: Some("which composer".into()),
    }
}

fn language_java() -> LanguageDef {
    LanguageDef {
        key: "java".into(),
        name: "Java".into(),
        manager: Some("jvm".into()),
        install_command_template: None,
        tool_check: Some("which javac".into()),
    }
}

fn language_scala() -> LanguageDef {
    LanguageDef {
        key: "scala".into(),
        name: "Scala".into(),
        manager: Some("sbt".into()),
        install_command_template: None,
        tool_check: Some("which sbt".into()),
    }
}

fn language_kotlin() -> LanguageDef {
    LanguageDef {
        key: "kotlin".into(),
        name: "Kotlin".into(),
        manager: Some("kotlin".into()),
        install_command_template: None,
        tool_check: Some("which kotlinc".into()),
    }
}

fn language_fsharp() -> LanguageDef {
    LanguageDef {
        key: "fsharp".into(),
        name: "F#".into(),
        manager: Some("dotnet".into()),
        install_command_template: None,
        tool_check: Some("which dotnet".into()),
    }
}

fn language_f() -> LanguageDef {
    LanguageDef {
        key: "f".into(),
        name: "F".into(),
        manager: None,
        install_command_template: None,
        tool_check: Some("which fsharp".into()),
    }
}

fn language_csharp() -> LanguageDef {
    LanguageDef {
        key: "csharp".into(),
        name: "C#".into(),
        manager: Some("dotnet".into()),
        install_command_template: None,
        tool_check: Some("which dotnet".into()),
    }
}

/// A catch-all language for anything not in the built-in list. It has no
/// built-in install template, so any dependency on it must supply a custom
/// command via `steal{ lib @ custom "cmd" }`.
fn language_custom() -> LanguageDef {
    LanguageDef {
        key: "custom".into(),
        name: "Custom".into(),
        manager: None,
        install_command_template: None,
        tool_check: None,
    }
}

pub fn resolve_language(key: &str) -> Result<LanguageDef, String> {
    // The @lang model is open-ended. Any non-empty language key is allowed as
    // long as it does not conflict with an existing built-in key that has a
    // distinct install/runtime meaning. User-defined custom flags share the same
    // kind as built-in flags; the only restriction is the conflict rule.
    let languages = environment_languages();
    if LanguageDef::by_key(&languages, key).is_some() {
        return Ok(LanguageDef::by_key(&languages, key).unwrap().clone());
    }
    // An unrecognized key is treated as a user-defined custom language flag.
    // It is allowed as long as it does not collide with a reserved built-in key.
    if key.is_empty() {
        return Err("language name must not be empty".to_string());
    }
    if key.contains(char::is_whitespace) {
        return Err("language name must not contain whitespace".to_string());
    }
    if key.contains('"') {
        return Err("language name must not contain double quotes".to_string());
    }
    // Treat unknown keys as customizable ecosystem slots. They get the same
    // general shape as the catch-all 'custom' slot, but their key is preserved
    // so the standard can route installs and calls by that exact @lang value.
    Ok(LanguageDef {
        key: key.to_string(),
        name: key.to_string(),
        manager: None,
        install_command_template: None,
        tool_check: None,
    })
}

/// An entry recorded in `rho.list` for one dependency.
/// The language field is the @lang flag. It can be any non-conflicting
/// language name, including user-defined custom language flags.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RhoEntry {
    pub language: String,
    pub library: String,
    /// Optional custom command supplied by the user in the `steal{}` form.
    /// This is part of the standard for languages that do not have a
    /// universal package manager.
    pub command: Option<String>,
}

/// A project view written into `rho.list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RhoList {
    pub languages: std::collections::BTreeMap<String, Vec<RhoEntry>>,
}

impl RhoList {
    pub fn new() -> Self {
        RhoList {
            languages: std::collections::BTreeMap::new(),
        }
    }

    pub fn add(&mut self, language: String, library: String, command: Option<String>) {
        self.languages
            .entry(language.clone())
            .or_default()
            .push(RhoEntry {
                language,
                library,
                command,
            });
    }

    pub fn sandbox_dir(project_root: &Path) -> std::path::PathBuf {
        project_root.join("pressCACHE")
    }

    /// Per-language sandbox directory for this project.
    pub fn language_sandbox(project_root: &Path, language: &str) -> std::path::PathBuf {
        Self::sandbox_dir(project_root).join(language)
    }
}
