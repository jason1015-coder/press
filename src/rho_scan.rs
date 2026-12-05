//! AST-based scanner for `steal()` forms in press sources.
//!
//! Shared by the `rho` binary and by tests so that dependency discovery and
//! codegen use the same parser. The old line-based scanner in `rho` accepted
//! only `steal(...)` at the start of a line and could not see nested forms.

use crate::ecosystem::RhoEntry;
use crate::expr::Expr;

/// Parse every statement in `text` with the real press parser and collect the
/// `Expr::Steal` nodes in the resulting AST. Statements are grouped by paren
/// balance, so a `steal()` split across lines is seen as one expression, and
/// comments are skipped before parsing.
pub fn collect_steals_from_text(text: &str) -> Result<Vec<RhoEntry>, String> {
    let mut out = Vec::new();
    for expr in parse_statements(text)? {
        collect_steals(&expr, &mut out);
    }
    Ok(out)
}

/// Whether a real foreign-call AST node targets the built-in UI backend.
/// This deliberately uses the parser rather than searching source text.
pub fn source_uses_press_ui(text: &str) -> Result<bool, String> {
    Ok(parse_statements(text)?.iter().any(expr_uses_press_ui))
}

fn parse_statements(text: &str) -> Result<Vec<Expr>, String> {
    let mut expressions = Vec::new();
    for source in crate::parser::logical_lines(text) {
        let mut env = crate::parser::Environment {
            variables: std::collections::HashMap::new(),
            functions: std::collections::HashMap::new(),
        };
        let (expr, _) = if source.starts_with("def ") {
            crate::parser::parse_def(&source, 0, &mut env)
        } else {
            crate::parser::parse_expr(&source, 0)
        }
        .map_err(|e| format!("parse error: {}", e))?;
        expressions.push(expr);
    }
    Ok(expressions)
}

fn expr_uses_press_ui(expr: &Expr) -> bool {
    match expr {
        Expr::ForeignCall { language, args, .. } => {
            crate::abi::is_press_ui(language) || args.iter().any(expr_uses_press_ui)
        }
        Expr::FunctionDef(_, _, body) => expr_uses_press_ui(body),
        Expr::Let { bindings, body } => {
            bindings.iter().any(|binding| {
                binding.default.as_ref().is_some_and(expr_uses_press_ui)
            }) || expr_uses_press_ui(body)
        }
        Expr::IfCond(condition, then_branch, else_branch) => {
            expr_uses_press_ui(condition)
                || expr_uses_press_ui(then_branch)
                || else_branch.as_deref().is_some_and(expr_uses_press_ui)
        }
        Expr::Loop { condition, body } => {
            expr_uses_press_ui(condition) || expr_uses_press_ui(body)
        }
        Expr::Try { body, handler } => expr_uses_press_ui(body) || expr_uses_press_ui(handler),
        Expr::Block(items) => items.iter().any(expr_uses_press_ui),
        Expr::FunctionCall(_, args) => args.iter().any(expr_uses_press_ui),
        Expr::Neg(inner) | Expr::Return(inner) => expr_uses_press_ui(inner),
        Expr::BinaryOp { left, right, .. } => {
            expr_uses_press_ui(left) || expr_uses_press_ui(right)
        }
        Expr::Update { value, .. } => expr_uses_press_ui(value),
        Expr::Import { functions, .. } => functions.values().any(|f| expr_uses_press_ui(&f.body)),
        Expr::Steal { .. }
        | Expr::Use { .. }
        | Expr::Number(_)
        | Expr::String(_)
        | Expr::Boolean(_)
        | Expr::Null
        | Expr::Variable(_) => false,
    }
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
        Expr::Neg(e) | Expr::Return(e) => collect_steals(e, out),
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
