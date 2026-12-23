// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use noca_config::{
    Config, ConfigError, ConfigPaths, DEFAULT_SERVICE_RELEASE_API_URL, DIR_NAME,
    ENV_CREDENTIAL_ROOT, ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI, ENV_SERVICE_BINARIES_PATH,
    ENV_SERVICE_PACKAGE_S3_BASE_URI, ENV_SERVICE_RELEASE_API_URL, ENV_SERVICES_VERSION, YamlScalar,
    default_cli_config_path_with, ensure_dir, ensure_private_dir, load, load_or_default, save,
    try_dir_with,
};

static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("noca-config-{label}-{pid}-{nanos}-{seq}"));
        fs::create_dir_all(&path).expect("create temp test dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn env_lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |key| map.get(key).cloned()
}

#[test]
fn config_paths_match_go_reference() {
    let home = PathBuf::from("/tmp/noca-home");
    let root = home.join(DIR_NAME);
    let paths = ConfigPaths::from_home(&home);

    assert_eq!(paths.root(), root.as_path());
    assert_eq!(paths.config_path(), root.join("config.yaml"));
    assert_eq!(paths.file_path("bindings.yaml"), root.join("bindings.yaml"));
    assert_eq!(paths.cache_dir(), root.join("cache"));
    assert_eq!(
        paths.service_packages_cache_dir(),
        root.join("cache").join("services")
    );
    assert_eq!(paths.service_tls_dir(), root.join("service-tls"));
    assert_eq!(paths.mcp_dir(), root.join("mcp"));
    assert_eq!(
        paths.mcp_servers_registry_path(),
        root.join("mcp").join("servers.yaml")
    );
    assert_eq!(paths.openshell_root_dir(), root.join("openshell"));
    assert_eq!(
        paths.openshell_cache_dir("0.0.1", "linux-amd64"),
        root.join("openshell").join("0.0.1").join("linux-amd64")
    );
    assert_eq!(paths.operations_dir(), root.join("operations"));
    assert_eq!(
        paths.openshell_gateway_dir(),
        root.join("openshell").join("gateway")
    );
    assert_eq!(
        paths.openshell_gateway_manifest_path(),
        root.join("openshell").join("gateway").join("manifest.yaml")
    );
    assert_eq!(
        paths.openshell_mutation_lock_path(),
        root.join("openshell").join(".mutation.lock")
    );
    assert_eq!(paths.installation_id_path(), root.join("installation-id"));
    assert_eq!(
        paths.installation_id_lock_path(),
        root.join(".installation-id.lock")
    );
    assert_eq!(
        paths.sandbox_package_cache_dir("deadbeef"),
        root.join("cache").join("sandbox-packages").join("deadbeef")
    );
    assert_eq!(paths.sandboxes_path(), root.join("sandboxes.yaml"));
    assert_eq!(paths.router_config_path(), root.join("router.yaml"));
    assert_eq!(paths.router_pid_path(), root.join("router.pid"));
    assert_eq!(paths.router_log_path(), root.join("router.log"));
    assert_eq!(paths.known_hosts_path(), root.join("known_hosts"));
    assert_eq!(paths.vms_path(), root.join("vms.yaml"));
    assert_eq!(paths.credentials_path(), root.join("credentials.json"));
}

#[test]
fn credential_root_overrides_state_dir_but_not_default_cli_config_path() {
    let env = env_lookup(&[
        ("HOME", "/home/alice"),
        (ENV_CREDENTIAL_ROOT, "/var/lib/noca-custom"),
    ]);
    assert_eq!(
        try_dir_with(&env).unwrap(),
        PathBuf::from("/var/lib/noca-custom")
    );
    assert_eq!(
        ConfigPaths::try_from_env_with(&env).unwrap().vms_path(),
        PathBuf::from("/var/lib/noca-custom/vms.yaml")
    );
    assert_eq!(
        default_cli_config_path_with(&env).unwrap(),
        PathBuf::from("/home/alice/.noca/config.yaml")
    );

    // Empty NOCA_CREDENTIAL_ROOT falls back to HOME/.noca just like Go.
    let empty_root = env_lookup(&[("HOME", "/home/alice"), (ENV_CREDENTIAL_ROOT, "")]);
    assert_eq!(
        try_dir_with(&empty_root).unwrap(),
        PathBuf::from("/home/alice/.noca")
    );

    // Missing HOME without NOCA_CREDENTIAL_ROOT returns MissingHomeDir.
    let no_home = env_lookup(&[("HOME", "")]);
    assert!(matches!(
        try_dir_with(&no_home),
        Err(ConfigError::MissingHomeDir)
    ));
}

#[test]
fn ensure_dir_and_private_dir_create_expected_modes() {
    let tmp = TempDir::new("dirs");
    let public_nested = tmp.path().join("a").join("b");
    let created = ensure_dir(&public_nested).unwrap();
    assert_eq!(created, public_nested);
    assert!(public_nested.is_dir());

    let private_nested = tmp.path().join("secret").join("sub");
    let created_priv = ensure_private_dir(&private_nested).unwrap();
    assert_eq!(created_priv, private_nested);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&private_nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        // Existing outer temp dir must not have been chmod'ed to 0o700 by accident.
        let parent_mode = fs::metadata(tmp.path()).unwrap().permissions().mode() & 0o777;
        assert_ne!(parent_mode, 0o700);

        let link_path = tmp.path().join("symlink-dir");
        std::os::unix::fs::symlink(&private_nested, &link_path).unwrap();
        assert!(ensure_private_dir(&link_path).is_err());
    }

    assert!(ensure_dir("").is_err());
    assert!(ensure_private_dir("").is_err());
}

#[test]
fn default_config_matches_go_reference_defaults() {
    let cfg = Config::default();
    assert_eq!(cfg.noca_services_version, None);
    assert_eq!(cfg.service_release_api_url, DEFAULT_SERVICE_RELEASE_API_URL);
    assert_eq!(cfg.service_package_s3_base_uri, None);
    assert_eq!(cfg.service_binaries_path, None);
    assert!(cfg.extra.is_empty());
}

#[test]
fn load_missing_file_distinguishes_strict_and_default() {
    let tmp = TempDir::new("missing");
    let missing = tmp.path().join("config.yaml");

    assert!(matches!(
        load(&missing),
        Err(ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound
    ));
    assert_eq!(load_or_default(&missing).unwrap(), Config::default());
}

#[test]
fn parses_valid_yaml_variants_and_preserves_unknown_scalars() {
    let input = "\u{feff}---\r\n\
# Top-level comment\r\n\
noca_services_version: 0.0.66 # pinned release\r\n\
service_release_api_url: \"https://mirror.example/releases#v1\"\r\n\
service_package_s3_base_uri: 's3://bucket/it''s-prefix'\r\n\
service_binaries_path: \"  /opt/noca/bin  \"\r\n\
custom_bool: true\r\n\
custom_int: -42\r\n\
custom_float: 3.14\r\n\
custom_null: ~\r\n\
custom_escaped: \"line1\\nline2\\t\\u0041\\x21\"\r\n\
\"quoted_key\": \"true\"\r\n\
...\r\n";

    let cfg = Config::from_yaml(input).unwrap();
    assert_eq!(cfg.noca_services_version.as_deref(), Some("0.0.66"));
    assert_eq!(
        cfg.service_release_api_url,
        "https://mirror.example/releases#v1"
    );
    assert_eq!(
        cfg.service_package_s3_base_uri.as_deref(),
        Some("s3://bucket/it's-prefix")
    );
    assert_eq!(cfg.service_binaries_path.as_deref(), Some("/opt/noca/bin"));
    assert_eq!(cfg.extra.get("custom_bool"), Some(&YamlScalar::Bool(true)));
    assert_eq!(cfg.extra.get("custom_int"), Some(&YamlScalar::Int(-42)));
    assert_eq!(
        cfg.extra.get("custom_float"),
        Some(&YamlScalar::Float("3.14".to_owned()))
    );
    assert_eq!(cfg.extra.get("custom_null"), Some(&YamlScalar::Null));
    assert_eq!(
        cfg.extra.get("custom_escaped"),
        Some(&YamlScalar::String("line1\nline2\tA!".to_owned()))
    );
    assert_eq!(
        cfg.extra.get("quoted_key"),
        Some(&YamlScalar::String("true".to_owned()))
    );

    // Round-trip through YAML preserves all typed fields and unknown scalars.
    let rendered = cfg.to_yaml().unwrap();
    let reparsed = Config::from_yaml(&rendered).unwrap();
    assert_eq!(reparsed, cfg);
    assert!(rendered.contains("noca_services_version: 0.0.66\n"));
    assert!(rendered.contains("custom_bool: true\n"));
    assert!(rendered.contains("quoted_key: \"true\"\n"));
}

#[test]
fn empty_or_null_known_keys_fall_back_to_defaults() {
    let input = "\
noca_services_version:
service_release_api_url: \"   \"
service_package_s3_base_uri: null
service_binaries_path: \"\"
";
    assert_eq!(Config::from_yaml(input).unwrap(), Config::default());
    assert_eq!(
        Config::from_yaml("# comment only\n").unwrap(),
        Config::default()
    );
}

#[test]
fn rejects_duplicate_malformed_and_unsupported_yaml() {
    let cases = [
        (
            "duplicate key",
            "noca_services_version: 0.1.0\nnoca_services_version: 0.2.0\n",
            2,
        ),
        ("nested mapping", "nested:\n  child: value\n", 2),
        ("sequence", "- item\n", 1),
        ("block scalar", "note: |\n  hello\n", 1),
        ("flow mapping", "meta: {a: 1}\n", 1),
        ("flow sequence", "items: [1, 2]\n", 1),
        ("anchor", "a: &ref value\n", 1),
        ("tag", "a: !!str value\n", 1),
        ("unterminated double quote", "a: \"oops\n", 1),
        ("unterminated single quote", "a: 'oops\n", 1),
        ("bad escape", "a: \"\\q\"\n", 1),
        ("trailing garbage", "a: \"ok\" trailing\n", 1),
        ("multi document", "a: 1\n---\nb: 2\n", 2),
        ("content after end marker", "a: 1\n...\nb: 2\n", 3),
        ("missing colon", "just_a_token\n", 1),
        ("no space after colon", "a:b\n", 1),
    ];

    for (name, input, expected_line) in cases {
        let err = Config::from_yaml(input).expect_err(name);
        match err {
            ConfigError::Parse { line, .. } => {
                assert_eq!(line, expected_line, "case '{name}' error: {err}");
            }
            other => panic!("case '{name}' returned unexpected error: {other}"),
        }
    }
}

#[test]
fn env_overrides_match_go_precedence_rules() {
    let mut cfg = Config::from_yaml(
        "\
noca_services_version: 0.0.66
service_release_api_url: https://file.example/releases
service_package_s3_base_uri: s3://file/services
service_binaries_path: /file/bin
",
    )
    .unwrap();

    // Blank environment overrides must not clobber config file values.
    cfg.apply_env_with(env_lookup(&[
        (ENV_SERVICES_VERSION, "   "),
        (ENV_SERVICE_RELEASE_API_URL, ""),
        (ENV_SERVICE_PACKAGE_S3_BASE_URI, ""),
        (ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI, " "),
        (ENV_SERVICE_BINARIES_PATH, ""),
    ]));
    assert_eq!(cfg.noca_services_version.as_deref(), Some("0.0.66"));
    assert_eq!(cfg.service_release_api_url, "https://file.example/releases");
    assert_eq!(
        cfg.service_package_s3_base_uri.as_deref(),
        Some("s3://file/services")
    );
    assert_eq!(cfg.service_binaries_path.as_deref(), Some("/file/bin"));

    // Legacy S3 env overrides file when primary env is unset/empty.
    cfg.apply_env_with(env_lookup(&[
        (ENV_SERVICE_PACKAGE_S3_BASE_URI, ""),
        (
            ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI,
            "s3://legacy/services",
        ),
    ]));
    assert_eq!(
        cfg.service_package_s3_base_uri.as_deref(),
        Some("s3://legacy/services")
    );

    // Primary S3 env takes precedence over legacy S3 env, and other overrides apply.
    cfg.apply_env_with(env_lookup(&[
        (ENV_SERVICES_VERSION, " 0.0.77 "),
        (
            ENV_SERVICE_RELEASE_API_URL,
            "https://mirror.example/releases",
        ),
        (ENV_SERVICE_PACKAGE_S3_BASE_URI, "s3://new/services"),
        (
            ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI,
            "s3://legacy/services",
        ),
        (ENV_SERVICE_BINARIES_PATH, "/env/bin"),
    ]));
    assert_eq!(cfg.noca_services_version.as_deref(), Some("0.0.77"));
    assert_eq!(
        cfg.service_release_api_url,
        "https://mirror.example/releases"
    );
    assert_eq!(
        cfg.service_package_s3_base_uri.as_deref(),
        Some("s3://new/services")
    );
    assert_eq!(cfg.service_binaries_path.as_deref(), Some("/env/bin"));
}

#[test]
fn save_writes_atomically_with_private_permissions_and_round_trips() {
    let tmp = TempDir::new("save");
    let config_dir = tmp.path().join(".noca");
    let path = config_dir.join("config.yaml");

    let mut cfg = Config {
        noca_services_version: Some("0.0.66".to_owned()),
        service_release_api_url: "https://mirror.example/releases".to_owned(),
        service_package_s3_base_uri: Some("s3://bucket/prefix".to_owned()),
        service_binaries_path: Some("/opt/noca".to_owned()),
        extra: Default::default(),
    };
    cfg.extra
        .insert("keep_flag".to_owned(), YamlScalar::Bool(false));
    cfg.extra
        .insert("keep_zero".to_owned(), YamlScalar::String("007".to_owned()));

    save(&path, &cfg).unwrap();
    let loaded = load(&path).unwrap();
    assert_eq!(loaded, cfg);

    // No leftover temp files in directory.
    let entries: Vec<_> = fs::read_dir(&config_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["config.yaml".to_owned()]);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&config_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let outer_mode = fs::metadata(tmp.path()).unwrap().permissions().mode() & 0o777;
        assert_ne!(outer_mode, 0o700);
    }

    // Overwriting replaces content atomically.
    let updated = Config::default();
    save(&path, &updated).unwrap();
    assert_eq!(load(&path).unwrap(), updated);
}

#[test]
fn save_validates_config_and_rejects_invalid_targets() {
    let tmp = TempDir::new("validate");
    let path = tmp.path().join("config.yaml");

    let bad_url = Config {
        service_release_api_url: "   ".to_owned(),
        ..Default::default()
    };
    assert!(matches!(
        save(&path, &bad_url),
        Err(ConfigError::InvalidValue { field, .. }) if field == "service_release_api_url"
    ));

    let mut colliding = Config::default();
    colliding.extra.insert(
        "noca_services_version".to_owned(),
        YamlScalar::String("1.0".to_owned()),
    );
    assert!(matches!(
        save(&path, &colliding),
        Err(ConfigError::InvalidValue { field, .. }) if field == "extra"
    ));

    // Special characters inside unknown keys are quoted cleanly and round-trip.
    let mut special = Config::default();
    special.extra.insert(
        "odd\"key\\{1}".to_owned(),
        YamlScalar::String("v".to_owned()),
    );
    let special_yaml = special.to_yaml().unwrap();
    assert!(special_yaml.contains("\"odd\\\"key\\\\{1}\": v\n"));
    assert_eq!(Config::from_yaml(&special_yaml).unwrap(), special);

    assert!(matches!(
        save("", &Config::default()),
        Err(ConfigError::InvalidValue { field, .. }) if field == "path"
    ));

    // Directory target is rejected.
    let dir_target = tmp.path().join("as-dir");
    fs::create_dir(&dir_target).unwrap();
    assert!(save(&dir_target, &Config::default()).is_err());

    // Symlink target is rejected.
    #[cfg(unix)]
    {
        let real = tmp.path().join("real.yaml");
        fs::write(&real, "").unwrap();
        let link = tmp.path().join("link.yaml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(save(&link, &Config::default()).is_err());
    }

    // Non-UTF-8 file fails cleanly on load.
    let binary_path = tmp.path().join("bad-utf8.yaml");
    fs::write(&binary_path, [0xff, 0xfe, 0xfd]).unwrap();
    assert!(matches!(load(&binary_path), Err(ConfigError::Io { .. })));
}

#[test]
fn process_env_integration_in_isolated_subprocess() {
    const CHILD_FLAG: &str = "NOCA_CONFIG_TEST_SUBPROCESS";
    if std::env::var_os(CHILD_FLAG).is_some() {
        let paths = ConfigPaths::from_env();
        assert_eq!(paths.root(), Path::new("/tmp/noca-sub-root"));
        assert_eq!(
            noca_config::credentials_path(),
            PathBuf::from("/tmp/noca-sub-root/credentials.json")
        );
        assert_eq!(
            noca_config::router_config_path(),
            PathBuf::from("/tmp/noca-sub-root/router.yaml")
        );
        assert_eq!(
            noca_config::router_pid_path(),
            PathBuf::from("/tmp/noca-sub-root/router.pid")
        );
        assert_eq!(
            noca_config::router_log_path(),
            PathBuf::from("/tmp/noca-sub-root/router.log")
        );
        assert_eq!(
            noca_config::known_hosts_path(),
            PathBuf::from("/tmp/noca-sub-root/known_hosts")
        );
        assert_eq!(
            noca_config::vms_path(),
            PathBuf::from("/tmp/noca-sub-root/vms.yaml")
        );
        assert_eq!(
            noca_config::service_packages_cache_dir(),
            PathBuf::from("/tmp/noca-sub-root/cache/services")
        );
        assert_eq!(
            noca_config::mcp_dir(),
            PathBuf::from("/tmp/noca-sub-root/mcp")
        );
        assert_eq!(
            noca_config::mcp_servers_registry_path(),
            PathBuf::from("/tmp/noca-sub-root/mcp/servers.yaml")
        );
        assert_eq!(
            noca_config::operations_dir(),
            PathBuf::from("/tmp/noca-sub-root/operations")
        );
        assert_eq!(
            noca_config::default_cli_config_path().unwrap(),
            PathBuf::from("/tmp/noca-sub-home/.noca/config.yaml")
        );
        let cfg = noca_config::load_effective("/tmp/noca-sub-root/missing.yaml").unwrap();
        assert_eq!(cfg.noca_services_version.as_deref(), Some("0.0.99"));
        assert_eq!(cfg.service_release_api_url, "https://sub.example/releases");
        assert_eq!(
            cfg.service_package_s3_base_uri.as_deref(),
            Some("s3://primary/prefix")
        );
        assert_eq!(cfg.service_binaries_path.as_deref(), Some("/sub/bin"));
        return;
    }

    let exe = std::env::current_exe().expect("locate test binary");
    let status = Command::new(exe)
        .args([
            "--exact",
            "process_env_integration_in_isolated_subprocess",
            "--nocapture",
        ])
        .env(CHILD_FLAG, "1")
        .env("HOME", "/tmp/noca-sub-home")
        .env(ENV_CREDENTIAL_ROOT, "/tmp/noca-sub-root")
        .env(ENV_SERVICES_VERSION, "0.0.99")
        .env(ENV_SERVICE_RELEASE_API_URL, "https://sub.example/releases")
        .env(ENV_SERVICE_PACKAGE_S3_BASE_URI, "s3://primary/prefix")
        .env(ENV_LEGACY_SERVICE_PACKAGE_S3_BASE_URI, "s3://legacy/prefix")
        .env(ENV_SERVICE_BINARIES_PATH, "/sub/bin")
        .status()
        .expect("spawn subprocess test");
    assert!(status.success(), "subprocess test failed: {status}");
}
