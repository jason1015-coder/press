use crate::expr::{BinOp, Expr, LetBinding, Value};

pub fn parse_num(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let mut end = pos;
    let mut neg = false;
    if end < i.len() && i.chars().nth(end) == Some('-') {
        neg = true;
        end += 1;
    }
    while end < i.len() && i.chars().nth(end).is_some_and(|c| c.is_ascii_digit()) {
        end += 1;
    }
    if end == pos {
        return Err("Expected number".to_string());
    }
    let n: f64 = i[pos..end].parse().map_err(|_| "Bad number")?;
    let v = if neg { -n } else { n };
    Ok((Expr::Number(v), end))
}

pub fn parse_str(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    if pos >= i.len() || i.chars().nth(pos) != Some('"') {
        return Err("Expected string".to_string());
    }
    let mut end = pos + 1;
    let mut result = String::new();
    while end < i.len() {
        let c = i.chars().nth(end).ok_or("Short input")?;
        if c == '"' {
            end += 1;
            break;
        }
        if c == '\\' {
            end += 1;
            if end < i.len() {
                let e = i.chars().nth(end).ok_or("Bad esc")?;
                match e {
                    'n' => result.push('\n'),
                    't' => result.push('\t'),
                    '\\' => result.push('\\'),
                    '"' => result.push('\"'),
                    _ => result.push(e),
                }
            }
            end += 1;
        } else {
            result.push(c);
            end += 1;
        }
    }
    Ok((Expr::String(result), end))
}

fn parse_bool(i: &str, pos: usize, exp: &str) -> Result<(Expr, usize), String> {
    if i[pos..].starts_with(exp) {
        Ok((Expr::Boolean(exp == "true"), pos + exp.len()))
    } else {
        Err(format!("Expected '{}'", exp))
    }
}

pub fn parse_value(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    if let Ok(p) = parse_num(i, pos) {
        return Ok(p);
    }
    if let Ok(p) = parse_str(i, pos) {
        return Ok(p);
    }
    if i[pos..].starts_with("true") {
        return parse_bool(i, pos, "true");
    }
    if i[pos..].starts_with("false") {
        return parse_bool(i, pos, "false");
    }
    if i[pos..].starts_with("null") {
        return Ok((Expr::Null, pos + 4));
    }
    // Numeric negation is handled directly by `parse_num` (e.g. "-3"). If we
    // reach here with a leading '-', the operand is not a plain number, so
    // negation of arbitrary expressions is unsupported.
    let mut end = pos;
    while end < i.len()
        && i.chars()
            .nth(end)
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        end += 1;
    }
    if end > pos {
        return Ok((Expr::Variable(i[pos..end].to_string()), end));
    }
    Err(format!("Expected value at {}", pos))
}

pub fn parse_print(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    // parse_print parses `print(expr)`.
    // `print(` is 6 characters; r starts right after the opening paren.
    let r = &i[pos + 6..];
    let mut depth = 1usize;
    let mut p = 0;
    while p < r.len() && depth > 0 {
        match r.chars().nth(p) {
            Some('(') => depth += 1,
            Some(')') => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Some(_) => {}
            None => break,
        }
        p += 1;
    }
    if depth != 0 {
        return Err("Unbalanced ( in print()".to_string());
    }
    let inner = &r[..p];
    let (expr, _) = parse_expr(inner, 0)?;
    let total_end = pos + 6 + p + 1;
    Ok((Expr::Print(Box::new(expr)), total_end))
}

pub fn parse_update(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    // Parse `update name = expr`.
    let after_keyword = if i[pos..].starts_with("update ") {
        pos + 7
    } else {
        pos + 6
    };
    let name_start = skip_ws(i, after_keyword);
    let name_end = name_start
        + i[name_start..]
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(i.len() - name_start);
    if name_end == name_start {
        return Err("Expected variable name after update".to_string());
    }
    let name = i[name_start..name_end].to_string();
    let after_name = skip_ws(i, name_end);
    if !i[after_name..].starts_with('=') {
        return Err("Expected = after update name".to_string());
    }
    let after_eq = skip_ws(i, after_name + 1);
    let (value, value_end) = parse_expr(i, after_eq)?;
    Ok((Expr::Update { name, value: Box::new(value) }, value_end))
}

pub fn parse_block(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = &i[pos..];
    let bs = r.find('{').ok_or("Expected {")?;
    let ce = r[bs..].find('}').ok_or("Expected }")? + bs + 1;
    let inner = &r[bs + 1..ce];
    let mut elems = Vec::new();
    let mut cur = 0;
    let len = inner.len();
    while cur < len {
        let rest = &inner[cur..].trim_start();
        if rest.is_empty() {
            break;
        }
        let (expr, end) = parse_expr(rest, 0)?;
        elems.push(expr);
        cur = end;
        let after = &inner[cur..].trim_start();
        if after.is_empty() {
            break;
        }
        if !after.starts_with(",") && !after.starts_with(";") {
            return Err(format!(
                "Expected , or ; between block expressions, got first='{}'",
                after.chars().next().unwrap_or('\0')
            ));
        }
        cur += 1;
    }
    Ok((Expr::Block(elems), pos + bs + 1 + (ce - bs) + 1))
}

pub fn parse_loop(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("loop ") {
        &i[pos + 5..]
    } else {
        &i[pos + 4..]
    };
    let cond_end = r.find('{').ok_or("Expected {")?;
    let cond_str = r[..cond_end].trim();
    let (cond_expr, _) = if cond_str.starts_with('(') && cond_str.ends_with(')') {
        parse_expr(cond_str, 0)?
    } else {
        parse_value(cond_str, 0)?
    };
    let body_start = cond_end + 1;
    let body_content = &r[body_start..];
    let mut depth = 1usize;
    let mut end = 0usize;
    for (i, c) in body_content.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("Unbalanced braces".to_string());
    }
    let body = &body_content[..end].trim();
    let (body_expr, _) = parse_value(body, 0)?;
    let offset = if i[pos..].starts_with("loop ") { 5 } else { 4 };
    Ok((
        Expr::Loop {
            condition: Box::new(cond_expr),
            body: Box::new(body_expr),
        },
        pos + offset + cond_end + 1 + end + 1,
    ))
}

pub fn parse_if(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("if ") {
        &i[pos + 3..]
    } else {
        &i[pos + 2..]
    };
    let ce = r.find('{').unwrap_or(r.len());
    let c = &r[..ce].trim();
    let (cexpr, _) = if c.starts_with('(') && c.ends_with(')') {
        parse_expr(c, 0)?
    } else {
        parse_value(c, 0)?
    };
    let ac = &r[ce + 1..];
    let mut d = 1usize;
    let mut tp = 0usize;
    while tp < ac.len() && d > 0 {
        match ac.chars().nth(tp) {
            Some('{') => d += 1,
            Some('}') => {
                d -= 1;
                if d == 0 {
                    break;
                }
            }
            Some(_) => {}
            None => break,
        }
        tp += 1;
    }
    let tb = &ac[..tp];
    let (tbody_expr, _) = parse_expr(tb, 0)?;
    let mut ep = 0usize;
    let eb = if ac.len() > tp + 1 && ac[tp + 1..].starts_with("else") {
        let else_start = tp + 1 + 4;
        let es = &ac[else_start..];
        if !es.starts_with('{') {
            return Err("Expected { after else".to_string());
        }
        let mut dp = 1usize;
        ep = 1usize;
        while ep < es.len() && dp > 0 {
            match es.chars().nth(ep) {
                Some('{') => dp += 1,
                Some('}') => {
                    dp -= 1;
                    if dp == 0 {
                        break;
                    }
                }
                Some(_) => {}
                None => break,
            }
            ep += 1;
        }
        let fbody = &es[1..ep];
        let (fbody_expr, _) = parse_expr(fbody, 0)?;
        Some(Box::new(fbody_expr))
    } else {
        None
    };
    let co_base = if i[pos..].starts_with("if ") { 3 } else { 2 } + ce + 1 + tp + 1;
    // `ep + 5` accounts for `else` (4) + `{` + body + `}` of the else branch.
    let co = match eb {
        Some(_) => co_base + ep + 5,
        None => co_base,
    };
    Ok((
        Expr::IfCond(Box::new(cexpr), Box::new(tbody_expr), eb),
        pos + co,
    ))
}

/// Parse `steal{ library @ language ["cmd"] }`.
///
/// Only the inline form is accepted: the `@ language` (and optional
/// `"cmd"`) must appear inside the braces. The `steal{ lib } @ lang`
/// form is no longer valid and is rejected.
pub fn parse_steal(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = &i[pos + 5..];
    if !r.starts_with("{") {
        return Err("Expected steal{".to_string());
    }
    let r = &r[1..];
    let brace_end = r.find('}').ok_or("Expected }")?;

    let inside = r[..brace_end].trim();

    // Reject any text after the closing brace — that would be the old
    // "outside braces" form, which is no longer supported.
    let after_brace = r[brace_end + 1..].trim_start();
    if !after_brace.is_empty() {
        return Err(
            "Expected \"}\" to end steal{} — extra text after braces is not allowed; \"@ language\" must be inside the braces, e.g. steal{ lib @ python }".to_string(),
        );
    }

    let at = inside.find('@');
    let (library, after_at) = match at {
        Some(idx) => (inside[..idx].trim().to_string(), Some(&inside[idx + 1..])),
        None => (inside.to_string(), None),
    };

    if !library
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '/' || c == '.')
    {
        return Err(format!("invalid library name: {}", library));
    }

    let (language, command) = match after_at {
        Some(after_at) if !after_at.is_empty() => {
            let (lang, cmd) = parse_lang_and_command(after_at)?;
            (lang, cmd)
        }
        _ => {
            return Err(
                "expected `@ language` inside `steal{}` — e.g. steal{ lib @ python }".to_string(),
            );
        }
    };

    let total_end = pos + 5 + 1 + brace_end + 1;
    Ok((
        Expr::Steal {
            library,
            language,
            command,
        },
        total_end,
    ))
}

    /// After the first `@` in a foreign call: `language` is mandatory.
    /// In `steal{}` the same syntax is used, but a quoted `"cmd"` is allowed
    /// for languages that do not have a universal package manager.
/// The language is the leading token (no whitespace and no double quote).
/// If a double-quoted string follows (after optional whitespace), it is the
/// custom command. Otherwise there is no custom command.
fn parse_lang_and_command(rest: &str) -> Result<(String, Option<String>), String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Err("Expected language after @".to_string());
    }
    // Language token ends at the first whitespace or double quote.
    let lang_end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    let language = rest[..lang_end].trim().to_string();
    if language.is_empty() {
        return Err("Expected language after @".to_string());
    }
    // After the language token, look for an optional quoted command.
    let after_lang = rest[lang_end..].trim_start();
    let command = if let Some(first) = after_lang.chars().next() {
        if first == '"' {
            let close = after_lang[1..]
                .find('"')
                .ok_or("Expected closing quote for steal command")?
                + 1;
            Some(after_lang[1..close].to_string())
        } else {
            None
        }
    } else {
        None
    };
    Ok((language, command))
}

pub fn parse_let(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("let ") {
        &i[pos + 4..]
    } else {
        &i[pos + 3..]
    };
    let bs = r.find('{').ok_or("Expected {")?;
    let ce = r[bs..].find('}').ok_or("Expected }")? + bs + 1;
    let inner = &r[bs + 1..ce];
    let segments: Vec<&str> = inner.split(';').collect();
    if segments.len() < 2 {
        return Err("Expected bindings and body in let".to_string());
    }
    let body_str = segments.last().unwrap().trim();
    let (body_expr, _) = parse_expr(body_str, 0)?;
    let mut bindings = Vec::new();
    for seg in segments[..segments.len() - 1].iter() {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        for binding_str in seg.split(',') {
            let binding_str = binding_str.trim();
            if binding_str.is_empty() {
                continue;
            }
            if let Some(eq_pos) = binding_str.find('=') {
                let name = binding_str[..eq_pos].trim().to_string();
                let default_str = binding_str[eq_pos + 1..].trim();
                let (default_expr, _) = parse_expr(default_str, 0)?;
                bindings.push(LetBinding {
                    name,
                    default: Some(default_expr),
                });
            } else {
                let name = binding_str.to_string();
                bindings.push(LetBinding {
                    name,
                    default: None,
                });
            }
        }
    }
    Ok((
        Expr::Let {
            bindings,
            body: Box::new(body_expr),
        },
        pos + (if i[pos..].starts_with("let ") { 4 } else { 3 }) + ce,
    ))
}

pub fn parse_expr(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    if i[pos..].starts_with("let")
        && (i.len() == pos + 3
            || i.chars().nth(pos + 3) == Some(' ')
            || i.chars().nth(pos + 3) == Some('{'))
    {
        return parse_let(i, pos);
    }
    if i[pos..].starts_with("if")
        && (i.len() == pos + 2
            || i.chars().nth(pos + 2) == Some(' ')
            || i.chars().nth(pos + 2) == Some('('))
    {
        return parse_if(i, pos);
    }
    if i[pos..].starts_with("loop")
        && (i.len() == pos + 4
            || i.chars().nth(pos + 4) == Some(' ')
            || i.chars().nth(pos + 4) == Some('('))
    {
        return parse_loop(i, pos);
    }
    if i[pos..].starts_with("steal{") {
        return parse_steal(i, pos);
    }
    if i[pos..].starts_with("@")
        && (i.len() == pos + 1
            || i.chars().nth(pos + 1).is_some_and(|c| c.is_whitespace()))
    {
        return Err("unexpected @ language without a preceding call".to_string());
    }
    if i[pos..].starts_with("{") {
        return parse_block(i, pos);
    }
    if i[pos..].starts_with("print(") {
        return parse_print(i, pos);
    }
    if i[pos..].starts_with("update")
        && (i.len() == pos + 6
            || i.chars().nth(pos + 6) == Some(' '))
    {
        return parse_update(i, pos);
    }
    if i[pos..].starts_with("(") {
        let mut depth = 1usize;
        let mut p = 1;
        while p < i.len() && depth > 0 {
            match i.chars().nth(p) {
                Some('(') => depth += 1,
                Some(')') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Some(_) => {}
                None => break,
            }
            p += 1;
        }
        if depth != 0 {
            return Err("Unbalanced (".to_string());
        }
        let (inner, _) = parse_expr(&i[pos + 1..p], 0)?;
        return parse_binop_rhs(i, skip_ws(i, p + 1), inner, 0);
    }
    let (left, end) = parse_primary(i, pos)?;
    return parse_binop_rhs(i, end, left, 0);
}

/// Parse a single operand: a literal/variable, a parenthesized expression, or
/// a function call. Binary operators are handled by `parse_binop_rhs`.
fn parse_primary(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let ws = skip_ws(i, pos);
    if ws < i.len() && i[ws..].starts_with('-') && allows_unary_minus(&i[ws..]) {
        let op_pos = ws;
        let rhs_start = skip_ws(i, op_pos + 1);
        let (operand, operand_end) = parse_primary(i, rhs_start)?;
        return Ok((Expr::Neg(Box::new(operand)), operand_end));
    }
    if i[pos..].starts_with("(") {
        let mut depth = 1usize;
        let mut p = pos + 1;
        while p < i.len() && depth > 0 {
            match i.chars().nth(p) {
                Some('(') => depth += 1,
                Some(')') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Some(_) => {}
                None => break,
            }
            p += 1;
        }
        if depth != 0 {
            return Err("Unbalanced (".to_string());
        }
        let (inner, _) = parse_expr(&i[pos + 1..p], 0)?;
        return Ok((inner, p + 1));
    }
    let (first, end) = parse_value(i, pos)?;
    let after = &i[end..].trim_start();
    if after.is_empty() {
        return Ok((first, end));
    }
    if after.starts_with("(") {
        let (call_expr, call_end) = parse_call_after_target(first, end, i)?;
        let rest = &i[call_end..].trim_start();
        if rest.is_empty() {
            return Ok((call_expr, call_end));
        }
        return parse_at_lang_suffix(call_expr, call_end, i);
    }
    Ok((first, end))
}

/// After a call target and its argument list, enforce the standard
/// `func(args)@lang` shape for external calls. If there is no `@lang`,
/// the form is a plain Press function call. If there is an `@lang`,
/// it becomes a foreign call and the language tag is mandatory.
fn parse_at_lang_suffix(call_expr: Expr, call_end: usize, i: &str) -> Result<(Expr, usize), String> {
    // Allow whitespace between the closing paren and the `@`.
    let rest = &i[call_end..];
    let rest = rest.trim_start();
    if !rest.starts_with('@') {
        return Ok((call_expr, call_end));
    }
    let _at_in_rest = rest.chars().next().unwrap();
    let lang_start = call_end + (i[call_end..].len() - rest.len()) + 1;
    let lang_start = skip_ws(i, lang_start);
    let lang_end = i[lang_start..]
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(i.len());
    let language = i[lang_start..lang_end].trim().to_string();
    if language.is_empty() {
        return Err("expected language name after @ in a foreign call".to_string());
    }
    let total_end = lang_end;
    let expr = match call_expr {
        Expr::FunctionCall(name, args) => Expr::ForeignCall {
            function: name,
            args,
            language,
        },
        _ => {
            return Err("only function calls can be followed by @lang".to_string())
        }
    };
    Ok((expr, total_end))
}

/// Parse `function_name(args...)` after the call target `function_name`.
fn parse_call_after_target(
    first: Expr,
    name_end: usize,
    i: &str,
) -> Result<(Expr, usize), String> {
    let after = &i[name_end..].trim_start();
    if !after.starts_with("(") {
        return Ok((first, name_end));
    }
    let mut depth = 1usize;
    let mut p = 1;
    while p < after.len() && depth > 0 {
        match after.chars().nth(p) {
            Some('(') => depth += 1,
            Some(')') => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Some(_) => {}
            None => break,
        }
        p += 1;
    }
    if depth != 0 {
        return Err("Unbalanced (".to_string());
    }
    let mut args = Vec::new();
    let mut cur = 1;
    let inner = &after[..p];
    let inv_len = inner.len();
    while cur < inv_len {
        let rest = &inner[cur..].trim_start();
        if rest.is_empty() {
            break;
        }
        let base = cur + (inner[cur..].len() - rest.len());
        let (arg, arg_end) = parse_expr(rest, 0)?;
        args.push(arg);
        cur = base + arg_end;
        let tail = &inner[cur..].trim_start();
        if tail.is_empty() {
            break;
        }
        if !tail.starts_with(",") {
            return Err("Expected , between call arguments".to_string());
        }
        cur += 1;
    }
    let total_end = name_end + p + 1;
    let expr = match &first {
        Expr::Variable(name) => Expr::FunctionCall(
            name.clone(),
            args,
        ),
        _ => {
            return Err("call target must be a name".to_string());
        }
    };
    Ok((expr, total_end))
}

/// Parse zero or more binary operators, climbing by precedence so that
/// multiplicative binds tighter than additive, which binds tighter than
/// comparison. Operators of equal precedence associate left.
fn parse_binop_rhs(
    i: &str,
    mut end: usize,
    mut left: Expr,
    min_prec: u8,
) -> Result<(Expr, usize), String> {
    loop {
        let rest = i[end..].trim_start();
        let (op, op_len) = match parse_operator(rest) {
            Some(o) => o,
            None => break,
        };
        let prec = op.precedence();
        if prec < min_prec {
            break;
        }
        let op_pos = end + (i[end..].len() - rest.len());
        let rhs_start = skip_ws(i, op_pos + op_len);
        let (mut right, mut right_end) = parse_primary(i, rhs_start)?;
        loop {
            let rest2 = i[right_end..].trim_start();
            let (op2, op2_len) = match parse_operator(rest2) {
                Some(o) => o,
                None => break,
            };
            let prec2 = op2.precedence();
            if prec2 < prec + 1 {
                break;
            }
            let op2_pos = right_end + (i[right_end..].len() - rest2.len());
            let (r2, r2end) =
                parse_binop_rhs(i, skip_ws(i, op2_pos + op2_len), right, prec2 + 1)?;
            right = r2;
            right_end = r2end;
        }
        left = Expr::BinaryOp {
            op,
            left: Box::new(left),
            right: Box::new(right),
        };
        end = right_end;
    }
    Ok((left, end))
}

/// Parse an optional binary operator at the start of `rest`.
fn skip_ws(i: &str, mut p: usize) -> usize {
    while p < i.len() && i[p..].starts_with(char::is_whitespace) {
        p += 1;
    }
    p
}

fn allows_unary_minus(rest: &str) -> bool {
    // Treat `-` as unary negation when the next token is a value, a
    // parenthesized expression, a block, or another unary construct (if/loop/let/def/steal).
    // We allow whitespace between the `-` and the operand.
    let rest = rest.trim_start();
    if rest.is_empty() || !rest.starts_with('-') {
        return false;
    }
    // After the `-`, skip whitespace to find the operand's first character.
    let operand_start = rest[1..].trim_start();
    if operand_start.is_empty() {
        return false;
    }
    let first = operand_start.chars().next().unwrap();
    matches!(first, '(' | '{' | '-' | '"' | 't' | 'f' | 'n' | 'i' | 'l' | 's' | 'd' | 'e' | 'c' | 'b' | 'a')
        || first.is_ascii_digit()
        || first.is_alphabetic()
}

fn parse_operator(rest: &str) -> Option<(BinOp, usize)> {
    if rest.starts_with("==") {
        return Some((BinOp::Eq, 2));
    }
    if rest.starts_with("!=") {
        return Some((BinOp::Ne, 2));
    }
    if rest.starts_with("<=") {
        return Some((BinOp::Le, 2));
    }
    if rest.starts_with(">=") {
        return Some((BinOp::Ge, 2));
    }
    match rest.chars().next() {
        Some('+') => Some((BinOp::Add, 1)),
        Some('-') => Some((BinOp::Sub, 1)),
        Some('*') => Some((BinOp::Mul, 1)),
        Some('/') => Some((BinOp::Div, 1)),
        Some('<') => Some((BinOp::Lt, 1)),
        Some('>') => Some((BinOp::Gt, 1)),
        _ => None,
    }
}

pub struct Environment {
    pub variables: std::collections::HashMap<String, Value>,
    pub functions: std::collections::HashMap<String, crate::expr::Function>,
}

pub fn parse_def(i: &str, pos: usize, env: &mut Environment) -> Result<(Expr, usize), String> {
    let r = &i[pos + 4..];
    let brace_start = r.find('{').ok_or("Expected {")?;
    let header = &r[..brace_start].trim_start();
    let paren_start = header.find('(').ok_or("Expected def name(params)")?;
    let name = header[..paren_start].trim().to_string();
    let params_str = &header[paren_start + 1..];
    let paren_end = params_str.rfind(')').ok_or("Expected def name(params)")?;
    if paren_end != params_str.len() - 1 {
        return Err("Expected ) at end of param list".to_string());
    }
    let params_inner = &params_str[..paren_end];
    let params = if params_inner.trim().is_empty() {
        Vec::new()
    } else {
        params_inner
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let brace_content = &r[brace_start + 1..];
    let mut depth = 1usize;
    let mut close = 0usize;
    for (idx, c) in brace_content.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("Unbalanced braces".to_string());
    }
    let body_str = &brace_content[..close].trim();
    if body_str.is_empty() {
        return Err("def body must not be empty".to_string());
    }
    let (body, _) = parse_expr(body_str, 0)?;
    let total_end = pos + 4 + brace_start + 1 + close + 1;
    let store = crate::expr::Function {
        name: name.clone(),
        params: params.clone(),
        body: Box::new(body.clone()),
    };
    env.functions.insert(name.clone(), store);
    Ok((Expr::FunctionDef(name, params, Box::new(body)), total_end))
}
