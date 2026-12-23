// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("noca-transfer-diff-{label}-{pid}-{seq}"));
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

fn noca_go_path() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidate = manifest_dir.join("../../../noca-go");
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn run_go(
    bin: &Path,
    args: &[&str],
    home: &Path,
    extra_root: Option<&Path>,
) -> (i32, String, String) {
    let mut cmd = Command::new(bin);
    cmd.arg("transfer").args(args).env_clear().env("HOME", home);
    if let Some(root) = extra_root {
        cmd.env("NOCA_CREDENTIAL_ROOT", root);
    }
    let output = cmd.output().expect("execute noca-go");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8(output.stdout).expect("go stdout utf8"),
        String::from_utf8(output.stderr).expect("go stderr utf8"),
    )
}

fn run_rs(args: &[&str], home: &Path, extra_root: Option<&Path>) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let home_str = home.to_string_lossy().into_owned();
    let root_str = extra_root.map(|p| p.to_string_lossy().into_owned());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = noca_transfer::run_with_env_and_io(
        &args,
        |key| match key {
            "HOME" => Some(home_str.clone()),
            "NOCA_CREDENTIAL_ROOT" => root_str.clone(),
            _ => None,
        },
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).expect("rs stdout utf8"),
        String::from_utf8(err).expect("rs stderr utf8"),
    )
}

#[test]
fn matches_noca_go_on_disposable_home() {
    let Some(go_bin) = noca_go_path() else {
        eprintln!("skipping differential test: ../noca-go not found");
        return;
    };

    let tmp = TempDir::new("oracle");
    let home = tmp.path().join("home");
    let transfers = home
        .join(".noca")
        .join("mcp")
        .join("relay-control")
        .join("transfers");
    fs::create_dir_all(&transfers).unwrap();

    let id1 = "1".repeat(64);
    let id2 = "2".repeat(64);
    let id3 = "a".repeat(64);
    let id4 = "b".repeat(64);
    let id5 = "c".repeat(64);
    let id_upper = "A".repeat(64);

    let write = |id: &str, content: &str| {
        let d = transfers.join(id);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("record.json"), content).unwrap();
        d
    };

    write(
        &id1,
        &format!(
            r#"{{"transfer_id":"{id1}","scope":"{}","target":"sb1","task":"t1","binding":"vm1","request":{{"direction":"download","source":"dir","destination":"/tmp/dl","overwrite":false,"transfer_id":""}},"entries":null,"state":"ready","destination":"/tmp/dl","backup":"","updated":1699999999}}"#,
            "s".repeat(64)
        ),
    );
    write(
        &id2,
        &format!(
            r#"{{"transfer_id":"{id2}","scope":"{}","target":"sb1","task":"t2","binding":"vm1","request":{{"direction":"upload","source":"a\bb\fc\u2028d\u2029e<>&","destination":"out.txt","overwrite":true,"transfer_id":""}},"entries":[{{"path":".","directory":false,"size":5,"sha256":"{}"}}],"state":"completed","destination":"/vm/out.txt","backup":"/vm/.backup-{id2}","updated":1700000000}}"#,
            "s".repeat(64),
            "f".repeat(64)
        ),
    );
    let d3 = write(
        &id3,
        &format!(
            r#"{{"transfer_id":"{id3}","scope":"{}","target":"sb1","task":"t1","binding":"vm1","request":{{"direction":"upload","source":"x","destination":"y","overwrite":false,"transfer_id":""}},"entries":[],"state":"publishing","destination":"y","updated":1700000001}}"#,
            "s".repeat(64)
        ),
    );
    write(&id4, "{invalid json");
    write(
        &id5,
        &format!(
            r#"{{"TRANSFER_ID":"{id5}","TARGET":"sb1","TASK":"t3","ENTRIES":[null],"STATE":"completed","EXTRA":[1,2,3]}}"#
        ),
    );
    write(
        &id_upper,
        &format!(
            r#"{{"transfer_id":"{id_upper}","target":"sb1","task":"t1","state":"completed"}}"#
        ),
    );

    // Symlink dir must be ignored by both Go and Rust.
    #[cfg(unix)]
    {
        let sym_target = tmp.path().join("sym-target");
        fs::create_dir_all(&sym_target).unwrap();
        let id_sym = "d".repeat(64);
        fs::write(
            sym_target.join("record.json"),
            format!(
                r#"{{"transfer_id":"{id_sym}","target":"sb1","task":"t1","state":"completed"}}"#
            ),
        )
        .unwrap();
        std::os::unix::fs::symlink(&sym_target, transfers.join(id_sym)).unwrap();
    }

    // Hold lock on id3 first to test live publishing parity across Go and Rust.
    let lock_path = d3.join("publication.lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    lock.try_lock().unwrap();

    for args in [
        vec!["list", "sb1"],
        vec!["status", "sb1", "--transfer-id", id3.as_str()],
    ] {
        assert_eq!(
            run_rs(&args, &home, None),
            run_go(&go_bin, &args, &home, None),
            "locked mismatch for {args:?}"
        );
    }

    drop(lock);

    let cases: Vec<Vec<&str>> = vec![
        vec![],
        vec!["--help"],
        vec!["-h"],
        vec!["unknown"],
        vec!["help"],
        vec!["help", "list"],
        vec!["help", "bogus"],
        vec!["list", "--help"],
        vec!["list", "-vh", "sb1"],
        vec!["status", "--help"],
        vec!["status", "-h"],
        vec!["list", "sb1"],
        vec!["list", "sb1", "--task-id", "t1"],
        vec!["list", "sb1", "--task-id", ""],
        vec!["list", "sb1", "--task-id", "missing"],
        vec!["list", "--task-id=t2", "sb1"],
        vec!["list", "other-sandbox"],
        vec!["list", "--", "-sb"],
        vec!["list", "sb1", "-o", "text"],
        vec!["list", "sb1", "-o", "json"],
        vec!["list", "sb1", "-v"],
        vec!["list", "sb1", "--config", "/nonexistent"],
        vec!["list"],
        vec!["list", "a", "b"],
        vec!["list", "--", "sb", "extra"],
        vec!["list", "--transfer-id", "x", "sb1"],
        vec!["list", "-x", "sb1"],
        vec!["list", "--bad", "sb1"],
        vec!["list", "--task-id"],
        vec!["list", "sb1", "-o"],
        vec!["list", "sb1", "--config"],
        vec!["status"],
        vec!["status", "a", "b"],
        vec!["status", "sb1"],
        vec!["status", "sb1", "--transfer-id", ""],
        vec!["status", "sb1", "--transfer-id=bad"],
        vec!["status", "sb1", "--transfer-id", id2.as_str()],
        vec![
            "status",
            "sb1",
            "--transfer-id",
            id2.as_str(),
            "--task-id",
            "t1",
        ],
        vec![
            "status",
            "sb1",
            "--transfer-id",
            id2.as_str(),
            "--task-id",
            "t2",
        ],
        vec![
            "status",
            "sb1",
            "--transfer-id",
            id2.as_str(),
            "--transfer-id",
            id1.as_str(),
        ],
        vec!["status", "sb1", "--transfer-id", id3.as_str()],
        vec!["status", "sb1", "--transfer-id"],
    ];

    for args in cases {
        let got = run_rs(&args, &home, None);
        let want = run_go(&go_bin, &args, &home, None);
        assert_eq!(got, want, "mismatch for args={args:?}");
    }

    // Verify NOCA_CREDENTIAL_ROOT parity as well.
    let alt_root = tmp.path().join("alt-root");
    let alt_dir = alt_root
        .join("mcp")
        .join("relay-control")
        .join("transfers")
        .join(&id1);
    fs::create_dir_all(&alt_dir).unwrap();
    fs::write(
        alt_dir.join("record.json"),
        format!(r#"{{"transfer_id":"{id1}","target":"alt-sb","task":"t","state":"completed"}}"#),
    )
    .unwrap();
    assert_eq!(
        run_rs(&["list", "alt-sb"], &home, Some(&alt_root)),
        run_go(&go_bin, &["list", "alt-sb"], &home, Some(&alt_root)),
        "NOCA_CREDENTIAL_ROOT mismatch"
    );

    // Ensure id3 record.json was never modified by inspection.
    assert!(
        fs::read_to_string(d3.join("record.json"))
            .unwrap()
            .contains(r#""state":"publishing""#)
    );
}
