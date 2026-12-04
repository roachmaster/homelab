//! Validated resource policy and authenticated subject-to-owner grants.

use super::{catalog, strategies};
use crate::task::{CrudError, CrudOperation};
use crate::util::quote_identifier;
use std::collections::BTreeSet;

/// Deployment grant for a reviewed resource and trusted owner.
#[derive(Clone)]
pub struct CrudGrant {
    pub subject: String,
    pub resource: String,
    pub owner: String,
    pub operations: BTreeSet<CrudOperation>,
}

pub(super) struct ResourceDeclaration {
    pub alias: &'static str,
    pub profile: &'static str,
    pub schema: &'static str,
    pub table: &'static str,
    pub key: &'static str,
    pub owner: &'static str,
    pub revision: &'static str,
    pub deleted_at: &'static str,
    pub fields: &'static [&'static str],
    pub max_page_size: u32,
    pub create: &'static str,
    pub read: &'static str,
    pub update: &'static str,
    pub delete: &'static str,
}

#[derive(Clone)]
pub(crate) struct ResourcePolicy {
    pub(crate) table: String,
    pub(crate) key: String,
    pub(crate) owner: String,
    pub(crate) revision: String,
    pub(crate) deleted_at: Option<String>,
    pub(crate) fields: Vec<String>,
    pub(crate) max_page_size: u32,
    pub(super) read: strategies::Read,
    pub(super) delete: strategies::Delete,
}

impl ResourcePolicy {
    fn validate(raw: &ResourceDeclaration) -> Result<Self, CrudError> {
        let identifier = |value| quote_identifier(value).ok_or(CrudError::Invalid);
        if raw.schema.starts_with("pg_")
            || raw.schema == "information_schema"
            || !(1..=100).contains(&raw.max_page_size)
            || !(1..=16).contains(&raw.fields.len())
            || raw.create != "insert"
            || raw.update != "compare_revision"
        {
            return Err(CrudError::Invalid);
        }
        let read = match raw.read {
            "scoped_lookup" => strategies::Read::Lookup,
            "scoped_page" => strategies::Read::Page,
            _ => return Err(CrudError::Invalid),
        };
        let delete = match raw.delete {
            "soft_delete" if !raw.deleted_at.is_empty() => strategies::Delete::Soft,
            "hard_delete" => strategies::Delete::Hard,
            _ => return Err(CrudError::Invalid),
        };
        let mut columns = BTreeSet::new();
        for column in [raw.key, raw.owner, raw.revision]
            .into_iter()
            .chain((!raw.deleted_at.is_empty()).then_some(raw.deleted_at))
            .chain(raw.fields.iter().copied())
        {
            if !columns.insert(column) {
                return Err(CrudError::Invalid);
            }
            identifier(column)?;
        }
        Ok(Self {
            table: format!("{}.{}", identifier(raw.schema)?, identifier(raw.table)?),
            key: identifier(raw.key)?,
            owner: identifier(raw.owner)?,
            revision: identifier(raw.revision)?,
            deleted_at: (!raw.deleted_at.is_empty())
                .then(|| identifier(raw.deleted_at))
                .transpose()?,
            fields: raw.fields.iter().map(|field| (*field).into()).collect(),
            max_page_size: raw.max_page_size,
            read,
            delete,
        })
    }
}

pub(crate) fn configured_resource(alias: &str, profile: &str) -> Result<ResourcePolicy, CrudError> {
    let mut matches = catalog::RESOURCES
        .iter()
        .filter(|entry| entry.alias == alias);
    let raw = matches.next().ok_or(CrudError::Invalid)?;
    if matches.next().is_some() || raw.profile != profile {
        return Err(CrudError::Invalid);
    }
    ResourcePolicy::validate(raw)
}
