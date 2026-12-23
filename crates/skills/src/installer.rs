// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::fmt;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SKILL_NAME: &str = "noca-cli";

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    All,
    Codex,
    Claude,
    Agents,
}

impl Agent {
    pub fn as_str(self) -> &'static str {
        match self {
            Agent::All => "all",
            Agent::Codex => "codex",
            Agent::Claude => "claude",
            Agent::Agents => "agents",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_lowercase().as_str() {
            "" | "all" => Ok(Agent::All),
            "codex" => Ok(Agent::Codex),
            "claude" => Ok(Agent::Claude),
            "agents" => Ok(Agent::Agents),
            _ => Err(format!(
                "unknown agent {value:?}; expected all, codex, claude, or agents"
            )),
        }
    }
}

impl fmt::Display for Agent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub agent: Agent,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallResult {
    pub target: Target,
    pub action: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFile<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

pub const EMBEDDED_SKILL_FILES: &[SkillFile<'static>] = &[
    SkillFile {
        name: "SKILL.md",
        data: include_bytes!("../assets/noca-cli/SKILL.md"),
    },
    SkillFile {
        name: "agents/openai.yaml",
        data: include_bytes!("../assets/noca-cli/agents/openai.yaml"),
    },
    SkillFile {
        name: "prompts/sandbox-task.md",
        data: include_bytes!("../assets/noca-cli/prompts/sandbox-task.md"),
    },
    SkillFile {
        name: "reference/commands.md",
        data: include_bytes!("../assets/noca-cli/reference/commands.md"),
    },
];

pub fn targets(home: &Path, agent: Agent) -> Result<Vec<Target>, String> {
    let base: PathBuf = match home.to_str() {
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("home directory is required".to_string());
            }
            PathBuf::from(trimmed)
        }
        None => {
            if home.as_os_str().is_empty() {
                return Err("home directory is required".to_string());
            }
            home.to_path_buf()
        }
    };

    let all = vec![
        Target {
            agent: Agent::Codex,
            path: base.join(".codex").join("skills").join(SKILL_NAME),
        },
        Target {
            agent: Agent::Claude,
            path: base.join(".claude").join("skills").join(SKILL_NAME),
        },
        Target {
            agent: Agent::Agents,
            path: base.join(".agents").join("skills").join(SKILL_NAME),
        },
    ];

    if agent == Agent::All {
        return Ok(all);
    }

    all.into_iter()
        .find(|target| target.agent == agent)
        .map(|target| vec![target])
        .ok_or_else(|| format!("unknown agent {agent:?}"))
}

pub fn install(
    source_files: &[SkillFile<'_>],
    source_root: &str,
    home: &Path,
    agent: Agent,
    dry_run: bool,
) -> Result<Vec<InstallResult>, (Vec<InstallResult>, String)> {
    let files = collect_files(source_files, source_root).map_err(|err| (Vec::new(), err))?;
    let targets = targets(home, agent).map_err(|err| (Vec::new(), err))?;

    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        if dry_run {
            results.push(InstallResult {
                target,
                action: "would install",
            });
            continue;
        }
        if let Err(err) = install_target(&files, &target) {
            return Err((results, err));
        }
        results.push(InstallResult {
            target,
            action: "installed",
        });
    }

    Ok(results)
}

pub fn uninstall(
    home: &Path,
    agent: Agent,
    dry_run: bool,
) -> Result<Vec<InstallResult>, (Vec<InstallResult>, String)> {
    let targets = targets(home, agent).map_err(|err| (Vec::new(), err))?;

    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        if dry_run {
            results.push(InstallResult {
                target,
                action: "would uninstall",
            });
            continue;
        }
        if let Err(err) = remove_path_all(&target.path) {
            return Err((
                results,
                format!(
                    "remove {} skill at {}: {err}",
                    target.agent,
                    target.path.display()
                ),
            ));
        }
        results.push(InstallResult {
            target,
            action: "uninstalled",
        });
    }

    Ok(results)
}

fn collect_files<'a>(
    source_files: &'a [SkillFile<'a>],
    source_root: &str,
) -> Result<Vec<SkillFile<'a>>, String> {
    let root = source_root.trim().trim_matches('/');
    if root.is_empty() {
        return Err("source root is required".to_string());
    }
    if source_files.is_empty() {
        return Err(format!("embedded skill {root} has no files"));
    }

    let mut files = Vec::with_capacity(source_files.len());
    for file in source_files {
        validate_relative_skill_path(root, file.name)?;
        files.push(*file);
    }
    files.sort_by(|a, b| a.name.cmp(b.name));
    Ok(files)
}

fn validate_relative_skill_path(root: &str, name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('\\') {
        return Err(format!("read embedded skill {root}: invalid path {name:?}"));
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return Err(format!("read embedded skill {root}: invalid path {name:?}"));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(format!("read embedded skill {root}: invalid path {name:?}"));
            }
        }
    }
    Ok(())
}

struct TempDirGuard {
    path: PathBuf,
    active: bool,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = remove_path_all(&self.path);
        }
    }
}

fn install_target(files: &[SkillFile<'_>], target: &Target) -> Result<(), String> {
    let parent = target.path.parent().ok_or_else(|| {
        format!(
            "create parent directory for {} skill at {}: path has no parent",
            target.agent,
            target.path.display()
        )
    })?;
    create_dir_all_with_mode(parent, 0o755).map_err(|err| {
        format!(
            "create parent directory for {} skill at {}: {err}",
            target.agent,
            parent.display()
        )
    })?;

    let base = target
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| SKILL_NAME.to_string());
    let temp_path = create_temp_dir(parent, &format!(".{base}.tmp-")).map_err(|err| {
        format!(
            "create temporary directory for {} skill near {}: {err}",
            target.agent,
            target.path.display()
        )
    })?;
    let mut cleanup = TempDirGuard::new(temp_path.clone());

    write_target_files(&temp_path, files)?;
    replace_target(&temp_path, target)?;
    cleanup.disarm();
    Ok(())
}

fn write_target_files(temp_path: &Path, files: &[SkillFile<'_>]) -> Result<(), String> {
    for file in files {
        let mut destination = temp_path.to_path_buf();
        for segment in file.name.split('/') {
            destination.push(segment);
        }
        if let Some(parent) = destination.parent() {
            create_dir_all_with_mode(parent, 0o755)
                .map_err(|err| format!("create directory for {}: {err}", destination.display()))?;
        }
        write_file_with_mode(&destination, file.data, 0o644)
            .map_err(|err| format!("write {}: {err}", destination.display()))?;
    }
    Ok(())
}

fn replace_target(temp_path: &Path, target: &Target) -> Result<(), String> {
    if fs::rename(temp_path, &target.path).is_ok() {
        return Ok(());
    }
    remove_path_all(&target.path).map_err(|err| {
        format!(
            "replace {} skill at {} with {}: remove existing target: {err}",
            target.agent,
            target.path.display(),
            temp_path.display()
        )
    })?;
    fs::rename(temp_path, &target.path).map_err(|err| {
        format!(
            "replace {} skill at {} with {}: {err}",
            target.agent,
            target.path.display(),
            temp_path.display()
        )
    })
}

fn remove_path_all(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn create_temp_dir(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    let pid = std::process::id();
    for _ in 0..1024 {
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{prefix}{pid}-{seq}"));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary directory",
    ))
}

fn create_dir_all_with_mode(path: &Path, _mode: u32) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(_mode);
    }
    builder.create(path)
}

fn write_file_with_mode(path: &Path, data: &[u8], _mode: u32) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(_mode);
    }
    let mut file = options.open(path)?;
    io::Write::write_all(&mut file, data)
}
