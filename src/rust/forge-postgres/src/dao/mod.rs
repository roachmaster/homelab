//! Converts CRUD strategy plans into bound PostgreSQL requests.

mod execute;
#[cfg(test)]
mod tests;

pub(crate) use execute::CrudDao;
