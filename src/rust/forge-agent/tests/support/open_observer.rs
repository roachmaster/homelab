//! Observe actual opens of one disposable project file.
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use std::path::Path;

pub(super) fn watch(path: &Path) -> Inotify {
    let fd = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC).unwrap();
    fd.add_watch(path, AddWatchFlags::IN_OPEN).unwrap();
    fd
}
pub(super) fn opens(fd: &Inotify) -> usize {
    match fd.read_events() {
        Ok(events) => events
            .iter()
            .filter(|e| e.mask.contains(AddWatchFlags::IN_OPEN))
            .count(),
        Err(nix::errno::Errno::EAGAIN) => 0,
        Err(e) => panic!("file observation failed: {e}"),
    }
}
