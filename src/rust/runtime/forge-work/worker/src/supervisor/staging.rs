use std::path::Path;

/// Read a staged file through a no-follow descriptor and verify it
/// byte-for-byte, with the caller's extra metadata checks.
pub(super) fn verify_staged_file(
    path: &Path,
    expected: &[u8],
    extra: &dyn Fn(&nix::sys::stat::FileStat) -> bool,
) -> bool {
    use nix::fcntl::{open, OFlag};
    use nix::sys::stat::Mode;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    let Ok(fd) = open(path, flags, Mode::empty()) else {
        return false;
    };
    let Ok(metadata) = nix::sys::stat::fstat(&fd) else {
        return false;
    };
    let is_regular = (metadata.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFREG;
    if !is_regular || metadata.st_size != expected.len() as i64 || !extra(&metadata) {
        return false;
    }
    use std::io::Read;
    let mut file = std::fs::File::from(fd);
    let mut content = Vec::new();
    if file.read_to_end(&mut content).is_err() {
        return false;
    }
    content == expected
}
