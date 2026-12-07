//! Checks the declared K3s Service DNS form.

pub(crate) fn is_service_dns(host: &str) -> bool {
    let short = host.strip_suffix(".cluster.local").unwrap_or(host);
    let Some((service, namespace)) = short
        .strip_suffix(".svc")
        .and_then(|host| host.split_once('.'))
    else {
        return false;
    };
    [service, namespace].into_iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}
