// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct IsolatedHome {
    path: PathBuf,
}

impl IsolatedHome {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("noca-audit-it-{label}-{pid}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join(".noca/mcp")).unwrap();
        fs::set_permissions(path.join(".noca"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(path.join(".noca/mcp"), fs::Permissions::from_mode(0o700)).unwrap();
        Self { path }
    }
}

impl Drop for IsolatedHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|i| (*i).to_owned()).collect()
}

#[test]
fn public_run_with_env_and_io_reads_python_v2_ledger() {
    // Reuses the synthetic Fernet vector from NOCA internal/mcphost/testdata/python-v2.json
    // alongside a meta/signing-key row (ignored by audit while verifying key/db private checks
    // and sqlite3 read-only querying end to end).
    let home = IsolatedHome::new("pyvec");
    fs::write(
        home.path.join(".noca/sandboxes.yaml"),
        "sandboxes:\n  - id: sb1\n    agent_runtime: native\n",
    )
    .unwrap();
    fs::write(
        home.path.join(".noca/mcp/servers.yaml"),
        "servers:\n  docs:\n    url: http://127.0.0.1:8080/mcp\n",
    )
    .unwrap();
    let control = home.path.join(".noca/mcp/relay-control");
    fs::create_dir_all(&control).unwrap();
    fs::set_permissions(&control, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        control.join("key"),
        b"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
    )
    .unwrap();
    fs::set_permissions(control.join("key"), fs::Permissions::from_mode(0o600)).unwrap();

    let token = "gAAAAABq2kNkgjWhgcqNaqgTDmLLJcUhwlcqlQWrJdo-eU6wfVxRtSpIZ639ASTjquwmChBNTh-wZjhrQEJsCbj7WAWa9du2HvGZOS9xUs-aUHbvNEjdHX9oB19AP-xGCawbhzptj_yhVFsWHPy3WYgDT70lDW9FsP2rcdwP_qVi7FuCdyXPgE8_zMsD_RuF-mZ3oL22lUL4rcjOmrghMdHCfSGB26F6yA==";
    let hex_token: String = token.bytes().map(|b| format!("{b:02x}")).collect();
    let db_path = control.join("authorization.sqlite3");
    let sql = format!(
        "CREATE TABLE records(kind TEXT, id TEXT, payload BLOB, PRIMARY KEY(kind,id));\
         INSERT INTO records VALUES('meta','signing-key',X'{hex_token}');"
    );
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch(&sql)
        .unwrap();
    fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600)).unwrap();

    let mut env = HashMap::new();
    env.insert("HOME", home.path.display().to_string());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = noca_audit::run_with_env_and_io(
        &s(&["sb1", "--task-id", "t1"]),
        |k| env.get(k).cloned(),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 0);
    assert!(err.is_empty());
    let parsed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        parsed,
        serde_json::json!({"calls": [], "denials": [], "scope": null})
    );
}

#[test]
fn public_run_returns_nonzero_without_args() {
    assert_eq!(noca_audit::run(&[]), 1);
}
