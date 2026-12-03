//! Bounds supported text field values before database execution.

use std::collections::BTreeMap;

pub(crate) const FIELD_BYTES: usize = 1024;

pub(crate) fn valid_fields(fields: &BTreeMap<String, String>, allowed: &[String]) -> bool {
    !fields.is_empty()
        && fields.iter().all(|(key, value)| {
            allowed.contains(key) && value.len() <= FIELD_BYTES && !value.contains('\0')
        })
}
