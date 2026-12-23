// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Read-only transfer broker inspection mirroring `internal/vmtransfer`.

use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::json;

/// Transfer manifest entry (`vmtransfer.Entry`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub directory: bool,
    pub size: i64,
    pub sha256: String,
}

/// Transfer request metadata (`vmtransfer.Request`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub direction: String,
    pub source: String,
    pub destination: String,
    pub overwrite: bool,
    pub transfer_id: String,
}

/// Persisted host-managed transfer record (`vmtransfer.Record`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub scope: String,
    pub target: String,
    pub task: String,
    pub binding: String,
    pub request: Request,
    pub entries: Option<Vec<Entry>>,
    pub state: String,
    pub destination: String,
    pub backup: String,
    pub updated: i64,
}

/// Read-only inspection view over the transfer store directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broker {
    pub directory: PathBuf,
}

impl Broker {
    /// Creates a broker reading records from `directory`.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    fn record_dir(&self, id: &str) -> PathBuf {
        self.directory.join(id)
    }

    /// Lists records matching `target` and (when non-empty) `task`, sorted by
    /// transfer ID directory name. Mirrors `vmtransfer.Broker.List`.
    ///
    /// A missing store directory yields an empty list. Malformed or unreadable
    /// individual records are skipped. For records in state `"publishing"`,
    /// checks `publication.lock` (creating it if absent, matching `gofrs/flock`)
    /// to distinguish live vs interrupted publications without modifying
    /// `record.json`.
    pub fn list(&self, target: &str, task: &str) -> io::Result<Vec<Record>> {
        let read_dir = match fs::read_dir(&self.directory) {
            Ok(iter) => iter,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!("open {}: {err}", self.directory.display()),
                ));
            }
        };

        let mut dirs = Vec::new();
        for item in read_dir {
            let item = item?;
            if !item.file_type()?.is_dir() {
                continue;
            }
            let name = item.file_name();
            let Some(id) = name.to_str() else {
                continue;
            };
            if valid_id(id) {
                dirs.push(id.to_owned());
            }
        }
        // Match Go's os.ReadDir lexical filename ordering.
        dirs.sort();

        let mut out = Vec::new();
        for id in dirs {
            let record_path = self.record_dir(&id).join("record.json");
            let Ok(data) = fs::read_to_string(&record_path) else {
                continue;
            };
            let Ok(mut record) = json::parse_record(&data) else {
                continue;
            };
            if record.target == target && (task.is_empty() || record.task == task) {
                self.observe_publication(&mut record)?;
                out.push(record);
            }
        }
        Ok(out)
    }

    /// Mirrors `vmtransfer.Broker.observePublication`.
    ///
    /// Note: refuses invalid `record.id` values rather than traversing outside
    /// `self.directory`.
    fn observe_publication(&self, record: &mut Record) -> io::Result<()> {
        if record.state != "publishing" {
            return Ok(());
        }
        if !valid_id(&record.id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "transfer_id_invalid",
            ));
        }

        let dir = self.record_dir(&record.id);
        let lock_path = dir.join("publication.lock");
        let file = open_lock_file(&lock_path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Error(err)) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!("lock {}: {err}", lock_path.display()),
                ));
            }
        }

        // Re-read after acquiring the lock in case publication finished between
        // the initial read and acquiring publication.lock.
        let record_path = dir.join("record.json");
        let data = fs::read_to_string(&record_path).map_err(|err| {
            io::Error::new(err.kind(), format!("open {}: {err}", record_path.display()))
        })?;
        json::merge_record_from_json(record, &data).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("parse {}: {err}", record_path.display()),
            )
        })?;
        if record.state == "publishing" {
            record.state = "unknown".to_owned();
        }
        let _ = file.unlock();
        Ok(())
    }
}

/// Validates a lowercase 64-character hexadecimal SHA-256 transfer ID,
/// mirroring `vmtransfer.validID`.
pub fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn open_lock_file(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|err| io::Error::new(err.kind(), format!("open {}: {err}", path.display())))
}
