//! Parse the declared nftables script and refuse self-lockout candidates.

use super::HostFirewallError;
use serde::Deserialize;
use serde_yaml_ng::Value;
use std::collections::BTreeSet;

/// One management path the candidate table must still accept.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Preserve {
    pub name: String,
    pub proto: String,
    pub dport: u16,
    #[serde(default)]
    pub iifname: Option<String>,
}

/// Packet match understood by the diff and the lockout check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
    IifnameEq(String),
    IifnameNe(BTreeSet<String>),
    IpSaddr(String),
    TcpDport(BTreeSet<u16>),
    /// A live expression this reconciler does not interpret. Kept so a diff
    /// cannot treat an unknown match as absent.
    Opaque(String),
}

/// Terminal verdict of one rule or of a chain policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    Drop,
    Reject,
    Return,
    Opaque(String),
}

impl Verdict {
    pub(crate) fn allows(&self) -> bool {
        matches!(self, Self::Accept)
    }
}

/// One filter rule, in declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleModel {
    pub matches: Vec<Match>,
    pub verdict: Verdict,
}

/// One chain inside the declared or observed table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainModel {
    pub name: String,
    pub kind: String,
    pub hook: String,
    pub priority: i64,
    pub policy: String,
    pub rules: Vec<RuleModel>,
}

/// One nftables table. Identity is `(family, name)` from the declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableModel {
    pub family: String,
    pub name: String,
    pub chains: Vec<ChainModel>,
}

impl TableModel {
    pub fn bare(family: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            family: family.into(),
            name: name.into(),
            chains: Vec::new(),
        }
    }

    pub(crate) fn governed_dports(&self) -> BTreeSet<u16> {
        self.chains
            .iter()
            .flat_map(|chain| chain.rules.iter())
            .flat_map(|rule| rule.matches.iter())
            .filter_map(|m| match m {
                Match::TcpDport(ports) => Some(ports.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }
}

/// Declared policy. `ruleset` is the script applied in one `nft -f -` transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub ruleset: String,
    pub table: TableModel,
    pub preserve: Vec<Preserve>,
}

impl Policy {
    /// Fail closed when any declared management path would not be accepted.
    pub fn check_lockout(&self) -> Result<(), HostFirewallError> {
        let mut blocked = Vec::new();
        for probe in &self.preserve {
            if !management_accepted(&self.table, probe) {
                blocked.push(probe.name.clone());
            }
        }
        if blocked.is_empty() {
            Ok(())
        } else {
            Err(HostFirewallError::SelfLockout {
                access: blocked.join(", "),
            })
        }
    }
}

/// Load a policy document, or the `policy` key of a Helm values file.
pub fn load_policy(yaml: &str) -> Result<Policy, HostFirewallError> {
    let doc: Value = serde_yaml_ng::from_str(yaml)
        .map_err(|e| HostFirewallError::Policy(format!("invalid policy YAML: {e}")))?;
    let body = if doc.get("ruleset").is_some() {
        doc
    } else {
        doc.get("policy")
            .cloned()
            .ok_or_else(|| HostFirewallError::Policy("missing policy.ruleset".into()))?
    };
    let file: PolicyFile = serde_yaml_ng::from_value(body)
        .map_err(|e| HostFirewallError::Policy(format!("invalid policy document: {e}")))?;
    if file.ruleset.trim().is_empty() {
        return Err(HostFirewallError::Policy(
            "policy.ruleset must be the declared nftables table".into(),
        ));
    }
    if file.preserve.is_empty() {
        return Err(HostFirewallError::Policy(
            "policy.preserve must name the management access that has to stay reachable".into(),
        ));
    }
    for probe in &file.preserve {
        if probe.name.trim().is_empty() {
            return Err(HostFirewallError::Policy(
                "each preserve entry needs a name".into(),
            ));
        }
        if probe.proto != "tcp" {
            return Err(HostFirewallError::Policy(format!(
                "preserve `{}` must use proto tcp",
                probe.name
            )));
        }
        if probe.dport == 0 {
            return Err(HostFirewallError::Policy(format!(
                "preserve `{}` needs a destination port",
                probe.name
            )));
        }
    }
    let table = parse_ruleset(&file.ruleset)?;
    Ok(Policy {
        ruleset: file.ruleset,
        table,
        preserve: file.preserve,
    })
}

#[derive(Deserialize)]
struct PolicyFile {
    ruleset: String,
    preserve: Vec<Preserve>,
}

pub(crate) fn parse_ruleset(text: &str) -> Result<TableModel, HostFirewallError> {
    let cleaned = strip_comments(text);
    let (header, body) = split_block(&cleaned)?;
    let mut header_tokens = tokenize(header)?;
    if header_tokens.first().map(String::as_str) != Some("table") {
        return Err(HostFirewallError::Policy(
            "ruleset must open with one table block".into(),
        ));
    }
    if header_tokens.len() != 3 {
        return Err(HostFirewallError::Policy(
            "table header must be `table <family> <name>`".into(),
        ));
    }
    let family = header_tokens.remove(1);
    let name = header_tokens.remove(1);
    validate_ident("table family", &family)?;
    validate_ident("table name", &name)?;
    let mut table = TableModel::bare(family, name);
    let mut cursor = body.trim();
    while !cursor.is_empty() {
        if !cursor.starts_with("chain") {
            return Err(HostFirewallError::Policy(format!(
                "unexpected table content `{cursor}`"
            )));
        }
        let open = cursor
            .find('{')
            .ok_or_else(|| HostFirewallError::Policy("chain is missing `{`".into()))?;
        let header = cursor[..open].trim();
        let after = &cursor[open + 1..];
        let close = matching_brace(after)?;
        let chain_body = &after[..close];
        let tokens = tokenize(header)?;
        if tokens.len() != 2 || tokens[0] != "chain" {
            return Err(HostFirewallError::Policy(
                "chain header must be `chain <name>`".into(),
            ));
        }
        validate_ident("chain name", &tokens[1])?;
        table.chains.push(parse_chain(&tokens[1], chain_body)?);
        cursor = after[close + 1..].trim_start();
    }
    if table.chains.is_empty() {
        return Err(HostFirewallError::Policy(
            "declared table needs at least one chain".into(),
        ));
    }
    Ok(table)
}

fn parse_chain(name: &str, body: &str) -> Result<ChainModel, HostFirewallError> {
    let mut chain = ChainModel {
        name: name.to_string(),
        kind: String::new(),
        hook: String::new(),
        priority: 0,
        policy: String::new(),
        rules: Vec::new(),
    };
    for statement in split_statements(body) {
        let tokens = tokenize(&statement)?;
        if tokens.first().map(String::as_str) == Some("type") {
            if tokens.len() != 6 || tokens[2] != "hook" || tokens[4] != "priority" {
                return Err(HostFirewallError::Policy(format!(
                    "chain `{name}` type line must be `type <kind> hook <hook> priority <n>`"
                )));
            }
            chain.kind = tokens[1].clone();
            chain.hook = tokens[3].clone();
            chain.priority = tokens[5].parse().map_err(|_| {
                HostFirewallError::Policy(format!("chain `{name}` priority must be an integer"))
            })?;
            continue;
        }
        if tokens.first().map(String::as_str) == Some("policy") {
            if tokens.len() != 2 {
                return Err(HostFirewallError::Policy(format!(
                    "chain `{name}` policy must be `policy <verdict>`"
                )));
            }
            chain.policy = tokens[1].clone();
            continue;
        }
        chain.rules.push(parse_rule(&statement)?);
    }
    if chain.kind.is_empty() || chain.hook.is_empty() || chain.policy.is_empty() {
        return Err(HostFirewallError::Policy(format!(
            "chain `{name}` needs a type, hook, and policy"
        )));
    }
    Ok(chain)
}

fn parse_rule(statement: &str) -> Result<RuleModel, HostFirewallError> {
    let tokens = tokenize(statement)?;
    let verdict_token = tokens
        .last()
        .ok_or_else(|| HostFirewallError::Policy(format!("empty rule `{statement}`")))?;
    let verdict = match verdict_token.as_str() {
        "accept" => Verdict::Accept,
        "drop" => Verdict::Drop,
        "reject" => Verdict::Reject,
        "return" => Verdict::Return,
        other => {
            return Err(HostFirewallError::Policy(format!(
                "rule `{statement}` ends with unknown verdict `{other}`"
            )))
        }
    };
    let matches = parse_matches(&tokens[..tokens.len() - 1])?;
    Ok(RuleModel { matches, verdict })
}

fn parse_matches(tokens: &[String]) -> Result<Vec<Match>, HostFirewallError> {
    let mut matches = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "meta" if tokens.get(i + 1).map(String::as_str) == Some("l4proto") => {
                i += 3;
            }
            "iifname" | "iif" if tokens.get(i + 1).map(String::as_str) == Some("!=") => {
                let set = parse_name_set(tokens.get(i + 2).map(String::as_str).unwrap_or(""))?;
                matches.push(Match::IifnameNe(set));
                i += 3;
            }
            "iifname" | "iif" => {
                let name = unquote(tokens.get(i + 1).ok_or_else(|| {
                    HostFirewallError::Policy("iifname needs an interface".into())
                })?);
                matches.push(Match::IifnameEq(name));
                i += 2;
            }
            "ip" if tokens.get(i + 1).map(String::as_str) == Some("saddr") => {
                let addr = unquote(tokens.get(i + 2).ok_or_else(|| {
                    HostFirewallError::Policy("ip saddr needs an address".into())
                })?);
                matches.push(Match::IpSaddr(addr));
                i += 3;
            }
            "tcp" if tokens.get(i + 1).map(String::as_str) == Some("dport") => {
                let ports = parse_port_set(tokens.get(i + 2).ok_or_else(|| {
                    HostFirewallError::Policy("tcp dport needs a port or set".into())
                })?)?;
                matches.push(Match::TcpDport(ports));
                i += 3;
            }
            other => {
                return Err(HostFirewallError::Policy(format!(
                    "unsupported match starting at `{other}`"
                )))
            }
        }
    }
    Ok(matches)
}

fn management_accepted(table: &TableModel, probe: &Preserve) -> bool {
    let input: Vec<&ChainModel> = table
        .chains
        .iter()
        .filter(|chain| chain.hook == "input")
        .collect();
    if input.is_empty() {
        return true;
    }
    input
        .iter()
        .all(|chain| probe_verdict(chain, probe).allows())
}

fn probe_verdict(chain: &ChainModel, probe: &Preserve) -> Verdict {
    for rule in &chain.rules {
        if rule_matches(rule, probe) {
            return rule.verdict.clone();
        }
    }
    match chain.policy.as_str() {
        "accept" => Verdict::Accept,
        "drop" => Verdict::Drop,
        "reject" => Verdict::Reject,
        other => Verdict::Opaque(other.to_string()),
    }
}

fn rule_matches(rule: &RuleModel, probe: &Preserve) -> bool {
    rule.matches.iter().all(|m| match_probe(m, probe))
}

fn match_probe(m: &Match, probe: &Preserve) -> bool {
    match m {
        Match::IifnameEq(name) => probe.iifname.as_deref() == Some(name.as_str()),
        Match::IifnameNe(set) => probe
            .iifname
            .as_ref()
            .is_some_and(|name| !set.contains(name)),
        Match::IpSaddr(_) => false,
        Match::TcpDport(ports) => probe.proto == "tcp" && ports.contains(&probe.dport),
        Match::Opaque(_) => false,
    }
}

fn split_block(text: &str) -> Result<(&str, &str), HostFirewallError> {
    let open = text
        .find('{')
        .ok_or_else(|| HostFirewallError::Policy("block is missing `{`".into()))?;
    let after = &text[open + 1..];
    let close = matching_brace(after)?;
    Ok((text[..open].trim(), &after[..close]))
}

fn matching_brace(text: &str) -> Result<usize, HostFirewallError> {
    let mut depth = 1usize;
    let mut quote = false;
    for (idx, ch) in text.char_indices() {
        match ch {
            '"' => quote = !quote,
            '{' if !quote => depth += 1,
            '}' if !quote => {
                depth -= 1;
                if depth == 0 {
                    return Ok(idx);
                }
            }
            _ => {}
        }
    }
    Err(HostFirewallError::Policy(
        "unbalanced `{` in ruleset".into(),
    ))
}

fn split_statements(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut brace = 0i32;
    let mut quote = false;
    for ch in body.chars() {
        match ch {
            '"' => {
                quote = !quote;
                cur.push(ch);
            }
            '{' if !quote => {
                brace += 1;
                cur.push(ch);
            }
            '}' if !quote => {
                brace -= 1;
                cur.push(ch);
            }
            ';' | '\n' if !quote && brace == 0 => {
                push_statement(&mut out, &mut cur);
            }
            _ => cur.push(ch),
        }
    }
    push_statement(&mut out, &mut cur);
    out
}

fn push_statement(out: &mut Vec<String>, cur: &mut String) {
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    cur.clear();
}

fn tokenize(text: &str) -> Result<Vec<String>, HostFirewallError> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut brace = 0i32;
    let mut quote = false;
    for ch in text.chars() {
        match ch {
            '"' => {
                quote = !quote;
                cur.push(ch);
            }
            '{' if !quote => {
                brace += 1;
                cur.push(ch);
            }
            '}' if !quote => {
                brace -= 1;
                cur.push(ch);
            }
            ch if !quote && brace == 0 && ch.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            ch => cur.push(ch),
        }
    }
    if quote || brace != 0 {
        return Err(HostFirewallError::Policy(format!(
            "unbalanced token in `{text}`"
        )));
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    Ok(tokens)
}

fn parse_port_set(token: &str) -> Result<BTreeSet<u16>, HostFirewallError> {
    let mut ports = BTreeSet::new();
    for part in set_parts(token) {
        let port: u16 = part
            .parse()
            .map_err(|_| HostFirewallError::Policy(format!("invalid tcp dport `{part}`")))?;
        ports.insert(port);
    }
    if ports.is_empty() {
        return Err(HostFirewallError::Policy("tcp dport set is empty".into()));
    }
    Ok(ports)
}

fn parse_name_set(token: &str) -> Result<BTreeSet<String>, HostFirewallError> {
    let names: BTreeSet<String> = set_parts(token).map(|part| unquote(&part)).collect();
    if names.is_empty() {
        return Err(HostFirewallError::Policy("interface set is empty".into()));
    }
    Ok(names)
}

fn set_parts(token: &str) -> impl Iterator<Item = String> {
    let inner = token.trim();
    let inner = inner
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(inner);
    inner
        .split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .into_iter()
}

fn unquote(token: &str) -> String {
    token.trim().trim_matches('"').to_string()
}

fn validate_ident(what: &str, value: &str) -> Result<(), HostFirewallError> {
    let ok = value
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if ok {
        Ok(())
    } else {
        Err(HostFirewallError::Policy(format!(
            "{what} `{value}` is not an nftables identifier"
        )))
    }
}

fn strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut quote = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quote = !quote;
                out.push(ch);
            }
            '#' if !quote => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ch => out.push(ch),
        }
    }
    out
}
