/// The effective uid (os.geteuid): std has no getter, so it
/// is read from the Uid line of /proc/self/status (the second
/// field is the effective uid).
#[cfg(not(target_os = "macos"))]
pub(super) fn nix_uid() -> u32 {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                let fields: Vec<&str> = rest.split_whitespace().collect();
                if let Some(effective) = fields.get(1) {
                    if let Ok(uid) = effective.parse::<u32>() {
                        return uid;
                    }
                }
            }
        }
    }
    u32::MAX
}

#[cfg(target_os = "macos")]
pub(super) fn nix_uid() -> u32 {
    crate::publication::durable_files::effective_uid()
}
