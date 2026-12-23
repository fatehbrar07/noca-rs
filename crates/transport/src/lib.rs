// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Controller service transport contract parsing and validation.
//!
//! Covers:
//! - `controllers/service-transport.json` schema validation matching
//!   `internal/vm/service_packages.go` (`validateServiceTransportManifest`) and
//!   `controllers/scripts/verify_service_artifacts.py`.
//! - `controllers/service_transport.py` mandatory TLS environment validation
//!   (`uvicorn_tls_kwargs`).
//!
//! Out of scope:
//! - Live network transport, TLS certificate/key parsing, or Uvicorn startup.
//! - Archive extraction (`.tar.gz` / `.zip`) from service packages.

#![forbid(unsafe_code)]

use serde::Deserialize;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Expected manifest file name inside controller service packages and artifacts.
pub const SERVICE_TRANSPORT_MANIFEST_NAME: &str = "service-transport.json";

/// Only supported `service-transport.json` schema version.
pub const SERVICE_TRANSPORT_VERSION: u64 = 1;

/// Exact set of logical controller service identifiers required by the contract.
pub const REQUIRED_SERVICES: [&str; 3] = ["computer_use", "browser_use", "terminal_use"];

/// Only permitted transport scheme for packaged controller services.
pub const REQUIRED_TRANSPORT_SCHEME: &str = "https";

/// Maximum manifest size read from disk, matching Go's `64 * 1024` byte limit.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

/// Environment variable specifying the PEM certificate file path.
pub const TLS_CERT_FILE_ENV: &str = "NOCA_SERVICE_TLS_CERT_FILE";

/// Environment variable specifying the PEM private key file path.
pub const TLS_KEY_FILE_ENV: &str = "NOCA_SERVICE_TLS_KEY_FILE";

/// Errors returned when validating the service transport manifest or TLS config.
#[derive(Debug)]
pub enum TransportError {
    /// Empty manifest payload (matches Go's `missing required service-transport.json`).
    MissingManifest,
    /// Manifest file exceeded [`MAX_MANIFEST_BYTES`].
    ManifestTooLarge { max_bytes: usize },
    /// Malformed JSON, invalid UTF-8, duplicate key, or invalid field type.
    DecodeManifest(String),
    /// The top-level `version` field was omitted.
    MissingVersion,
    /// The top-level `version` integer was not [`SERVICE_TRANSPORT_VERSION`].
    UnsupportedVersion(i128),
    /// The `services` mapping was missing, null, partial, had extra keys, or used a non-HTTPS scheme.
    UnsupportedServiceMapping,
    /// Filesystem I/O failure while reading a manifest file.
    Io { path: PathBuf, source: io::Error },
    /// One or both TLS environment variables were missing or blank after trimming.
    MissingTlsEnv,
    /// A TLS environment variable contained non-UTF-8 data.
    InvalidTlsEnvEncoding { variable: &'static str },
    /// A configured TLS path did not reference an existing regular file.
    InvalidTlsFile {
        variable: &'static str,
        path: String,
    },
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingManifest => {
                write!(f, "missing required {SERVICE_TRANSPORT_MANIFEST_NAME}")
            }
            Self::ManifestTooLarge { max_bytes } => {
                write!(
                    f,
                    "{SERVICE_TRANSPORT_MANIFEST_NAME} exceeds maximum size of {max_bytes} bytes"
                )
            }
            Self::DecodeManifest(message) => {
                write!(f, "decode {SERVICE_TRANSPORT_MANIFEST_NAME}: {message}")
            }
            Self::MissingVersion => {
                write!(
                    f,
                    "missing required version in {SERVICE_TRANSPORT_MANIFEST_NAME}"
                )
            }
            Self::UnsupportedVersion(version) => {
                write!(
                    f,
                    "unsupported {SERVICE_TRANSPORT_MANIFEST_NAME} version {version}"
                )
            }
            Self::UnsupportedServiceMapping => {
                write!(
                    f,
                    "unsupported service mapping in {SERVICE_TRANSPORT_MANIFEST_NAME}"
                )
            }
            Self::Io { path, source } => {
                write!(
                    f,
                    "service transport I/O error at '{}': {source}",
                    path.display()
                )
            }
            Self::MissingTlsEnv => {
                write!(f, "{TLS_CERT_FILE_ENV} and {TLS_KEY_FILE_ENV} are required")
            }
            Self::InvalidTlsEnvEncoding { variable } => {
                write!(f, "{variable} must be valid UTF-8")
            }
            Self::InvalidTlsFile { variable, path } => {
                write!(f, "{variable} does not reference a readable file: {path}")
            }
        }
    }
}

impl Error for TransportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Validated representation of `controllers/service-transport.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTransportManifest {
    version: u64,
    services: BTreeMap<String, String>,
}

impl ServiceTransportManifest {
    /// Returns the canonical version-1 HTTPS-only manifest.
    pub fn canonical() -> Self {
        let services = REQUIRED_SERVICES
            .iter()
            .map(|service| ((*service).to_owned(), REQUIRED_TRANSPORT_SCHEME.to_owned()))
            .collect();
        Self {
            version: SERVICE_TRANSPORT_VERSION,
            services,
        }
    }

    /// Parses and validates a `service-transport.json` byte slice.
    ///
    /// Mirrors `internal/vm/service_packages.go` by rejecting empty input,
    /// malformed JSON, non-integer or non-`1` versions, and any `services`
    /// mapping other than the exact three controller services mapped to
    /// `"https"`. Duplicate keys for `version`, `services`, or service entries
    /// are rejected. Unknown top-level keys are ignored for forward parity with
    /// the Go and Python consumers.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, TransportError> {
        if bytes.is_empty() {
            return Err(TransportError::MissingManifest);
        }

        let mut deserializer = serde_json::Deserializer::from_slice(bytes);
        let raw = RawManifest::deserialize(&mut deserializer)
            .map_err(|err| TransportError::DecodeManifest(err.to_string()))?;
        deserializer
            .end()
            .map_err(|err| TransportError::DecodeManifest(err.to_string()))?;

        let version = match raw.version {
            None => return Err(TransportError::MissingVersion),
            Some(version) if version == i128::from(SERVICE_TRANSPORT_VERSION) => {
                SERVICE_TRANSPORT_VERSION
            }
            Some(version) => return Err(TransportError::UnsupportedVersion(version)),
        };

        let Some(services) = raw.services else {
            return Err(TransportError::UnsupportedServiceMapping);
        };

        if services.len() != REQUIRED_SERVICES.len()
            || !REQUIRED_SERVICES.iter().all(|service| {
                services
                    .get(*service)
                    .is_some_and(|scheme| scheme == REQUIRED_TRANSPORT_SCHEME)
            })
        {
            return Err(TransportError::UnsupportedServiceMapping);
        }

        Ok(Self { version, services })
    }

    /// Parses and validates a `service-transport.json` UTF-8 string.
    pub fn parse_str(input: &str) -> Result<Self, TransportError> {
        Self::parse_bytes(input.as_bytes())
    }

    /// Reads and validates a `service-transport.json` file from disk.
    ///
    /// Enforces [`MAX_MANIFEST_BYTES`] without buffering arbitrarily large
    /// files and rejects non-regular files (directories, FIFOs, devices).
    pub fn load_file(path: impl AsRef<Path>) -> Result<Self, TransportError> {
        let path = path.as_ref();
        let metadata = fs::metadata(path).map_err(|source| TransportError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if !metadata.is_file() {
            return Err(TransportError::Io {
                path: path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"),
            });
        }

        let file = File::open(path).map_err(|source| TransportError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut bytes = Vec::with_capacity(
            usize::try_from(metadata.len())
                .unwrap_or(MAX_MANIFEST_BYTES)
                .min(MAX_MANIFEST_BYTES),
        );
        file.take((MAX_MANIFEST_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|source| TransportError::Io {
                path: path.to_path_buf(),
                source,
            })?;

        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(TransportError::ManifestTooLarge {
                max_bytes: MAX_MANIFEST_BYTES,
            });
        }

        Self::parse_bytes(&bytes)
    }

    /// Returns the validated manifest schema version.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Returns the validated mapping of logical service identifier to scheme.
    pub fn services(&self) -> &BTreeMap<String, String> {
        &self.services
    }

    /// Returns the configured transport scheme for a service identifier, if present.
    pub fn scheme(&self, service: &str) -> Option<&str> {
        self.services.get(service).map(String::as_str)
    }

    /// Converts the manifest to a [`serde_json::Value`].
    pub fn to_json_value(&self) -> Value {
        let mut services = Map::new();
        for (service, scheme) in &self.services {
            services.insert(service.clone(), Value::String(scheme.clone()));
        }
        let mut root = Map::new();
        root.insert("version".to_owned(), Value::from(self.version));
        root.insert("services".to_owned(), Value::Object(services));
        Value::Object(root)
    }

    /// Serializes the manifest to a compact JSON string.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(&self.to_json_value())
            .expect("ServiceTransportManifest JSON serialization is infallible")
    }
}

struct RawManifest {
    version: Option<i128>,
    services: Option<BTreeMap<String, String>>,
}

struct VersionInteger(i128);

impl<'de> Deserialize<'de> for VersionInteger {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct VersionVisitor;

        impl Visitor<'_> for VersionVisitor {
            type Value = VersionInteger;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an integer version")
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(VersionInteger(i128::from(value)))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(VersionInteger(i128::from(value)))
            }
        }

        deserializer.deserialize_any(VersionVisitor)
    }
}

struct StrictServicesMap(Option<BTreeMap<String, String>>);

impl<'de> Deserialize<'de> for StrictServicesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ServicesVisitor;

        impl<'de> Visitor<'de> for ServicesVisitor {
            type Value = StrictServicesMap;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of service names to transport scheme strings or null")
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictServicesMap(None))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut services = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, String>()? {
                    if services.insert(key.clone(), value).is_some() {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in services"
                        )));
                    }
                }
                Ok(StrictServicesMap(Some(services)))
            }
        }

        deserializer.deserialize_any(ServicesVisitor)
    }
}

impl<'de> Deserialize<'de> for RawManifest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ManifestVisitor;

        impl<'de> Visitor<'de> for ManifestVisitor {
            type Value = RawManifest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a service-transport.json object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut version = None;
                let mut services_seen = false;
                let mut services = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "version" => {
                            if version.is_some() {
                                return Err(de::Error::duplicate_field("version"));
                            }
                            version = Some(map.next_value::<VersionInteger>()?.0);
                        }
                        "services" => {
                            if services_seen {
                                return Err(de::Error::duplicate_field("services"));
                            }
                            services_seen = true;
                            services = map.next_value::<StrictServicesMap>()?.0;
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }

                Ok(RawManifest { version, services })
            }
        }

        deserializer.deserialize_map(ManifestVisitor)
    }
}

/// Validated mandatory TLS file configuration matching `service_transport.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTlsConfig {
    cert_file: String,
    key_file: String,
}

impl ServiceTlsConfig {
    /// Resolves and validates TLS configuration from the current process environment.
    pub fn from_env() -> Result<Self, TransportError> {
        let cert_raw = read_env_utf8(TLS_CERT_FILE_ENV)?;
        let key_raw = read_env_utf8(TLS_KEY_FILE_ENV)?;
        Self::validate_pair(cert_raw.as_deref(), key_raw.as_deref())
    }

    /// Resolves and validates TLS configuration using the provided environment lookup closure.
    pub fn from_lookup<F>(get_env: F) -> Result<Self, TransportError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let cert_raw = get_env(TLS_CERT_FILE_ENV);
        let key_raw = get_env(TLS_KEY_FILE_ENV);
        Self::validate_pair(cert_raw.as_deref(), key_raw.as_deref())
    }

    fn validate_pair(
        cert_raw: Option<&str>,
        key_raw: Option<&str>,
    ) -> Result<Self, TransportError> {
        let cert_file = cert_raw.unwrap_or("").trim();
        let key_file = key_raw.unwrap_or("").trim();

        if cert_file.is_empty() || key_file.is_empty() {
            return Err(TransportError::MissingTlsEnv);
        }

        for (variable, configured_path) in
            [(TLS_CERT_FILE_ENV, cert_file), (TLS_KEY_FILE_ENV, key_file)]
        {
            if !Path::new(configured_path).is_file() {
                return Err(TransportError::InvalidTlsFile {
                    variable,
                    path: configured_path.to_owned(),
                });
            }
        }

        Ok(Self {
            cert_file: cert_file.to_owned(),
            key_file: key_file.to_owned(),
        })
    }

    /// Returns the trimmed certificate file path string.
    pub fn cert_file(&self) -> &str {
        &self.cert_file
    }

    /// Returns the trimmed private key file path string.
    pub fn key_file(&self) -> &str {
        &self.key_file
    }

    /// Returns the certificate file path.
    pub fn cert_path(&self) -> &Path {
        Path::new(&self.cert_file)
    }

    /// Returns the private key file path.
    pub fn key_path(&self) -> &Path {
        Path::new(&self.key_file)
    }

    /// Returns the Uvicorn TLS keyword argument mapping (`ssl_certfile`, `ssl_keyfile`).
    pub fn uvicorn_kwargs(&self) -> BTreeMap<&'static str, String> {
        let mut kwargs = BTreeMap::new();
        kwargs.insert("ssl_certfile", self.cert_file.clone());
        kwargs.insert("ssl_keyfile", self.key_file.clone());
        kwargs
    }
}

/// Rust equivalent of Python `service_transport.uvicorn_tls_kwargs(environ)`.
pub fn uvicorn_tls_kwargs<F>(get_env: F) -> Result<BTreeMap<&'static str, String>, TransportError>
where
    F: Fn(&str) -> Option<String>,
{
    ServiceTlsConfig::from_lookup(get_env).map(|config| config.uvicorn_kwargs())
}

fn read_env_utf8(variable: &'static str) -> Result<Option<String>, TransportError> {
    decode_env_utf8(variable, env::var_os(variable))
}

fn decode_env_utf8(
    variable: &'static str,
    value: Option<std::ffi::OsString>,
) -> Result<Option<String>, TransportError> {
    match value {
        None => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| TransportError::InvalidTlsEnvEncoding { variable }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_env_utf8_handles_missing_valid_and_non_utf8() {
        assert_eq!(decode_env_utf8(TLS_CERT_FILE_ENV, None).unwrap(), None);
        assert_eq!(
            decode_env_utf8(TLS_CERT_FILE_ENV, Some("cert.pem".into())).unwrap(),
            Some("cert.pem".to_owned())
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let err = decode_env_utf8(
                TLS_CERT_FILE_ENV,
                Some(std::ffi::OsString::from_vec(vec![0xff])),
            )
            .expect_err("non-utf8 must fail");
            assert!(matches!(
                err,
                TransportError::InvalidTlsEnvEncoding {
                    variable: TLS_CERT_FILE_ENV
                }
            ));
            assert_eq!(
                err.to_string(),
                format!("{TLS_CERT_FILE_ENV} must be valid UTF-8")
            );
        }
    }
}
