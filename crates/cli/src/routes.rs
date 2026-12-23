//! Public model aliases only. Provider credentials are never materialized.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    listen: String,
    public_url: String,
    providers: BTreeMap<String, Provider>,
    routes: BTreeMap<String, Route>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Route {
    #[serde(skip_deserializing)]
    alias: String,
    provider: String,
    model: String,
    capability: String,
    timeout: i64,
}
#[derive(Serialize)]
struct Output {
    routes: Vec<Route>,
}

fn load() -> io::Result<Config> {
    let paths = noca_config::ConfigPaths::try_from_env().map_err(io::Error::other)?;
    let cfg: Config = crate::registry::load(paths.root(), "router.yaml")?;
    if !matches!(cfg.listen.as_str(), "" | "127.0.0.1:8090") {
        return Err(io::Error::other(
            "load router config: router listen must be 127.0.0.1:8090 (loopback only); correct router.yaml listen",
        ));
    }
    if !matches!(
        cfg.public_url.as_str(),
        "" | "http://host.openshell.internal:8090/v1"
    ) {
        return Err(io::Error::other(
            "load router config: router public_url must be http://host.openshell.internal:8090/v1",
        ));
    }
    Ok(cfg)
}
pub fn list(json: bool) -> io::Result<()> {
    let cfg = load()?;
    let routes: Vec<_> = cfg
        .routes
        .into_iter()
        .map(|(alias, mut r)| {
            r.alias = alias;
            if r.timeout == 0 {
                r.timeout = 60;
            }
            if r.capability.is_empty() {
                r.capability = "chat".into();
            }
            r
        })
        .collect();
    let mut out = io::stdout().lock();
    if json {
        return crate::output::json(&mut out, &Output { routes });
    }
    if routes.is_empty() {
        return writeln!(out, "No routes configured.");
    }
    let mut rows = vec![["ALIAS", "PROVIDER", "MODEL", "CAPABILITY", "TIMEOUT"].map(String::from)];
    rows.extend(routes.into_iter().map(|r| {
        [
            r.alias,
            r.provider,
            r.model,
            r.capability,
            r.timeout.to_string(),
        ]
    }));
    crate::output::table(&mut out, &rows)?;
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Provider {
    r#type: String,
    base_url: String,
    api_key_env: String,
    api_key_ref: String,
}
#[derive(Serialize)]
struct ProviderView {
    name: String,
    r#type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    endpoint: String,
    key_label: String,
    status: &'static str,
    models: [String; 0],
}
#[derive(Serialize)]
struct Providers {
    providers: Vec<ProviderView>,
}

pub fn providers(json: bool) -> Option<io::Result<()>> {
    let cfg = match load() {
        Ok(cfg) => cfg,
        Err(e) => return Some(Err(e)),
    };
    // A stored credential must be resolved by the upstream credential service.
    if cfg.providers.values().any(|p| !p.api_key_ref.is_empty()) {
        return None;
    }
    let providers = cfg
        .providers
        .into_iter()
        .map(|(name, p)| {
            let status = if p.api_key_env.is_empty()
                || std::env::var_os(&p.api_key_env).is_some_and(|s| !s.is_empty())
            {
                "ok"
            } else {
                "missing"
            };
            ProviderView {
                name,
                r#type: p.r#type,
                endpoint: p.base_url,
                key_label: p.api_key_env,
                status,
                models: [],
            }
        })
        .collect();
    Some(render_providers(Providers { providers }, json))
}

fn render_providers(data: Providers, json: bool) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if json {
        return crate::output::json(&mut out, &data);
    }
    if data.providers.is_empty() {
        return writeln!(out, "No providers configured.");
    }
    let mut rows = vec![["NAME", "TYPE", "KEY SOURCE", "CREDENTIALS"]];
    for p in &data.providers {
        rows.push([
            &p.name,
            &p.r#type,
            &p.key_label,
            if p.key_label.is_empty() {
                "n/a"
            } else {
                p.status
            },
        ]);
    }
    crate::output::table(&mut out, &rows)?;
    Ok(())
}
