//! Store rejection and database failure for Studio PostgreSQL operations.

#[derive(Debug)]
pub enum StoreError {
    Rejected { status: u16, code: String },
    Db(String),
}

impl StoreError {
    pub fn rejected(status: u16, code: &str) -> StoreError {
        StoreError::Rejected {
            status,
            code: code.to_string(),
        }
    }
}

pub type StoreResult<T> = Result<T, StoreError>;
