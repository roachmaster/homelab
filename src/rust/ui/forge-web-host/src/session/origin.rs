//! Canonical HTTPS origin validation for trusted-proxy browser sessions.

use super::state::SessionError;

/// A deliberately narrow canonical HTTPS origin: ASCII DNS name, optionally a
/// non-default port. No URL normalization, userinfo, path, or forwarded metadata.
pub fn https_authority(origin: &str) -> Result<&str, SessionError> {
    let invalid = || SessionError::Configuration("canonical HTTPS public origin required");
    let authority = origin.strip_prefix("https://").ok_or_else(invalid)?;
    if origin.len() > 256 {
        return Err(invalid());
    }
    let name = match authority.split_once(':') {
        Some((name, port)) => {
            let number = port.parse::<u16>().map_err(|_| invalid())?;
            if number == 0 || number == 443 || number.to_string() != port {
                return Err(invalid());
            }
            name
        }
        None => authority,
    };
    // Browsers parse numeric final labels as IPv4, including legacy decimal,
    // octal and hexadecimal forms that std::net::IpAddr does not recognize.
    // Match WHATWG's ends-in-a-number check without normalizing trusted input:
    // https://url.spec.whatwg.org/#ends-in-a-number-checker
    // Empty/trailing labels and uppercase spelling are rejected separately below.
    let last_label = name.rsplit('.').next().unwrap_or_default();
    let numeric_last_label = !last_label.is_empty()
        && (last_label.bytes().all(|b| b.is_ascii_digit())
            || last_label
                .strip_prefix("0x")
                .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit())));
    if name.is_empty()
        || name.len() > 253
        || numeric_last_label
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err(invalid());
    }
    Ok(authority)
}
