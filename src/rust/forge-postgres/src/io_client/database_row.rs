//! A database observation with lazily decoded columns and constructible branch fixtures.

use crate::error::AdapterError;
use std::fmt;
use tokio_postgres::types::FromSqlOwned;
#[cfg(any(test, feature = "test-doubles"))]
use {
    bytes::BytesMut,
    tokio_postgres::types::{IsNull, ToSql, Type},
};

#[derive(Debug)]
pub enum ColumnError {
    Native(tokio_postgres::Error),
    #[cfg(any(test, feature = "test-doubles"))]
    Fixture(String),
}

impl fmt::Display for ColumnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native(error) => error.fmt(f),
            #[cfg(any(test, feature = "test-doubles"))]
            Self::Fixture(message) => message.fmt(f),
        }
    }
}

impl From<ColumnError> for AdapterError {
    fn from(error: ColumnError) -> Self {
        match error {
            ColumnError::Native(error) => error.into(),
            #[cfg(any(test, feature = "test-doubles"))]
            ColumnError::Fixture(message) => Self::Protocol(message),
        }
    }
}

pub struct DatabaseRow {
    storage: Storage,
}

enum Storage {
    Native(tokio_postgres::Row),
    #[cfg(any(test, feature = "test-doubles"))]
    Fixture(Vec<FixtureColumn>),
}

/// Address a returned column by position or name.
pub enum Column<'a> {
    Position(usize),
    Name(&'a str),
}

impl From<usize> for Column<'_> {
    fn from(value: usize) -> Self {
        Self::Position(value)
    }
}

impl<'a> From<&'a str> for Column<'a> {
    fn from(value: &'a str) -> Self {
        Self::Name(value)
    }
}

impl From<tokio_postgres::Row> for DatabaseRow {
    fn from(row: tokio_postgres::Row) -> Self {
        Self {
            storage: Storage::Native(row),
        }
    }
}

impl DatabaseRow {
    pub fn has_column(&self, name: &str) -> bool {
        match &self.storage {
            Storage::Native(row) => row.columns().iter().any(|column| column.name() == name),
            #[cfg(any(test, feature = "test-doubles"))]
            Storage::Fixture(columns) => columns.iter().any(|column| column.name == name),
        }
    }

    pub fn try_get<'a, I: Into<Column<'a>>, T: FromSqlOwned>(
        &self,
        column: I,
    ) -> Result<T, ColumnError> {
        let column = column.into();
        match &self.storage {
            Storage::Native(row) => match column {
                Column::Position(index) => row.try_get(index).map_err(ColumnError::Native),
                Column::Name(name) => row.try_get(name).map_err(ColumnError::Native),
            },
            #[cfg(any(test, feature = "test-doubles"))]
            Storage::Fixture(columns) => decode_fixture(columns, column),
        }
    }

    pub fn get<'a, I: Into<Column<'a>>, T: FromSqlOwned>(&self, column: I) -> T {
        self.try_get(column).expect("database result column")
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn fixture(columns: Vec<FixtureColumn>) -> Self {
        Self {
            storage: Storage::Fixture(columns),
        }
    }
}

#[cfg(any(test, feature = "test-doubles"))]
pub struct FixtureColumn {
    name: String,
    pg_type: Type,
    value: Option<BytesMut>,
}

#[cfg(any(test, feature = "test-doubles"))]
impl FixtureColumn {
    pub fn new(name: impl Into<String>, pg_type: Type, value: &impl ToSql) -> Self {
        let mut raw = BytesMut::new();
        let value = match value
            .to_sql_checked(&pg_type, &mut raw)
            .expect("valid fixture column")
        {
            IsNull::Yes => None,
            IsNull::No => Some(raw),
        };
        Self {
            name: name.into(),
            pg_type,
            value,
        }
    }

    pub fn null(name: impl Into<String>, pg_type: Type) -> Self {
        Self {
            name: name.into(),
            pg_type,
            value: None,
        }
    }
}

#[cfg(any(test, feature = "test-doubles"))]
fn decode_fixture<T: FromSqlOwned>(
    columns: &[FixtureColumn],
    column: Column<'_>,
) -> Result<T, ColumnError> {
    let field = match column {
        Column::Position(index) => columns.get(index),
        Column::Name(name) => columns.iter().find(|column| column.name == name),
    }
    .filter(|column| T::accepts(&column.pg_type))
    .ok_or_else(|| ColumnError::Fixture("missing or incorrectly typed statement result".into()))?;
    T::from_sql_nullable(&field.pg_type, field.value.as_deref())
        .map_err(|error| ColumnError::Fixture(error.to_string()))
}
