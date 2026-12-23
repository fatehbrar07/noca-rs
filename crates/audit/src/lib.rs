// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Read-only Rust implementation of `noca mcp audit <sandbox> --task-id <id>`
//! (`cmd/mcp_audit.go`, `internal/mcpbroker`, `internal/vmrelay`, `internal/relay`).

#![forbid(unsafe_code)]

mod fernet;
mod ledger;
mod registry;

use std::io::{self, Write};

use serde_json::Value;

#[derive(Debug, PartialEq, Eq)]
enum ParsedAction {
    Help,
    Run {
        sandbox: String,
        task_id: String,
        has_config_flag: bool,
    },
}

/// Executes `noca mcp audit` using arguments AFTER `mcp audit`.
pub fn run(args: &[String]) -> i32 {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_with_env_and_io(
        args,
        |name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()),
        &mut stdout,
        &mut stderr,
    )
}

/// Executes `noca mcp audit` with an injected environment lookup and output
/// writers so tests stay isolated from process globals and live state.
pub fn run_with_env_and_io<F>(
    args: &[String],
    get_env: F,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32
where
    F: Fn(&str) -> Option<String>,
{
    let action = match parse_args(args) {
        Ok(action) => action,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    let (sandbox, task_id, has_config_flag) = match action {
        ParsedAction::Help => {
            if let Err(err) = write_help(stdout) {
                let _ = writeln!(stderr, "Error: {err}");
                return 1;
            }
            return 0;
        }
        ParsedAction::Run {
            sandbox,
            task_id,
            has_config_flag,
        } => (sandbox, task_id, has_config_flag),
    };

    if !has_config_flag
        && let Err(noca_config::ConfigError::MissingHomeDir) =
            noca_config::default_cli_config_path_with(&get_env)
    {
        let _ = writeln!(stderr, "$HOME is not defined");
        return 1;
    }

    let paths = match noca_config::ConfigPaths::try_from_env_with(&get_env) {
        Ok(paths) => paths,
        Err(_) => noca_config::ConfigPaths::from_root(noca_config::DIR_NAME),
    };

    let payload = match execute_audit(&paths, &sandbox, &task_id) {
        Ok(value) => value,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    if let Err(err) = write_json_payload(stdout, &payload) {
        let _ = writeln!(stderr, "Error: {err}");
        return 1;
    }
    0
}

fn execute_audit(
    paths: &noca_config::ConfigPaths,
    sandbox: &str,
    task_id: &str,
) -> Result<Value, String> {
    let record = registry::get_sandbox(&paths.sandboxes_path(), sandbox)?;
    let registry_path = paths.mcp_servers_registry_path();
    if !registry::has_host_broker(&record, &registry_path)? {
        return Err("no host MCP registrations".to_owned());
    }
    let registry_dir = registry::abs_registry_parent(&registry_path).map_err(|e| e.to_string())?;
    ledger::audit_ledger(&registry_dir, sandbox, task_id)
}

fn parse_args(args: &[String]) -> Result<ParsedAction, String> {
    let mut task_id: Option<String> = None;
    let mut has_config_flag = false;
    let mut help = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut after_double_dash = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if after_double_dash {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == "-h" || arg == "--help" {
            help = true;
            i += 1;
            continue;
        }
        if arg == "--task-id" {
            i += 1;
            let value = args
                .get(i)
                .ok_or_else(|| "flag needs an argument: --task-id".to_owned())?;
            task_id = Some(value.clone());
            i += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--task-id=") {
            task_id = Some(value.to_owned());
            i += 1;
            continue;
        }
        if let Some(consumed) = consume_global_flag(args, i)? {
            if consumed.help {
                help = true;
            }
            if consumed.config {
                has_config_flag = true;
            }
            i += consumed.advance;
            continue;
        }
        if arg.starts_with("--") {
            let name = arg.split('=').next().unwrap_or(arg);
            return Err(format!("unknown flag: {name}"));
        }
        if arg.starts_with('-') && arg != "-" {
            let ch = arg.chars().nth(1).unwrap_or('-');
            return Err(format!("unknown shorthand flag: '{ch}' in {arg}"));
        }
        positionals.push(arg.to_owned());
        i += 1;
    }

    if help {
        return Ok(ParsedAction::Help);
    }
    if positionals.len() != 1 {
        return Err(format!("accepts 1 arg(s), received {}", positionals.len()));
    }
    let Some(task_id) = task_id else {
        return Err("required flag(s) \"task-id\" not set".to_owned());
    };

    Ok(ParsedAction::Run {
        sandbox: positionals.remove(0),
        task_id,
        has_config_flag,
    })
}

struct GlobalFlagResult {
    advance: usize,
    help: bool,
    config: bool,
}

fn consume_global_flag(args: &[String], index: usize) -> Result<Option<GlobalFlagResult>, String> {
    let arg = args[index].as_str();
    match arg {
        "--config" => {
            if args.get(index + 1).is_none() {
                return Err("flag needs an argument: --config".to_owned());
            }
            Ok(Some(GlobalFlagResult {
                advance: 2,
                help: false,
                config: true,
            }))
        }
        _ if arg.starts_with("--config=") => Ok(Some(GlobalFlagResult {
            advance: 1,
            help: false,
            config: true,
        })),
        "--output" => {
            if args.get(index + 1).is_none() {
                return Err("flag needs an argument: --output".to_owned());
            }
            Ok(Some(GlobalFlagResult {
                advance: 2,
                help: false,
                config: false,
            }))
        }
        _ if arg.starts_with("--output=") => Ok(Some(GlobalFlagResult {
            advance: 1,
            help: false,
            config: false,
        })),
        "--verbose" => Ok(Some(GlobalFlagResult {
            advance: 1,
            help: false,
            config: false,
        })),
        _ if arg.starts_with("--verbose=") => {
            let value = &arg["--verbose=".len()..];
            parse_go_bool(value)
                .ok_or_else(|| format!("invalid argument {value:?} for \"-v, --verbose\" flag"))?;
            Ok(Some(GlobalFlagResult {
                advance: 1,
                help: false,
                config: false,
            }))
        }
        _ if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 => {
            let mut help = false;
            for (offset, ch) in arg[1..].char_indices() {
                match ch {
                    'v' => continue,
                    'h' => {
                        help = true;
                        continue;
                    }
                    'o' => {
                        let rest = &arg[1 + offset + ch.len_utf8()..];
                        if !rest.is_empty() {
                            return Ok(Some(GlobalFlagResult {
                                advance: 1,
                                help,
                                config: false,
                            }));
                        }
                        if args.get(index + 1).is_none() {
                            return Err("flag needs an argument: 'o' in -o".to_owned());
                        }
                        return Ok(Some(GlobalFlagResult {
                            advance: 2,
                            help,
                            config: false,
                        }));
                    }
                    _ => return Err(format!("unknown shorthand flag: '{ch}' in {arg}")),
                }
            }
            Ok(Some(GlobalFlagResult {
                advance: 1,
                help,
                config: false,
            }))
        }
        _ => Ok(None),
    }
}

fn parse_go_bool(value: &str) -> Option<bool> {
    match value {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

fn write_json_payload(out: &mut dyn Write, value: &Value) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    for ch in text.chars() {
        match ch {
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => write!(out, "\\u{:04x}", ch as u32)?,
            _ => write!(out, "{ch}")?,
        }
    }
    writeln!(out)
}

fn write_help(out: &mut dyn Write) -> io::Result<()> {
    write!(
        out,
        "Inspect host-verified MCP approvals and execution outcomes\n\n\
Usage:\n  \
noca mcp audit <sandbox> --task-id <id> [flags]\n\n\
Flags:\n  \
-h, --help             help for audit\n      \
--task-id string   Task identifier\n\n\
Global Flags:\n      \
--config string   config file (default ~/.noca/config.yaml)\n  \
-o, --output string   output format (text|json) (default \"text\")\n  \
-v, --verbose         verbose output\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempHome {
        path: PathBuf,
    }

    impl TempHome {
        fn new(label: &str) -> Self {
            let pid = std::process::id();
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("noca-audit-test-{label}-{pid}-{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join(".noca/mcp")).expect("create .noca/mcp");
            fs::set_permissions(path.join(".noca"), fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(path.join(".noca/mcp"), fs::Permissions::from_mode(0o700)).unwrap();
            Self { path }
        }

        fn env(&self) -> HashMap<&'static str, String> {
            let mut env = HashMap::new();
            env.insert("HOME", self.path.display().to_string());
            env
        }

        fn noca_dir(&self) -> PathBuf {
            self.path.join(".noca")
        }

        fn mcp_dir(&self) -> PathBuf {
            self.noca_dir().join("mcp")
        }

        fn write_sandboxes(&self, yaml: &str) {
            fs::write(self.noca_dir().join("sandboxes.yaml"), yaml).unwrap();
        }

        fn write_servers(&self, yaml: &str) {
            fs::write(self.mcp_dir().join("servers.yaml"), yaml).unwrap();
        }

        fn init_ledger(&self, key: &[u8; 32], rows: &[(&str, &str, &Value)]) -> PathBuf {
            let control = self.mcp_dir().join("relay-control");
            fs::create_dir_all(&control).unwrap();
            fs::set_permissions(&control, fs::Permissions::from_mode(0o700)).unwrap();

            let key_path = control.join("key");
            fs::write(&key_path, fernet::base64url_encode(key)).unwrap();
            fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).unwrap();

            let db_path = control.join("authorization.sqlite3");
            let mut sql = String::from(
                "CREATE TABLE records(kind TEXT, id TEXT, payload BLOB, PRIMARY KEY(kind,id));\n",
            );
            for (kind, id, value) in rows.iter() {
                let envelope = serde_json::json!({
                    "kind": kind,
                    "id": id,
                    "value": value,
                });
                let plain = serde_json::to_vec(&envelope).unwrap();
                let sealed = fernet::seal(key, &plain);
                let hex = fernet::hex_encode_lower(&sealed);
                sql.push_str(&format!(
                    "INSERT INTO records(kind, id, payload) VALUES ('{kind}', '{id}', X'{hex}');\n"
                ));
            }
            rusqlite::Connection::open(&db_path)
                .unwrap()
                .execute_batch(&sql)
                .unwrap();
            fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600)).unwrap();
            control
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_owned()).collect()
    }

    fn invoke(args: &[&str], env: &HashMap<&'static str, String>) -> (i32, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_env_and_io(&s(args), |name| env.get(name).cloned(), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn write_raw_db_row(control: &Path, kind: &str, id: &str, payload: &[u8]) {
        let db_path = control.join("authorization.sqlite3");
        let hex = fernet::hex_encode_lower(payload);
        let sql = format!(
            "INSERT OR REPLACE INTO records(kind, id, payload) VALUES ('{kind}', '{id}', X'{hex}');"
        );
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute_batch(&sql)
            .unwrap();
    }

    #[test]
    fn help_and_flag_validation() {
        let empty = HashMap::new();
        let (code, out, err) = invoke(&["--help"], &empty);
        assert_eq!(code, 0);
        assert!(out.contains("noca mcp audit <sandbox> --task-id <id> [flags]"));
        assert!(err.is_empty());

        for (args, expected) in [
            (vec![], "Error: accepts 1 arg(s), received 0\n"),
            (vec!["a", "b"], "Error: accepts 1 arg(s), received 2\n"),
            (vec!["sb1"], "Error: required flag(s) \"task-id\" not set\n"),
            (
                vec!["sb1", "--task-id"],
                "Error: flag needs an argument: --task-id\n",
            ),
            (
                vec!["sb1", "--bogus", "--task-id", "t1"],
                "Error: unknown flag: --bogus\n",
            ),
            (
                vec!["sb1", "-x", "--task-id", "t1"],
                "Error: unknown shorthand flag: 'x' in -x\n",
            ),
            (
                vec!["sb1", "--verbose=nope", "--task-id", "t1"],
                "Error: invalid argument \"nope\" for \"-v, --verbose\" flag\n",
            ),
        ] {
            let (code, out, err) = invoke(&args, &empty);
            assert_eq!(code, 1, "args={args:?}");
            assert!(out.is_empty(), "args={args:?}");
            assert_eq!(err, expected, "args={args:?}");
        }

        let (code, out, err) = invoke(&["sb1", "--task-id", "t1"], &empty);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert_eq!(err, "$HOME is not defined\n");
    }

    #[test]
    fn broker_gating_for_sandbox_and_mcp_registry() {
        let home = TempHome::new("gating");
        let env = home.env();

        // Missing sandboxes.yaml
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert_eq!(
            err,
            "Error: sandbox \"sb1\" was not found in the local registry\n"
        );

        // Non-native runtime
        home.write_sandboxes(
            "sandboxes:\n  - id: codex1\n    agent_runtime: codex\n  - id: nat1\n    agent_runtime: native\n  - id: link1\n    agent_runtime: native\n    linked_vm: vm-1\n",
        );
        let (code, _, err) = invoke(&["codex1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: no host MCP registrations\n");

        // Native without servers and without linked_vm
        let (code, _, err) = invoke(&["nat1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: no host MCP registrations\n");

        // Agent-only and relay routes do not enable broker
        home.write_servers(
            "servers:\n  remote:\n    url: https://example.com/mcp\n    execution_host: agent\n  relayed:\n    relay:\n      socket: /sandbox/.noca/mcp/relay/socket\n      server: relayed\n",
        );
        let (code, _, err) = invoke(&["nat1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: no host MCP registrations\n");

        // Linked VM enables broker even without host servers; missing relay-control returns empty audit without creating files
        let (code, out, err) = invoke(&["link1", "--task-id", "t1"], &env);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({"calls": [], "denials": [], "scope": null})
        );
        assert!(!home.mcp_dir().join("relay-control").exists());

        // Loopback, oauth, env_vars, headers_env, credentials, or host execution enable broker
        for yaml in [
            "servers:\n  local:\n    url: http://localhost:8080/mcp\n",
            "servers:\n  local:\n    url: http://127.0.0.1:8080/mcp\n",
            "servers:\n  local:\n    url: http://[::1]:8080/mcp\n",
            "servers:\n  local:\n    url: https://example.com/mcp\n    oauth:\n      scopes: [read]\n",
            "servers:\n  local:\n    url: https://example.com/mcp\n    execution_host: host\n",
            "servers:\n  local:\n    url: https://example.com/mcp\n    headers_env:\n      X-Key: KEY_ENV\n",
            "servers:\n  local:\n    command: npx\n    env_vars:\n      TOK: TOK\n",
            "servers:\n  local:\n    url: https://example.com/mcp\n    authorization: Bearer canary\n    execution_host: agent\n",
        ] {
            home.write_servers(yaml);
            let (code, out, err) = invoke(&["nat1", "--task-id", "t1"], &env);
            assert_eq!(code, 0, "yaml={yaml}");
            assert!(err.is_empty(), "yaml={yaml}");
            assert_eq!(
                serde_json::from_str::<Value>(&out).unwrap(),
                serde_json::json!({"calls": [], "denials": [], "scope": null}),
                "yaml={yaml}"
            );
        }
    }

    #[test]
    fn reads_filters_sorts_and_escapes_encrypted_ledger() {
        let home = TempHome::new("full-ledger");
        let env = home.env();
        home.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home.write_servers("servers:\n  docs:\n    url: http://127.0.0.1:9999/mcp\n");

        let key = [0x42u8; 32];
        let scope_key = ledger::scope_id("sb1", "task-1");
        let scope_val = serde_json::json!({
            "target": "sb1",
            "task": "task-1",
            "kind": "task",
            "revoked": false,
            "approve_tools": false
        });
        let call_b = serde_json::json!({
            "target": "sb1",
            "task": "task-1",
            "call_id": "c2",
            "tool": "mcp_docs_search",
            "args": {"q": "<tag>&\u{2028}café"},
            "state": "completed"
        });
        let call_a = serde_json::json!({
            "target": "sb1",
            "task": "task-1",
            "call_id": "c1",
            "state": "authorized"
        });
        let call_other = serde_json::json!({
            "target": "sb1",
            "task": "other-task",
            "call_id": "c0",
            "state": "pending"
        });
        let denial_1 = serde_json::json!({
            "target": "sb1",
            "task": "task-1",
            "reason": "policy"
        });
        let denial_other = serde_json::json!({
            "target": "sb2",
            "task": "task-1",
            "reason": "other"
        });
        home.init_ledger(
            &key,
            &[
                ("scope", &scope_key, &scope_val),
                ("call", "b-id", &call_b),
                ("call", "a-id", &call_a),
                ("call", "other-id", &call_other),
                ("denial", "d1", &denial_1),
                ("denial", "d0", &denial_other),
            ],
        );

        let (code, out, err) = invoke(&["-vo", "json", "sb1", "--task-id=task-1"], &env);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert!(out.contains(r"\u003ctag\u003e\u0026\u2028café"));
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["scope"], scope_val);
        assert_eq!(parsed["calls"], serde_json::json!([call_a, call_b]));
        assert_eq!(parsed["denials"], serde_json::json!([denial_1]));

        // Explicit empty task-id works and yields scope: null with empty arrays.
        let (code, out, err) = invoke(&["sb1", "--task-id", ""], &env);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            serde_json::json!({"calls": [], "denials": [], "scope": null})
        );
    }

    #[test]
    fn rejects_key_references_permissions_symlinks_and_corruption() {
        let home = TempHome::new("security");
        let env = home.env();
        home.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home.write_servers("servers:\n  docs:\n    url: http://127.0.0.1:9999/mcp\n");

        let key = [0x33u8; 32];
        let control = home.init_ledger(&key, &[]);

        // NCU1 key reference must fail without leaking the reference.
        let fake_ref = format!(
            "NCU1:ncu1:{}:mcp-key:{}:{}\n",
            "a".repeat(32),
            "b".repeat(64),
            "c".repeat(32)
        );
        fs::write(control.join("key"), &fake_ref).unwrap();
        let (code, out, err) = invoke(&["sb1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(err.contains("mcp_credential_backend_unavailable"));
        assert!(!err.contains("ncu1:"));

        // Restore valid key, check duplicate JSON keys rejected.
        fs::write(control.join("key"), fernet::base64url_encode(&key)).unwrap();
        let dup_plain =
            br#"{"kind":"call","id":"dup","value":{"target":"sb1","task":"t1","x":1,"x":2}}"#;
        let dup_sealed = fernet::seal(&key, dup_plain);
        write_raw_db_row(&control, "call", "dup", &dup_sealed);
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: MCP host: mcp_relay_store_corrupt\n");

        // Fresh ledger with mismatched id rejected.
        let home2 = TempHome::new("mismatch");
        let env2 = home2.env();
        home2.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home2.write_servers("servers:\n  docs:\n    url: http://127.0.0.1:9999/mcp\n");
        let control2 = home2.init_ledger(&key, &[]);
        let mismatch = br#"{"kind":"call","id":"wrong","value":{"target":"sb1","task":"t1"}}"#;
        write_raw_db_row(&control2, "call", "right", &fernet::seal(&key, mismatch));
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env2);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: MCP host: mcp_relay_store_corrupt\n");

        // Loose key permissions rejected.
        let home3 = TempHome::new("perms");
        let env3 = home3.env();
        home3.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home3.write_servers("servers:\n  docs:\n    url: http://127.0.0.1:9999/mcp\n");
        let control3 = home3.init_ledger(&key, &[]);
        fs::set_permissions(control3.join("key"), fs::Permissions::from_mode(0o644)).unwrap();
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env3);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: MCP host: mcp_relay_configuration_error\n");

        // Loose sidecar permissions rejected.
        fs::set_permissions(control3.join("key"), fs::Permissions::from_mode(0o600)).unwrap();
        let wal = control3.join("authorization.sqlite3-wal");
        fs::write(&wal, b"").unwrap();
        fs::set_permissions(&wal, fs::Permissions::from_mode(0o644)).unwrap();
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env3);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: MCP host: mcp_relay_configuration_error\n");
        fs::remove_file(&wal).unwrap();

        // Symlinked key rejected.
        let ext = home3.path.join("real-key");
        fs::rename(control3.join("key"), &ext).unwrap();
        std::os::unix::fs::symlink(&ext, control3.join("key")).unwrap();
        let (code, _, err) = invoke(&["sb1", "--task-id", "t1"], &env3);
        assert_eq!(code, 1);
        assert_eq!(err, "Error: MCP host: mcp_relay_configuration_error\n");

        // Malformed YAML must not leak secret canary.
        let home4 = TempHome::new("yaml-canary");
        let env4 = home4.env();
        home4.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home4.write_servers("servers: [SECRET_CANARY_123");
        let (code, out, err) = invoke(&["sb1", "--task-id", "t1"], &env4);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(!err.contains("SECRET_CANARY_123"));
        assert!(err.contains("invalid YAML"));
    }

    #[test]
    fn scope_id_matches_canonical_sha256() {
        // sha256(b'["sb1","task-1"]')
        assert_eq!(
            ledger::scope_id("sb1", "task-1"),
            "36f25334e795c8dc66cd93d00d70fa34f55225dc815e547ebea1f6633ac2fd43"
        );
    }

    #[test]
    fn config_flag_allows_credential_root_without_home() {
        let home = TempHome::new("cred-root");
        home.write_sandboxes("sandboxes:\n  - id: sb1\n    agent_runtime: native\n");
        home.write_servers("servers:\n  docs:\n    url: http://localhost/mcp\n");

        let mut env = HashMap::new();
        env.insert(
            "NOCA_CREDENTIAL_ROOT",
            home.noca_dir().display().to_string(),
        );
        let (code, out, err) = invoke(&["--config", "/unused", "sb1", "--task-id", "t1"], &env);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            serde_json::json!({"calls": [], "denials": [], "scope": null})
        );
    }
}
