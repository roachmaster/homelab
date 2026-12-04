//! Validates the typed inputs for each administration operation before I/O.

use crate::manager::AdminPlan;
use crate::task::{admin_identifier, AdminAction, AdminColumnType, AdminError, AdminRequest};
use std::collections::BTreeSet;

pub(in crate::manager) fn prepare_admin(request: AdminRequest) -> Result<AdminPlan, AdminError> {
    let target = request.target.qualified()?;
    let action = match request.action {
        AdminAction::CreateTable {
            columns,
            primary_key,
        } => {
            if columns.is_empty() {
                return Err(AdminError::Invalid("supply at least one column"));
            }
            let names: BTreeSet<_> = columns.iter().map(|column| &column.name).collect();
            let keys: BTreeSet<_> = primary_key.iter().collect();
            if names.len() != columns.len()
                || keys.len() != primary_key.len()
                || !keys.is_subset(&names)
            {
                return Err(AdminError::Invalid(
                    "column names and primary-key columns must be unique and defined",
                ));
            }
            for column in &columns {
                validate_column(column)?;
            }
            AdminAction::CreateTable {
                columns,
                primary_key,
            }
        }
        AdminAction::AddColumn { column } => {
            validate_column(&column)?;
            AdminAction::AddColumn { column }
        }
        AdminAction::DeleteRow { key } => {
            if key.is_empty() || key.len() > 32 {
                return Err(AdminError::Invalid("supply every primary-key column"));
            }
            AdminAction::DeleteRow { key }
        }
    };
    Ok(AdminPlan { target, action })
}

fn validate_column(column: &crate::task::AdminColumn) -> Result<(), AdminError> {
    admin_identifier(&column.name)?;
    if column.identity
        && !matches!(
            column.kind,
            AdminColumnType::Smallint | AdminColumnType::Integer | AdminColumnType::Bigint
        )
    {
        return Err(AdminError::Invalid("identity requires an integer column"));
    }
    Ok(())
}
