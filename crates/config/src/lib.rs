// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Rust compatibility layer for NOCA host configuration paths, defaults,
//! loading, environment overrides, and atomic YAML saving.
//!
//! Covers:
//! - `internal/config/config.go` (`DirName`, `Dir`, `FilePath`, `EnsureDir`, and
//!   all registry/cache/OpenShell/router/VM/credential path helpers).
//! - Host CLI `~/.noca/config.yaml` defaults and environment overrides from
//!   `cmd/root.go`, `cmd/vm.go`, `internal/vm/service_packages.go`, and
//!   `internal/tui/state/cli_config.go`.
//!
//! Out of scope (owned by separate NOCA subsystems):
//! - `router.yaml` schema/validation (`internal/router/config.go`)
//! - `guardrails/config.yaml` schema/validation (`internal/guardrail/config.go`)
//! - `sandboxes.yaml`, `vms.yaml`, `mcp/servers.yaml`, `credentials.json`
//! - Native Python agent `config.toml` (`agent/`)

mod paths;
mod yaml;

use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use paths::{
    ConfigPaths, DEFAULT_CONFIG_FILE_NAME, DEFAULT_SERVICE_RELEASE_API_URL, DIR_NAME,
    ENV_CREDENTIAL_ROOT, ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI, ENV_SERVICE_BINARIES_PATH,
    ENV_SERVICE_PACKAGE_S3_BASE_URI, ENV_SERVICE_RELEASE_API_URL, ENV_SERVICES_VERSION, cache_dir,
    credentials_path, default_cli_config_path, default_cli_config_path_with, dir, ensure_dir,
    ensure_private_dir, file_path, installation_id_lock_path, installation_id_path,
    known_hosts_path, mcp_dir, mcp_servers_registry_path, openshell_cache_dir,
    openshell_gateway_dir, openshell_gateway_manifest_path, openshell_mutation_lock_path,
    openshell_root_dir, operations_dir, router_config_path, router_log_path, router_pid_path,
    sandbox_package_cache_dir, sandboxes_path, service_packages_cache_dir, service_tls_dir,
    try_dir, try_dir_with, vms_path,
};
pub use yaml::YamlScalar;

const KEY_SERVICES_VERSION: &str = "noca_services_version";
const KEY_SERVICE_RELEASE_API_URL: &str = "service_release_api_url";
const KEY_SERVICE_PACKAGE_S3_BASE_URI: &str = "service_package_s3_base_uri";
const KEY_SERVICE_BINARIES_PATH: &str = "service_binaries_path";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned by NOCA config path resolution, loading, parsing, validation,
/// and saving operations.
#[derive(Debug)]
pub enum ConfigError {
    /// No home directory environment variable was available when resolving
    /// the default `~/.noca` directory.
    MissingHomeDir,
    /// Filesystem I/O failure associated with a path.
    Io { path: PathBuf, source: io::Error },
    /// YAML syntax or unsupported construct error with 1-indexed line number.
    Parse { line: usize, message: String },
    /// Semantic validation error before saving or ensuring paths.
    InvalidValue { field: String, message: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHomeDir => {
                write!(f, "unable to determine operator home directory")
            }
            Self::Io { path, source } => {
                write!(f, "config I/O error at '{}': {source}", path.display())
            }
            Self::Parse { line, message } => {
                write!(f, "invalid config YAML at line {line}: {message}")
            }
            Self::InvalidValue { field, message } => {
                write!(f, "invalid config field '{field}': {message}")
            }
        }
    }
}

impl Error for ConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Host CLI configuration stored in `~/.noca/config.yaml`.
///
/// Matches the keys consumed by `cmd/root.go`, `cmd/vm.go`, and
/// `internal/tui/state/cli_config.go`, while preserving unknown top-level
/// scalar entries in `extra` across load/save round-trips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Optional pinned NOCA service package version (`noca_services_version`).
    pub noca_services_version: Option<String>,
    /// Release metadata endpoint (`service_release_api_url`).
    pub service_release_api_url: String,
    /// Optional AWS S3 base URI for service packages (`service_package_s3_base_uri`).
    pub service_package_s3_base_uri: Option<String>,
    /// Optional local directory override for service binaries (`service_binaries_path`).
    pub service_binaries_path: Option<String>,
    /// Additional unknown top-level scalar entries preserved on save.
    pub extra: BTreeMap<String, YamlScalar>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            noca_services_version: None,
            service_release_api_url: DEFAULT_SERVICE_RELEASE_API_URL.to_owned(),
            service_package_s3_base_uri: None,
            service_binaries_path: None,
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Parses a flat single-document YAML mapping into a [`Config`], filling
    /// missing or blank known keys with defaults.
    pub fn from_yaml(input: &str) -> Result<Self, ConfigError> {
        let mut cfg = Self::default();
        for (key, scalar) in yaml::parse_flat_mapping(input)? {
            match key.as_str() {
                KEY_SERVICES_VERSION => {
                    cfg.noca_services_version = scalar.into_trimmed_string();
                }
                KEY_SERVICE_RELEASE_API_URL => {
                    if let Some(value) = scalar.into_trimmed_string() {
                        cfg.service_release_api_url = value;
                    }
                }
                KEY_SERVICE_PACKAGE_S3_BASE_URI => {
                    cfg.service_package_s3_base_uri = scalar.into_trimmed_string();
                }
                KEY_SERVICE_BINARIES_PATH => {
                    cfg.service_binaries_path = scalar.into_trimmed_string();
                }
                _ => {
                    cfg.extra.insert(key, scalar);
                }
            }
        }
        Ok(cfg)
    }

    /// Validates this configuration prior to persisting it.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.service_release_api_url.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: KEY_SERVICE_RELEASE_API_URL.to_owned(),
                message: "must not be empty".to_owned(),
            });
        }
        for key in self.extra.keys() {
            if key.is_empty() || key.contains(['\r', '\n', '\0']) {
                return Err(ConfigError::InvalidValue {
                    field: "extra".to_owned(),
                    message: format!("invalid key {key:?}"),
                });
            }
            if matches!(
                key.as_str(),
                KEY_SERVICES_VERSION
                    | KEY_SERVICE_RELEASE_API_URL
                    | KEY_SERVICE_PACKAGE_S3_BASE_URI
                    | KEY_SERVICE_BINARIES_PATH
            ) {
                return Err(ConfigError::InvalidValue {
                    field: "extra".to_owned(),
                    message: format!("key '{key}' conflicts with a built-in config field"),
                });
            }
        }
        Ok(())
    }

    /// Serializes this configuration as canonical YAML compatible with Go's
    /// `viper` and `go.yaml.in/yaml/v3`.
    pub fn to_yaml(&self) -> Result<String, ConfigError> {
        self.validate()?;
        let mut out = String::new();
        if let Some(version) = normalize_opt(&self.noca_services_version) {
            push_entry(
                &mut out,
                KEY_SERVICES_VERSION,
                &yaml::format_string(version),
            );
        }
        push_entry(
            &mut out,
            KEY_SERVICE_RELEASE_API_URL,
            &yaml::format_string(self.service_release_api_url.trim()),
        );
        if let Some(uri) = normalize_opt(&self.service_package_s3_base_uri) {
            push_entry(
                &mut out,
                KEY_SERVICE_PACKAGE_S3_BASE_URI,
                &yaml::format_string(uri),
            );
        }
        if let Some(binaries_path) = normalize_opt(&self.service_binaries_path) {
            push_entry(
                &mut out,
                KEY_SERVICE_BINARIES_PATH,
                &yaml::format_string(binaries_path),
            );
        }
        for (key, value) in &self.extra {
            push_entry(
                &mut out,
                &yaml::format_key(key),
                &yaml::format_scalar(value),
            );
        }
        Ok(out)
    }

    /// Applies environment variable overrides from the current process
    /// environment, matching `cmd/root.go`, `cmd/vm.go`, and
    /// `internal/tui/state/cli_config.go`.
    pub fn apply_env(&mut self) {
        self.apply_env_with(|name| env::var_os(name).map(|v| v.to_string_lossy().into_owned()));
    }

    /// Applies environment variable overrides using the supplied lookup
    /// function so callers and tests can avoid mutating global process state.
    pub fn apply_env_with<F>(&mut self, get_env: F)
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some(version) = trimmed_non_empty(get_env(ENV_SERVICES_VERSION)) {
            self.noca_services_version = Some(version);
        }
        if let Some(api_url) = trimmed_non_empty(get_env(ENV_SERVICE_RELEASE_API_URL)) {
            self.service_release_api_url = api_url;
        }
        if let Some(uri) = trimmed_non_empty(get_env(ENV_SERVICE_PACKAGE_S3_BASE_URI))
            .or_else(|| trimmed_non_empty(get_env(ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI)))
        {
            self.service_package_s3_base_uri = Some(uri);
        }
        if let Some(binaries_path) = trimmed_non_empty(get_env(ENV_SERVICE_BINARIES_PATH)) {
            self.service_binaries_path = Some(binaries_path);
        }
    }

    /// Strictly loads a YAML config file from `path`. Missing files return an
    /// error; use [`Self::load_or_default`] for CLI startup fallback semantics.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        load(path)
    }

    /// Loads a YAML config file from `path`, returning [`Self::default`] only
    /// when the file does not exist.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        load_or_default(path)
    }

    /// Loads a YAML config file (or defaults when missing) and applies process
    /// environment overrides.
    pub fn load_effective(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        load_effective(path)
    }

    /// Atomically saves this configuration as YAML to `path` with mode `0o600`
    /// on Unix.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        save(path, self)
    }
}

fn push_entry(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(": ");
    out.push_str(value);
    out.push('\n');
}

fn normalize_opt(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn trimmed_non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

/// Strictly reads and parses a NOCA YAML config file at `path`.
pub fn load(path: impl AsRef<Path>) -> Result<Config, ConfigError> {
    let path = path.as_ref();
    let content = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Config::from_yaml(&content)
}

/// Reads and parses a NOCA YAML config file at `path`, returning
/// [`Config::default`] if the file does not exist. All other I/O and parse
/// errors are propagated.
pub fn load_or_default(path: impl AsRef<Path>) -> Result<Config, ConfigError> {
    let path = path.as_ref();
    match fs::read_to_string(path) {
        Ok(content) => Config::from_yaml(&content),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(source) => Err(ConfigError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Loads `path` with [`load_or_default`] and applies process environment
/// variable overrides.
pub fn load_effective(path: impl AsRef<Path>) -> Result<Config, ConfigError> {
    let mut cfg = load_or_default(path)?;
    cfg.apply_env();
    Ok(cfg)
}

/// Atomically serializes and writes `cfg` to `path` with mode `0o600` on Unix.
///
/// Missing parent directories are created with mode `0o700` on Unix without
/// changing permissions on already-existing parent directories. Refuses to
/// overwrite symlinks or non-regular files.
pub fn save(path: impl AsRef<Path>, cfg: &Config) -> Result<(), ConfigError> {
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return Err(ConfigError::InvalidValue {
            field: "path".to_owned(),
            message: "config file path must not be empty".to_owned(),
        });
    }
    let serialized = cfg.to_yaml()?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    paths::create_dir_all_private(parent)?;

    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(ConfigError::Io {
                path: path.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "config target must be a regular file",
                ),
            });
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(ConfigError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    }

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent)?;
    let mut cleanup = TempFileGuard::new(tmp_path.clone());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp_file
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|source| ConfigError::Io {
                path: tmp_path.clone(),
                source,
            })?;
    }

    tmp_file
        .write_all(serialized.as_bytes())
        .map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    tmp_file.sync_all().map_err(|source| ConfigError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    drop(tmp_file);

    fs::rename(&tmp_path, path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    cleanup.disarm();

    let dir_handle = File::open(parent).map_err(|source| ConfigError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    dir_handle.sync_all().map_err(|source| ConfigError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    #[cfg(not(unix))]
    let _ = dir_handle;

    Ok(())
}

fn create_unique_temp_file(parent: &Path) -> Result<(PathBuf, File), ConfigError> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = parent.join(format!(".config-{pid}-{nanos}-{seq}.tmp"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(ConfigError::Io {
                    path: candidate,
                    source,
                });
            }
        }
    }
    Err(ConfigError::Io {
        path: parent.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate unique temporary config file",
        ),
    })
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}
