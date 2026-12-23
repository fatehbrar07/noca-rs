// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashSet;

use crate::ConfigError;

/// Scalar value preserved for unknown top-level keys in `~/.noca/config.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YamlScalar {
    /// YAML null (`null`, `Null`, `NULL`, `~`, or empty value).
    Null,
    /// YAML boolean (`true`/`false`, case-variants accepted by YAML 1.1/1.2).
    Bool(bool),
    /// Signed 64-bit integer scalar.
    Int(i64),
    /// Finite floating-point literal preserved verbatim to keep `Eq` exact.
    Float(String),
    /// String scalar.
    String(String),
}

impl YamlScalar {
    /// Converts a scalar to its trimmed string value, mirroring Go's
    /// `configFileString` (`strings.TrimSpace(fmt.Sprint(v))`).
    pub fn into_trimmed_string(self) -> Option<String> {
        let raw = match self {
            Self::Null => return None,
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => f,
            Self::String(s) => s,
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }
}

fn parse_err(line: usize, message: impl Into<String>) -> ConfigError {
    ConfigError::Parse {
        line,
        message: message.into(),
    }
}

/// Parses a single-document flat top-level YAML mapping (`key: scalar`).
/// Rejects duplicate keys, nested mappings, sequences, block scalars, flow
/// collections, anchors/aliases, tags, and multiple documents so callers never
/// suffer silent data corruption on round-trip.
pub(crate) fn parse_flat_mapping(input: &str) -> Result<Vec<(String, YamlScalar)>, ConfigError> {
    let content = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut entries = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut saw_doc_start = false;
    let mut saw_doc_end = false;

    for (idx, line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if saw_doc_end {
            return Err(parse_err(
                line_num,
                "unexpected content after YAML document end marker '...'",
            ));
        }
        if is_doc_marker(line, "---") {
            if saw_doc_start || !entries.is_empty() {
                return Err(parse_err(
                    line_num,
                    "multiple YAML documents are not supported",
                ));
            }
            saw_doc_start = true;
            continue;
        }
        if is_doc_marker(line, "...") {
            saw_doc_end = true;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(parse_err(
                line_num,
                "nested or indented YAML entries are not supported",
            ));
        }
        if line == "-" || line.starts_with("- ") || line.starts_with("-\t") {
            return Err(parse_err(
                line_num,
                "top-level YAML sequences are not supported",
            ));
        }

        let (key, rest) = parse_key(line, line_num)?;
        if !seen_keys.insert(key.clone()) {
            return Err(parse_err(line_num, format!("duplicate key '{key}'")));
        }
        let value = parse_scalar(rest, line_num)?;
        entries.push((key, value));
    }

    Ok(entries)
}

fn is_doc_marker(line: &str, marker: &str) -> bool {
    let Some(rest) = line.strip_prefix(marker) else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '\t']);
    rest.is_empty() || rest.starts_with('#')
}

fn parse_key(line: &str, line_num: usize) -> Result<(String, &str), ConfigError> {
    if line.starts_with('"') {
        let (key, after) = parse_double_quoted(line, line_num)?;
        let rest = expect_mapping_colon(after, line_num)?;
        if key.is_empty() {
            return Err(parse_err(line_num, "YAML key must not be empty"));
        }
        return Ok((key, rest));
    }
    if line.starts_with('\'') {
        let (key, after) = parse_single_quoted(line, line_num)?;
        let rest = expect_mapping_colon(after, line_num)?;
        if key.is_empty() {
            return Err(parse_err(line_num, "YAML key must not be empty"));
        }
        return Ok((key, rest));
    }

    let first = line.chars().next().unwrap_or_default();
    if matches!(
        first,
        '&' | '*' | '!' | '?' | '[' | '{' | ',' | '|' | '>' | '@' | '`' | '%'
    ) {
        return Err(parse_err(
            line_num,
            format!("unsupported YAML syntax starting with '{first}'"),
        ));
    }

    let bytes = line.as_bytes();
    let mut colon_idx = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let next = bytes.get(i + 1).copied();
            if next.is_none() || matches!(next, Some(b' ' | b'\t')) {
                colon_idx = Some(i);
                break;
            }
        }
    }
    let Some(idx) = colon_idx else {
        return Err(parse_err(line_num, "expected 'key: value' mapping entry"));
    };

    let raw_key = line[..idx].trim_end_matches([' ', '\t']);
    if raw_key.is_empty() {
        return Err(parse_err(line_num, "YAML key must not be empty"));
    }
    if has_inline_comment(raw_key) {
        return Err(parse_err(line_num, "comment before ':' in mapping key"));
    }
    let rest = &line[idx + 1..];
    Ok((raw_key.to_owned(), rest))
}

fn expect_mapping_colon(after_key: &str, line_num: usize) -> Result<&str, ConfigError> {
    let trimmed = after_key.trim_start_matches([' ', '\t']);
    let Some(rest) = trimmed.strip_prefix(':') else {
        return Err(parse_err(line_num, "expected ':' after quoted YAML key"));
    };
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return Err(parse_err(
            line_num,
            "expected whitespace or end of line after ':'",
        ));
    }
    Ok(rest)
}

fn has_inline_comment(s: &str) -> bool {
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch == '#' && prev_ws {
            return true;
        }
        prev_ws = ch == ' ' || ch == '\t';
    }
    false
}

fn strip_inline_comment(s: &str) -> &str {
    let mut prev_ws = false;
    for (idx, ch) in s.char_indices() {
        if ch == '#' && prev_ws {
            return s[..idx].trim_end_matches([' ', '\t']);
        }
        prev_ws = ch == ' ' || ch == '\t';
    }
    s.trim_end_matches([' ', '\t'])
}

fn parse_scalar(raw: &str, line_num: usize) -> Result<YamlScalar, ConfigError> {
    let rest = raw.trim_start_matches([' ', '\t']);
    if rest.is_empty() || rest.starts_with('#') {
        return Ok(YamlScalar::Null);
    }

    if rest.starts_with('"') {
        let (value, tail) = parse_double_quoted(rest, line_num)?;
        ensure_only_comment(tail, line_num)?;
        return Ok(YamlScalar::String(value));
    }
    if rest.starts_with('\'') {
        let (value, tail) = parse_single_quoted(rest, line_num)?;
        ensure_only_comment(tail, line_num)?;
        return Ok(YamlScalar::String(value));
    }

    let first = rest.chars().next().unwrap_or_default();
    match first {
        '|' | '>' => {
            return Err(parse_err(line_num, "YAML block scalars are not supported"));
        }
        '[' | '{' => {
            return Err(parse_err(
                line_num,
                "YAML flow sequences and mappings are not supported",
            ));
        }
        '&' | '*' => {
            return Err(parse_err(
                line_num,
                "YAML anchors and aliases are not supported",
            ));
        }
        '!' => {
            return Err(parse_err(line_num, "YAML tags are not supported"));
        }
        _ => {}
    }

    let unquoted = strip_inline_comment(rest);
    Ok(classify_unquoted(unquoted))
}

fn ensure_only_comment(tail: &str, line_num: usize) -> Result<(), ConfigError> {
    if tail.is_empty() {
        return Ok(());
    }
    let Some(first) = tail.chars().next() else {
        return Ok(());
    };
    if first != ' ' && first != '\t' {
        return Err(parse_err(
            line_num,
            "unexpected trailing characters after quoted scalar",
        ));
    }
    let rest = tail.trim_start_matches([' ', '\t']);
    if rest.is_empty() || rest.starts_with('#') {
        Ok(())
    } else {
        Err(parse_err(
            line_num,
            "unexpected trailing characters after quoted scalar",
        ))
    }
}

fn parse_double_quoted(input: &str, line_num: usize) -> Result<(String, &str), ConfigError> {
    let mut chars = input.char_indices();
    let Some((_, '"')) = chars.next() else {
        return Err(parse_err(line_num, "expected opening '\"'"));
    };
    let mut out = String::new();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &input[idx + 1..])),
            '\\' => {
                let Some((_, esc)) = chars.next() else {
                    return Err(parse_err(line_num, "unterminated escape sequence"));
                };
                match esc {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '/' => out.push('/'),
                    '0' => out.push('\0'),
                    'a' => out.push('\x07'),
                    'b' => out.push('\x08'),
                    't' => out.push('\t'),
                    'n' => out.push('\n'),
                    'v' => out.push('\x0b'),
                    'f' => out.push('\x0c'),
                    'r' => out.push('\r'),
                    'e' => out.push('\x1b'),
                    ' ' => out.push(' '),
                    'x' => out.push(parse_hex_escape(&mut chars, 2, line_num)?),
                    'u' => out.push(parse_hex_escape(&mut chars, 4, line_num)?),
                    'U' => out.push(parse_hex_escape(&mut chars, 8, line_num)?),
                    other => {
                        return Err(parse_err(
                            line_num,
                            format!("unsupported escape sequence '\\{other}'"),
                        ));
                    }
                }
            }
            other => out.push(other),
        }
    }
    Err(parse_err(line_num, "unterminated double-quoted string"))
}

fn parse_hex_escape(
    chars: &mut std::str::CharIndices<'_>,
    digits: usize,
    line_num: usize,
) -> Result<char, ConfigError> {
    let mut code: u32 = 0;
    for _ in 0..digits {
        let Some((_, ch)) = chars.next() else {
            return Err(parse_err(line_num, "truncated hex escape sequence"));
        };
        let Some(val) = ch.to_digit(16) else {
            return Err(parse_err(
                line_num,
                format!("invalid hex digit '{ch}' in escape sequence"),
            ));
        };
        code = (code << 4) | val;
    }
    char::from_u32(code)
        .ok_or_else(|| parse_err(line_num, format!("invalid Unicode scalar value U+{code:X}")))
}

fn parse_single_quoted(input: &str, line_num: usize) -> Result<(String, &str), ConfigError> {
    let mut chars = input.char_indices().peekable();
    let Some((_, '\'')) = chars.next() else {
        return Err(parse_err(line_num, "expected opening '\''"));
    };
    let mut out = String::new();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\'' {
            if let Some(&(_, '\'')) = chars.peek() {
                chars.next();
                out.push('\'');
            } else {
                return Ok((out, &input[idx + 1..]));
            }
        } else {
            out.push(ch);
        }
    }
    Err(parse_err(line_num, "unterminated single-quoted string"))
}

fn classify_unquoted(raw: &str) -> YamlScalar {
    if matches!(raw, "" | "~" | "null" | "Null" | "NULL") {
        return YamlScalar::Null;
    }
    if matches!(raw, "true" | "True" | "TRUE") {
        return YamlScalar::Bool(true);
    }
    if matches!(raw, "false" | "False" | "FALSE") {
        return YamlScalar::Bool(false);
    }
    if is_decimal_int(raw)
        && let Ok(val) = raw.parse::<i64>()
    {
        return YamlScalar::Int(val);
    }
    if is_decimal_float(raw) {
        return YamlScalar::Float(raw.to_owned());
    }
    YamlScalar::String(raw.to_owned())
}

fn is_decimal_int(raw: &str) -> bool {
    let digits = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    // Avoid swallowing leading-zero octal-like strings such as "00" or "07".
    digits.len() == 1 || !digits.starts_with('0')
}

fn is_decimal_float(raw: &str) -> bool {
    let unsigned = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    if unsigned.is_empty() {
        return false;
    }
    if !unsigned.contains(['.', 'e', 'E']) {
        return false;
    }
    // Guard against multi-dot version tags like "0.0.66" and Rust-accepted
    // literals such as "inf", "infinity", "nan".
    if unsigned
        .bytes()
        .any(|b| !matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return false;
    }
    raw.parse::<f64>().is_ok_and(f64::is_finite)
}

fn is_yaml_11_ambiguous(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "y" | "n"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "true"
            | "false"
            | "null"
            | "~"
            | ".inf"
            | "+.inf"
            | "-.inf"
            | ".nan"
            | "inf"
            | "+inf"
            | "-inf"
            | "nan"
    )
}

fn can_emit_unquoted_string(s: &str) -> bool {
    if s.is_empty() || s.trim() != s {
        return false;
    }
    if s.ends_with(':') || s.contains(": ") || s.contains(" #") {
        return false;
    }
    if s.chars().any(|ch| {
        matches!(
            ch,
            '\0'..='\x1f' | '\x7f' | '\\' | '"' | '\'' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        )
    }) {
        return false;
    }
    let first = s.chars().next().unwrap_or_default();
    if matches!(
        first,
        '-' | '?'
            | ':'
            | ','
            | '['
            | ']'
            | '{'
            | '}'
            | '#'
            | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '%'
            | '@'
            | '`'
            | ' '
            | '\t'
    ) {
        return false;
    }
    if is_yaml_11_ambiguous(s) {
        return false;
    }
    if !matches!(classify_unquoted(s), YamlScalar::String(_)) {
        return false;
    }
    true
}

pub(crate) fn format_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            c if c.is_control() || matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}') => {
                let code = c as u32;
                if code <= 0xFFFF {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn format_key(key: &str) -> String {
    if !key.is_empty()
        && key.trim() == key
        && !key.contains(':')
        && !key.contains('#')
        && !key.chars().any(|ch| {
            ch.is_whitespace()
                || ch.is_control()
                || matches!(
                    ch,
                    '\\' | '"'
                        | '\''
                        | ','
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '\u{0085}'
                        | '\u{2028}'
                        | '\u{2029}'
                )
        })
        && !matches!(
            key.chars().next(),
            Some(
                '-' | '?'
                    | ':'
                    | ','
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '#'
                    | '&'
                    | '*'
                    | '!'
                    | '|'
                    | '>'
                    | '\''
                    | '"'
                    | '%'
                    | '@'
                    | '`'
            )
        )
        && !is_yaml_11_ambiguous(key)
        && matches!(classify_unquoted(key), YamlScalar::String(_))
    {
        key.to_owned()
    } else {
        format_double_quoted(key)
    }
}

pub(crate) fn format_string(value: &str) -> String {
    if can_emit_unquoted_string(value) {
        value.to_owned()
    } else {
        format_double_quoted(value)
    }
}

pub(crate) fn format_scalar(value: &YamlScalar) -> String {
    match value {
        YamlScalar::Null => "null".to_owned(),
        YamlScalar::Bool(b) => b.to_string(),
        YamlScalar::Int(i) => i.to_string(),
        YamlScalar::Float(f) => f.clone(),
        YamlScalar::String(s) => format_string(s),
    }
}
