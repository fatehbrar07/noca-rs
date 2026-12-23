use crate::registry::load;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{self, Write},
};
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Registry {
    vms: Vec<Vm>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Links {
    sandboxes: Vec<Link>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Link {
    id: String,
    linked_vm: String,
}

// Only explicitly public fields are deserialized. Never echo a raw YAML error.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Vm {
    id: String,
    kind: String,
    display_name: String,
    address: String,
    port: i64,
    username: String,
    os: String,
    status: String,
    #[serde(skip_deserializing)]
    linked_sandbox: String,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing)]
    noca_services_version: String,
}

pub fn list(json: bool) -> io::Result<()> {
    let paths = noca_config::ConfigPaths::try_from_env().map_err(io::Error::other)?;
    let home = paths.root();
    let mut registry: Registry = load(home, "vms.yaml")?;
    let links: Links = load(home, "sandboxes.yaml")?;
    let index: HashMap<_, _> = links
        .sandboxes
        .iter()
        .filter(|l| !l.linked_vm.trim().is_empty())
        .map(|l| (l.linked_vm.trim(), l.id.as_str()))
        .collect();
    for vm in &mut registry.vms {
        if json {
            vm.id = if vm.id.trim().is_empty() {
                vm.display_name.clone()
            } else {
                vm.id.trim().into()
            };
            for t in [&mut vm.created_at, &mut vm.updated_at] {
                if t.is_empty() {
                    *t = "0001-01-01T00:00:00Z".into()
                }
            }
        }
        vm.linked_sandbox = index
            .get(vm.id.as_str())
            .copied()
            .unwrap_or_default()
            .into();
    }
    let mut out = io::stdout().lock();
    if json {
        registry.vms.sort_by(|a, b| a.id.cmp(&b.id));
        return crate::output::json(&mut out, &registry);
    }
    if registry.vms.is_empty() {
        return writeln!(out, "no registered vms");
    }
    registry
        .vms
        .sort_by(|a, b| a.display_name.cmp(&b.display_name));
    for (kind, title) in [
        ("multipass", "Multipass"),
        ("byovm", "BYOVM"),
        ("local", "Local"),
    ] {
        let mut rows = vec![[
            "NAME",
            "HOST",
            "USER",
            "STATUS",
            "LINKED_SANDBOX",
            "SERVICES_VERSION",
        ]];
        for vm in registry.vms.iter().filter(|v| v.kind == kind) {
            let version = vm.noca_services_version.trim();
            rows.push([
                &vm.display_name,
                &vm.address,
                &vm.username,
                &vm.status,
                &vm.linked_sandbox,
                if version.is_empty() { "-" } else { version },
            ]);
        }
        if rows.len() == 1 {
            continue;
        }
        writeln!(out, "{title}")?;
        crate::output::table(&mut out, &rows)?;
    }
    Ok(())
}
