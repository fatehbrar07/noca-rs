// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Descriptor-relative reads for `sandboxes.yaml` and `mcp/servers.yaml`,
//! matching `internal/sandbox/store.go` and `internal/localmcp/registry.go`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::net::IpAddr;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{Mode, OFlags, fstat, open, openat};
use serde::Deserialize;

const MAX_REGISTRY_BYTES: u64 = 1024 * 1024;
const RUNTIME_NATIVE: &str = "native";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SandboxRegistryFile {
    sandboxes: Option<Vec<SandboxRecord>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SandboxRecord {
    pub id: String,
    pub agent_runtime: String,
    pub linked_vm: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct McpRegistryFile {
    servers: Option<BTreeMap<String, Option<McpServer>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct McpServer {
    execution_host: String,
    url: String,
    authorization_ref: String,
    headers_ref: Option<BTreeMap<String, serde_norway::Value>>,
    env_ref: Option<BTreeMap<String, serde_norway::Value>>,
    authorization: String,
    oauth: Option<serde_norway::Value>,
    relay: Option<serde_norway::Value>,
    headers_env: Option<BTreeMap<String, serde_norway::Value>>,
    env_vars: Option<BTreeMap<String, serde_norway::Value>>,
}

fn read_user_owned_file(path: &Path, label: &str) -> Result<Option<Vec<u8>>, String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| format!("read {label}: unable to resolve current directory"))?
            .join(path)
    };
    let parent = abs
        .parent()
        .ok_or_else(|| format!("read {label}: invalid path"))?;
    let name = abs
        .file_name()
        .ok_or_else(|| format!("read {label}: invalid filename"))?;

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = open("/", flags | OFlags::DIRECTORY, Mode::empty())
        .map_err(|e| format!("read {label}: {e}"))?;
    for part in parent.components().skip(1) {
        match part {
            Component::CurDir => continue,
            Component::Normal(segment) => {
                dir = match openat(&dir, segment, flags | OFlags::DIRECTORY, Mode::empty()) {
                    Ok(next) => next,
                    Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
                    Err(e) => return Err(format!("read {label}: {e}")),
                };
            }
            _ => return Err(format!("read {label}: invalid path component")),
        }
    }

    let dir_stat = fstat(&dir).map_err(|e| format!("read {label}: {e}"))?;
    let uid = rustix::process::geteuid().as_raw();
    if dir_stat.st_uid != uid || (dir_stat.st_mode & 0o022) != 0 {
        return Err(format!("read {label}: registry access denied"));
    }

    let fd = match openat(&dir, name, flags | OFlags::NONBLOCK, Mode::empty()) {
        Ok(fd) => fd,
        Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
        Err(e) => return Err(format!("read {label}: {e}")),
    };
    let file = File::from(fd);
    let meta = file.metadata().map_err(|e| format!("read {label}: {e}"))?;
    if !meta.is_file() || meta.uid() != uid {
        return Err(format!("read {label}: registry access denied"));
    }

    let mut bytes = Vec::new();
    file.take(MAX_REGISTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read {label}: {e}"))?;
    if (bytes.len() as u64) > MAX_REGISTRY_BYTES {
        return Err(format!("read {label}: size limit exceeded"));
    }
    Ok(Some(bytes))
}

pub fn get_sandbox(sandboxes_path: &Path, target: &str) -> Result<SandboxRecord, String> {
    let bytes = read_user_owned_file(sandboxes_path, "sandbox registry")?;
    let records = match bytes {
        None => Vec::new(),
        Some(raw) if raw.iter().all(u8::is_ascii_whitespace) => Vec::new(),
        Some(raw) => {
            let parsed: Option<SandboxRegistryFile> = serde_norway::from_slice(&raw)
                .map_err(|_| "decode sandbox registry: invalid YAML".to_owned())?;
            parsed.and_then(|f| f.sandboxes).unwrap_or_default()
        }
    };
    records
        .into_iter()
        .find(|record| record.id == target)
        .ok_or_else(|| format!("sandbox {target:?} was not found in the local registry"))
}

pub fn has_host_broker(record: &SandboxRecord, registry_path: &Path) -> Result<bool, String> {
    if record.agent_runtime != RUNTIME_NATIVE {
        return Ok(false);
    }
    let servers = load_mcp_servers(registry_path)?;
    let has_host_server = servers.values().flatten().any(is_host_execution);
    Ok(has_host_server || !record.linked_vm.is_empty())
}

fn load_mcp_servers(registry_path: &Path) -> Result<BTreeMap<String, Option<McpServer>>, String> {
    let bytes = read_user_owned_file(registry_path, "local MCP registry")?;
    let Some(raw) = bytes else {
        return Ok(BTreeMap::new());
    };
    if raw.iter().all(u8::is_ascii_whitespace) {
        return Ok(BTreeMap::new());
    }
    let parsed: Option<McpRegistryFile> = serde_norway::from_slice(&raw)
        .map_err(|_| "decode local MCP registry: invalid YAML".to_owned())?;
    Ok(parsed.and_then(|f| f.servers).unwrap_or_default())
}

fn map_non_empty(map: &Option<BTreeMap<String, serde_norway::Value>>) -> bool {
    map.as_ref().is_some_and(|m| !m.is_empty())
}

/// Mirrors `internal/localmcp/registry.go:HostExecution`.
fn is_host_execution(server: &McpServer) -> bool {
    if server.relay.is_some() {
        return false;
    }
    if !server.authorization.is_empty()
        || !server.authorization_ref.is_empty()
        || map_non_empty(&server.headers_ref)
        || map_non_empty(&server.env_ref)
    {
        return true;
    }
    if server.execution_host == "agent" {
        return false;
    }
    if server.execution_host == "host"
        || server.oauth.is_some()
        || map_non_empty(&server.headers_env)
        || map_non_empty(&server.env_vars)
    {
        return true;
    }
    url_is_loopback(&server.url)
}

fn url_is_loopback(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = authority
        .rsplit_once('@')
        .map_or(authority, |(_, right)| right);
    let host = if let Some(bracketed) = hostport.strip_prefix('[') {
        let Some((ipv6, _)) = bracketed.split_once(']') else {
            return false;
        };
        ipv6
    } else if let Some((h, port)) = hostport.split_once(':') {
        if port.contains(':') {
            return false;
        }
        h
    } else {
        hostport
    };
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn abs_registry_parent(registry_path: &Path) -> io::Result<PathBuf> {
    if registry_path.as_os_str().is_empty() {
        return Err(io::Error::other("MCP requires an explicit registry"));
    }
    let abs = if registry_path.is_absolute() {
        registry_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(registry_path)
    };
    Ok(abs.parent().unwrap_or_else(|| Path::new("/")).to_path_buf())
}
