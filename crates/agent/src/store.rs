//! Schema v1 in agent/src/noca_agent/store.py. No creation or migration.
use crate::Query;
use rusqlite::{Connection, ErrorCode, OpenFlags, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
pub struct Error(pub &'static str);
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self(match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "storage_busy",
            _ => "storage_error",
        })
    }
}
type Result<T> = std::result::Result<T, Error>;
fn decode(s: Option<String>) -> Result<Value> {
    match s {
        None => Ok(Value::Null),
        Some(s) => serde_json::from_str(&s).map_err(|_| Error("storage_error")),
    }
}
pub fn read(q: &Query) -> Result<Value> {
    let path = q.root.join("tasks.sqlite3");
    if !path.is_file() {
        if q.command != "list" {
            return Err(Error("task_not_found"));
        }
        if path.exists()
            || (q.root.exists() && !q.root.is_dir())
            || [
                "runner.lock",
                "tasks.sqlite3-wal",
                "tasks.sqlite3-shm",
                "tasks.sqlite3-journal",
            ]
            .iter()
            .any(|n| q.root.join(n).is_file())
        {
            return Err(Error("storage_unavailable"));
        }
        return Ok(json!({"tasks":[]}));
    }
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let tx = db.transaction()?;
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1 {
        return Err(Error("unsupported_schema"));
    }
    let Some(id) = q.id.as_deref() else {
        let mut stmt =
            tx.prepare("SELECT id,query,mode,status,revision FROM tasks ORDER BY rowid DESC")?;
        let tasks=stmt.query_map([],|r|Ok(json!({"task_id":r.get::<_,String>(0)?,"query":r.get::<_,String>(1)?,"mode":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?,"revision":r.get::<_,i64>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        return Ok(json!({"tasks":tasks}));
    };
    let mut query = tx.prepare(
        "SELECT query,mode,status,revision,used_requests,plan,final FROM tasks WHERE id=?",
    )?;
    let mut rows = query.query([id])?;
    let r = rows.next()?.ok_or(Error("task_not_found"))?;
    if q.command == "events" {
        let mut stmt = tx.prepare(
            "SELECT seq,kind,payload FROM events WHERE task_id=? AND seq>? ORDER BY seq LIMIT ?",
        )?;
        let mut rows = stmt.query(params![id, q.after, q.limit])?;
        let mut events = vec![];
        while let Some(e) = rows.next()? {
            events.push(json!({"seq":e.get::<_,i64>(0)?,"kind":e.get::<_,String>(1)?,"data":decode(e.get(2)?)?}));
        }
        return Ok(json!({"events":events}));
    }
    let checkpoint=decode(tx.query_row("SELECT (SELECT json_extract(payload,'$.checkpoint') FROM events WHERE task_id=? AND kind='progress' AND json_type(payload,'$.checkpoint')='object' ORDER BY seq DESC LIMIT 1)",[id],|r|r.get(0))?)?;
    let mut stmt = tx.prepare(
        "SELECT id,kind,payload,status,response FROM requests WHERE task_id=? ORDER BY rowid",
    )?;
    let mut requests = vec![];
    let mut rows = stmt.query([id])?;
    while let Some(req) = rows.next()? {
        requests.push(json!({"id":req.get::<_,String>(0)?,"kind":req.get::<_,String>(1)?,"payload":decode(req.get(2)?)?,"status":req.get::<_,String>(3)?,"response":decode(req.get(4)?)?}));
    }
    let mut steps = vec![];
    let mut artifacts = vec![];
    let mut histories = vec![];
    let mut stmt=tx.prepare("SELECT s.result FROM steps s WHERE s.task_id=? AND s.revision=(SELECT MAX(p.revision) FROM steps p WHERE p.task_id=s.task_id AND p.id=s.id) ORDER BY s.id")?;
    for row in stmt.query_map([id], |r| r.get(0))? {
        let mut step = decode(row?)?;
        let obj = step.as_object_mut().ok_or(Error("storage_error"))?;
        if let Some(path) = obj.remove("history").and_then(|v| v.get("path").cloned()) {
            histories.push(path)
        }
        for obs in obj
            .get("observations")
            .and_then(Value::as_array)
            .ok_or(Error("storage_error"))?
        {
            artifacts.extend(obs["artifacts"].as_array().into_iter().flatten().cloned());
            if obs["tool"] == "inspect_image" {
                let result = &obs["result"];
                if result["history_artifact"].is_string() {
                    artifacts.push(result["history_artifact"].clone())
                }
                if result["history"]["path"].is_string() {
                    histories.push(result["history"]["path"].clone())
                }
            }
        }
        artifacts.extend(
            obj.get("archives")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .cloned(),
        );
        if q.command == "status" {
            step = json!({"step_id":step["step_id"],"status":step["status"]})
        }
        steps.push(step)
    }
    artifacts.extend(histories);
    artifacts.retain(|p| p.as_str().is_some_and(|s| !Path::new(s).is_file()));
    Ok(
        json!({"task_id":id,"query":r.get::<_,String>(0)?,"mode":r.get::<_,String>(1)?,"status":r.get::<_,String>(2)?,"revision":r.get::<_,i64>(3)?,"used_requests":r.get::<_,i64>(4)?,"plan":decode(r.get(5)?)?,"final":decode(r.get(6)?)?,"checkpoint":checkpoint,"steps":steps,"requests":requests,"missing_artifacts":artifacts}),
    )
}
