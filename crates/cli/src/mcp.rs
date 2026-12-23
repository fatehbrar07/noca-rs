//! cmd/mcp_servers.go lists public metadata only, without connecting.
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

#[derive(Deserialize)]
struct Registry {
    servers: Option<BTreeMap<String, Option<Server>>>,
}
#[derive(Default, Deserialize)]
struct Server {
    command: Option<String>,
    summary: Option<String>,
}

pub fn dispatch(args: &[&str]) -> Option<io::Result<()>> {
    if !args.contains(&"mcp") || !args.contains(&"list") {
        return None;
    }
    let mut words = Vec::new();
    let mut registry = "";
    let mut flags = args.iter().copied();
    let mut err = None;
    while let Some(arg) = flags.next() {
        match arg {
            "--registry" | "-o" | "--output" | "--config" => {
                let Some(value) = flags.next() else {
                    let label = if arg == "-o" { "'o' in -o" } else { arg };
                    err = Some(format!("flag needs an argument: {label}"));
                    break;
                };
                if arg == "--registry" {
                    registry = value
                }
            }
            "--verbose" | "-v" | "--verbose=true" | "--verbose=false" => (),
            a if a.starts_with("--registry=") => registry = a.strip_prefix("--registry=")?,
            a if a.starts_with("--output=") || a.starts_with("--config=") => (),
            "--" => {
                words.extend(flags);
                break;
            }
            "--help" | "-h" => return None,
            a if a.starts_with("--") => {
                err = Some(format!("unknown flag: {}", a.split('=').next()?));
                break;
            }
            a if a.starts_with('-') => return None,
            a => words.push(a),
        }
    }
    let ["mcp", "list", rest @ ..] = words.as_slice() else {
        return None;
    };
    if let Some(msg) = err {
        return Some(Err(io::Error::other(msg)));
    }
    if let Some(extra) = rest.first() {
        return Some(Err(io::Error::other(format!(
            "unknown command {extra:?} for \"noca mcp list\""
        ))));
    }
    Some(list(registry))
}

fn list(registry: &str) -> io::Result<()> {
    let path = if registry.is_empty() {
        noca_config::ConfigPaths::try_from_env()
            .map_err(io::Error::other)?
            .mcp_servers_registry_path()
    } else {
        PathBuf::from(registry)
    };
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io::Error::other(format!("read local MCP registry: {e}"))),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(
            "read local MCP registry: expected regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(1048577).read_to_end(&mut bytes)?;
    if bytes.len() > 1048576 {
        return Err(io::Error::other(
            "read local MCP registry: size limit exceeded",
        ));
    }
    let registry: Option<Registry> = serde_norway::from_slice(&bytes)
        .map_err(|_| io::Error::other("decode local MCP registry: invalid YAML"))?;
    let mut out = io::stdout().lock();
    for (name, server) in registry.and_then(|r| r.servers).unwrap_or_default() {
        let server = server.unwrap_or_default();
        let transport = if server.command.is_some_and(|s| !s.is_empty()) {
            "stdio"
        } else {
            "http"
        };
        writeln!(
            out,
            "{name}\t{transport}\t{}",
            server.summary.unwrap_or_default()
        )?;
    }
    Ok(())
}
