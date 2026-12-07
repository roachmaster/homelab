//! Pure remote source selection, reply, and path validation.

use super::contract::{SourceCall, SourceReply, SourceSelection};
use crate::{
    model::Name,
    task::source::{digest, MAX_SOURCE_BYTES},
};
use forge_remote::RemoteError;

pub fn validate_selection(selection: &SourceSelection) -> Result<(), RemoteError> {
    if selection.path.is_empty() || selection.path.len() > 64 {
        return Err(RemoteError::InvalidRequest);
    }
    let mut bytes = 0usize;
    for name in &selection.path {
        let valid = match name {
            Name::Utf8(s) => {
                bytes += s.len();
                !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
            }
            Name::UnixBytes(s) | Name::EncodedBytes(s) => {
                bytes += s.len();
                !s.is_empty()
                    && s != b"."
                    && s != b".."
                    && !s.iter().any(|v| matches!(v, 0 | 47 | 92))
            }
            Name::WindowsWide(s) => {
                bytes += s.len() * 2;
                !s.is_empty()
                    && s != &[46]
                    && s != &[46, 46]
                    && !s.iter().any(|v| matches!(v, 0 | 47 | 92))
            }
        };
        if !valid || bytes > 4096 {
            return Err(RemoteError::InvalidRequest);
        }
    }
    Ok(())
}

pub fn validate_reply(call: &SourceCall, reply: &SourceReply) -> Result<(), RemoteError> {
    let doc = &reply.response.payload;
    if reply.responder != call.target
        || reply.response.header != (&call.request.header).into()
        || doc.sha256 != call.request.payload.sha256
        || doc.text.contains('\0')
        || digest(doc.text.as_bytes()) != doc.sha256
    {
        return Err(RemoteError::InvalidResponse);
    }
    if doc.text.len() > MAX_SOURCE_BYTES {
        return Err(RemoteError::Limit);
    }
    Ok(())
}

pub fn native_path(names: &[Name]) -> Result<std::path::PathBuf, RemoteError> {
    let mut path = std::path::PathBuf::new();
    for name in names {
        let value = match name {
            Name::Utf8(s) => std::ffi::OsString::from(s),
            #[cfg(unix)]
            Name::UnixBytes(s) => {
                use std::os::unix::ffi::OsStringExt;
                std::ffi::OsString::from_vec(s.clone())
            }
            #[cfg(windows)]
            Name::WindowsWide(s) => {
                use std::os::windows::ffi::OsStringExt;
                std::ffi::OsString::from_wide(s)
            }
            _ => return Err(RemoteError::InvalidRequest),
        };
        if std::path::Path::new(&value).components().count() != 1
            || !matches!(
                std::path::Path::new(&value).components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err(RemoteError::InvalidRequest);
        }
        path.push(value);
    }
    Ok(path)
}
