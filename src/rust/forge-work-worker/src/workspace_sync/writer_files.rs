//! One bounded conflict attachment per agent. Its immutable Pod termination digest is authoritative.
use super::MAX_PROJECTED_BYTES;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

fn check(id: Uuid, bytes: &[u8]) -> Result<(), String> {
    if id.is_nil() || bytes.is_empty() || bytes.len() > MAX_PROJECTED_BYTES {
        return Err("invalid workspace attachment size or Pod".into());
    }
    Ok(())
}
pub fn persist_writer_attachment(root: &Path, uid: Uuid, bytes: &[u8]) -> Result<(), String> {
    check(uid, bytes)?;
    let next = root.join("conflict.next");
    match fs::remove_file(&next) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("cannot clear interrupted report copy".into()),
    }
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut f = options
        .open(&next)
        .map_err(|_| "cannot stage conflict report")?;
    f.write_all(uid.as_bytes())
        .and_then(|_| f.write_all(bytes))
        .and_then(|_| f.sync_all())
        .map_err(|_| "cannot persist conflict report")?;
    fs::rename(&next, root.join("conflict"))
        .and_then(|_| File::open(root)?.sync_all())
        .map_err(|_| "cannot activate conflict report".into())
}
pub fn read_writer_attachment(root: &Path, uid: Uuid, length: usize) -> Result<String, String> {
    if !(4097..=MAX_PROJECTED_BYTES).contains(&length) || uid.is_nil() {
        return Err("invalid conflict attachment reference".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let f = options
        .open(root.join("conflict"))
        .map_err(|_| "cannot open stopped writer attachment")?;
    let m = f.metadata().map_err(|_| "missing conflict file metadata")?;
    if !m.is_file() || m.len() != length as u64 + 16 {
        return Err("incomplete stopped writer attachment".into());
    }
    let mut bytes = Vec::with_capacity(length + 16);
    f.take(length as u64 + 17)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read conflict attachment")?;
    if bytes.len() != length + 16 || &bytes[..16] != uid.as_bytes() {
        return Err("conflict file identifies another Pod".into());
    }
    String::from_utf8(bytes.split_off(16)).map_err(|_| "invalid conflict report encoding".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_and_replaced_attachments_cannot_qualify_an_older_pod() {
        let uid = Uuid::new_v4();
        let newer = Uuid::new_v4();
        let dir = std::env::temp_dir().join(format!("forge-report-{uid}"));
        fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let bytes = "a".repeat(6000);
        persist_writer_attachment(&dir, uid, bytes.as_bytes()).unwrap();
        assert_eq!(read_writer_attachment(&dir, uid, 6000).unwrap(), bytes);
        assert!(read_writer_attachment(&dir, uid, 5999).is_err());
        fs::write(dir.join("conflict.next"), b"interrupted").unwrap();
        assert_eq!(read_writer_attachment(&dir, uid, 6000).unwrap(), bytes);
        persist_writer_attachment(&dir, newer, bytes.as_bytes()).unwrap();
        assert!(read_writer_attachment(&dir, uid, 6000).is_err());
        assert_eq!(read_writer_attachment(&dir, newer, 6000).unwrap(), bytes);
    }
}
