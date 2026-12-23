//! Descriptor-relative reads of user-owned registry files.
use rustix::fs::{Mode, OFlags, open, openat};

use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

fn read(root: &Path, name: &str) -> io::Result<Vec<u8>> {
    let denied = || io::Error::other("registry access denied");
    let home = root.parent().ok_or_else(denied)?;
    let leaf = root.file_name().ok_or_else(denied)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = open("/", flags | OFlags::DIRECTORY, Mode::empty())?;
    if !home.is_absolute() {
        return Err(denied());
    }
    for part in home.components().skip(1) {
        let Component::Normal(part) = part else {
            return Err(denied());
        };
        dir = openat(&dir, part, flags | OFlags::DIRECTORY, Mode::empty())?;
    }
    if name == "vms.yaml" {
        match rustix::fs::mkdirat(&dir, leaf, Mode::RWXU) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => (),
            Err(err) => return Err(err.into()),
        }
    }
    dir = openat(&dir, leaf, flags | OFlags::DIRECTORY, Mode::empty())?;
    let st = rustix::fs::fstat(&dir)?;
    if st.st_uid != rustix::process::geteuid().as_raw() || st.st_mode & 0o022 != 0 {
        return Err(denied());
    }
    let _guard = if name == "vms.yaml" {
        let lock = File::from(openat(
            &dir,
            "vms.yaml.lock",
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::RUSR | Mode::WUSR,
        )?);
        let meta = lock.metadata()?;
        if !meta.is_file()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err(denied());
        }
        let start = std::time::Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if start.elapsed().as_secs() < 2 => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(io::Error::other(
                        "acquire vm registry lock: timed out after 2s",
                    ));
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        Some(lock)
    } else {
        None
    };
    let file = File::from(openat(dir, name, flags | OFlags::NONBLOCK, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || (name == "vms.yaml" && meta.mode() & 0o077 != 0)
    {
        return Err(denied());
    }
    let mut bytes = vec![];
    file.take(1048577).read_to_end(&mut bytes)?;
    if bytes.len() > 1048576 {
        return Err(denied());
    }
    Ok(bytes)
}
pub fn load<T: serde::de::DeserializeOwned + Default>(home: &Path, name: &str) -> io::Result<T> {
    match read(home, name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Ok(T::default()),
        Ok(b) => serde_norway::from_slice(&b)
            .map_err(|_| io::Error::other(format!("decode registry: {name}"))),
        Err(e) => Err(e),
    }
}
