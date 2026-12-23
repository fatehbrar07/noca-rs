// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Minimal RFC 8259 JSON parser and Go `encoding/json`-compatible pretty-printer
//! for NOCA `vmtransfer` records.

use std::fmt::Write as _;
use std::io::{self, Write};

use crate::broker::{Entry, Record, Request};

/// Parses a `Record` from JSON using Go `encoding/json` semantics for missing,
/// `null`, unknown, and ASCII case-insensitive field names.
pub fn parse_record(input: &str) -> Result<Record, String> {
    let mut record = Record::default();
    merge_record_from_json(&mut record, input)?;
    Ok(record)
}

/// Unmarshals JSON into an existing `Record` in place (mirroring Go's
/// `json.Unmarshal(data, r)` during `observePublication`).
pub fn merge_record_from_json(record: &mut Record, input: &str) -> Result<(), String> {
    let mut parser = Parser::new(input);
    parser.skip_ws();
    if parser.consume_null() {
        parser.skip_ws();
        return parser.expect_eof();
    }
    parser.parse_record_object(record)?;
    parser.skip_ws();
    parser.expect_eof()
}

/// Pretty-prints a single `Record` with 2-space indentation and a trailing
/// newline, matching `cmd/output.go::writeJSON`.
pub fn write_record_json(out: &mut dyn Write, record: &Record) -> io::Result<()> {
    let mut buf = String::new();
    fmt_record(&mut buf, record, 0);
    buf.push('\n');
    out.write_all(buf.as_bytes())
}

/// Pretty-prints a slice of `Record` values with 2-space indentation and a
/// trailing newline, matching `cmd/output.go::writeJSON`.
pub fn write_records_json(out: &mut dyn Write, records: &[Record]) -> io::Result<()> {
    let mut buf = String::new();
    if records.is_empty() {
        buf.push_str("[]\n");
        return out.write_all(buf.as_bytes());
    }
    buf.push_str("[\n");
    for (i, record) in records.iter().enumerate() {
        if i > 0 {
            buf.push_str(",\n");
        }
        push_indent(&mut buf, 1);
        fmt_record(&mut buf, record, 1);
    }
    buf.push_str("\n]\n");
    out.write_all(buf.as_bytes())
}

fn push_indent(buf: &mut String, depth: usize) {
    for _ in 0..depth {
        buf.push_str("  ");
    }
}

fn fmt_record(buf: &mut String, r: &Record, depth: usize) {
    let inner = depth + 1;
    buf.push_str("{\n");
    write_str_field(buf, inner, "transfer_id", &r.id, true);
    write_str_field(buf, inner, "scope", &r.scope, true);
    write_str_field(buf, inner, "target", &r.target, true);
    write_str_field(buf, inner, "task", &r.task, true);
    write_str_field(buf, inner, "binding", &r.binding, true);

    push_indent(buf, inner);
    buf.push_str("\"request\": ");
    fmt_request(buf, &r.request, inner);
    buf.push_str(",\n");

    push_indent(buf, inner);
    buf.push_str("\"entries\": ");
    match &r.entries {
        None => buf.push_str("null"),
        Some(entries) if entries.is_empty() => buf.push_str("[]"),
        Some(entries) => {
            buf.push_str("[\n");
            for (i, entry) in entries.iter().enumerate() {
                if i > 0 {
                    buf.push_str(",\n");
                }
                push_indent(buf, inner + 1);
                fmt_entry(buf, entry, inner + 1);
            }
            buf.push('\n');
            push_indent(buf, inner);
            buf.push(']');
        }
    }
    buf.push_str(",\n");

    write_str_field(buf, inner, "state", &r.state, true);
    write_str_field(buf, inner, "destination", &r.destination, true);
    if !r.backup.is_empty() {
        write_str_field(buf, inner, "backup", &r.backup, true);
    }

    push_indent(buf, inner);
    buf.push_str("\"updated\": ");
    let _ = write!(buf, "{}", r.updated);
    buf.push('\n');

    push_indent(buf, depth);
    buf.push('}');
}

fn fmt_request(buf: &mut String, req: &Request, depth: usize) {
    let inner = depth + 1;
    buf.push_str("{\n");
    write_str_field(buf, inner, "direction", &req.direction, true);
    write_str_field(buf, inner, "source", &req.source, true);
    write_str_field(buf, inner, "destination", &req.destination, true);

    push_indent(buf, inner);
    buf.push_str("\"overwrite\": ");
    buf.push_str(if req.overwrite { "true" } else { "false" });
    buf.push_str(",\n");

    write_str_field(buf, inner, "transfer_id", &req.transfer_id, false);

    push_indent(buf, depth);
    buf.push('}');
}

fn fmt_entry(buf: &mut String, entry: &Entry, depth: usize) {
    let inner = depth + 1;
    buf.push_str("{\n");
    write_str_field(buf, inner, "path", &entry.path, true);

    push_indent(buf, inner);
    buf.push_str("\"directory\": ");
    buf.push_str(if entry.directory { "true" } else { "false" });
    buf.push_str(",\n");

    push_indent(buf, inner);
    buf.push_str("\"size\": ");
    let _ = write!(buf, "{}", entry.size);
    buf.push_str(",\n");

    write_str_field(buf, inner, "sha256", &entry.sha256, false);

    push_indent(buf, depth);
    buf.push('}');
}

fn write_str_field(buf: &mut String, depth: usize, key: &str, value: &str, comma: bool) {
    push_indent(buf, depth);
    buf.push('"');
    buf.push_str(key);
    buf.push_str("\": ");
    fmt_go_json_string(buf, value);
    if comma {
        buf.push(',');
    }
    buf.push('\n');
}

/// Escapes a string following Go's `encoding/json` HTML-safe encoder rules
/// (`<`, `>`, `&`, U+2028, U+2029, control chars, quotes, and backslashes).
fn fmt_go_json_string(buf: &mut String, s: &str) {
    buf.push('"');
    for ch in s.chars() {
        match ch {
            '"' => buf.push_str("\\\""),
            '\\' => buf.push_str("\\\\"),
            '\n' => buf.push_str("\\n"),
            '\r' => buf.push_str("\\r"),
            '\t' => buf.push_str("\\t"),
            '\x08' => buf.push_str("\\b"),
            '\x0c' => buf.push_str("\\f"),
            '<' => buf.push_str("\\u003c"),
            '>' => buf.push_str("\\u003e"),
            '&' => buf.push_str("\\u0026"),
            '\u{2028}' => buf.push_str("\\u2028"),
            '\u{2029}' => buf.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                let _ = write!(buf, "\\u{:04x}", c as u32);
            }
            c => buf.push(c),
        }
    }
    buf.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        match self.next() {
            Some(b) if b == expected => Ok(()),
            Some(b) => Err(format!(
                "expected '{}' at byte {}, found '{}'",
                expected as char,
                self.pos - 1,
                b as char
            )),
            None => Err(format!(
                "unexpected end of JSON, expected '{}'",
                expected as char
            )),
        }
    }

    fn expect_eof(&self) -> Result<(), String> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(format!("trailing data at byte {}", self.pos))
        }
    }

    fn consume_literal(&mut self, lit: &[u8]) -> bool {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn consume_null(&mut self) -> bool {
        self.consume_literal(b"null")
    }

    fn parse_record_object(&mut self, record: &mut Record) -> Result<(), String> {
        self.parse_object(|parser, key| {
            if key == "transfer_id" || key.eq_ignore_ascii_case("transfer_id") {
                parser.parse_nullable_string(&mut record.id)
            } else if key == "scope" || key.eq_ignore_ascii_case("scope") {
                parser.parse_nullable_string(&mut record.scope)
            } else if key == "target" || key.eq_ignore_ascii_case("target") {
                parser.parse_nullable_string(&mut record.target)
            } else if key == "task" || key.eq_ignore_ascii_case("task") {
                parser.parse_nullable_string(&mut record.task)
            } else if key == "binding" || key.eq_ignore_ascii_case("binding") {
                parser.parse_nullable_string(&mut record.binding)
            } else if key == "request" || key.eq_ignore_ascii_case("request") {
                if parser.consume_null() {
                    Ok(())
                } else {
                    parser.parse_request_object(&mut record.request)
                }
            } else if key == "entries" || key.eq_ignore_ascii_case("entries") {
                if parser.consume_null() {
                    record.entries = None;
                    Ok(())
                } else {
                    record.entries = Some(parser.parse_entries_array()?);
                    Ok(())
                }
            } else if key == "state" || key.eq_ignore_ascii_case("state") {
                parser.parse_nullable_string(&mut record.state)
            } else if key == "destination" || key.eq_ignore_ascii_case("destination") {
                parser.parse_nullable_string(&mut record.destination)
            } else if key == "backup" || key.eq_ignore_ascii_case("backup") {
                parser.parse_nullable_string(&mut record.backup)
            } else if key == "updated" || key.eq_ignore_ascii_case("updated") {
                parser.parse_nullable_i64(&mut record.updated)
            } else {
                parser.skip_value()
            }
        })
    }

    fn parse_request_object(&mut self, req: &mut Request) -> Result<(), String> {
        self.parse_object(|parser, key| {
            if key == "direction" || key.eq_ignore_ascii_case("direction") {
                parser.parse_nullable_string(&mut req.direction)
            } else if key == "source" || key.eq_ignore_ascii_case("source") {
                parser.parse_nullable_string(&mut req.source)
            } else if key == "destination" || key.eq_ignore_ascii_case("destination") {
                parser.parse_nullable_string(&mut req.destination)
            } else if key == "overwrite" || key.eq_ignore_ascii_case("overwrite") {
                parser.parse_nullable_bool(&mut req.overwrite)
            } else if key == "transfer_id" || key.eq_ignore_ascii_case("transfer_id") {
                parser.parse_nullable_string(&mut req.transfer_id)
            } else {
                parser.skip_value()
            }
        })
    }

    fn parse_entry_object(&mut self, entry: &mut Entry) -> Result<(), String> {
        self.parse_object(|parser, key| {
            if key == "path" || key.eq_ignore_ascii_case("path") {
                parser.parse_nullable_string(&mut entry.path)
            } else if key == "directory" || key.eq_ignore_ascii_case("directory") {
                parser.parse_nullable_bool(&mut entry.directory)
            } else if key == "size" || key.eq_ignore_ascii_case("size") {
                parser.parse_nullable_i64(&mut entry.size)
            } else if key == "sha256" || key.eq_ignore_ascii_case("sha256") {
                parser.parse_nullable_string(&mut entry.sha256)
            } else {
                parser.skip_value()
            }
        })
    }

    fn parse_entries_array(&mut self) -> Result<Vec<Entry>, String> {
        self.expect_byte(b'[')?;
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(entries);
        }
        loop {
            self.skip_ws();
            let mut entry = Entry::default();
            if !self.consume_null() {
                self.parse_entry_object(&mut entry)?;
            }
            entries.push(entry);
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b']') => return Ok(entries),
                Some(b) => {
                    return Err(format!(
                        "expected ',' or ']' at byte {}, found '{}'",
                        self.pos - 1,
                        b as char
                    ));
                }
                None => return Err("unterminated JSON array".to_string()),
            }
        }
    }

    fn parse_object<F>(&mut self, mut on_field: F) -> Result<(), String>
    where
        F: FnMut(&mut Self, &str) -> Result<(), String>,
    {
        self.expect_byte(b'{')?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            self.skip_ws();
            on_field(self, &key)?;
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b'}') => return Ok(()),
                Some(b) => {
                    return Err(format!(
                        "expected ',' or '}}' at byte {}, found '{}'",
                        self.pos - 1,
                        b as char
                    ));
                }
                None => return Err("unterminated JSON object".to_string()),
            }
        }
    }

    fn parse_nullable_string(&mut self, dest: &mut String) -> Result<(), String> {
        if self.consume_null() {
            Ok(())
        } else {
            *dest = self.parse_string()?;
            Ok(())
        }
    }

    fn parse_nullable_bool(&mut self, dest: &mut bool) -> Result<(), String> {
        if self.consume_null() {
            Ok(())
        } else if self.consume_literal(b"true") {
            *dest = true;
            Ok(())
        } else if self.consume_literal(b"false") {
            *dest = false;
            Ok(())
        } else {
            Err(format!("expected boolean at byte {}", self.pos))
        }
    }

    fn parse_nullable_i64(&mut self, dest: &mut i64) -> Result<(), String> {
        if self.consume_null() {
            Ok(())
        } else {
            let start = self.pos;
            if self.peek() == Some(b'-') {
                self.pos += 1;
            }
            match self.next() {
                Some(b'0') => {}
                Some(b'1'..=b'9') => {
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                }
                _ => return Err(format!("invalid integer at byte {start}")),
            }
            if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
                return Err(format!("non-integer number at byte {}", self.pos));
            }
            let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| format!("invalid utf-8 in integer at byte {start}"))?;
            *dest = slice
                .parse::<i64>()
                .map_err(|_| format!("integer out of range at byte {start}: {slice}"))?;
            Ok(())
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        let mut chunk_start = self.pos;
        loop {
            let Some(&b) = self.bytes.get(self.pos) else {
                return Err("unterminated JSON string".to_string());
            };
            if b == b'"' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[chunk_start..self.pos])
                        .map_err(|_| "invalid utf-8 in JSON string".to_string())?,
                );
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[chunk_start..self.pos])
                        .map_err(|_| "invalid utf-8 in JSON string".to_string())?,
                );
                self.pos += 1;
                match self.next() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\x08'),
                    Some(b'f') => out.push('\x0c'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => {
                        let unit = self.parse_hex_u16()?;
                        if (0xD800..=0xDBFF).contains(&unit) {
                            // High surrogate: decode following low surrogate when present.
                            if self.bytes[self.pos..].starts_with(b"\\u") {
                                let saved = self.pos;
                                self.pos += 2;
                                let low = self.parse_hex_u16()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let code = 0x10000
                                        + (((u32::from(unit) - 0xD800) << 10)
                                            | (u32::from(low) - 0xDC00));
                                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                                } else {
                                    self.pos = saved;
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else if (0xDC00..=0xDFFF).contains(&unit) {
                            out.push('\u{FFFD}');
                        } else {
                            out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}'));
                        }
                    }
                    Some(esc) => return Err(format!("invalid escape '\\{}'", esc as char)),
                    None => return Err("unterminated escape sequence".to_string()),
                }
                chunk_start = self.pos;
                continue;
            }
            if b < 0x20 {
                return Err(format!("unescaped control byte 0x{b:02x} in JSON string"));
            }
            self.pos += 1;
        }
    }

    fn parse_hex_u16(&mut self) -> Result<u16, String> {
        let start = self.pos;
        let end = start + 4;
        let slice = self
            .bytes
            .get(start..end)
            .ok_or_else(|| "truncated \\u escape".to_string())?;
        let text = std::str::from_utf8(slice).map_err(|_| "invalid \\u escape".to_string())?;
        let value =
            u16::from_str_radix(text, 16).map_err(|_| format!("invalid \\u escape '\\u{text}'"))?;
        self.pos = end;
        Ok(value)
    }

    fn skip_value(&mut self) -> Result<(), String> {
        self.skip_value_depth(0)
    }

    fn skip_value_depth(&mut self, depth: usize) -> Result<(), String> {
        const MAX_DEPTH: usize = 1000;
        if depth > MAX_DEPTH {
            return Err("JSON nesting depth exceeded".to_string());
        }
        match self.peek() {
            Some(b'{') => self.parse_object(|p, _| p.skip_value_depth(depth + 1)),
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    self.skip_value_depth(depth + 1)?;
                    self.skip_ws();
                    match self.next() {
                        Some(b',') => continue,
                        Some(b']') => return Ok(()),
                        Some(b) => {
                            return Err(format!(
                                "expected ',' or ']' at byte {}, found '{}'",
                                self.pos - 1,
                                b as char
                            ));
                        }
                        None => return Err("unterminated JSON array".to_string()),
                    }
                }
            }
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b't') if self.consume_literal(b"true") => Ok(()),
            Some(b'f') if self.consume_literal(b"false") => Ok(()),
            Some(b'n') if self.consume_literal(b"null") => Ok(()),
            Some(b'-' | b'0'..=b'9') => self.skip_number(),
            Some(b) => Err(format!(
                "unexpected character '{}' at byte {}",
                b as char, self.pos
            )),
            None => Err("unexpected end of JSON".to_string()),
        }
    }

    fn skip_number(&mut self) -> Result<(), String> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.next() {
            Some(b'0') => {}
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {}", self.pos)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let mut digits = 0;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                digits += 1;
            }
            if digits == 0 {
                return Err(format!("invalid fraction at byte {}", self.pos));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let mut digits = 0;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                digits += 1;
            }
            if digits == 0 {
                return Err(format!("invalid exponent at byte {}", self.pos));
            }
        }
        Ok(())
    }
}
