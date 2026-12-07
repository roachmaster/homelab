//! Plans and binds exact-key deletion using PostgreSQL catalog observations.

use crate::io_client::{BoundDelete, ExactDelete};
use crate::task::{admin_identifier, AdminError, AdminKeyValue};
use std::collections::BTreeMap;

const SAFE_TABLE: &str = "SELECT EXISTS (
    SELECT 1 FROM pg_catalog.pg_class AS c
     WHERE c.oid = pg_catalog.to_regclass($1) AND c.relkind = 'r'
       AND NOT c.relispartition AND NOT c.relrowsecurity
       AND NOT EXISTS (
           SELECT 1 FROM pg_catalog.pg_constraint AS con
            WHERE con.confrelid = c.oid AND con.contype = 'f'
              AND con.confdeltype IN ('c', 'n', 'd')
       )
       AND NOT EXISTS (
           SELECT 1 FROM pg_catalog.pg_trigger AS t
            WHERE t.tgrelid = c.oid AND NOT t.tgisinternal AND (t.tgtype & 8) <> 0
       )
       AND NOT EXISTS (
           SELECT 1 FROM pg_catalog.pg_rewrite AS r
            WHERE r.ev_class = c.oid AND r.ev_type = '4'
       )
)";

const PRIMARY_KEY: &str = "SELECT a.attname::text, a.atttypid::regtype::text
  FROM pg_catalog.pg_class AS c
  JOIN pg_catalog.pg_index AS i ON i.indrelid = c.oid AND i.indisprimary AND i.indisvalid
  CROSS JOIN LATERAL pg_catalog.unnest(i.indkey::smallint[]) WITH ORDINALITY AS k(num, pos)
  JOIN pg_catalog.pg_attribute AS a ON a.attrelid = c.oid AND a.attnum = k.num
 WHERE c.oid = pg_catalog.to_regclass($1) AND c.relkind = 'r' AND k.pos <= i.indnkeyatts
 ORDER BY k.pos";

impl ExactDelete {
    pub(super) fn new(target: String, key: BTreeMap<String, AdminKeyValue>) -> Self {
        Self {
            lock_sql: format!("LOCK TABLE ONLY {target} IN ROW EXCLUSIVE MODE"),
            target,
            key,
            safety_sql: SAFE_TABLE,
            key_sql: PRIMARY_KEY,
        }
    }

    pub(crate) fn require_safe(&self, safe: bool) -> Result<(), AdminError> {
        if !safe {
            return Err(AdminError::Invalid(
                "delete requires a table without RLS or dependent delete actions",
            ));
        }
        Ok(())
    }

    pub(crate) fn bind(self, columns: Vec<(String, String)>) -> Result<BoundDelete, AdminError> {
        if columns.is_empty() || columns.len() != self.key.len() {
            return Err(AdminError::Invalid(
                "key must match every primary-key column of an ordinary table",
            ));
        }
        let mut predicates = Vec::new();
        let mut returning = Vec::new();
        let mut names = Vec::new();
        let mut values = Vec::new();
        for (name, kind) in columns {
            let value = self.key.get(&name).ok_or(AdminError::Invalid(
                "key must match every primary-key column",
            ))?;
            let column = admin_identifier(&name)?;
            let cast = match kind.as_str() {
                "smallint" => "pg_catalog.int2",
                "integer" => "pg_catalog.int4",
                "bigint" => "pg_catalog.int8",
                "uuid" => "pg_catalog.uuid",
                "text" => "pg_catalog.text",
                "character varying" => "pg_catalog.varchar",
                "boolean" => "pg_catalog.bool",
                "numeric" => "pg_catalog.numeric",
                _ => return Err(AdminError::Invalid("unsupported primary-key column type")),
            };
            values.push(match value {
                AdminKeyValue::Text(value) => value.clone(),
                AdminKeyValue::Integer(value) => value.to_string(),
                AdminKeyValue::Boolean(value) => value.to_string(),
            });
            predicates.push(format!("{column} = ${}::text::{cast}", values.len()));
            returning.push(format!("{column}::text"));
            names.push(name);
        }
        Ok(BoundDelete {
            sql: format!(
                "DELETE FROM ONLY {} WHERE {} RETURNING {}",
                self.target,
                predicates.join(" AND "),
                returning.join(", ")
            ),
            names,
            values,
        })
    }
}
