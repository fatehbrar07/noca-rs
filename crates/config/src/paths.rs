// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::ConfigError;

/// Default configuration directory name under the operator's home directory.
/// Matches `internal/config.DirName`.
pub const DIR_NAME: &str = ".noca";

/// Default host CLI configuration filename under `~/.noca/`.
/// Matches `cmd/root.go`.
pub const DEFAULT_CONFIG_FILE_NAME: &str = "config.yaml";

/// Environment variable that overrides the state root used by `dir()` and
/// path helpers in `internal/config`.
pub const ENV_CREDENTIAL_ROOT: &str = "NOCA_CREDENTIAL_ROOT";

/// Environment override for `noca_services_version`.
pub const ENV_SERVICES_VERSION: &str = "NOCA_SERVICES_VERSION";

/// Environment override for `service_release_api_url`.
pub const ENV_SERVICE_RELEASE_API_URL: &str = "SERVICE_RELEASE_API_URL";

/// Primary environment override for `service_package_s3_base_uri`.
pub const ENV_SERVICE_PACKAGE_S3_BASE_URI: &str = "NOCA_SERVICE_PACKAGE_S3_BASE_URI";

/// Legacy fallback environment override for `service_package_s3_base_uri`.
pub const ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI: &str = "SERVICE_PACKAGE_S3_BASE_URI";

/// Environment override for `service_binaries_path`.
pub const ENV_SERVICE_BINARIES_PATH: &str = "SERVICE_BINARIES_PATH";

/// Default GitHub Releases API endpoint for NOCA service packages.
/// Matches `internal/vm.DefaultServiceReleaseAPIURL`.
pub const DEFAULT_SERVICE_RELEASE_API_URL: &str =
    "https://api.github.com/repos/NVIDIA/NOCA/releases";

/// Resolved NOCA path helpers rooted at a state directory (defaults to
/// `$NOCA_CREDENTIAL_ROOT` when non-empty, otherwise `<home>/.noca`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    root: PathBuf,
}

impl ConfigPaths {
    /// Builds path helpers anchored at an explicit root directory.
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Builds path helpers anchored at `<home>/.noca`.
    pub fn from_home(home: impl AsRef<Path>) -> Self {
        Self {
            root: home.as_ref().join(DIR_NAME),
        }
    }

    /// Resolves path helpers from process environment variables, matching
    /// `internal/config.Dir()`.
    pub fn from_env() -> Self {
        Self { root: dir() }
    }

    /// Resolves path helpers from process environment variables, returning an
    /// error if `NOCA_CREDENTIAL_ROOT` is unset/empty and the home directory
    /// cannot be determined.
    pub fn try_from_env() -> Result<Self, ConfigError> {
        Ok(Self { root: try_dir()? })
    }

    /// Resolves path helpers using the supplied environment lookup function.
    /// Useful for deterministic tests without mutating process state.
    pub fn try_from_env_with<F>(get_env: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        Ok(Self {
            root: try_dir_with(get_env)?,
        })
    }

    /// Returns the NOCA state root (`~/.noca` or `NOCA_CREDENTIAL_ROOT`).
    /// Mirrors `config.Dir`.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the full path to a file inside the state root.
    /// Mirrors `config.FilePath`.
    pub fn file_path(&self, name: impl AsRef<Path>) -> PathBuf {
        self.root.join(name)
    }

    /// Returns `<root>/config.yaml`.
    /// Matches `internal/tui/state/cli_config.go` (note: `cmd/root.go` resolves
    /// `~/.noca/config.yaml` without checking `NOCA_CREDENTIAL_ROOT`; see
    /// [`default_cli_config_path`]).
    pub fn config_path(&self) -> PathBuf {
        self.file_path(DEFAULT_CONFIG_FILE_NAME)
    }

    /// Mirrors `config.CacheDir`.
    pub fn cache_dir(&self) -> PathBuf {
        self.file_path("cache")
    }

    /// Mirrors `config.ServicePackagesCacheDir`.
    pub fn service_packages_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("services")
    }

    /// Mirrors `config.ServiceTLSDir`.
    pub fn service_tls_dir(&self) -> PathBuf {
        self.root.join("service-tls")
    }

    /// Mirrors `config.MCPDir`.
    pub fn mcp_dir(&self) -> PathBuf {
        self.root.join("mcp")
    }

    /// Mirrors `config.MCPServersRegistryPath`.
    pub fn mcp_servers_registry_path(&self) -> PathBuf {
        self.mcp_dir().join("servers.yaml")
    }

    /// Mirrors `config.OpenShellRootDir`.
    pub fn openshell_root_dir(&self) -> PathBuf {
        self.root.join("openshell")
    }

    /// Mirrors `config.OpenShellCacheDir`.
    pub fn openshell_cache_dir(&self, version: &str, platform: &str) -> PathBuf {
        self.openshell_root_dir().join(version).join(platform)
    }

    /// Mirrors `config.OperationsDir`.
    pub fn operations_dir(&self) -> PathBuf {
        self.root.join("operations")
    }

    /// Mirrors `config.OpenShellGatewayDir`.
    pub fn openshell_gateway_dir(&self) -> PathBuf {
        self.openshell_root_dir().join("gateway")
    }

    /// Mirrors `config.OpenShellGatewayManifestPath`.
    pub fn openshell_gateway_manifest_path(&self) -> PathBuf {
        self.openshell_gateway_dir().join("manifest.yaml")
    }

    /// Mirrors `config.OpenShellMutationLockPath`.
    pub fn openshell_mutation_lock_path(&self) -> PathBuf {
        self.openshell_root_dir().join(".mutation.lock")
    }

    /// Mirrors `config.InstallationIDPath`.
    pub fn installation_id_path(&self) -> PathBuf {
        self.root.join("installation-id")
    }

    /// Mirrors `config.InstallationIDLockPath`.
    pub fn installation_id_lock_path(&self) -> PathBuf {
        self.root.join(".installation-id.lock")
    }

    /// Mirrors `config.SandboxPackageCacheDir`.
    pub fn sandbox_package_cache_dir(&self, package_hash: &str) -> PathBuf {
        self.cache_dir().join("sandbox-packages").join(package_hash)
    }

    /// Mirrors `config.SandboxesPath`.
    pub fn sandboxes_path(&self) -> PathBuf {
        self.file_path("sandboxes.yaml")
    }

    /// Mirrors `config.RouterConfigPath`.
    pub fn router_config_path(&self) -> PathBuf {
        self.file_path("router.yaml")
    }

    /// Mirrors `config.RouterPIDPath`.
    pub fn router_pid_path(&self) -> PathBuf {
        self.file_path("router.pid")
    }

    /// Mirrors `config.RouterLogPath`.
    pub fn router_log_path(&self) -> PathBuf {
        self.file_path("router.log")
    }

    /// Mirrors `config.KnownHostsPath`.
    pub fn known_hosts_path(&self) -> PathBuf {
        self.file_path("known_hosts")
    }

    /// Mirrors `config.VMsPath`.
    pub fn vms_path(&self) -> PathBuf {
        self.file_path("vms.yaml")
    }

    /// Mirrors `config.CredentialsPath`.
    pub fn credentials_path(&self) -> PathBuf {
        self.file_path("credentials.json")
    }
}

fn process_env(name: &str) -> Option<String> {
    env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

fn home_dir_with<F>(get_env: &F) -> Result<PathBuf, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    #[cfg(windows)]
    {
        if let Some(profile) = get_env("USERPROFILE")
            && !profile.is_empty()
        {
            return Ok(PathBuf::from(profile));
        }
        if let (Some(drive), Some(path)) = (get_env("HOMEDRIVE"), get_env("HOMEPATH"))
            && !drive.is_empty()
            && !path.is_empty()
        {
            return Ok(PathBuf::from(format!("{drive}{path}")));
        }
        Err(ConfigError::MissingHomeDir)
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = get_env("HOME")
            && !home.is_empty()
        {
            return Ok(PathBuf::from(home));
        }
        Err(ConfigError::MissingHomeDir)
    }
}

/// Resolves the NOCA state root using the supplied environment lookup function.
/// Matches `internal/config.Dir()` semantics: a non-empty
/// `NOCA_CREDENTIAL_ROOT` is returned verbatim; otherwise `<home>/.noca` is
/// returned.
pub fn try_dir_with<F>(get_env: F) -> Result<PathBuf, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(root) = get_env(ENV_CREDENTIAL_ROOT)
        && !root.is_empty()
    {
        return Ok(PathBuf::from(root));
    }
    Ok(home_dir_with(&get_env)?.join(DIR_NAME))
}

/// Resolves the NOCA state root from the process environment, returning an
/// error if `NOCA_CREDENTIAL_ROOT` is unset/empty and no home directory is set.
pub fn try_dir() -> Result<PathBuf, ConfigError> {
    try_dir_with(process_env)
}

/// Returns the NOCA state root (`~/.noca` or `NOCA_CREDENTIAL_ROOT`).
/// Mirrors `internal/config.Dir()`: if the home directory cannot be resolved,
/// falls back to the relative path `.noca` just like Go's `filepath.Join("", ".noca")`.
pub fn dir() -> PathBuf {
    try_dir().unwrap_or_else(|_| PathBuf::from(DIR_NAME))
}

/// Resolves the default host CLI YAML path (`~/.noca/config.yaml`) using the
/// supplied environment lookup function, ignoring `NOCA_CREDENTIAL_ROOT`.
/// Matches `cmd/root.go` and `hosted_docs/docs/docs/configuration.mdx`.
pub fn default_cli_config_path_with<F>(get_env: F) -> Result<PathBuf, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    Ok(home_dir_with(&get_env)?
        .join(DIR_NAME)
        .join(DEFAULT_CONFIG_FILE_NAME))
}

/// Resolves the default host CLI YAML path (`~/.noca/config.yaml`), ignoring
/// `NOCA_CREDENTIAL_ROOT` to match `cmd/root.go`.
pub fn default_cli_config_path() -> Result<PathBuf, ConfigError> {
    default_cli_config_path_with(process_env)
}

/// Mirrors `config.FilePath`.
pub fn file_path(name: impl AsRef<Path>) -> PathBuf {
    ConfigPaths::from_env().file_path(name)
}

/// Creates `path` and any missing parent directories with mode `0o755` on Unix
/// (subject to umask), matching `internal/config.EnsureDir`.
pub fn ensure_dir(path: impl AsRef<Path>) -> Result<PathBuf, ConfigError> {
    let path = path.as_ref().to_path_buf();
    if path.as_os_str().is_empty() {
        return Err(ConfigError::InvalidValue {
            field: "path".to_owned(),
            message: "directory path must not be empty".to_owned(),
        });
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o755);
    }
    builder.create(&path).map_err(|source| ConfigError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

/// Creates `path` and any missing parent directories with mode `0o700` on Unix,
/// rejects symlinks, and enforces mode `0o700` on `path` itself (never modifying
/// pre-existing parent directories). Matches the CLI POSIX permission policy
/// documented in `docs/cli/README.md`.
pub fn ensure_private_dir(path: impl AsRef<Path>) -> Result<PathBuf, ConfigError> {
    let path = path.as_ref().to_path_buf();
    if path.as_os_str().is_empty() {
        return Err(ConfigError::InvalidValue {
            field: "path".to_owned(),
            message: "directory path must not be empty".to_owned(),
        });
    }
    create_dir_all_private(&path)?;
    let meta = fs::symlink_metadata(&path).map_err(|source| ConfigError::Io {
        path: path.clone(),
        source,
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(ConfigError::Io {
            path: path.clone(),
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must be a real directory, not a symlink or file",
            ),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).map_err(|source| {
            ConfigError::Io {
                path: path.clone(),
                source,
            }
        })?;
    }
    Ok(path)
}

pub(crate) fn create_dir_all_private(path: &Path) -> Result<(), ConfigError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Mirrors `config.CacheDir`.
pub fn cache_dir() -> PathBuf {
    ConfigPaths::from_env().cache_dir()
}

/// Mirrors `config.ServicePackagesCacheDir`.
pub fn service_packages_cache_dir() -> PathBuf {
    ConfigPaths::from_env().service_packages_cache_dir()
}

/// Mirrors `config.ServiceTLSDir`.
pub fn service_tls_dir() -> PathBuf {
    ConfigPaths::from_env().service_tls_dir()
}

/// Mirrors `config.MCPDir`.
pub fn mcp_dir() -> PathBuf {
    ConfigPaths::from_env().mcp_dir()
}

/// Mirrors `config.MCPServersRegistryPath`.
pub fn mcp_servers_registry_path() -> PathBuf {
    ConfigPaths::from_env().mcp_servers_registry_path()
}

/// Mirrors `config.OpenShellRootDir`.
pub fn openshell_root_dir() -> PathBuf {
    ConfigPaths::from_env().openshell_root_dir()
}

/// Mirrors `config.OpenShellCacheDir`.
pub fn openshell_cache_dir(version: &str, platform: &str) -> PathBuf {
    ConfigPaths::from_env().openshell_cache_dir(version, platform)
}

/// Mirrors `config.OperationsDir`.
pub fn operations_dir() -> PathBuf {
    ConfigPaths::from_env().operations_dir()
}

/// Mirrors `config.OpenShellGatewayDir`.
pub fn openshell_gateway_dir() -> PathBuf {
    ConfigPaths::from_env().openshell_gateway_dir()
}

/// Mirrors `config.OpenShellGatewayManifestPath`.
pub fn openshell_gateway_manifest_path() -> PathBuf {
    ConfigPaths::from_env().openshell_gateway_manifest_path()
}

/// Mirrors `config.OpenShellMutationLockPath`.
pub fn openshell_mutation_lock_path() -> PathBuf {
    ConfigPaths::from_env().openshell_mutation_lock_path()
}

/// Mirrors `config.InstallationIDPath`.
pub fn installation_id_path() -> PathBuf {
    ConfigPaths::from_env().installation_id_path()
}

/// Mirrors `config.InstallationIDLockPath`.
pub fn installation_id_lock_path() -> PathBuf {
    ConfigPaths::from_env().installation_id_lock_path()
}

/// Mirrors `config.SandboxPackageCacheDir`.
pub fn sandbox_package_cache_dir(package_hash: &str) -> PathBuf {
    ConfigPaths::from_env().sandbox_package_cache_dir(package_hash)
}

/// Mirrors `config.SandboxesPath`.
pub fn sandboxes_path() -> PathBuf {
    ConfigPaths::from_env().sandboxes_path()
}

/// Mirrors `config.RouterConfigPath`.
pub fn router_config_path() -> PathBuf {
    ConfigPaths::from_env().router_config_path()
}

/// Mirrors `config.RouterPIDPath`.
pub fn router_pid_path() -> PathBuf {
    ConfigPaths::from_env().router_pid_path()
}

/// Mirrors `config.RouterLogPath`.
pub fn router_log_path() -> PathBuf {
    ConfigPaths::from_env().router_log_path()
}

/// Mirrors `config.KnownHostsPath`.
pub fn known_hosts_path() -> PathBuf {
    ConfigPaths::from_env().known_hosts_path()
}

/// Mirrors `config.VMsPath`.
pub fn vms_path() -> PathBuf {
    ConfigPaths::from_env().vms_path()
}

/// Mirrors `config.CredentialsPath`.
pub fn credentials_path() -> PathBuf {
    ConfigPaths::from_env().credentials_path()
}
