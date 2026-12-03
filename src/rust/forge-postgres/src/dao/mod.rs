//! Converts CRUD strategy plans into bound PostgreSQL requests.

mod admin;
mod exact_delete;
mod execute;
#[cfg(test)]
mod tests;

pub(crate) use admin::AdminDao;
pub(crate) use execute::CrudDao;
