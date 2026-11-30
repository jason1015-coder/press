//! AST-based scanner for `steal()` forms in press sources.
//!
//! Shared by the `rho` binary and by tests so that dependency discovery and
//! codegen use the same parser. The old line-based scanner in `rho` accepted
//! only `steal(...)` at the start of a line and could not see nested forms.

use crate::ecosystem::RhoEntry;
use crate::expr::Expr;

/// Parenthesis balance of one source line, ignoring parentheses inside string
/// literals. Used only to group physical lines into one parseable statement.
fn paren_delta(line: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for c in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Parse every statement in `text` with the real press parser and collect the
/// `Expr::Steal` nodes in the resulting AST. Statements are grouped by paren
/// balance, so a `steal()` split across lines is seen as one expression, and
/// comments are skipped before parsing.
pub fn collect_steals_from_text(text: &str) -> Result<Vec<RhoEntry>, String> {
    let mut out = Vec::new();
    let mut stmt = String::new();
    let mut depth = 0i32;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !stmt.is_empty() {
            stmt.push('\n');
        }
        stmt.push_str(line);
        depth += paren_delta(line);
        if depth < 0 {
            return Err("unbalanced ) in source".to_string());
        }
        if depth > 0 {
            continue;
        }

        let source = stmt.trim();
        let mut env = crate::parser::Environment {
            variables: std::collections::HashMap::new(),
            functions: std::collections::HashMap::new(),
        };
        let (expr, _) = if source.starts_with("def ") {
            crate::parser::parse_def(source, 0, &mut env)
        } else {
            crate::parser::parse_expr(source, 0)
        }
        .map_err(|e| format!("parse error: {}", e))?;
        collect_steals(&expr, &mut out);
        stmt.clear();
    }

    if depth != 0 {
        return Err("unbalanced ( at end of source".to_string());
    }
    Ok(out)
}

/// Walk the parsed AST and collect every `Steal` node, including ones nested
/// inside `def` bodies, `let` bodies, blocks and branches.
fn collect_steals(expr: &Expr, out: &mut Vec<RhoEntry>) {
    match expr {
        Expr::Steal {
            library,
            language,
            command,
            ..
        } => out.push(RhoEntry {
            language: language.clone(),
            library: library.clone(),
            command: command.clone(),
        }),
        Expr::Use { library, language } => out.push(RhoEntry {
            language: language.clone(),
            library: library.clone(),
            command: None,
        }),
        Expr::FunctionDef(_, _, body) => collect_steals(body, out),
        Expr::Let { bindings, body } => {
            for b in bindings {
                if let Some(v) = &b.default {
                    collect_steals(v, out);
                }
            }
            collect_steals(body, out);
        }
        Expr::IfCond(c, t, e) => {
            collect_steals(c, out);
            collect_steals(t, out);
            if let Some(e) = e {
                collect_steals(e, out);
            }
        }
        Expr::Loop { condition, body } => {
            collect_steals(condition, out);
            collect_steals(body, out);
        }
        Expr::Try { body, handler } => {
            collect_steals(body, out);
            collect_steals(handler, out);
        }
        Expr::Block(items) => {
            for it in items {
                collect_steals(it, out);
            }
        }
        Expr::FunctionCall(_, args) | Expr::ForeignCall { args, .. } => {
            for a in args {
                collect_steals(a, out);
            }
        }
        Expr::Print(e) | Expr::Neg(e) | Expr::Return(e) => collect_steals(e, out),
        Expr::BinaryOp { left, right, .. } => {
            collect_steals(left, out);
            collect_steals(right, out);
        }
        Expr::Update { value, .. } => collect_steals(value, out),
        Expr::Import { functions, .. } => {
            for f in functions.values() {
                collect_steals(&f.body, out);
            }
        }
        Expr::Number(_) | Expr::String(_) | Expr::Boolean(_) | Expr::Null | Expr::Variable(_) => {}
    }
}
