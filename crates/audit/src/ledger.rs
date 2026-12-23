// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Read-only inspection of the host MCP authorization ledger
//! (`internal/relay/ledger.go`, `control.go`, `protocol.go`, `private.go`).

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags, open};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::fernet;

const KEY_REFERENCE_PREFIX: &[u8] = b"NCU1:";
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024 * 1024;
const LEDGER_SUFFIXES: &[&str] = &["", "-journal", "-wal", "-shm"];

const ERR_CONFIG: &str = "MCP host: mcp_relay_configuration_error";
const ERR_CORRUPT: &str = "MCP host: mcp_relay_store_corrupt";
const ERR_KEY_BACKEND: &str = "MCP host: mcp_credential_backend_unavailable: OS-backed key reference requires a live credential backend";

#[derive(Debug, Deserialize)]
struct SqlRow {
    kind: String,
    id: String,
    payload_hex: Option<String>,
}

/// JSON value wrapper decoded via `serde_json` that rejects duplicate object
/// keys at any nesting depth (matching `internal/relay/protocol.go:Decode`).
struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StrictVisitor;

        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a strict JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(v.into())))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(v.into())))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let num = serde_json::Number::from_f64(v)
                    .ok_or_else(|| E::custom("non-finite JSON number"))?;
                Ok(StrictValue(Value::Number(num)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v.to_owned())))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v)))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut items = Vec::new();
                while let Some(StrictValue(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(StrictValue(Value::Array(items)))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut obj = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if obj.contains_key(&key) {
                        return Err(de::Error::custom("duplicate JSON object key"));
                    }
                    let StrictValue(value) = map.next_value()?;
                    obj.insert(key, value);
                }
                Ok(StrictValue(Value::Object(obj)))
            }
        }

        deserializer.deserialize_any(StrictVisitor)
    }
}

pub fn decode_strict_json(bytes: &[u8]) -> Result<Value, String> {
    let StrictValue(value) = serde_json::from_slice(bytes).map_err(|_| ERR_CORRUPT.to_owned())?;
    Ok(value)
}

/// Computes `relay.Digest([]any{target, task})` matching `internal/relay/protocol.go`.
pub fn scope_id(target: &str, task: &str) -> String {
    let canonical = serde_json::to_string(&[target, task]).expect("strings serialize as JSON");
    fernet::hex_encode_lower(&fernet::sha256(canonical.as_bytes()))
}

pub fn empty_audit_value() -> Value {
    let mut map = Map::new();
    map.insert("calls".to_owned(), Value::Array(Vec::new()));
    map.insert("denials".to_owned(), Value::Array(Vec::new()));
    map.insert("scope".to_owned(), Value::Null);
    Value::Object(map)
}

pub fn audit_ledger(registry_dir: &Path, target: &str, task: &str) -> Result<Value, String> {
    reject_links(registry_dir)?;
    let control_dir = registry_dir.join("relay-control");
    match fs::symlink_metadata(&control_dir) {
        Ok(_) => check_private(&control_dir, true)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(empty_audit_value()),
        Err(_) => return Err(ERR_CONFIG.to_owned()),
    }

    let db_path = control_dir.join("authorization.sqlite3");
    let db_meta = match fs::symlink_metadata(&db_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(empty_audit_value()),
        Err(_) => return Err(ERR_CONFIG.to_owned()),
    };
    check_private_meta(&db_meta, false)?;
    for suffix in &LEDGER_SUFFIXES[1..] {
        let sidecar = PathBuf::from(format!("{}{suffix}", db_path.display()));
        match fs::symlink_metadata(&sidecar) {
            Ok(meta) => check_private_meta(&meta, false)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => return Err(ERR_CONFIG.to_owned()),
        }
    }

    if db_meta.len() == 0 {
        return Ok(empty_audit_value());
    }

    let key = load_key(&control_dir.join("key"))?;
    let wanted_scope = scope_id(target, task);
    let rows = query_records(&db_path, &wanted_scope)?;

    let mut scope = Value::Null;
    let mut call_rows: Vec<(String, Value)> = Vec::new();
    let mut denial_rows: Vec<(String, Value)> = Vec::new();

    for row in rows {
        let hex_payload = row.payload_hex.ok_or_else(|| ERR_CORRUPT.to_owned())?;
        let encrypted = fernet::hex_decode(&hex_payload).map_err(|_| ERR_CORRUPT.to_owned())?;
        let plain = fernet::unseal(&key, &encrypted).map_err(|_| ERR_CORRUPT.to_owned())?;
        let decoded = decode_strict_json(&plain)?;
        let record = decoded.as_object().ok_or_else(|| ERR_CORRUPT.to_owned())?;
        if record.get("kind").and_then(Value::as_str) != Some(row.kind.as_str())
            || record.get("id").and_then(Value::as_str) != Some(row.id.as_str())
        {
            return Err(ERR_CORRUPT.to_owned());
        }
        let value = record
            .get("value")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or_else(|| ERR_CORRUPT.to_owned())?;

        match row.kind.as_str() {
            "scope" if row.id == wanted_scope => {
                scope = value;
            }
            "call" if matches_target_task(&value, target, task) => {
                call_rows.push((row.id, value));
            }
            "denial" if matches_target_task(&value, target, task) => {
                denial_rows.push((row.id, value));
            }
            _ => {}
        }
    }

    call_rows.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    denial_rows.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut result = Map::new();
    result.insert(
        "calls".to_owned(),
        Value::Array(call_rows.into_iter().map(|(_, v)| v).collect()),
    );
    result.insert(
        "denials".to_owned(),
        Value::Array(denial_rows.into_iter().map(|(_, v)| v).collect()),
    );
    result.insert("scope".to_owned(), scope);
    Ok(Value::Object(result))
}

fn matches_target_task(value: &Value, target: &str, task: &str) -> bool {
    value.get("target").and_then(Value::as_str) == Some(target)
        && value.get("task").and_then(Value::as_str) == Some(task)
}

fn reject_links(path: &Path) -> Result<(), String> {
    let mut current = path;
    loop {
        match fs::symlink_metadata(current) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(ERR_CONFIG.to_owned()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(ERR_CONFIG.to_owned()),
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent,
            _ => return Ok(()),
        }
    }
}

fn check_private(path: &Path, is_dir: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| ERR_CONFIG.to_owned())?;
    check_private_meta(&meta, is_dir)
}

fn check_private_meta(meta: &fs::Metadata, is_dir: bool) -> Result<(), String> {
    let file_type = meta.file_type();
    let uid = rustix::process::geteuid().as_raw();
    if file_type.is_symlink()
        || meta.is_dir() != is_dir
        || (!is_dir && !file_type.is_file())
        || meta.uid() != uid
        || (meta.mode() & 0o077) != 0
    {
        return Err(ERR_CONFIG.to_owned());
    }
    Ok(())
}

fn load_key(path: &Path) -> Result<[u8; 32], String> {
    let before = fs::symlink_metadata(path).map_err(|_| ERR_CONFIG.to_owned())?;
    check_private_meta(&before, false)?;

    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|_| ERR_CONFIG.to_owned())?;
    let file = File::from(fd);
    let after = file.metadata().map_err(|_| ERR_CONFIG.to_owned())?;
    if before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(ERR_CONFIG.to_owned());
    }
    if after.len() > MAX_KEY_FILE_BYTES {
        return Err("MCP host: mcp_relay_frame_too_large".to_owned());
    }

    let mut data = Vec::new();
    file.take(MAX_KEY_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| ERR_CONFIG.to_owned())?;
    if (data.len() as u64) > MAX_KEY_FILE_BYTES {
        return Err("MCP host: mcp_relay_frame_too_large".to_owned());
    }

    if data.starts_with(KEY_REFERENCE_PREFIX) {
        return Err(ERR_KEY_BACKEND.to_owned());
    }
    fernet::decode_fernet_key(&data).map_err(|_| ERR_CORRUPT.to_owned())
}

fn query_records(db_path: &Path, wanted_scope: &str) -> Result<Vec<SqlRow>, String> {
    use rusqlite::{Connection, ErrorCode, OpenFlags};
    fn map_error(e: rusqlite::Error) -> String {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                "MCP host: mcp_relay_busy".into()
            }
            _ => ERR_CORRUPT.into(),
        }
    }
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(map_error)?;
    db.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(map_error)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")
        .map_err(map_error)?;
    let mut stmt=db.prepare("SELECT kind,id,hex(payload) FROM records WHERE (kind='scope' AND id=?1) OR kind IN ('call','denial') ORDER BY kind,id").map_err(map_error)?;
    let rows = stmt
        .query_map([wanted_scope], |r| {
            Ok(SqlRow {
                kind: r.get(0)?,
                id: r.get(1)?,
                payload_hex: r.get(2)?,
            })
        })
        .map_err(map_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_error)
}
