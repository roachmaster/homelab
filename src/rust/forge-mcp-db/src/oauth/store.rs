//! Minimal OAuth 2.1 authorization server (mcp_oauth.py):
//! Authorization Code + PKCE (S256 only) with pre-registered
//! confidential clients, rotating refresh tokens with reuse
//! detection, RFC 7009 revocation and a single-operator password
//! login. Secrets at rest are hashed: client secrets, codes and
//! tokens with SHA-256; the operator password with scrypt
//! (hand-rolled: PBKDF2-HMAC-SHA256 + ROMix/Salsa20/8).

use std::sync::Mutex;

use crate::util::{constant_time_eq, sha256_hex, token_hex, token_urlsafe};

use super::*;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS codes (
  code_hash TEXT PRIMARY KEY, client_id TEXT NOT NULL, redirect_uri TEXT NOT NULL,
  challenge TEXT NOT NULL, scope TEXT NOT NULL, expires REAL NOT NULL,
  used_at REAL, grant_id TEXT);
CREATE TABLE IF NOT EXISTS grants (
  grant_id TEXT PRIMARY KEY, client_id TEXT NOT NULL, scope TEXT NOT NULL,
  created REAL NOT NULL, revoked_at REAL, revoke_reason TEXT);
CREATE TABLE IF NOT EXISTS tokens (
  token_hash TEXT PRIMARY KEY, grant_id TEXT NOT NULL REFERENCES grants(grant_id),
  kind TEXT NOT NULL CHECK (kind IN ('access', 'refresh')), expires REAL NOT NULL,
  used_at REAL, revoked_at REAL);
CREATE INDEX IF NOT EXISTS tokens_grant ON tokens(grant_id);
";

#[derive(Debug)]
pub enum StoreError {
    Db(String),
    OAuth(OAuthError),
}

impl From<OAuthError> for StoreError {
    fn from(error: OAuthError) -> Self {
        StoreError::OAuth(error)
    }
}

pub struct OAuthStore {
    path: std::path::PathBuf,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    lock: Mutex<()>,
}

type Tx<'a> = rusqlite::Transaction<'a>;

impl OAuthStore {
    pub fn new(path: &str) -> Result<Self, String> {
        let store = OAuthStore {
            path: std::path::PathBuf::from(path),
            clock: Box::new(crate::util::epoch_now),
            lock: Mutex::new(()),
        };
        let connection = store.connect().map_err(|error| match error {
            StoreError::Db(message) => message,
            StoreError::OAuth(error) => error.to_string(),
        })?;
        connection
            .execute_batch(SCHEMA)
            .map_err(|error| error.to_string())?;
        // Python creates the database under umask 0o077.
        if store.path.exists() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(store)
    }

    fn connect(&self) -> Result<rusqlite::Connection, StoreError> {
        let connection = rusqlite::Connection::open(&self.path)
            .map_err(|error| StoreError::Db(error.to_string()))?;
        connection
            .execute_batch("PRAGMA journal_mode=DELETE; PRAGMA foreign_keys=ON;")
            .map_err(|error| StoreError::Db(error.to_string()))?;
        Ok(connection)
    }

    fn transaction<T>(
        &self,
        body: impl FnOnce(&Tx) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let _guard = self.lock.lock().expect("oauth store lock");
        let mut connection = self.connect()?;
        let tx = connection
            .transaction()
            .map_err(|error| StoreError::Db(error.to_string()))?;
        let outcome = body(&tx)?;
        tx.commit()
            .map_err(|error| StoreError::Db(error.to_string()))?;
        Ok(outcome)
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    pub fn create_code(
        &self,
        client_id: &str,
        redirect_uri: &str,
        challenge: &str,
        scope: &str,
        ttl: i64,
    ) -> Result<String, StoreError> {
        let code = token_urlsafe(32);
        let now = self.now();
        let hash = sha256_hex(code.as_bytes());
        self.transaction(|tx| {
            tx.execute(
                "DELETE FROM codes WHERE expires < ?1",
                rusqlite::params![now - 86400.0],
            )
            .map_err(db)?;
            tx.execute(
                "INSERT INTO codes VALUES (?1,?2,?3,?4,?5,?6,NULL,NULL)",
                rusqlite::params![
                    hash,
                    client_id,
                    redirect_uri,
                    challenge,
                    scope,
                    now + ttl as f64
                ],
            )
            .map_err(db)?;
            Ok(())
        })?;
        Ok(code)
    }

    fn issue(
        tx: &Tx,
        grant_id: &str,
        access_ttl: i64,
        refresh_ttl: i64,
        now: f64,
    ) -> Result<(String, String), StoreError> {
        let access = format!("{ACCESS_PREFIX}{}", token_urlsafe(32));
        let refresh = format!("{REFRESH_PREFIX}{}", token_urlsafe(32));
        tx.execute(
            "INSERT INTO tokens VALUES (?1,?2,'access',?3,NULL,NULL)",
            rusqlite::params![
                sha256_hex(access.as_bytes()),
                grant_id,
                now + access_ttl as f64
            ],
        )
        .map_err(db)?;
        tx.execute(
            "INSERT INTO tokens VALUES (?1,?2,'refresh',?3,NULL,NULL)",
            rusqlite::params![
                sha256_hex(refresh.as_bytes()),
                grant_id,
                now + refresh_ttl as f64
            ],
        )
        .map_err(db)?;
        tx.execute(
            "DELETE FROM tokens WHERE expires < ?1",
            rusqlite::params![now - 86400.0],
        )
        .map_err(db)?;
        Ok((access, refresh))
    }

    fn revoke_grant(tx: &Tx, grant_id: &str, reason: &str, now: f64) -> Result<(), StoreError> {
        tx.execute(
            "UPDATE grants SET revoked_at=?1, revoke_reason=?2 WHERE grant_id=?3 AND revoked_at IS NULL",
            rusqlite::params![now, reason, grant_id],
        )
        .map_err(db)?;
        tx.execute(
            "UPDATE tokens SET revoked_at=?1 WHERE grant_id=?2 AND revoked_at IS NULL",
            rusqlite::params![now, grant_id],
        )
        .map_err(db)?;
        Ok(())
    }

    pub fn exchange_code(
        &self,
        client_id: &str,
        code: Option<&str>,
        redirect_uri: Option<&str>,
        verifier: Option<&str>,
        access_ttl: i64,
        refresh_ttl: i64,
    ) -> Result<(String, String, String), StoreError> {
        let invalid = |message: &str| StoreError::OAuth(OAuthError::new("invalid_grant", message));
        let Some(code) = code.filter(|code| is_opaque(code)) else {
            return Err(invalid("unknown authorization code"));
        };
        let Some(verifier) = verifier.filter(|verifier| is_verifier(verifier)) else {
            return Err(invalid("code_verifier is missing or malformed"));
        };
        let now = self.now();
        let code_hash = sha256_hex(code.as_bytes());
        let outcome = self.transaction(|tx| {
            let row = tx
                .query_row(
                    "SELECT client_id, redirect_uri, challenge, scope, expires, used_at, grant_id FROM codes WHERE code_hash=?1",
                    rusqlite::params![code_hash],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, f64>(4)?,
                            row.get::<_, Option<f64>>(5)?,
                            row.get::<_, Option<String>>(6)?,
                        ))
                    },
                )
                .map_err(|error| match error {
                    rusqlite::Error::QueryReturnedNoRows => {
                        StoreError::OAuth(OAuthError::new("invalid_grant", "unknown authorization code"))
                    }
                    other => db(other),
                })?;
            let (owner, bound_uri, challenge, scope, expires, used_at, prior_grant) = row;
            let mut failure: Option<OAuthError> = None;
            let mut issued: Option<(String, String)> = None;
            if used_at.is_some() {
                if let Some(grant_id) = &prior_grant {
                    Self::revoke_grant(tx, grant_id, "authorization code reused", now)?;
                }
                failure = Some(OAuthError::new(
                    "invalid_grant",
                    "authorization code was already used",
                ));
            } else {
                tx.execute(
                    "UPDATE codes SET used_at=?1 WHERE code_hash=?2",
                    rusqlite::params![now, code_hash],
                )
                .map_err(db)?;
                if owner != client_id {
                    failure = Some(OAuthError::new(
                        "invalid_grant",
                        "code was issued to another client",
                    ));
                } else if expires <= now {
                    failure = Some(OAuthError::new(
                        "invalid_grant",
                        "authorization code expired",
                    ));
                } else if !redirect_uri
                    .is_some_and(|uri| constant_time_eq(bound_uri.as_bytes(), uri.as_bytes()))
                {
                    failure = Some(OAuthError::new(
                        "invalid_grant",
                        "redirect_uri does not match",
                    ));
                } else if !constant_time_eq(
                    s256(verifier).as_bytes(),
                    challenge.as_bytes(),
                ) {
                    failure = Some(OAuthError::new(
                        "invalid_grant",
                        "PKCE verification failed",
                    ));
                }
            }
            if failure.is_none() {
                let grant_id = token_hex(8);
                tx.execute(
                    "INSERT INTO grants VALUES (?1,?2,?3,?4,NULL,NULL)",
                    rusqlite::params![grant_id, client_id, scope, now],
                )
                .map_err(db)?;
                tx.execute(
                    "UPDATE codes SET grant_id=?1 WHERE code_hash=?2",
                    rusqlite::params![grant_id, code_hash],
                )
                .map_err(db)?;
                issued = Some(Self::issue(tx, &grant_id, access_ttl, refresh_ttl, now)?);
            }
            Ok((failure, issued, scope))
        })?;
        if let Some(failure) = outcome.0 {
            return Err(StoreError::OAuth(failure));
        }
        let (access, refresh) = outcome.1.expect("issued when no failure");
        Ok((access, refresh, outcome.2))
    }

    pub fn refresh(
        &self,
        client_id: &str,
        refresh_token: Option<&str>,
        requested_scope: Option<&str>,
        access_ttl: i64,
        refresh_ttl: i64,
    ) -> Result<(String, String, String), StoreError> {
        let invalid = |message: &str| StoreError::OAuth(OAuthError::new("invalid_grant", message));
        let Some(refresh_token) = refresh_token.filter(|token| token.starts_with(REFRESH_PREFIX))
        else {
            return Err(invalid("unknown refresh token"));
        };
        let now = self.now();
        let token_hash = sha256_hex(refresh_token.as_bytes());
        let outcome = self.transaction(|tx| {
            let row = tx
                .query_row(
                    "SELECT t.grant_id, t.expires, t.used_at, t.revoked_at, g.client_id, g.scope, g.revoked_at \
                     FROM tokens t JOIN grants g USING (grant_id) WHERE t.token_hash=?1 AND t.kind='refresh'",
                    rusqlite::params![token_hash],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, f64>(1)?,
                            row.get::<_, Option<f64>>(2)?,
                            row.get::<_, Option<f64>>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, Option<f64>>(6)?,
                        ))
                    },
                )
                .map_err(|error| match error {
                    rusqlite::Error::QueryReturnedNoRows => {
                        StoreError::OAuth(OAuthError::new("invalid_grant", "unknown refresh token"))
                    }
                    other => db(other),
                })?;
            let (grant_id, expires, used_at, revoked_at, owner, scope, grant_revoked) = row;
            let mut failure: Option<OAuthError> = None;
            let mut issued: Option<(String, String)> = None;
            if owner != client_id {
                failure = Some(OAuthError::new(
                    "invalid_grant",
                    "refresh token was issued to another client",
                ));
            } else if grant_revoked.is_some() || revoked_at.is_some() {
                failure = Some(OAuthError::new(
                    "invalid_grant",
                    "refresh token was revoked",
                ));
            } else if used_at.is_some() {
                Self::revoke_grant(tx, &grant_id, "refresh token reused", now)?;
                failure = Some(OAuthError::new(
                    "invalid_grant",
                    "refresh token was already used; grant revoked",
                ));
            } else if expires <= now {
                failure = Some(OAuthError::new(
                    "invalid_grant",
                    "refresh token expired",
                ));
            } else if requested_scope.is_some_and(|requested| {
                !requested
                    .split_whitespace()
                    .all(|item| scope.split_whitespace().any(|held| held == item))
            }) {
                failure = Some(OAuthError::new(
                    "invalid_scope",
                    "requested scope exceeds the original grant",
                ));
            } else {
                tx.execute(
                    "UPDATE tokens SET used_at=?1 WHERE token_hash=?2",
                    rusqlite::params![now, token_hash],
                )
                .map_err(db)?;
                issued = Some(Self::issue(tx, &grant_id, access_ttl, refresh_ttl, now)?);
            }
            Ok((failure, issued, scope))
        })?;
        if let Some(failure) = outcome.0 {
            return Err(StoreError::OAuth(failure));
        }
        let (access, refresh) = outcome.1.expect("issued when no failure");
        Ok((access, refresh, outcome.2))
    }

    pub fn revoke_token(&self, client_id: &str, token: Option<&str>) -> Result<bool, StoreError> {
        let Some(token) = token.filter(|token| is_opaque(token)) else {
            return Ok(false);
        };
        let now = self.now();
        let token_hash = sha256_hex(token.as_bytes());
        self.transaction(|tx| {
            let row = tx.query_row(
                "SELECT t.kind, t.grant_id, g.client_id FROM tokens t JOIN grants g USING (grant_id) WHERE t.token_hash=?1",
                rusqlite::params![token_hash],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            );
            let (kind, grant_id, owner) = match row {
                Ok(values) => values,
                Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(false),
                Err(error) => return Err(db(error)),
            };
            if owner != client_id {
                return Ok(false);
            }
            if kind == "refresh" {
                Self::revoke_grant(tx, &grant_id, "revoked by client", now)?;
            } else {
                tx.execute(
                    "UPDATE tokens SET revoked_at=?1 WHERE token_hash=?2 AND revoked_at IS NULL",
                    rusqlite::params![now, token_hash],
                )
                .map_err(db)?;
            }
            Ok(true)
        })
    }

    pub fn lookup_access(&self, token: &str) -> Option<(String, String, String)> {
        let now = self.now();
        let connection = self.connect().ok()?;
        connection
            .query_row(
                "SELECT t.grant_id, g.client_id, g.scope FROM tokens t JOIN grants g USING (grant_id) \
                 WHERE t.token_hash=?1 AND t.kind='access' AND t.revoked_at IS NULL AND g.revoked_at IS NULL \
                 AND t.expires > ?2",
                rusqlite::params![sha256_hex(token.as_bytes()), now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok()
    }

    pub fn list_grants(&self) -> Result<Vec<GrantRow>, StoreError> {
        let now = self.now();
        let connection = self.connect()?;
        let mut statement = connection
            .prepare(
                "SELECT g.grant_id, g.client_id, g.scope, g.created, g.revoked_at, g.revoke_reason, \
                 (SELECT COUNT(*) FROM tokens t WHERE t.grant_id=g.grant_id AND t.kind='refresh' \
                  AND t.used_at IS NULL AND t.revoked_at IS NULL AND t.expires > ?1) \
                 FROM grants g ORDER BY g.created",
            )
            .map_err(db)?;
        let rows = statement
            .query_map(rusqlite::params![now], |row| {
                Ok(GrantRow {
                    grant_id: row.get(0)?,
                    client_id: row.get(1)?,
                    scope: row.get(2)?,
                    created: row.get(3)?,
                    revoked_at: row.get(4)?,
                    revoke_reason: row.get(5)?,
                    live_refresh_tokens: row.get(6)?,
                })
            })
            .map_err(db)?;
        rows.collect::<Result<_, _>>().map_err(db)
    }

    pub fn revoke_grants(
        &self,
        grant_id: Option<&str>,
        client_id: Option<&str>,
    ) -> Result<usize, StoreError> {
        let now = self.now();
        self.transaction(|tx| {
            let ids: Vec<String> = if let Some(grant_id) = grant_id {
                collect_ids(
                    tx,
                    "SELECT grant_id FROM grants WHERE grant_id=?1",
                    grant_id,
                )?
            } else {
                collect_ids(
                    tx,
                    "SELECT grant_id FROM grants WHERE client_id=?1",
                    client_id.unwrap_or_default(),
                )?
            };
            for id in &ids {
                Self::revoke_grant(tx, id, "revoked by operator", now)?;
            }
            Ok(ids.len())
        })
    }
}

fn collect_ids(tx: &Tx, sql: &str, param: &str) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare(sql).map_err(db)?;
    let rows = statement
        .query_map(rusqlite::params![param], |row| row.get(0))
        .map_err(db)?;
    rows.collect::<Result<_, _>>().map_err(db)
}

fn db(error: rusqlite::Error) -> StoreError {
    StoreError::Db(error.to_string())
}

#[derive(Debug, Clone)]
pub struct GrantRow {
    pub grant_id: String,
    pub client_id: String,
    pub scope: String,
    pub created: f64,
    pub revoked_at: Option<f64>,
    pub revoke_reason: Option<String>,
    pub live_refresh_tokens: i64,
}

/// (hmcpat_|hmcprt_)?[A-Za-z0-9_-]{43}
fn is_opaque(text: &str) -> bool {
    let body = text
        .strip_prefix(ACCESS_PREFIX)
        .or_else(|| text.strip_prefix(REFRESH_PREFIX))
        .unwrap_or(text);
    body.len() == 43
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// [A-Za-z0-9._~-]{43,128}
fn is_verifier(text: &str) -> bool {
    (43..=128).contains(&text.len())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._~-".contains(c))
}

/// [A-Za-z0-9_-]{43}
pub fn is_challenge(text: &str) -> bool {
    text.len() == 43
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
#[path = "store_test.rs"]
mod tests;
