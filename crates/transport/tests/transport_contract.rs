// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

use noca_transport::{
    MAX_MANIFEST_BYTES, REQUIRED_SERVICES, REQUIRED_TRANSPORT_SCHEME,
    SERVICE_TRANSPORT_MANIFEST_NAME, SERVICE_TRANSPORT_VERSION, ServiceTlsConfig,
    ServiceTransportManifest, TLS_CERT_FILE_ENV, TLS_KEY_FILE_ENV, TransportError,
    uvicorn_tls_kwargs,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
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
        let path = std::env::temp_dir().join(format!("noca-transport-{label}-{pid}-{seq}"));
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

fn reference_controllers_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("NOCA_CONTROLLERS").expect("set NOCA_CONTROLLERS"))
}

fn lookup_from(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn canonical_manifest_round_trips_via_serde_json() {
    let manifest = ServiceTransportManifest::canonical();
    assert_eq!(manifest.version(), SERVICE_TRANSPORT_VERSION);
    assert_eq!(manifest.services().len(), REQUIRED_SERVICES.len());
    for service in REQUIRED_SERVICES {
        assert_eq!(manifest.scheme(service), Some(REQUIRED_TRANSPORT_SCHEME));
    }
    assert_eq!(manifest.scheme("unknown"), None);

    let json_text = manifest.to_json_string();
    let parsed = ServiceTransportManifest::parse_str(&json_text).expect("round-trip parse");
    assert_eq!(parsed, manifest);

    let value: Value = manifest.to_json_value();
    assert_eq!(value["version"], 1);
    assert_eq!(value["services"]["computer_use"], "https");
    assert_eq!(value["services"]["browser_use"], "https");
    assert_eq!(value["services"]["terminal_use"], "https");
}

#[test]
fn accepts_valid_manifest_with_unknown_top_level_field() {
    let json = r#"{
        "version": 1,
        "services": {
            "terminal_use": "https",
            "computer_use": "https",
            "browser_use": "https"
        },
        "metadata": {"note": "future additive field"}
    }"#;
    let parsed = ServiceTransportManifest::parse_str(json).expect("valid manifest");
    assert_eq!(parsed, ServiceTransportManifest::canonical());
}

#[test]
fn rejects_empty_manifest() {
    let err = ServiceTransportManifest::parse_bytes(b"").expect_err("empty must fail");
    assert!(matches!(err, TransportError::MissingManifest));
    assert_eq!(
        err.to_string(),
        format!("missing required {SERVICE_TRANSPORT_MANIFEST_NAME}")
    );
    assert!(err.source().is_none());
}

#[test]
fn rejects_malformed_json_and_trailing_tokens() {
    let cases: &[&[u8]] = &[
        b"   ",
        b"{",
        b"[]",
        b"null",
        b"\"string\"",
        b"42",
        b"true",
        b"\xff\xfe",
        br#"{"version":1,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}} trailing"#,
        b"\xef\xbb\xbf{\"version\":1,\"services\":{\"computer_use\":\"https\",\"browser_use\":\"https\",\"terminal_use\":\"https\"}}",
    ];
    for bytes in cases {
        let err = ServiceTransportManifest::parse_bytes(bytes).expect_err("must fail decode");
        assert!(
            matches!(err, TransportError::DecodeManifest(_)),
            "expected DecodeManifest for {bytes:?}, got {err:?}"
        );
        assert!(
            err.to_string()
                .starts_with("decode service-transport.json: ")
        );
    }
}

#[test]
fn rejects_missing_invalid_and_unsupported_versions() {
    let missing =
        r#"{"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#;
    let err = ServiceTransportManifest::parse_str(missing).expect_err("missing version");
    assert!(matches!(err, TransportError::MissingVersion));
    assert!(err.to_string().contains("missing required version"));

    for (raw, expected) in [
        (
            r#"{"version":0,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
            0_i128,
        ),
        (
            r#"{"version":2,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
            2_i128,
        ),
        (
            r#"{"version":-1,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
            -1_i128,
        ),
    ] {
        let err = ServiceTransportManifest::parse_str(raw).expect_err("unsupported version");
        assert!(matches!(err, TransportError::UnsupportedVersion(v) if v == expected));
        assert_eq!(
            err.to_string(),
            format!("unsupported {SERVICE_TRANSPORT_MANIFEST_NAME} version {expected}")
        );
    }

    for bad_type in [
        r#"{"version":"1","services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":1.0,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":true,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":null,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":18446744073709551616,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
    ] {
        let err = ServiceTransportManifest::parse_str(bad_type).expect_err("bad version type");
        assert!(matches!(err, TransportError::DecodeManifest(_)));
    }
}

#[test]
fn rejects_unsupported_service_mappings() {
    let cases = [
        ("missing services", r#"{"version":1}"#),
        ("null services", r#"{"version":1,"services":null}"#),
        (
            "legacy HTTP computer",
            r#"{"version":1,"services":{"computer_use":"http","browser_use":"https","terminal_use":"https"}}"#,
        ),
        (
            "partial",
            r#"{"version":1,"services":{"computer_use":"https","browser_use":"https"}}"#,
        ),
        (
            "unsupported transport browser",
            r#"{"version":1,"services":{"computer_use":"https","browser_use":"http","terminal_use":"https"}}"#,
        ),
        (
            "unsupported transport terminal",
            r#"{"version":1,"services":{"computer_use":"https","browser_use":"https","terminal_use":"wss"}}"#,
        ),
        (
            "uppercase HTTPS",
            r#"{"version":1,"services":{"computer_use":"HTTPS","browser_use":"https","terminal_use":"https"}}"#,
        ),
        (
            "trailing space scheme",
            r#"{"version":1,"services":{"computer_use":"https ","browser_use":"https","terminal_use":"https"}}"#,
        ),
        (
            "extra service",
            r#"{"version":1,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https","other":"https"}}"#,
        ),
        (
            "renamed service",
            r#"{"version":1,"services":{"computer":"https","browser_use":"https","terminal_use":"https"}}"#,
        ),
    ];
    for (name, manifest) in cases {
        let Err(actual) = ServiceTransportManifest::parse_str(manifest) else {
            panic!("expected failure for {name}");
        };
        assert!(
            matches!(actual, TransportError::UnsupportedServiceMapping),
            "case {name}: got {actual:?}"
        );
        assert!(actual.to_string().contains("unsupported service mapping"));
    }
}

#[test]
fn rejects_non_object_services_non_string_schemes_and_duplicate_keys() {
    let cases = [
        r#"{"version":1,"services":[]}"#,
        r#"{"version":1,"services":"https"}"#,
        r#"{"version":1,"services":{"computer_use":true,"browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":1,"services":{"computer_use":null,"browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":1,"version":1,"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":1,"services":{},"services":{"computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
        r#"{"version":1,"services":{"computer_use":"http","computer_use":"https","browser_use":"https","terminal_use":"https"}}"#,
    ];
    for manifest in cases {
        let err = ServiceTransportManifest::parse_str(manifest).expect_err("must reject");
        assert!(
            matches!(err, TransportError::DecodeManifest(_)),
            "expected DecodeManifest for {manifest}, got {err:?}"
        );
    }
}

#[test]
fn load_file_validates_regular_file_and_size_limit() {
    let dir = TempDir::new("manifest-file");
    let valid_path = dir.path().join(SERVICE_TRANSPORT_MANIFEST_NAME);
    fs::write(
        &valid_path,
        ServiceTransportManifest::canonical().to_json_string(),
    )
    .expect("write valid manifest");
    assert_eq!(
        ServiceTransportManifest::load_file(&valid_path).expect("load valid"),
        ServiceTransportManifest::canonical()
    );

    let missing_path = dir.path().join("missing.json");
    let missing_err = ServiceTransportManifest::load_file(&missing_path).expect_err("missing");
    assert!(matches!(missing_err, TransportError::Io { .. }));
    assert!(missing_err.source().is_some());
    assert!(
        missing_err
            .to_string()
            .contains("service transport I/O error")
    );

    let dir_err = ServiceTransportManifest::load_file(dir.path()).expect_err("directory");
    assert!(matches!(dir_err, TransportError::Io { .. }));
    assert!(dir_err.to_string().contains("not a regular file"));

    let exact_limit_path = dir.path().join("exact-limit.json");
    let base = ServiceTransportManifest::canonical().to_json_string();
    let mut exact_payload = base.clone();
    exact_payload.push_str(&" ".repeat(MAX_MANIFEST_BYTES - base.len()));
    assert_eq!(exact_payload.len(), MAX_MANIFEST_BYTES);
    fs::write(&exact_limit_path, exact_payload).expect("write exact-limit");
    assert_eq!(
        ServiceTransportManifest::load_file(&exact_limit_path).expect("exact limit valid"),
        ServiceTransportManifest::canonical()
    );

    let oversized_path = dir.path().join("oversized.json");
    let mut payload = base;
    payload.push_str(&" ".repeat(MAX_MANIFEST_BYTES));
    fs::write(&oversized_path, payload).expect("write oversized");
    let size_err = ServiceTransportManifest::load_file(&oversized_path).expect_err("oversized");
    assert!(matches!(
        size_err,
        TransportError::ManifestTooLarge {
            max_bytes: MAX_MANIFEST_BYTES
        }
    ));
    assert!(size_err.to_string().contains("exceeds maximum size"));
}

#[test]
fn tls_files_are_required_and_trimmed() {
    let cases = [
        vec![],
        vec![(TLS_CERT_FILE_ENV, "/tmp/server.pem")],
        vec![(TLS_KEY_FILE_ENV, "/tmp/server-key.pem")],
        vec![
            (TLS_CERT_FILE_ENV, "   "),
            (TLS_KEY_FILE_ENV, "/tmp/server-key.pem"),
        ],
        vec![
            (TLS_CERT_FILE_ENV, "/tmp/server.pem"),
            (TLS_KEY_FILE_ENV, "\t\n"),
        ],
    ];
    for pairs in cases {
        let env = lookup_from(&pairs);
        let err = uvicorn_tls_kwargs(|k| env.get(k).cloned()).expect_err("must require both");
        assert!(matches!(err, TransportError::MissingTlsEnv));
        assert_eq!(
            err.to_string(),
            format!("{TLS_CERT_FILE_ENV} and {TLS_KEY_FILE_ENV} are required")
        );
    }
}

#[test]
fn tls_files_must_exist_as_regular_files() {
    let dir = TempDir::new("tls-missing");
    let cert_file = dir.path().join("server.pem");
    fs::write(&cert_file, "certificate").expect("write cert");

    let env_missing_cert = lookup_from(&[
        (TLS_CERT_FILE_ENV, "/missing/server.pem"),
        (TLS_KEY_FILE_ENV, "/missing/server-key.pem"),
    ]);
    let err = uvicorn_tls_kwargs(|k| env_missing_cert.get(k).cloned()).expect_err("missing cert");
    assert!(matches!(
        err,
        TransportError::InvalidTlsFile {
            variable: TLS_CERT_FILE_ENV,
            ..
        }
    ));
    assert_eq!(
        err.to_string(),
        format!("{TLS_CERT_FILE_ENV} does not reference a readable file: /missing/server.pem")
    );

    let env_dir_key = lookup_from(&[
        (TLS_CERT_FILE_ENV, cert_file.to_str().expect("utf8")),
        (TLS_KEY_FILE_ENV, dir.path().to_str().expect("utf8")),
    ]);
    let err = uvicorn_tls_kwargs(|k| env_dir_key.get(k).cloned()).expect_err("dir key");
    assert!(matches!(
        err,
        TransportError::InvalidTlsFile {
            variable: TLS_KEY_FILE_ENV,
            ..
        }
    ));
    assert!(err.to_string().contains(TLS_KEY_FILE_ENV));
}

#[test]
fn returns_uvicorn_builtin_tls_arguments_and_preserves_trimmed_paths() {
    let dir = TempDir::new("tls-valid");
    let cert_file = dir.path().join("server.pem");
    let key_file = dir.path().join("server-key.pem");
    fs::write(&cert_file, "certificate").expect("write cert");
    fs::write(&key_file, "private key").expect("write key");

    let padded_cert = format!("  {}  ", cert_file.display());
    let padded_key = format!("\t{}\n", key_file.display());
    let env = lookup_from(&[
        (TLS_CERT_FILE_ENV, &padded_cert),
        (TLS_KEY_FILE_ENV, &padded_key),
    ]);

    let config = ServiceTlsConfig::from_lookup(|k| env.get(k).cloned()).expect("valid tls config");
    assert_eq!(config.cert_file(), cert_file.to_str().unwrap());
    assert_eq!(config.key_file(), key_file.to_str().unwrap());
    assert_eq!(config.cert_path(), cert_file.as_path());
    assert_eq!(config.key_path(), key_file.as_path());

    let kwargs = uvicorn_tls_kwargs(|k| env.get(k).cloned()).expect("kwargs");
    let expected = BTreeMap::from([
        ("ssl_certfile", cert_file.to_string_lossy().into_owned()),
        ("ssl_keyfile", key_file.to_string_lossy().into_owned()),
    ]);
    assert_eq!(kwargs, expected);
}

#[test]
fn from_env_returns_error_when_tls_vars_missing() {
    // Only asserts behavior if caller has not set the env vars in this process.
    if std::env::var_os(TLS_CERT_FILE_ENV).is_none() || std::env::var_os(TLS_KEY_FILE_ENV).is_none()
    {
        let err = ServiceTlsConfig::from_env().expect_err("missing env");
        assert!(matches!(err, TransportError::MissingTlsEnv));
    }
}

#[test]
#[ignore = "requires pinned NOCA_CONTROLLERS and Python 3"]
fn parity_with_reference_manifest_and_python_service_transport() {
    let ref_dir = reference_controllers_dir();
    assert!(ref_dir.is_dir());

    let manifest_path = ref_dir.join(SERVICE_TRANSPORT_MANIFEST_NAME);
    let loaded =
        ServiceTransportManifest::load_file(&manifest_path).expect("reference manifest parses");
    assert_eq!(loaded, ServiceTransportManifest::canonical());

    let ref_json: Value =
        serde_json::from_slice(&fs::read(&manifest_path).expect("read ref manifest"))
            .expect("ref json");
    assert_eq!(loaded.to_json_value(), ref_json);

    let dir = TempDir::new("py-parity");
    let cert_file = dir.path().join("server.pem");
    let key_file = dir.path().join("server-key.pem");
    fs::write(&cert_file, "synthetic cert").expect("write cert");
    fs::write(&key_file, "synthetic key").expect("write key");

    let script = r#"
import json, sys
sys.path.insert(0, sys.argv[1])
import service_transport

cert, key = sys.argv[2], sys.argv[3]
out = {
    "cert_env": service_transport.TLS_CERT_FILE_ENV,
    "key_env": service_transport.TLS_KEY_FILE_ENV,
    "cases": {},
}
for name, env in [
    ("empty", {}),
    ("only_cert", {service_transport.TLS_CERT_FILE_ENV: cert}),
    ("missing_cert", {service_transport.TLS_CERT_FILE_ENV: "/missing/server.pem", service_transport.TLS_KEY_FILE_ENV: key}),
    ("missing_key", {service_transport.TLS_CERT_FILE_ENV: cert, service_transport.TLS_KEY_FILE_ENV: "/missing/server-key.pem"}),
    ("dir_as_cert", {service_transport.TLS_CERT_FILE_ENV: sys.argv[4], service_transport.TLS_KEY_FILE_ENV: key}),
    ("valid_padded", {service_transport.TLS_CERT_FILE_ENV: f"  {cert}  ", service_transport.TLS_KEY_FILE_ENV: f"\t{key}\n"}),
]:
    try:
        out["cases"][name] = {"ok": service_transport.uvicorn_tls_kwargs(env)}
    except RuntimeError as exc:
        out["cases"][name] = {"err": str(exc)}
print(json.dumps(out))
"#;

    let output = Command::new("python3")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg("-c")
        .arg(script)
        .arg(&ref_dir)
        .arg(&cert_file)
        .arg(&key_file)
        .arg(dir.path())
        .output()
        .expect("run python3 parity probe");
    assert!(
        output.status.success(),
        "python parity probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let py: Value = serde_json::from_slice(&output.stdout).expect("parse python json");

    assert_eq!(py["cert_env"], TLS_CERT_FILE_ENV);
    assert_eq!(py["key_env"], TLS_KEY_FILE_ENV);

    let cert_s = cert_file.to_str().unwrap();
    let key_s = key_file.to_str().unwrap();
    let padded_cert = format!("  {cert_s}  ");
    let padded_key = format!("\t{key_s}\n");

    let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("empty", vec![]),
        ("only_cert", vec![(TLS_CERT_FILE_ENV, cert_s)]),
        (
            "missing_cert",
            vec![
                (TLS_CERT_FILE_ENV, "/missing/server.pem"),
                (TLS_KEY_FILE_ENV, key_s),
            ],
        ),
        (
            "missing_key",
            vec![
                (TLS_CERT_FILE_ENV, cert_s),
                (TLS_KEY_FILE_ENV, "/missing/server-key.pem"),
            ],
        ),
        (
            "dir_as_cert",
            vec![
                (TLS_CERT_FILE_ENV, dir.path().to_str().unwrap()),
                (TLS_KEY_FILE_ENV, key_s),
            ],
        ),
        (
            "valid_padded",
            vec![
                (TLS_CERT_FILE_ENV, &padded_cert),
                (TLS_KEY_FILE_ENV, &padded_key),
            ],
        ),
    ];

    for (name, pairs) in cases {
        let env = lookup_from(&pairs);
        let rs = uvicorn_tls_kwargs(|k| env.get(k).cloned());
        match (rs, &py["cases"][name]) {
            (Ok(kwargs), py_case) if py_case.get("ok").is_some() => {
                assert_eq!(
                    serde_json::to_value(kwargs).expect("serialize kwargs"),
                    py_case["ok"],
                    "case {name} ok mismatch"
                );
            }
            (Err(err), py_case) if py_case.get("err").is_some() => {
                assert_eq!(
                    err.to_string(),
                    py_case["err"].as_str().unwrap(),
                    "case {name} error mismatch"
                );
            }
            (rs, py_case) => panic!("case {name} outcome mismatch: rs={rs:?}, py={py_case}"),
        }
    }
}
