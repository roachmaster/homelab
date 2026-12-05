//! Durable private output from a single writer, captured later on one descriptor.
use super::types::{valid_protected_report_path, FsError};
use std::path::Path;

#[cfg(unix)]
mod native {
    use super::*;
    use nix::{
        errno::Errno,
        fcntl::{openat, renameat, OFlag},
        sys::stat::{fstat, Mode, SFlag},
        unistd::{fsync, unlinkat, UnlinkatFlags},
    };
    use std::{
        ffi::OsStr,
        fs::File,
        io::{Read, Write},
        path::Component,
    };

    /// Release the open-file-description lock even if a forked child still holds a copy.
    struct WriterLock<'a>(&'a File);

    impl<'a> WriterLock<'a> {
        fn acquire(dir: &'a File) -> Result<Self, FsError> {
            dir.try_lock().map_err(error)?;
            Ok(Self(dir))
        }
    }

    impl Drop for WriterLock<'_> {
        fn drop(&mut self) {
            let _ = self.0.unlock();
        }
    }

    fn parent(path: &Path) -> Result<(File, &OsStr), FsError> {
        if !valid_protected_report_path(path) {
            return Err(FsError::Io("invalid private transfer path".into()));
        }
        let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mut dir = openat(nix::fcntl::AT_FDCWD, "/", flags, Mode::empty()).map_err(error)?;
        for part in path.parent().unwrap().components() {
            if let Component::Normal(name) = part {
                dir = openat(&dir, name, flags, Mode::empty()).map_err(error)?;
            }
        }
        Ok((File::from(dir), path.file_name().unwrap()))
    }
    fn error(e: impl std::fmt::Display) -> FsError {
        FsError::Io(format!("private transfer: {e}"))
    }

    pub(super) fn read(path: &Path, expected: usize) -> Result<Vec<u8>, FsError> {
        let (dir, name) = parent(path)?;
        let fd = openat(
            &dir,
            name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?;
        let stat = fstat(&fd).map_err(error)?;
        if expected == 0
            || SFlag::from_bits_truncate(stat.st_mode) != SFlag::S_IFREG
            || stat.st_nlink != 1
            || stat.st_mode & 0o077 != 0
            || usize::try_from(stat.st_size).ok() != Some(expected)
        {
            return Err(error("unsafe or incomplete private file"));
        }
        let mut bytes = Vec::new();
        let limit = u64::try_from(expected)
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| error("invalid transfer size"))?;
        File::from(fd)
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() != expected {
            return Err(error("transfer size changed"));
        }
        Ok(bytes)
    }

    pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), FsError> {
        let (dir, name) = parent(path)?;
        let _writer = WriterLock::acquire(&dir)?;
        let mut next = name.to_os_string();
        next.push(".forge-next");
        match unlinkat(&dir, next.as_os_str(), UnlinkatFlags::NoRemoveDir) {
            Ok(()) | Err(Errno::ENOENT) => {}
            Err(e) => return Err(error(e)),
        }
        let fd = openat(
            &dir,
            next.as_os_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(error)?;
        let mut file = File::from(fd);
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(error)?;
        renameat(&dir, next.as_os_str(), &dir, name)
            .and_then(|_| fsync(&dir))
            .map_err(error)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn writer_scope_releases_ownership_while_an_inherited_descriptor_is_still_open() {
            let (fd, path) =
                nix::unistd::mkstemp(&std::env::temp_dir().join("forge-transfer-XXXXXX")).unwrap();
            let first = File::from(fd);
            let second = File::open(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            let inherited = first.try_clone().unwrap();
            let writer = WriterLock::acquire(&first).unwrap();
            assert!(WriterLock::acquire(&second).is_err());
            drop(writer);
            let next =
                WriterLock::acquire(&second).expect("completed writer relinquishes the lock");
            drop(inherited);
            assert!(WriterLock::acquire(&first).is_err());
            drop(next);
            assert!(WriterLock::acquire(&first).is_ok());
        }
    }
}

pub(super) fn read(path: &Path, expected: usize) -> Result<Vec<u8>, FsError> {
    #[cfg(unix)]
    {
        native::read(path, expected)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, expected);
        Err(FsError::Io("private transfer unavailable".into()))
    }
}
pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        native::replace(path, bytes)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, bytes);
        Err(FsError::Io("private transfer unavailable".into()))
    }
}
