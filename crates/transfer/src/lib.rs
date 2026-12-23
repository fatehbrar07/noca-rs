// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Read-only Rust compatibility layer for `noca transfer list` and
//! `noca transfer status` (`cmd/transfer.go` and `internal/vmtransfer`).

#![forbid(unsafe_code)]

pub mod broker;
pub mod json;

use std::io::{self, Write};
use std::path::PathBuf;

pub use broker::{Broker, Entry, Record, Request, valid_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subcommand {
    List,
    Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpTopic {
    Root,
    List,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedAction {
    Help(HelpTopic),
    Run {
        subcommand: Subcommand,
        sandbox: String,
        task_id: String,
        transfer_id: String,
        has_config_flag: bool,
    },
}

/// Executes the `noca transfer` command using arguments AFTER `transfer`.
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

/// Executes `noca transfer` with an explicit transfers directory and output
/// writers. Useful for isolated tests without modifying global environment.
pub fn run_with_io(
    args: &[String],
    transfers_dir: Result<PathBuf, String>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    run_inner(args, |_| transfers_dir.clone(), stdout, stderr)
}

/// Executes `noca transfer` using the supplied environment lookup function
/// (honoring `NOCA_CREDENTIAL_ROOT` and `HOME` via `noca-config`).
pub fn run_with_env_and_io<F>(
    args: &[String],
    get_env: F,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32
where
    F: Fn(&str) -> Option<String>,
{
    run_inner(
        args,
        |has_config_flag| resolve_transfers_dir(&get_env, has_config_flag),
        stdout,
        stderr,
    )
}

fn run_inner<R>(
    args: &[String],
    resolve_dir: R,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32
where
    R: FnOnce(bool) -> Result<PathBuf, String>,
{
    let action = match parse_args(args) {
        Ok(action) => action,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    let (subcommand, sandbox, task_id, transfer_id, has_config_flag) = match action {
        ParsedAction::Help(topic) => {
            if let Err(err) = write_help(stdout, topic) {
                let _ = writeln!(stderr, "Error: {err}");
                return 1;
            }
            return 0;
        }
        ParsedAction::Run {
            subcommand,
            sandbox,
            task_id,
            transfer_id,
            has_config_flag,
        } => (subcommand, sandbox, task_id, transfer_id, has_config_flag),
    };

    let transfers_dir = match resolve_dir(has_config_flag) {
        Ok(dir) => dir,
        Err(err) => {
            let _ = writeln!(stderr, "{err}");
            return 1;
        }
    };

    let broker = Broker::new(transfers_dir);
    let records = match broker.list(&sandbox, &task_id) {
        Ok(records) => records,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    let write_res = match subcommand {
        Subcommand::List => json::write_records_json(stdout, &records),
        Subcommand::Status => {
            if transfer_id.is_empty() {
                let _ = writeln!(stderr, "Error: --transfer-id is required");
                return 1;
            }
            let Some(record) = records.iter().find(|r| r.id == transfer_id) else {
                let _ = writeln!(stderr, "Error: transfer not found for this sandbox");
                return 1;
            };
            json::write_record_json(stdout, record)
        }
    };

    if let Err(err) = write_res {
        let _ = writeln!(stderr, "Error: {err}");
        return 1;
    }

    0
}

fn resolve_transfers_dir<F>(get_env: &F, has_config_flag: bool) -> Result<PathBuf, String>
where
    F: Fn(&str) -> Option<String>,
{
    // Match cmd/root.go initConfig(): without --config, require HOME on Unix
    // even when NOCA_CREDENTIAL_ROOT is unset (and return Go's message format).
    if !has_config_flag
        && let Err(noca_config::ConfigError::MissingHomeDir) =
            noca_config::default_cli_config_path_with(get_env)
    {
        return Err(missing_home_message().to_owned());
    }

    let registry = match noca_config::ConfigPaths::try_from_env_with(get_env) {
        Ok(paths) => paths.mcp_servers_registry_path(),
        Err(_) => {
            noca_config::ConfigPaths::from_root(noca_config::DIR_NAME).mcp_servers_registry_path()
        }
    };
    let parent = registry
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    Ok(parent.join("relay-control").join("transfers"))
}

fn missing_home_message() -> &'static str {
    #[cfg(windows)]
    {
        "%userprofile% is not defined"
    }
    #[cfg(not(windows))]
    {
        "$HOME is not defined"
    }
}

fn parse_args(args: &[String]) -> Result<ParsedAction, String> {
    let subcommand = match args.first().map(String::as_str) {
        Some("list") => Some(Subcommand::List),
        Some("status") => Some(Subcommand::Status),
        _ => None,
    };

    let (subcommand, flag_args) = match subcommand {
        Some(sub) => (sub, &args[1..]),
        None => {
            // Check for global flags errors on root `transfer` before printing root help.
            let mut i = 0;
            while i < args.len() {
                let arg = args[i].as_str();
                if arg == "--" {
                    break;
                }
                if arg == "-h" || arg == "--help" {
                    return Ok(ParsedAction::Help(HelpTopic::Root));
                }
                if let Some(consumed) = consume_global_flag(args, i)? {
                    if consumed.help {
                        return Ok(ParsedAction::Help(HelpTopic::Root));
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
                // Match Cobra: unrecognized subcommand (including `transfer help ...`)
                // displays root `transfer` help and exits 0.
                return Ok(ParsedAction::Help(HelpTopic::Root));
            }
            return Ok(ParsedAction::Help(HelpTopic::Root));
        }
    };

    let mut task_id = String::new();
    let mut transfer_id = String::new();
    let mut has_config_flag = false;
    let mut help = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut after_double_dash = false;

    let mut i = 0;
    while i < flag_args.len() {
        let arg = flag_args[i].as_str();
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
            let value = flag_args
                .get(i)
                .ok_or_else(|| "flag needs an argument: --task-id".to_owned())?;
            task_id = value.clone();
            i += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--task-id=") {
            task_id = value.to_owned();
            i += 1;
            continue;
        }
        if subcommand == Subcommand::Status {
            if arg == "--transfer-id" {
                i += 1;
                let value = flag_args
                    .get(i)
                    .ok_or_else(|| "flag needs an argument: --transfer-id".to_owned())?;
                transfer_id = value.clone();
                i += 1;
                continue;
            }
            if let Some(value) = arg.strip_prefix("--transfer-id=") {
                transfer_id = value.to_owned();
                i += 1;
                continue;
            }
        }
        if let Some(consumed) = consume_global_flag(flag_args, i)? {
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
        let topic = match subcommand {
            Subcommand::List => HelpTopic::List,
            Subcommand::Status => HelpTopic::Status,
        };
        return Ok(ParsedAction::Help(topic));
    }

    if positionals.len() != 1 {
        return Err(format!("accepts 1 arg(s), received {}", positionals.len()));
    }

    Ok(ParsedAction::Run {
        subcommand,
        sandbox: positionals.remove(0),
        task_id,
        transfer_id,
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
                    _ => {
                        return Err(format!("unknown shorthand flag: '{ch}' in {arg}"));
                    }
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

fn write_help(out: &mut dyn Write, topic: HelpTopic) -> io::Result<()> {
    match topic {
        HelpTopic::Root => write!(
            out,
            "Inspect host-managed file and folder transfers\n\n\
Usage:\n  \
noca transfer [command]\n\n\
Available Commands:\n  \
list        \n  \
status      \n\n\
Flags:\n  \
-h, --help   help for transfer\n\n\
Global Flags:\n      \
--config string   config file (default ~/.noca/config.yaml)\n  \
-o, --output string   output format (text|json) (default \"text\")\n  \
-v, --verbose         verbose output\n\n\
Use \"noca transfer [command] --help\" for more information about a command.\n"
        ),
        HelpTopic::List => write!(
            out,
            "Usage:\n  \
noca transfer list <sandbox> [flags]\n\n\
Flags:\n  \
-h, --help             help for list\n      \
--task-id string   Filter by task ID\n\n\
Global Flags:\n      \
--config string   config file (default ~/.noca/config.yaml)\n  \
-o, --output string   output format (text|json) (default \"text\")\n  \
-v, --verbose         verbose output\n"
        ),
        HelpTopic::Status => write!(
            out,
            "Usage:\n  \
noca transfer status <sandbox> [flags]\n\n\
Flags:\n  \
-h, --help                 help for status\n      \
--task-id string       Filter by task ID\n      \
--transfer-id string   Transfer ID\n\n\
Global Flags:\n      \
--config string   config file (default ~/.noca/config.yaml)\n  \
-o, --output string   output format (text|json) (default \"text\")\n  \
-v, --verbose         verbose output\n"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let pid = std::process::id();
            let seq = TEST_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("noca-transfer-test-{label}-{pid}-{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn write_record(dir: &Path, id: &str, body: &str) -> PathBuf {
        let rec_dir = dir.join(id);
        fs::create_dir_all(&rec_dir).expect("create record dir");
        fs::write(rec_dir.join("record.json"), body).expect("write record.json");
        rec_dir
    }

    #[test]
    fn valid_id_accepts_only_64_lowercase_hex_chars() {
        assert!(valid_id(&"0".repeat(64)));
        assert!(valid_id(&"abcdef01".repeat(8)));
        assert!(!valid_id(""));
        assert!(!valid_id(&"a".repeat(63)));
        assert!(!valid_id(&"a".repeat(65)));
        assert!(!valid_id(&"A".repeat(64)));
        assert!(!valid_id(&format!("{}g", "a".repeat(63))));
    }

    #[test]
    fn list_missing_directory_returns_empty_array() {
        let tmp = TempDir::new("missing");
        let missing = tmp.path().join("does-not-exist");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_io(&s(&["list", "sb1"]), Ok(missing), &mut out, &mut err);
        assert_eq!(code, 0);
        assert_eq!(String::from_utf8(out).unwrap(), "[]\n");
        assert!(err.is_empty());
    }

    #[test]
    fn list_filters_sorts_skips_invalid_and_ignores_symlinks() {
        let tmp = TempDir::new("filter-sort");
        let store = tmp.path().join("transfers");
        fs::create_dir_all(&store).unwrap();

        let id1 = "1".repeat(64);
        let id2 = "2".repeat(64);
        let id_other = "3".repeat(64);
        let id_bad_json = "4".repeat(64);
        let id_bad_type = "5".repeat(64);
        let id_upper = "A".repeat(64);

        write_record(
            &store,
            &id2,
            &format!(
                r#"{{"transfer_id":"{id2}","scope":"s","target":"sb1","task":"t2","binding":"vm","request":{{"direction":"upload","source":"a<>&b\u2028c","destination":"out","overwrite":true,"transfer_id":""}},"entries":[{{"path":".","directory":false,"size":5,"sha256":"{}"}}],"state":"completed","destination":"dest","backup":"bak","updated":1700000000}}"#,
                "c".repeat(64)
            ),
        );
        write_record(
            &store,
            &id1,
            &format!(
                r#"{{"TRANSFER_ID":"{id1}","TARGET":"sb1","TASK":"t1","ENTRIES":null,"STATE":"ready","BACKUP":"","EXTRA":{{"nested":[1,2.5,true,null]}}}}"#
            ),
        );
        write_record(
            &store,
            &id_other,
            &format!(
                r#"{{"transfer_id":"{id_other}","target":"sb2","task":"t1","state":"ready"}}"#
            ),
        );
        write_record(&store, &id_bad_json, "{not valid json");
        write_record(
            &store,
            &id_bad_type,
            &format!(r#"{{"transfer_id":"{id_bad_type}","target":"sb1","entries":{{}}}}"#),
        );
        write_record(
            &store,
            &id_upper,
            &format!(r#"{{"transfer_id":"{id_upper}","target":"sb1","state":"completed"}}"#),
        );
        fs::write(store.join("6".repeat(64)), "not a dir").unwrap();

        #[cfg(unix)]
        {
            let ext = tmp.path().join("external");
            fs::create_dir_all(&ext).unwrap();
            let id_sym = "d".repeat(64);
            fs::write(
                ext.join("record.json"),
                format!(r#"{{"transfer_id":"{id_sym}","target":"sb1","state":"completed"}}"#),
            )
            .unwrap();
            std::os::unix::fs::symlink(&ext, store.join(&id_sym)).unwrap();
        }

        let broker = Broker::new(&store);
        let all = broker.list("sb1", "").unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, id1);
        assert_eq!(all[0].entries, None);
        assert_eq!(all[1].id, id2);
        assert_eq!(all[1].backup, "bak");

        let t1 = broker.list("sb1", "t1").unwrap();
        assert_eq!(t1.len(), 1);
        assert_eq!(t1[0].id, id1);

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_io(
            &s(&["list", "sb1", "--task-id=t2"]),
            Ok(store),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(err.is_empty());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(r"\u003c\u003e\u0026"));
        assert!(text.contains(r"\u2028"));
        assert!(text.contains(r#""backup": "bak""#));
    }

    #[test]
    fn observe_publication_distinguishes_live_and_interrupted() {
        let tmp = TempDir::new("observe-pub");
        let store = tmp.path().join("transfers");
        let id = "a".repeat(64);
        let rec_dir = write_record(
            &store,
            &id,
            &format!(
                r#"{{"transfer_id":"{id}","target":"sb1","task":"t1","entries":[],"state":"publishing","updated":42}}"#
            ),
        );

        let lock_path = rec_dir.join("publication.lock");
        let lock_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        lock_file.try_lock().unwrap();

        let broker = Broker::new(&store);
        let live = broker.list("sb1", "t1").unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].state, "publishing");

        drop(lock_file);

        let interrupted = broker.list("sb1", "t1").unwrap();
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].state, "unknown");

        // On-disk record.json must remain unchanged.
        let disk = fs::read_to_string(rec_dir.join("record.json")).unwrap();
        assert!(disk.contains(r#""state":"publishing""#));
    }

    #[test]
    fn observe_publication_rejects_traversal_record_id() {
        let tmp = TempDir::new("observe-traversal");
        let store = tmp.path().join("transfers");
        let dir_id = "f".repeat(64);
        write_record(
            &store,
            &dir_id,
            r#"{"transfer_id":"../outside","target":"sb1","task":"t1","state":"publishing"}"#,
        );
        let broker = Broker::new(&store);
        let err = broker.list("sb1", "").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!tmp.path().join("outside").exists());
    }

    #[test]
    fn status_command_and_errors_match_reference() {
        let tmp = TempDir::new("status");
        let store = tmp.path().join("transfers");
        let id = "b".repeat(64);
        write_record(
            &store,
            &id,
            &format!(
                r#"{{"transfer_id":"{id}","target":"sb1","task":"t2","entries":[],"state":"completed","updated":99}}"#
            ),
        );

        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            run_with_io(
                &s(&["status", "sb1", "--transfer-id", &id, "--task-id", "t2"]),
                Ok(store.clone()),
                &mut out,
                &mut err,
            ),
            0
        );
        assert!(err.is_empty());
        let stdout = std::str::from_utf8(&out).unwrap();
        assert!(stdout.starts_with("{\n"));
        assert!(!stdout.contains("\"backup\""));
        assert!(stdout.contains("\"entries\": []"));

        // Duplicate --transfer-id: last wins.
        out.clear();
        assert_eq!(
            run_with_io(
                &s(&[
                    "status",
                    "sb1",
                    "--transfer-id",
                    "wrong",
                    "--transfer-id",
                    &id
                ]),
                Ok(store.clone()),
                &mut out,
                &mut err,
            ),
            0
        );

        // Wrong task filter -> not found.
        out.clear();
        err.clear();
        assert_eq!(
            run_with_io(
                &s(&["status", "sb1", "--transfer-id", &id, "--task-id", "t1"]),
                Ok(store.clone()),
                &mut out,
                &mut err,
            ),
            1
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "Error: transfer not found for this sandbox\n"
        );

        // Missing --transfer-id.
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            run_with_io(
                &s(&["status", "sb1"]),
                Ok(store.clone()),
                &mut out,
                &mut err
            ),
            1
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "Error: --transfer-id is required\n"
        );

        // Invalid arg count and flag errors.
        for (args, want_err) in [
            (vec!["list"], "Error: accepts 1 arg(s), received 0\n"),
            (
                vec!["list", "a", "b"],
                "Error: accepts 1 arg(s), received 2\n",
            ),
            (vec!["status"], "Error: accepts 1 arg(s), received 0\n"),
            (
                vec!["list", "--transfer-id", "x", "sb1"],
                "Error: unknown flag: --transfer-id\n",
            ),
            (
                vec!["list", "-x", "sb1"],
                "Error: unknown shorthand flag: 'x' in -x\n",
            ),
            (
                vec!["list", "--task-id"],
                "Error: flag needs an argument: --task-id\n",
            ),
            (
                vec!["list", "sb1", "-o"],
                "Error: flag needs an argument: 'o' in -o\n",
            ),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            assert_eq!(
                run_with_io(&s(&args), Ok(store.clone()), &mut out, &mut err),
                1,
                "args={args:?}"
            );
            assert!(out.is_empty());
            assert_eq!(String::from_utf8(err).unwrap(), want_err, "args={args:?}");
        }
    }

    #[test]
    fn help_and_env_resolution() {
        for (args, needle) in [
            (vec![], "Inspect host-managed file and folder transfers"),
            (
                vec!["--help"],
                "Inspect host-managed file and folder transfers",
            ),
            (
                vec!["unknown"],
                "Inspect host-managed file and folder transfers",
            ),
            (
                vec!["help", "list"],
                "Inspect host-managed file and folder transfers",
            ),
            (
                vec!["list", "--help"],
                "noca transfer list <sandbox> [flags]",
            ),
            (
                vec!["list", "-vh", "sb1"],
                "noca transfer list <sandbox> [flags]",
            ),
            (
                vec!["status", "-h"],
                "noca transfer status <sandbox> [flags]",
            ),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_with_env_and_io(&s(&args), |_| None, &mut out, &mut err);
            assert_eq!(code, 0, "args={args:?}");
            assert!(
                String::from_utf8(out).unwrap().contains(needle),
                "args={args:?}"
            );
            assert!(err.is_empty());
        }

        // Missing HOME without --config matches Go initConfig message.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_env_and_io(&s(&["list", "sb1"]), |_| None, &mut out, &mut err);
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("{}\n", missing_home_message())
        );

        // NOCA_CREDENTIAL_ROOT override works with HOME set.
        let tmp = TempDir::new("env-root");
        let alt = tmp.path().join("alt");
        let store = alt.join("mcp").join("relay-control").join("transfers");
        let id = "e".repeat(64);
        write_record(
            &store,
            &id,
            &format!(r#"{{"transfer_id":"{id}","target":"sb-alt","state":"ready"}}"#),
        );
        let alt_str = alt.to_string_lossy().into_owned();
        let home_str = tmp.path().join("home").to_string_lossy().into_owned();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_env_and_io(
            &s(&["list", "sb-alt"]),
            |k| match k {
                "NOCA_CREDENTIAL_ROOT" => Some(alt_str.clone()),
                "HOME" => Some(home_str.clone()),
                _ => None,
            },
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert!(String::from_utf8(out).unwrap().contains("sb-alt"));
    }

    #[test]
    fn json_parser_handles_surrogates_escapes_and_rejects_malformed() {
        let rec = json::parse_record(
            r#"{"request":{"source":"a\bb\fc\u0001d\uD83D\uDE00e<>&\u2028\u2029"},"updated":-9223372036854775808,"entries":[null,{"path":"x","size":42}]}"#,
        )
        .unwrap();
        assert_eq!(rec.updated, i64::MIN);
        assert_eq!(rec.request.source, "a\x08b\x0cc\x01d😀e<>&\u{2028}\u{2029}");
        assert_eq!(rec.entries.as_ref().unwrap().len(), 2);

        let mut out = Vec::new();
        json::write_record_json(&mut out, &rec).unwrap();
        let serialized = String::from_utf8(out).unwrap();
        assert!(
            serialized.contains(r#""source": "a\bb\fc\u0001d😀e\u003c\u003e\u0026\u2028\u2029""#)
        );

        for bad in [
            "",
            "\u{feff}{}",
            "{trailing",
            "{} {}",
            r#"{"updated":1.5}"#,
            r#"{"updated":999999999999999999999999}"#,
            r#"{"entries":"nope"}"#,
            r#"{"state":123}"#,
            r#"{"request":{"overwrite":"true"}}"#,
            "[]",
        ] {
            assert!(
                json::parse_record(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }
}
