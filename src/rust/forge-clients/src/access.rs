//! Application-scoped Cloudflare Access verification for installed HTTP origins.
//! Key material comes from operator configuration. Request headers never select a key source.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const ASSERTION_HEADER: &str = "cf-access-jwt-assertion";
const MAX_POLICY: usize = 65536;
const INVALID: &str = "invalid Cloudflare Access application policy";

#[derive(Clone, Debug)]
pub struct AccessVerifier {
    issuer: String,
    audience: String,
    operator_subject: Option<String>,
    keys: BTreeMap<String, (Vec<u8>, Vec<u8>)>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum AccessPrincipal {
    Person(String),
    Service(String),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    team_name: String,
    audience: String,
    operator_subject: Option<String>,
    jwks: Jwks,
}
#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Key>,
}
#[derive(Deserialize)]
struct Key {
    kid: String,
    kty: String,
    n: String,
    e: String,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
}
#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Vec<String>,
    exp: u64,
    iat: u64,
    nbf: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
    sub: String,
    common_name: Option<String>,
}

impl AccessVerifier {
    /// Select the public key set mounted by the installed role before accepting connections.
    pub fn for_role() -> Result<Option<Self>, &'static str> {
        std::env::var_os("FORGE_ACCESS_POLICY_FILE")
            .as_deref()
            .map(Path::new)
            .map(Self::load)
            .transpose()
    }
    /// Read a public trust document from the operator-selected configuration mount at startup.
    pub fn load(path: &Path) -> Result<Self, &'static str> {
        if !path.is_absolute() {
            return Err(INVALID);
        }
        let mut bytes = Vec::new();
        let file = File::open(path).map_err(|_| INVALID)?;
        if !file.metadata().map_err(|_| INVALID)?.is_file() {
            return Err(INVALID);
        }
        file.take(MAX_POLICY as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        Self::from_bytes(&bytes)
    }
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_POLICY {
            return Err(INVALID);
        }
        let policy: Policy = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let team = &policy.team_name;
        if !(1..=63).contains(&team.len())
            || team.starts_with('-')
            || team.ends_with('-')
            || !team
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || policy
                .operator_subject
                .as_deref()
                .is_some_and(|s| !identifier(s))
            || policy.audience.len() != 64
            || !policy
                .audience
                .bytes()
                .all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
            || !(1..=16).contains(&policy.jwks.keys.len())
        {
            return Err(INVALID);
        }
        let mut keys = BTreeMap::new();
        for key in policy.jwks.keys {
            if key.kty != "RSA"
                || key.alg.as_deref().is_some_and(|v| v != "RS256")
                || key.usage.as_deref().is_some_and(|v| v != "sig")
                || !identifier(&key.kid)
            {
                return Err(INVALID);
            }
            let n = URL_SAFE_NO_PAD.decode(key.n).map_err(|_| INVALID)?;
            let e = URL_SAFE_NO_PAD.decode(key.e).map_err(|_| INVALID)?;
            if !(256..=1024).contains(&n.len())
                || !(1..=5).contains(&e.len())
                || keys.insert(key.kid, (n, e)).is_some()
            {
                return Err(INVALID);
            }
        }
        Ok(Self {
            issuer: format!("https://{team}.cloudflareaccess.com"),
            audience: policy.audience,
            operator_subject: policy.operator_subject,
            keys,
        })
    }
    /// Require exactly one assertion independently of the application's own credential.
    pub fn admit<'a>(&self, mut headers: impl Iterator<Item = &'a str>) -> Option<AccessPrincipal> {
        let token = headers.next()?;
        if headers.next().is_some() {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        self.verify_at(token, now)
    }
    /// The portal's shared single-operator session belongs to this signed person.
    pub fn admits_operator<'a>(&self, headers: impl Iterator<Item = &'a str>) -> bool {
        matches!(self.admit(headers), Some(AccessPrincipal::Person(subject)) if self.operator_subject.as_ref()==Some(&subject))
    }
    pub fn has_operator(&self) -> bool {
        self.operator_subject.is_some()
    }
    pub fn verify_at(&self, token: &str, now: u64) -> Option<AccessPrincipal> {
        if token.len() > 16 * 1024 {
            return None;
        }
        let (input, sig) = token.rsplit_once('.')?;
        let (head, body) = input.split_once('.')?;
        let header: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(head).ok()?).ok()?;
        if header.alg != "RS256" || header.crit.is_some() {
            return None;
        }
        let (n, e) = self.keys.get(&header.kid)?;
        RsaPublicKeyComponents { n, e }
            .verify(
                &RSA_PKCS1_2048_8192_SHA256,
                input.as_bytes(),
                &URL_SAFE_NO_PAD.decode(sig).ok()?,
            )
            .ok()?;
        let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
        if claims.iss != self.issuer
            || !claims.aud.contains(&self.audience)
            || claims.kind != "app"
            || claims.exp <= now
            || claims.iat > now
            || claims.nbf.is_some_and(|start| start > now)
        {
            return None;
        }
        if claims.sub.is_empty() {
            claims
                .common_name
                .filter(|s| identifier(s))
                .map(AccessPrincipal::Service)
        } else if identifier(&claims.sub) {
            Some(AccessPrincipal::Person(claims.sub))
        } else {
            None
        }
    }
}
fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests;
