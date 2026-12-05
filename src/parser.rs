use crate::expr::{BinOp, Expr, LetBinding, Value};
use std::collections::HashMap;

/// Split source into complete logical expressions. Most press expressions fit
/// on one line, while definitions and UI views may span several lines. Parentheses
/// inside strings and comments do not affect the balance.
pub fn logical_lines(source: &str) -> Vec<String> {
    let mut logical = Vec::new();
    let mut pending: Option<String> = None;
    let mut depth = 0i32;

    for raw_line in source.lines() {
        let line = raw_line.trim();
        if let Some(current) = pending.as_mut() {
            current.push('\n');
            current.push_str(line);
            depth += paren_delta(line);
            if depth <= 0 {
                logical.push(pending.take().expect("pending definition exists"));
                depth = 0;
            }
            continue;
        }

        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_depth = paren_delta(line);
        if line_depth > 0 {
            pending = Some(line.to_string());
            depth = line_depth;
        } else {
            logical.push(line.to_string());
        }
    }

    if let Some(remaining) = pending {
        logical.push(remaining);
    }
    logical
}

/// Parentheses opened minus closed on one line, ignoring quoted text and
/// comments. This is deliberately lexical rather than a full parser because it
/// only decides where a logical expression ends.
fn paren_delta(line: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for byte in line.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'#' => break,
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
    }
    depth
}

pub fn parse_num(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let bytes = i.as_bytes();
    let mut end = pos;
    if bytes.get(end) == Some(&b'-') {
        end += 1;
    }
    let mut digits = 0usize;
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
        digits += 1;
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return Err("Expected number".to_string());
    }
    // Scientific notation: 6.674e-11, 1e308, 2E+3.
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let exp_start = end;
        end += 1;
        if matches!(bytes.get(end), Some(b'+' | b'-')) {
            end += 1;
        }
        let exp_digits_start = end;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        if end == exp_digits_start {
            // `e` did not start an exponent after all (e.g. an identifier).
            end = exp_start;
        }
    }
    let n: f64 = i[pos..end].parse().map_err(|_| "Bad number")?;
    Ok((Expr::Number(n), end))
}

pub fn parse_str(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let bytes = i.as_bytes();
    if pos >= bytes.len() || bytes[pos] != b'"' {
        return Err("Expected string".to_string());
    }
    let mut cursor = pos + 1;
    let mut result = String::new();
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'"' => return Ok((Expr::String(result), cursor + 1)),
            b'\\' => {
                cursor += 1;
                let Some(escaped) = i[cursor..].chars().next() else {
                    return Err("Bad escape in string".to_string());
                };
                match escaped {
                    'n' => result.push('\n'),
                    't' => result.push('\t'),
                    '\\' => result.push('\\'),
                    '"' => result.push('\"'),
                    _ => result.push(escaped),
                }
                cursor += escaped.len_utf8();
            }
            _ => {
                // `cursor` is a byte offset, so advance by the encoded width.
                // Advancing by one byte here used to split UTF-8 characters.
                let character = i[cursor..]
                    .chars()
                    .next()
                    .ok_or("Bad UTF-8 in string")?;
                result.push(character);
                cursor += character.len_utf8();
            }
        }
    }
    Err("Unterminated string".to_string())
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
    // Names may be dotted (`pygame.draw.rect`); the whole spelling is kept and
    // resolved by the codegen backend, which treats a bound head as a receiver.
    let mut end = pos;
    while end < i.len() {
        let c = match i[end..].chars().next() {
            Some(c) => c,
            None => break,
        };
        if c.is_alphanumeric() || c == '_' {
            end += c.len_utf8();
            continue;
        }
        if c == '.'
            && i[end + 1..]
                .chars()
                .next()
                .is_some_and(|n| n.is_alphanumeric() || n == '_')
        {
            end += 1;
            continue;
        }
        break;
    }
    if end > pos {
        return Ok((Expr::Variable(i[pos..end].to_string()), end));
    }
    Err(format!("Expected value at {}", pos))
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
    Ok((
        Expr::Update {
            name,
            value: Box::new(value),
        },
        value_end,
    ))
}

pub fn parse_block(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = &i[pos..];
    let bs = r.find('(').ok_or("Expected (")?;
    // Find the matching ')' by tracking paren depth
    let after_open = &r[bs + 1..];
    let mut depth = 1usize;
    let mut close = 0usize;
    for (idx, c) in after_open.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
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
        return Err("Unbalanced ( in block".to_string());
    }
    let inner = &after_open[..close];
    let mut elems = Vec::new();
    let mut cur = 0;
    let len = inner.len();
    while cur < len {
        let rest = &inner[cur..].trim_start();
        if rest.is_empty() {
            break;
        }
        // `parse_expr` reports offsets relative to `rest`, so shift them back
        // into `inner` before advancing.
        let base = cur + (inner[cur..].len() - rest.len());
        let (expr, end) = parse_expr(rest, 0)?;
        elems.push(expr);
        cur = base + end;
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
    let total_end = pos + bs + 1 + close + 1;
    // `(x)` is just a grouped expression; only real sequences become blocks.
    if elems.len() == 1 {
        return Ok((elems.pop().unwrap(), total_end));
    }
    Ok((Expr::Block(elems), total_end))
}

pub fn parse_loop(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("loop ") {
        &i[pos + 5..]
    } else {
        &i[pos + 4..]
    };
    // The condition is in parens: loop(cond)(body)
    // Find the first '(' which starts the condition
    let cond_start = r.find('(').ok_or("Expected ( after loop")?;
    let after_cond_open = &r[cond_start + 1..];
    // Find matching ')' for the condition
    let mut depth = 1usize;
    let mut cond_close = 0usize;
    for (idx, c) in after_cond_open.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    cond_close = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("Unbalanced ( in loop condition".to_string());
    }
    let cond_str = after_cond_open[..cond_close].trim();
    // Conditions are full expressions: calls (`alive()`), comparisons, blocks.
    let (cond_expr, _) = parse_expr(cond_str, 0)?;
    // The body starts after the condition's closing ')'
    let body_start_in_r = cond_start + 1 + cond_close + 1;
    let body_content = &r[body_start_in_r..];
    // Skip whitespace to find the body's opening '('
    let body_trimmed = body_content.trim_start();
    let ws_len = body_content.len() - body_trimmed.len();
    if !body_trimmed.starts_with('(') {
        return Err("Expected ( for loop body".to_string());
    }
    let body_after_open = &body_trimmed[1..];
    let mut bdepth = 1usize;
    let mut bend = 0usize;
    for (idx, c) in body_after_open.char_indices() {
        match c {
            '(' => bdepth += 1,
            ')' => {
                bdepth -= 1;
                if bdepth == 0 {
                    bend = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    if bdepth != 0 {
        return Err("Unbalanced ( in loop body".to_string());
    }
    let body = body_after_open[..bend].trim();
    // The body is a full expression: a call, a block, if/else, or a nested loop.
    let (body_expr, _) = parse_expr(body, 0)?;
    let offset = if i[pos..].starts_with("loop ") { 5 } else { 4 };
    let total = offset + body_start_in_r + ws_len + 1 + bend + 1;
    Ok((
        Expr::Loop {
            condition: Box::new(cond_expr),
            body: Box::new(body_expr),
        },
        pos + total,
    ))
}

/// Parse one parenthesized expression group: `( expr )`. Returns the inner
/// expression and the number of bytes consumed including the closing paren.
fn parse_paren_group(s: &str) -> Result<(Expr, usize), String> {
    if !s.starts_with('(') {
        return Err("Expected (".to_string());
    }
    let mut depth = 1usize;
    let mut close = 0usize;
    for (idx, c) in s.char_indices().skip(1) {
        match c {
            '(' => depth += 1,
            ')' => {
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
        return Err("Unbalanced ( in group".to_string());
    }
    let inner = s[1..close].trim();
    let (expr, _) = parse_expr(inner, 0)?;
    Ok((expr, close + 1))
}

/// Parse `try(body)(handler)`. The handler is evaluated only when the body
/// produces an error value, with `err` bound to the message.
pub fn parse_try(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let (r, keyword_len) = if i[pos..].starts_with("try ") {
        (&i[pos + 4..], 4)
    } else {
        (&i[pos + 3..], 3)
    };
    let trimmed = r.trim_start();
    let ws = r.len() - trimmed.len();
    let (body, consumed) = parse_paren_group(trimmed)?;
    let rest = &trimmed[consumed..];
    let handler_trimmed = rest.trim_start();
    let ws2 = rest.len() - handler_trimmed.len();
    let (handler, consumed2) = parse_paren_group(handler_trimmed)?;
    Ok((
        Expr::Try {
            body: Box::new(body),
            handler: Box::new(handler),
        },
        pos + keyword_len + ws + consumed + ws2 + consumed2,
    ))
}

pub fn parse_if(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("if ") {
        &i[pos + 3..]
    } else {
        &i[pos + 2..]
    };
    let keyword_len = if i[pos..].starts_with("if ") { 3 } else { 2 };
    // Condition is in parens: if(cond)(then) else (else)
    let cond_open = r.find('(').ok_or("Expected ( after if")?;
    let after_cond_open = &r[cond_open + 1..];
    let mut d = 1usize;
    let mut cond_close = 0usize;
    for (idx, c) in after_cond_open.char_indices() {
        match c {
            '(' => d += 1,
            ')' => {
                d -= 1;
                if d == 0 {
                    cond_close = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    if d != 0 {
        return Err("Unbalanced ( in if condition".to_string());
    }
    let c = after_cond_open[..cond_close].trim();
    // Conditions are full expressions: `if(a < b)`, `if(alive())`, `if((x, y))`.
    let (cexpr, _) = parse_expr(c, 0)?;
    // Track absolute position in `r` after the condition's ')'
    let mut rpos = cond_open + 1 + cond_close + 1;
    // Skip whitespace to find the then-branch's '('
    while rpos < r.len() && r[rpos..].starts_with(char::is_whitespace) {
        rpos += 1;
    }
    if rpos >= r.len() || !r[rpos..].starts_with('(') {
        return Err("Expected ( for then branch".to_string());
    }
    rpos += 1; // skip '('
    let then_content = &r[rpos..];
    let mut td = 1usize;
    let mut then_close = 0usize;
    for (idx, c) in then_content.char_indices() {
        match c {
            '(' => td += 1,
            ')' => {
                td -= 1;
                if td == 0 {
                    then_close = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    if td != 0 {
        return Err("Unbalanced ( in then branch".to_string());
    }
    let tb = then_content[..then_close].trim();
    let (tbody_expr, _) = parse_expr(tb, 0)?;
    rpos += then_close + 1; // skip past ')'
    // Skip whitespace to check for else
    while rpos < r.len() && r[rpos..].starts_with(char::is_whitespace) {
        rpos += 1;
    }
    let eb = if r[rpos..].starts_with("else") {
        rpos += 4; // skip 'else'
        // Skip whitespace to find '('
        while rpos < r.len() && r[rpos..].starts_with(char::is_whitespace) {
            rpos += 1;
        }
        if rpos >= r.len() || !r[rpos..].starts_with('(') {
            return Err("Expected ( after else".to_string());
        }
        rpos += 1; // skip '('
        let else_content = &r[rpos..];
        let mut ed = 1usize;
        let mut else_close = 0usize;
        for (idx, c) in else_content.char_indices() {
            match c {
                '(' => ed += 1,
                ')' => {
                    ed -= 1;
                    if ed == 0 {
                        else_close = idx;
                        break;
                    }
                }
                _ => {}
            }
        }
        if ed != 0 {
            return Err("Unbalanced ( in else branch".to_string());
        }
        let fbody = else_content[..else_close].trim();
        let (fbody_expr, _) = parse_expr(fbody, 0)?;
        rpos += else_close + 1; // skip past ')'
        Some(Box::new(fbody_expr))
    } else {
        None
    };
    Ok((
        Expr::IfCond(Box::new(cexpr), Box::new(tbody_expr), eb),
        pos + keyword_len + rpos,
    ))
}

/// Parse `steal( library @ language [as alias] ["cmd"] )`.
///
/// Only the inline form is accepted: the `@ language` (plus an optional
/// `as alias` and an optional `"cmd"`) must appear inside the parens.
/// The `steal( lib ) @ lang` form is no longer valid and is rejected.
pub fn parse_steal(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = &i[pos + 5..];
    if !r.starts_with("(") {
        return Err("Expected steal(".to_string());
    }
    let r = &r[1..];
    let paren_end = r.find(')').ok_or("Expected )")?;

    let inside = r[..paren_end].trim();

    // Reject any text after the closing paren — that would be the old
    // "outside parens" form, which is no longer supported.
    let after_paren = r[paren_end + 1..].trim_start();
    if !after_paren.is_empty() {
        return Err(
            "Expected \")\" to end steal() — extra text after parens is not allowed; \"@ language\" must be inside the parens, e.g. steal( lib @ python )".to_string(),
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

    let (language, alias, command) = match after_at {
        Some(after_at) if !after_at.is_empty() => parse_lang_alias_and_command(after_at)?,
        _ => {
            return Err(
                "expected `@ language` inside `steal()` — e.g. steal( lib @ python )".to_string(),
            );
        }
    };

    let total_end = pos + 5 + 1 + paren_end + 1;
    Ok((
        Expr::Steal {
            library,
            language,
            command,
            alias,
        },
        total_end,
    ))
}

/// Parse `use( library @ language )` — pull a stolen library's members into
/// scope without a full-module bind. No alias, no custom command.
pub fn parse_use(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = &i[pos + 3..];
    if !r.starts_with('(') {
        return Err("Expected use(".to_string());
    }
    let r = &r[1..];
    let paren_end = r.find(')').ok_or("Expected )")?;
    let inside = r[..paren_end].trim();
    let after_paren = r[paren_end + 1..].trim_start();
    if !after_paren.is_empty() {
        return Err(
            "Expected \")\" to end use() — e.g. use( lib @ python )".to_string(),
        );
    }
    let at = inside.find('@').ok_or(
        "expected `@ language` inside `use()` — e.g. use( lib @ python )".to_string(),
    )?;
    let library = inside[..at].trim().to_string();
    let language = inside[at + 1..].trim().to_string();
    if library.is_empty() || language.is_empty() {
        return Err("use() needs `library @ language`".to_string());
    }
    if language.contains(char::is_whitespace) || language.contains('"') {
        return Err(format!("invalid language name: {}", language));
    }
    let total_end = pos + 3 + 1 + paren_end + 1;
    Ok((Expr::Use { library, language }, total_end))
}

/// Language slot inside `steal()`: `language [as alias] ["cmd"]`.
fn parse_lang_alias_and_command(rest: &str) -> Result<(String, Option<String>, Option<String>), String> {
    let (language, after_lang) = parse_lang_token(rest)?;
    let after_lang = after_lang.trim_start();
    // Optional `as alias` — the alias is a bare word, not a quoted string.
    let (alias, after_alias) = if strip_as_keyword(after_lang).is_some() {
        let rest = strip_as_keyword(after_lang).unwrap().trim_start();
        let alias_end = rest
            .find(|c: char| c.is_whitespace() || c == '"')
            .unwrap_or(rest.len());
        let alias = rest[..alias_end].trim().to_string();
        if alias.is_empty() || !alias.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Err(format!("invalid alias name: {}", alias));
        }
        (Some(alias), rest[alias_end..].trim_start())
    } else {
        (None, after_lang)
    };
    let command = if let Some(first) = after_alias.chars().next() {
        if first == '"' {
            let close = after_alias[1..]
                .find('"')
                .ok_or("Expected closing quote for steal command")?
                + 1;
            Some(after_alias[1..close].to_string())
        } else {
            return Err(format!(
                "unexpected text after steal(): \"{}\" — expected `as alias` or a quoted command",
                after_alias
            ));
        }
    } else {
        None
    };
    Ok((language, alias, command))
}

/// Split the leading language token off `rest`; return it plus the remainder.
fn parse_lang_token(rest: &str) -> Result<(String, &str), String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Err("Expected language after @".to_string());
    }
    let lang_end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    let language = rest[..lang_end].trim().to_string();
    if language.is_empty() {
        return Err("Expected language after @".to_string());
    }
    Ok((language, &rest[lang_end..]))
}

/// If `rest` starts with the keyword `as` (followed by a boundary), return
/// the remainder after it.
fn strip_as_keyword(rest: &str) -> Option<&str> {
    if !rest.starts_with("as") {
        return None;
    }
    let tail = &rest[2..];
    if tail.is_empty() {
        return None;
    }
    let next = tail.chars().next().unwrap();
    if next.is_whitespace() {
        Some(tail)
    } else {
        None
    }
}

pub fn parse_let(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    let r = if i[pos..].starts_with("let ") {
        &i[pos + 4..]
    } else {
        &i[pos + 3..]
    };
    let bs = r.find('(').ok_or("Expected (")?;
    // Find the matching ')' by tracking paren depth
    let after_open = &r[bs + 1..];
    let mut depth = 1usize;
    let mut close = 0usize;
    for (idx, c) in after_open.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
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
        return Err("Unbalanced ( in let".to_string());
    }
    let inner = &after_open[..close];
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
        pos + (if i[pos..].starts_with("let ") { 4 } else { 3 }) + bs + 1 + close + 1,
    ))
}

pub fn parse_expr(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    if i[pos..].starts_with("let")
        && (i.len() == pos + 3
            || i.as_bytes().get(pos + 3) == Some(&b' ')
            || i.as_bytes().get(pos + 3) == Some(&b'('))
    {
        return parse_let(i, pos);
    }
    if i[pos..].starts_with("if")
        && (i.len() == pos + 2
            || i.as_bytes().get(pos + 2) == Some(&b' ')
            || i.as_bytes().get(pos + 2) == Some(&b'('))
    {
        return parse_if(i, pos);
    }
    if i[pos..].starts_with("loop")
        && (i.len() == pos + 4
            || i.as_bytes().get(pos + 4) == Some(&b' ')
            || i.as_bytes().get(pos + 4) == Some(&b'('))
    {
        return parse_loop(i, pos);
    }
    if i[pos..].starts_with("steal(") {
        return parse_steal(i, pos);
    }
    if i[pos..].starts_with("use(") {
        return parse_use(i, pos);
    }
    if i[pos..].starts_with("import(") {
        return parse_import(i, pos);
    }
    if i[pos..].starts_with("return(") {
        return parse_return(i, pos);
    }
    if i[pos..].starts_with("@")
        && (i.len() == pos + 1
            || i[pos + 1..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace))
    {
        return Err("unexpected @ language without a preceding call".to_string());
    }
    if matches!(
        i[pos..].chars().next(),
        Some('t')
    ) && (i[pos..].starts_with("try(") || i[pos..].starts_with("try "))
    {
        return parse_try(i, pos);
    }
    if i[pos..].starts_with("update")
        && (i.len() == pos + 6 || i.as_bytes().get(pos + 6) == Some(&b' '))
    {
        return parse_update(i, pos);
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
            match i.as_bytes()[p] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            p += 1;
        }
        if depth != 0 {
            return Err("Unbalanced (".to_string());
        }
        // A parenthesised group is a block: `(a, b, c)` runs each element in
        // order and yields the last, so press code can sequence steps inside
        // if/else, loop, let and def bodies.
        let (inner, _) = parse_block(i, pos)?;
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
fn parse_at_lang_suffix(
    call_expr: Expr,
    call_end: usize,
    i: &str,
) -> Result<(Expr, usize), String> {
    // Allow whitespace between the closing paren and the `@`.
    let rest = &i[call_end..];
    let rest = rest.trim_start();
    if !rest.starts_with('@') {
        return Ok((call_expr, call_end));
    }
    let _at_in_rest = rest.chars().next().unwrap();
    let lang_start = call_end + (i[call_end..].len() - rest.len()) + 1;
    let lang_start = skip_ws(i, lang_start);
    // The language token ends at whitespace, a quote, or the end of the call
    // we are nested in (`f(tuple(1, 2)@python, 3)`).
    let lang_end = i[lang_start..]
        .find(|c: char| c.is_whitespace() || c == '"' || c == ',' || c == ')')
        .map(|offset| lang_start + offset)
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
        _ => return Err("only function calls can be followed by @lang".to_string()),
    };
    Ok((expr, total_end))
}

/// Parse `function_name(args...)` after the call target `function_name`.
fn parse_call_after_target(first: Expr, name_end: usize, i: &str) -> Result<(Expr, usize), String> {
    let after = &i[name_end..].trim_start();
    if !after.starts_with("(") {
        return Ok((first, name_end));
    }
    let mut depth = 1usize;
    let mut p = 1;
    while p < after.len() && depth > 0 {
        match after.as_bytes()[p] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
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
        Expr::Variable(name) => Expr::FunctionCall(name.clone(), args),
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
            let rhs_after_op = skip_ws(i, op2_pos + op2_len);
            let (r2, r2end) = parse_primary(i, rhs_after_op)?;
            // A tighter operator keeps its own left operand: `1 > 2 - 1` must
            // read as `1 > (2 - 1)`, not `1 > 1`.
            right = Expr::BinaryOp {
                op: op2,
                left: Box::new(right),
                right: Box::new(r2),
            };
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
    matches!(
        first,
        '(' | '-' | '"' | 't' | 'f' | 'n' | 'i' | 'l' | 's' | 'd' | 'e' | 'c' | 'b' | 'a' | 'r'
    ) || first.is_ascii_digit()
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

/// Parse `import( module_name )` where module_name is alphanumeric, `/`, `_`, `-`, `.`
pub fn parse_import(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    // `import(` is 7 characters; content starts right after the opening paren.
    let r = &i[pos + 7..];
    let paren_end = r.find(')').ok_or("Expected ) after import module name")?;
    let module = r[..paren_end].trim().to_string();
    if module.is_empty() {
        return Err("Expected module name in import()".to_string());
    }
    if !module
        .chars()
        .all(|c| c.is_alphanumeric() || c == '/' || c == '_' || c == '-' || c == '.')
    {
        return Err(format!("invalid module name: {}", module));
    }
    let total_end = pos + 7 + paren_end + 1;
    Ok((
        Expr::Import {
            module,
            functions: HashMap::new(),
        },
        total_end,
    ))
}

/// Parse `return( expr )`
pub fn parse_return(i: &str, pos: usize) -> Result<(Expr, usize), String> {
    // `return(` is 7 characters; content starts right after the opening paren.
    let r = &i[pos + 7..];
    let mut depth = 1usize;
    let mut p = 0;
    while p < r.len() && depth > 0 {
        match r.as_bytes()[p] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        p += 1;
    }
    if depth != 0 {
        return Err("Unbalanced ( in return()".to_string());
    }
    let inner = &r[..p];
    let inner_trimmed = inner.trim();
    if inner_trimmed.is_empty() {
        return Err("return() requires an expression".to_string());
    }
    let (expr, _) = parse_expr(inner_trimmed, 0)?;
    let total_end = pos + 7 + p + 1;
    Ok((Expr::Return(Box::new(expr)), total_end))
}

pub fn parse_def(i: &str, pos: usize, env: &mut Environment) -> Result<(Expr, usize), String> {
    let r = &i[pos + 4..];
    // New syntax: def name(params)(body)
    // Find the first '(' which starts the params
    let paren_start = r.find('(').ok_or("Expected def name(params)")?;
    let header = &r[..paren_start].trim_start();
    let name = header.trim().to_string();
    let params_str = &r[paren_start + 1..];
    let paren_end = params_str.find(')').ok_or("Expected def name(params)")?;
    if paren_end != params_str.len() - 1 && !params_str[paren_end + 1..].trim_start().starts_with('(') {
        // There may be whitespace then '(' for the body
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
    // After the params ')', the body starts with '('
    let after_params = &params_str[paren_end + 1..];
    let body_trimmed = after_params.trim_start();
    let body_ws = after_params.len() - body_trimmed.len();
    if !body_trimmed.starts_with('(') {
        return Err("Expected ( for def body".to_string());
    }
    let body_content = &body_trimmed[1..];
    let mut depth = 1usize;
    let mut close = 0usize;
    for (idx, c) in body_content.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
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
        return Err("Unbalanced parens".to_string());
    }
    let body_str = &body_content[..close].trim();
    if body_str.is_empty() {
        return Err("def body must not be empty".to_string());
    }
    let (body, _) = parse_expr(body_str, 0)?;
    let total_end = pos + 4 + paren_start + 1 + paren_end + 1 + body_ws + 1 + close + 1;
    let store = crate::expr::Function {
        name: name.clone(),
        params: params.clone(),
        body: Box::new(body.clone()),
    };
    env.functions.insert(name.clone(), store);
    Ok((Expr::FunctionDef(name, params, Box::new(body)), total_end))
}
