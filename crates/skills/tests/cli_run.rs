// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "noca-skills-it-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp home");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn public_run_installs_and_uninstalls_inside_temp_home() {
    const CHILD_FLAG: &str = "NOCA_SKILLS_CHILD_HOME";
    if let Ok(home_str) = std::env::var(CHILD_FLAG) {
        let home = PathBuf::from(&home_str);
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));

        let code = noca_skills::run(&[
            "install".to_string(),
            "--agent".to_string(),
            "codex".to_string(),
        ]);
        assert_eq!(code, 0);
        let skill_md = home.join(".codex/skills/noca-cli/SKILL.md");
        assert!(
            skill_md.exists(),
            "expected installed {}",
            skill_md.display()
        );
        assert!(!home.join(".claude/skills/noca-cli").exists());
        assert!(!home.join(".agents/skills/noca-cli").exists());

        let code = noca_skills::run(&[
            "uninstall".to_string(),
            "--agent".to_string(),
            "codex".to_string(),
        ]);
        assert_eq!(code, 0);
        assert!(!home.join(".codex/skills/noca-cli").exists());
        return;
    }

    let temp_home = TempDir::new("public-run");
    let exe = std::env::current_exe().expect("current test exe");
    let output = Command::new(exe)
        .arg("--exact")
        .arg("public_run_installs_and_uninstalls_inside_temp_home")
        .arg("--nocapture")
        .env("HOME", &temp_home.0)
        .env(CHILD_FLAG, &temp_home.0)
        .output()
        .expect("spawn child test");

    assert!(
        output.status.success(),
        "child failed: status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!(
        "Installed Codex Skill at {}",
        temp_home.0.join(".codex/skills/noca-cli").display()
    )));
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!(
        "Uninstalled Codex Skill at {}",
        temp_home.0.join(".codex/skills/noca-cli").display()
    )));
}
