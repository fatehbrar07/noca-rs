//! Read-only subset of the sandbox-side noca-agent protocol.
#![forbid(unsafe_code)]
mod store;
use serde_json::json;
use std::{path::PathBuf, process::ExitCode};

struct Query {
    root: PathBuf,
    command: String,
    id: Option<String>,
    after: i64,
    limit: i64,
}
fn parse() -> Result<Query, &'static str> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--state-dir") {
        return Err("expected --state-dir PATH");
    }
    let root = PathBuf::from(args.next().ok_or("missing state directory")?);
    let command = args.next().ok_or("missing command")?;
    if !matches!(command.as_str(), "list" | "status" | "result" | "events") {
        return Err("unsupported command");
    }
    let mut q = Query {
        root,
        command,
        id: None,
        after: 0,
        limit: 100,
    };
    while let Some(flag) = args.next() {
        let v = args.next().ok_or("expected value")?;
        match flag.as_str() {
            "--task-id" if q.command != "list" => {
                if !(1..=128).contains(&v.len())
                    || !v.as_bytes()[0].is_ascii_alphanumeric()
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                {
                    return Err("invalid task ID");
                }
                q.id = Some(v);
            }
            "--after" if q.command == "events" => {
                q.after = v
                    .parse()
                    .ok()
                    .filter(|x| *x >= 0)
                    .ok_or("invalid event cursor")?
            }
            "--limit" if q.command == "events" => {
                q.limit = v
                    .parse()
                    .ok()
                    .filter(|x| (1..=1000).contains(x))
                    .ok_or("invalid event limit")?
            }
            _ => return Err("invalid argument"),
        }
    }
    if q.command != "list" && q.id.is_none() {
        return Err("the following arguments are required: --task-id");
    }
    Ok(q)
}
fn main() -> ExitCode {
    let q = match parse() {
        Ok(q) => q,
        Err(msg) => {
            println!(
                "{}",
                json!({"command":null,"task_id":null,"ok":false,"error":{"code":"invalid_arguments","message":msg,"retryable":false}})
            );
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };
    match store::read(&q) {
        Ok(data) => {
            println!(
                "{}",
                json!({"ok":true,"data":data,"command":q.command,"task_id":q.id})
            );
            ExitCode::SUCCESS
        }
        Err(store::Error(code)) => {
            println!(
                "{}",
                json!({"ok":false,"command":q.command,"task_id":q.id,"error":{"code":code,"message":code,"retryable":code=="storage_busy"}})
            );
            eprintln!("{code}");
            ExitCode::from(4)
        }
    }
}
