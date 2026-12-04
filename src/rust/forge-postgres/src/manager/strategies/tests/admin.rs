//! Administration planning rejects incompatible identity types and repeated columns.

use crate::manager::strategies::prepare_admin;
use crate::task::{
    AdminAction, AdminColumn, AdminColumnType, AdminError, AdminRequest, AdminTarget,
};

fn target() -> AdminTarget {
    AdminTarget {
        schema: "app".into(),
        table: "notes".into(),
    }
}

fn column(kind: AdminColumnType, identity: bool) -> AdminColumn {
    AdminColumn {
        name: "id".into(),
        kind,
        identity,
        not_null: true,
    }
}

#[test]
fn invalid_identity_and_duplicate_column_fail_during_preparation() {
    let bad_identity = AdminRequest {
        target: target(),
        action: AdminAction::AddColumn {
            column: column(AdminColumnType::Text, true),
        },
    };
    assert!(matches!(
        prepare_admin(bad_identity),
        Err(AdminError::Invalid("identity requires an integer column"))
    ));
    let duplicate = AdminRequest {
        target: target(),
        action: AdminAction::CreateTable {
            columns: vec![
                column(AdminColumnType::Bigint, true),
                column(AdminColumnType::Text, false),
            ],
            primary_key: vec!["id".into()],
        },
    };
    assert!(matches!(
        prepare_admin(duplicate),
        Err(AdminError::Invalid(
            "column names and primary-key columns must be unique and defined"
        ))
    ));
}
