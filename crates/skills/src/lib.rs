// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

pub mod installer;

use std::io::{self, Write};
use std::path::PathBuf;

pub use installer::{
    Agent, EMBEDDED_SKILL_FILES, InstallResult, SKILL_NAME, SkillFile, Target, install, targets,
    uninstall,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subcommand {
    Install,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedAction {
    Run {
        subcommand: Subcommand,
        agent: Agent,
        dry_run: bool,
    },
    Help(HelpTopic),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpTopic {
    Root,
    Install,
    Uninstall,
}

/// Executes the `noca agent-skill` command using arguments AFTER `agent-skill`.
pub fn run(args: &[String]) -> i32 {
    let home = resolve_home();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_with_io(args, home, &mut stdout, &mut stderr)
}

/// Executes `agent-skill` with an explicit home directory and output writers.
pub fn run_with_io(
    args: &[String],
    home: Result<PathBuf, String>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let action = match parse_args(args) {
        Ok(action) => action,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    let (subcommand, agent, dry_run) = match action {
        ParsedAction::Help(topic) => {
            if let Err(err) = write_help(stdout, topic) {
                let _ = writeln!(stderr, "Error: {err}");
                return 1;
            }
            return 0;
        }
        ParsedAction::Run {
            subcommand,
            agent,
            dry_run,
        } => (subcommand, agent, dry_run),
    };

    let home = match home {
        Ok(home) => home,
        Err(err) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    let results = match subcommand {
        Subcommand::Install => {
            installer::install(EMBEDDED_SKILL_FILES, SKILL_NAME, &home, agent, dry_run)
        }
        Subcommand::Uninstall => installer::uninstall(&home, agent, dry_run),
    };

    let results = match results {
        Ok(results) => results,
        Err((_partial, err)) => {
            let _ = writeln!(stderr, "Error: {err}");
            return 1;
        }
    };

    if let Err(err) = render_results(stdout, &results) {
        let _ = writeln!(stderr, "Error: {err}");
        return 1;
    }

    0
}

fn resolve_home() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE")
            && !profile.is_empty()
        {
            return Ok(PathBuf::from(profile));
        }
        Err("%userprofile% is not defined".to_string())
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            return Ok(PathBuf::from(home));
        }
        Err("$HOME is not defined".to_string())
    }
}

fn parse_args(args: &[String]) -> Result<ParsedAction, String> {
    let mut agent_raw = "all".to_string();
    let mut dry_run = false;
    let mut help = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut after_double_dash = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if after_double_dash {
            positionals.push(arg);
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

        if arg == "--agent" {
            i += 1;
            let value = args
                .get(i)
                .ok_or_else(|| "flag needs an argument: --agent".to_string())?;
            agent_raw = value.clone();
            i += 1;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--agent=") {
            agent_raw = value.to_string();
            i += 1;
            continue;
        }

        if arg == "--dry-run" {
            dry_run = true;
            i += 1;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--dry-run=") {
            dry_run = parse_go_bool(value)
                .ok_or_else(|| format!("invalid argument {value:?} for \"--dry-run\" flag"))?;
            i += 1;
            continue;
        }

        if arg.starts_with("--") {
            let name = arg.split('=').next().unwrap_or(arg);
            return Err(format!("unknown flag: {name}"));
        }

        if arg.starts_with('-') && arg != "-" {
            return Err(format!("unknown shorthand flag: {arg:?}"));
        }

        positionals.push(arg);
        i += 1;
    }

    if help {
        let topic = match positionals.first().copied() {
            Some("install") => HelpTopic::Install,
            Some("uninstall") => HelpTopic::Uninstall,
            _ => HelpTopic::Root,
        };
        return Ok(ParsedAction::Help(topic));
    }

    let subcommand = match positionals.as_slice() {
        [] => Subcommand::Install,
        ["install"] => Subcommand::Install,
        ["uninstall"] => Subcommand::Uninstall,
        ["help"] => return Ok(ParsedAction::Help(HelpTopic::Root)),
        ["help", "install"] => return Ok(ParsedAction::Help(HelpTopic::Install)),
        ["help", "uninstall"] => return Ok(ParsedAction::Help(HelpTopic::Uninstall)),
        ["help", other, ..] => {
            return Err(format!("unknown help topic [{other}]"));
        }
        ["install", ..] => {
            return Err(format!(
                "unknown command or unexpected argument(s) for \"noca agent-skill install\": {}",
                positionals[1..].join(" ")
            ));
        }
        ["uninstall", ..] => {
            return Err(format!(
                "unknown command or unexpected argument(s) for \"noca agent-skill uninstall\": {}",
                positionals[1..].join(" ")
            ));
        }
        [other, ..] => {
            return Err(format!(
                "unknown command {other:?} for \"noca agent-skill\""
            ));
        }
    };

    let agent = Agent::parse(&agent_raw)?;
    Ok(ParsedAction::Run {
        subcommand,
        agent,
        dry_run,
    })
}

fn parse_go_bool(value: &str) -> Option<bool> {
    match value {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

fn render_results(out: &mut dyn Write, results: &[InstallResult]) -> io::Result<()> {
    for result in results {
        writeln!(
            out,
            "{} {} Skill at {}",
            title_words(result.action),
            title_words(result.target.agent.as_str()),
            result.target.path.display()
        )?;
    }
    Ok(())
}

fn title_words(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut titled = first.to_uppercase().collect::<String>();
                    titled.push_str(chars.as_str());
                    titled
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn write_help(out: &mut dyn Write, topic: HelpTopic) -> io::Result<()> {
    match topic {
        HelpTopic::Root => write!(
            out,
            "Install NOCA Agent Skills\n\n\
Usage:\n  \
noca agent-skill [flags]\n  \
noca agent-skill [command]\n\n\
Available Commands:\n  \
install     Install the NOCA CLI skill for local agents\n  \
uninstall   Uninstall the NOCA CLI skill from local agents\n\n\
Flags:\n  \
    --agent string   agent target (all|codex|claude|agents) (default \"all\")\n  \
    --dry-run        show changes without writing files\n  \
-h, --help           help for agent-skill\n"
        ),
        HelpTopic::Install => write!(
            out,
            "Install the NOCA CLI skill for local agents\n\n\
Usage:\n  \
noca agent-skill install [flags]\n\n\
Flags:\n  \
    --agent string   agent target (all|codex|claude|agents) (default \"all\")\n  \
    --dry-run        show changes without writing files\n  \
-h, --help           help for install\n"
        ),
        HelpTopic::Uninstall => write!(
            out,
            "Uninstall the NOCA CLI skill from local agents\n\n\
Usage:\n  \
noca agent-skill uninstall [flags]\n\n\
Flags:\n  \
    --agent string   agent target (all|codex|claude|agents) (default \"all\")\n  \
    --dry-run        show changes without writing files\n  \
-h, --help           help for uninstall\n"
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
            let path = std::env::temp_dir().join(format!("noca-skills-test-{label}-{pid}-{seq}"));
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
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn parse_agent_matches_reference() {
        let cases = [
            ("", Agent::All),
            ("all", Agent::All),
            ("codex", Agent::Codex),
            ("claude", Agent::Claude),
            ("agents", Agent::Agents),
            ("  CoDeX \t", Agent::Codex),
            ("CLAUDE", Agent::Claude),
            ("Agents", Agent::Agents),
        ];
        for (input, want) in cases {
            let got =
                Agent::parse(input).unwrap_or_else(|e| panic!("parse({input:?}) failed: {e}"));
            assert_eq!(got, want, "input={input:?}");
        }
        let err = Agent::parse("other").unwrap_err();
        assert!(
            err.contains("expected all, codex, claude, or agents"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn targets_rejects_empty_and_returns_expected_order() {
        assert!(targets(Path::new(""), Agent::All).is_err());
        assert!(targets(Path::new("   "), Agent::All).is_err());

        let home = Path::new("/tmp/noca-home");
        let all = targets(home, Agent::All).expect("all targets");
        assert_eq!(
            all,
            vec![
                Target {
                    agent: Agent::Codex,
                    path: home.join(".codex/skills/noca-cli"),
                },
                Target {
                    agent: Agent::Claude,
                    path: home.join(".claude/skills/noca-cli"),
                },
                Target {
                    agent: Agent::Agents,
                    path: home.join(".agents/skills/noca-cli"),
                },
            ]
        );
        let single = targets(home, Agent::Claude).expect("claude target");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].agent, Agent::Claude);
    }

    #[test]
    fn install_installs_skill_for_all_agents() {
        let home = TempDir::new("install-all");
        let files = [
            SkillFile {
                name: "SKILL.md",
                data: b"skill",
            },
            SkillFile {
                name: "agents/openai.yaml",
                data: b"display_name: NOCA CLI\n",
            },
            SkillFile {
                name: "reference/commands.md",
                data: b"commands",
            },
            SkillFile {
                name: "prompts/sandbox-task.md",
                data: b"prompt",
            },
            SkillFile {
                name: "prompts/second-prompt.md",
                data: b"prompt two",
            },
        ];

        let results =
            install(&files, SKILL_NAME, home.path(), Agent::All, false).expect("install all");
        assert_eq!(results.len(), 3);
        for (idx, rel) in [
            ".codex/skills/noca-cli",
            ".claude/skills/noca-cli",
            ".agents/skills/noca-cli",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(results[idx].action, "installed");
            let dir = home.path().join(rel);
            assert_eq!(fs::read(dir.join("SKILL.md")).unwrap(), b"skill");
            assert_eq!(
                fs::read(dir.join("agents/openai.yaml")).unwrap(),
                b"display_name: NOCA CLI\n"
            );
            assert_eq!(
                fs::read(dir.join("reference/commands.md")).unwrap(),
                b"commands"
            );
            assert_eq!(
                fs::read(dir.join("prompts/sandbox-task.md")).unwrap(),
                b"prompt"
            );
            assert_eq!(
                fs::read(dir.join("prompts/second-prompt.md")).unwrap(),
                b"prompt two"
            );
        }
    }

    #[test]
    fn install_replaces_only_managed_skill() {
        let home = TempDir::new("replace-managed");
        let managed = home.path().join(".codex/skills").join(SKILL_NAME);
        let sibling = home.path().join(".codex/skills/other-skill");
        fs::create_dir_all(&managed).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        fs::write(managed.join("old.md"), b"old").unwrap();
        fs::write(sibling.join("keep.md"), b"keep").unwrap();

        let files = [SkillFile {
            name: "SKILL.md",
            data: b"new",
        }];
        install(&files, SKILL_NAME, home.path(), Agent::Codex, false).expect("replace");
        assert!(!managed.join("old.md").exists());
        assert_eq!(fs::read(managed.join("SKILL.md")).unwrap(), b"new");
        assert_eq!(fs::read(sibling.join("keep.md")).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn install_and_uninstall_replace_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let home = TempDir::new("symlink-target");
        let external = TempDir::new("symlink-external");
        let external_file = external.path().join("preserve.txt");
        fs::write(&external_file, b"untouched").unwrap();

        let skills_dir = home.path().join(".agents/skills");
        fs::create_dir_all(&skills_dir).unwrap();
        let managed = skills_dir.join(SKILL_NAME);
        symlink(external.path(), &managed).unwrap();

        let files = [SkillFile {
            name: "SKILL.md",
            data: b"fresh",
        }];
        install(&files, SKILL_NAME, home.path(), Agent::Agents, false).expect("install symlink");
        assert_eq!(fs::read(&external_file).unwrap(), b"untouched");
        assert!(
            !fs::symlink_metadata(&managed)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(managed.join("SKILL.md")).unwrap(), b"fresh");

        fs::remove_dir_all(&managed).unwrap();
        symlink(external.path(), &managed).unwrap();
        uninstall(home.path(), Agent::Agents, false).expect("uninstall symlink");
        assert!(!managed.exists());
        assert_eq!(fs::read(&external_file).unwrap(), b"untouched");
    }

    #[test]
    fn install_dry_run_does_not_write() {
        let home = TempDir::new("install-dry-run");
        let files = [SkillFile {
            name: "SKILL.md",
            data: b"skill",
        }];

        let results =
            install(&files, SKILL_NAME, home.path(), Agent::Claude, true).expect("dry run");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].action, "would install");
        assert!(!home.path().join(".claude/skills").join(SKILL_NAME).exists());
    }

    #[test]
    fn install_leaves_existing_skill_when_staging_fails() {
        let home = TempDir::new("staging-fail");
        let managed = home.path().join(".codex/skills").join(SKILL_NAME);
        fs::create_dir_all(&managed).unwrap();
        fs::write(managed.join("SKILL.md"), b"old").unwrap();

        let long_name = "a".repeat(300);
        let files = [SkillFile {
            name: &long_name,
            data: b"new",
        }];
        let err = install(&files, SKILL_NAME, home.path(), Agent::Codex, false);
        assert!(
            err.is_err(),
            "expected staging failure for 300-char filename"
        );
        assert_eq!(fs::read(managed.join("SKILL.md")).unwrap(), b"old");

        let parent = managed.parent().unwrap();
        let leftovers: Vec<_> = fs::read_dir(parent)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!(".{SKILL_NAME}.tmp-"))
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary install directories were not cleaned up: {leftovers:?}"
        );
    }

    #[test]
    fn install_rejects_empty_root_empty_files_and_path_traversal() {
        let home = TempDir::new("invalid-source");
        let valid = [SkillFile {
            name: "SKILL.md",
            data: b"ok",
        }];
        assert!(install(&valid, "  /  ", home.path(), Agent::Codex, false).is_err());
        assert!(install(&[], SKILL_NAME, home.path(), Agent::Codex, false).is_err());
        for bad in ["../escape", "/abs/path", "a/../../b", "sub\\file", ""] {
            let files = [SkillFile {
                name: bad,
                data: b"x",
            }];
            assert!(
                install(&files, SKILL_NAME, home.path(), Agent::Codex, false).is_err(),
                "expected error for {bad:?}"
            );
        }
        assert!(!home.path().join(".codex").exists());
    }

    #[test]
    fn uninstall_removes_only_managed_skill_and_handles_missing_and_dry_run() {
        let home = TempDir::new("uninstall");
        let managed = home.path().join(".agents/skills").join(SKILL_NAME);
        let sibling = home.path().join(".agents/skills/other-skill");
        fs::create_dir_all(&managed).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let dry = uninstall(home.path(), Agent::Agents, true).expect("dry uninstall");
        assert_eq!(dry.len(), 1);
        assert_eq!(dry[0].action, "would uninstall");
        assert!(managed.exists());

        let results = uninstall(home.path(), Agent::Agents, false).expect("uninstall");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].action, "uninstalled");
        assert!(!managed.exists());
        assert!(sibling.exists());

        // Uninstall when already absent succeeds cleanly.
        let again = uninstall(home.path(), Agent::Agents, false).expect("uninstall absent");
        assert_eq!(again[0].action, "uninstalled");
    }

    #[test]
    fn cli_default_install_writes_all_embedded_assets_and_expected_output() {
        let home = TempDir::new("cli-default");
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_with_io(&[], Ok(home.path().to_path_buf()), &mut out, &mut err);
        assert_eq!(code, 0, "stderr: {}", String::from_utf8_lossy(&err));
        assert!(err.is_empty());

        let stdout = String::from_utf8(out).unwrap();
        let expected = format!(
            "Installed Codex Skill at {}\n\
Installed Claude Skill at {}\n\
Installed Agents Skill at {}\n",
            home.path().join(".codex/skills/noca-cli").display(),
            home.path().join(".claude/skills/noca-cli").display(),
            home.path().join(".agents/skills/noca-cli").display(),
        );
        assert_eq!(stdout, expected);

        for rel in [
            ".codex/skills/noca-cli",
            ".claude/skills/noca-cli",
            ".agents/skills/noca-cli",
        ] {
            let root = home.path().join(rel);
            for file in EMBEDDED_SKILL_FILES {
                assert_eq!(
                    fs::read(root.join(file.name)).unwrap(),
                    file.data,
                    "mismatch for {rel}/{}",
                    file.name
                );
            }
        }
    }

    #[test]
    fn cli_install_selected_agent_and_uninstall_lifecycle() {
        let home = TempDir::new("cli-lifecycle");
        let mut out = Vec::new();
        let mut err = Vec::new();

        // Mirrors cmd/task_test.go::TestAgentSkillInstallWritesSelectedSkill.
        let code = run_with_io(
            &s(&["--agent", "codex", "--dry-run", "install"]),
            Ok(home.path().to_path_buf()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(
            String::from_utf8(out.clone())
                .unwrap()
                .contains("Would Install Codex Skill")
        );
        assert!(!home.path().join(".codex/skills/noca-cli").exists());

        out.clear();
        err.clear();
        let code = run_with_io(
            &s(&["--agent=codex", "--dry-run=false"]),
            Ok(home.path().to_path_buf()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(
            String::from_utf8(out.clone())
                .unwrap()
                .contains("Installed Codex Skill")
        );
        assert!(home.path().join(".codex/skills/noca-cli/SKILL.md").exists());
        assert!(!home.path().join(".claude/skills/noca-cli").exists());

        // Last repeated --agent flag wins.
        out.clear();
        err.clear();
        let code = run_with_io(
            &s(&["install", "--agent", "claude", "--agent", "agents"]),
            Ok(home.path().to_path_buf()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(!home.path().join(".claude/skills/noca-cli").exists());
        assert!(
            home.path()
                .join(".agents/skills/noca-cli/SKILL.md")
                .exists()
        );

        out.clear();
        err.clear();
        let code = run_with_io(
            &s(&["uninstall", "--agent", "codex", "--dry-run=true"]),
            Ok(home.path().to_path_buf()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(
            String::from_utf8(out.clone())
                .unwrap()
                .contains("Would Uninstall Codex Skill")
        );
        assert!(home.path().join(".codex/skills/noca-cli/SKILL.md").exists());

        out.clear();
        err.clear();
        let code = run_with_io(
            &s(&["--agent", "codex", "uninstall"]),
            Ok(home.path().to_path_buf()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(
            String::from_utf8(out.clone())
                .unwrap()
                .contains("Uninstalled Codex Skill")
        );
        assert!(!home.path().join(".codex/skills/noca-cli").exists());
        assert!(
            home.path()
                .join(".agents/skills/noca-cli/SKILL.md")
                .exists()
        );
    }

    #[test]
    fn cli_help_and_errors() {
        let home = TempDir::new("cli-errors");

        for args in [
            vec!["--help"],
            vec!["-h"],
            vec!["install", "--help"],
            vec!["uninstall", "-h"],
            vec!["help"],
            vec!["help", "install"],
            vec!["help", "uninstall"],
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_with_io(&s(&args), Ok(home.path().to_path_buf()), &mut out, &mut err);
            assert_eq!(
                code,
                0,
                "args={args:?} stderr={}",
                String::from_utf8_lossy(&err)
            );
            assert!(String::from_utf8(out).unwrap().contains("Usage:"));
            assert!(err.is_empty());
        }

        for args in [
            vec!["bogus"],
            vec!["install", "extra"],
            vec!["uninstall", "extra"],
            vec!["install", "--", "extra"],
            vec!["--agent"],
            vec!["install", "--agent"],
            vec!["--agent", "other"],
            vec!["--dry-run=maybe"],
            vec!["--unknown"],
            vec!["-x"],
            vec!["help", "unknown"],
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_with_io(&s(&args), Ok(home.path().to_path_buf()), &mut out, &mut err);
            assert_eq!(code, 1, "expected failure for args={args:?}");
            assert!(out.is_empty(), "expected empty stdout for args={args:?}");
            assert!(!err.is_empty(), "expected stderr message for args={args:?}");
        }

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_io(
            &[],
            Err("$HOME is not defined".to_string()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("$HOME is not defined")
        );
    }
}
