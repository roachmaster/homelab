//! Timed, policy-enforced design-store loading, code generation, and single-round repair.

use crate::design_forge::assemble::{
    approx_tokens, build_lean_repair_packet, build_packet, cargo_toml_content,
    find_invented_modules, find_loop_line, split_needs, strip_fences, truncate_chars, ANSWER,
    SYSTEM_PROMPT,
};
use crate::design_forge::assembly::DesignForgeConfig;
use crate::design_forge::model::{
    Card, ChatMessage, CrateSpec, DesignForgeError, DesignStore, GenerationItemReport,
    GenerationReport, HallucinationKind, LlmLogRecord, RepairReport, RulesDoc,
};
use crate::design_forge::ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse,
};
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Orchestration service over injected filesystem and LLM `IoClient` ports.
#[derive(Clone, Debug)]
pub struct DesignForgeService<F, L> {
    config: DesignForgeConfig,
    fs: F,
    llm: L,
}

impl<F, L> DesignForgeService<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError>,
{
    pub fn new(config: DesignForgeConfig, fs: F, llm: L) -> Self {
        Self { config, fs, llm }
    }

    pub fn config(&self) -> &DesignForgeConfig {
        &self.config
    }

    /// Load cards, glossary, rules, and optional `crate.json` from `design_dir`.
    pub fn load_store(&self, design_dir: &Path) -> Result<DesignStore, DesignForgeError> {
        let entries = match self
            .fs
            .execute(FsRequest::ListDir(design_dir.to_path_buf()))
            .map_err(|e| DesignForgeError::Io(e.to_string()))?
        {
            FsResponse::Entries(list) => list,
            _ => return Err(DesignForgeError::Io("unexpected ListDir response".into())),
        };

        let mut store = DesignStore::default();
        for name in entries {
            if !name.ends_with(".json") {
                continue;
            }
            let path = design_dir.join(&name);
            let raw = self.read_text(&path)?;
            if name == "glossary.json" {
                let map: BTreeMap<String, String> = serde_json::from_str(&raw)
                    .map_err(|e| DesignForgeError::Parse(format!("{name}: {e}")))?;
                store.glossary = map;
            } else if name == "rules.json" {
                let doc: RulesDoc = serde_json::from_str(&raw)
                    .map_err(|e| DesignForgeError::Parse(format!("{name}: {e}")))?;
                store.rules = doc.rules;
            } else if name == "crate.json" {
                let spec: CrateSpec = serde_json::from_str(&raw)
                    .map_err(|e| DesignForgeError::Parse(format!("{name}: {e}")))?;
                store.crate_spec = Some(spec);
            } else {
                let card: Card = serde_json::from_str(&raw)
                    .map_err(|e| DesignForgeError::Parse(format!("{name}: {e}")))?;
                store.cards.insert(card.id.clone(), card);
            }
        }
        Ok(store)
    }

    /// Assemble one context packet for `target_id`.
    pub fn assemble(&self, design_dir: &Path, target_id: &str) -> Result<String, DesignForgeError> {
        let store = self.load_store(design_dir)?;
        build_packet(target_id, &store)
    }

    /// Generate target Rust files in dependency order into `out_dir`.
    pub fn generate(
        &self,
        design_dir: &Path,
        out_dir: &Path,
        targets: &[String],
    ) -> Result<GenerationReport, DesignForgeError> {
        let store = self.load_store(design_dir)?;
        let known_modules: BTreeSet<String> = store
            .cards
            .values()
            .filter(|c| !c.file.contains('('))
            .filter_map(|c| {
                Path::new(&c.file)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(String::from)
            })
            .collect();

        self.create_dir_all(&out_dir.join("src"))?;
        self.create_dir_all(&out_dir.join("packets"))?;
        self.write_text(
            &out_dir.join("Cargo.toml"),
            cargo_toml_content(store.crate_spec.as_ref()),
        )?;

        let mut items = Vec::new();
        for target in targets {
            let card = store
                .cards
                .get(target)
                .ok_or_else(|| DesignForgeError::MissingCard(target.clone()))?;
            let packet = build_packet(target, &store)?;
            let approx_packet_tokens = approx_tokens(&packet);
            self.write_text(
                &out_dir.join("packets").join(format!("{target}.txt")),
                packet.clone(),
            )?;

            let mut messages = vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: SYSTEM_PROMPT.to_string(),
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: packet.clone(),
                },
            ];

            let first = match self.call_model_with_policy(
                out_dir,
                &messages,
                &format!("gen:{target}"),
                Some(&known_modules),
                self.config.max_tokens,
            ) {
                Ok(text) => text,
                Err(err) if err.retryable_kind().is_some() => {
                    let (kind, _) = err.retryable_kind().unwrap();
                    let blocked = format!("blocked: {kind}: {err}\n");
                    self.write_text(&out_dir.join(format!("NEED-{target}.txt")), blocked.clone())?;
                    items.push(GenerationItemReport {
                        target: target.clone(),
                        file: card.file.clone(),
                        wrote: false,
                        blocked_reason: Some(format!("{kind}: {err}")),
                        lines: 0,
                        approx_packet_tokens,
                        over_unit_cap: false,
                        note: String::new(),
                    });
                    continue;
                }
                Err(err) => return Err(err),
            };

            let (mut needs, mut code) = split_needs(&first);
            let mut note = String::new();
            if !needs.is_empty() && code.is_empty() {
                messages.push(ChatMessage {
                    role: "user".to_string(),
                    content: format!("{packet}{ANSWER}"),
                });
                let second = match self.call_model_with_policy(
                    out_dir,
                    &messages,
                    &format!("gen:{target}:need"),
                    Some(&known_modules),
                    self.config.max_tokens,
                ) {
                    Ok(text) => text,
                    Err(err) if err.retryable_kind().is_some() => {
                        let (kind, _) = err.retryable_kind().unwrap();
                        let blocked = format!("blocked: {kind}: {err}\n");
                        self.write_text(
                            &out_dir.join(format!("NEED-{target}.txt")),
                            blocked.clone(),
                        )?;
                        items.push(GenerationItemReport {
                            target: target.clone(),
                            file: card.file.clone(),
                            wrote: false,
                            blocked_reason: Some(format!("{kind}: {err}")),
                            lines: 0,
                            approx_packet_tokens,
                            over_unit_cap: false,
                            note: String::new(),
                        });
                        continue;
                    }
                    Err(err) => return Err(err),
                };
                let (needs2, code2) = split_needs(&second);
                note = format!(
                    "round1 NEED x{}, answered from store; round2 NEED x{}",
                    needs.len(),
                    needs2.len()
                );
                needs = needs2;
                code = code2;
            } else if !needs.is_empty() {
                note = format!("hedged: NEED x{} but generated anyway", needs.len());
            }

            if code.is_empty() {
                self.write_text(
                    &out_dir.join(format!("NEED-{target}.txt")),
                    needs.join("\n"),
                )?;
                items.push(GenerationItemReport {
                    target: target.clone(),
                    file: card.file.clone(),
                    wrote: false,
                    blocked_reason: Some(format!("still_blocked: {note}")),
                    lines: 0,
                    approx_packet_tokens,
                    over_unit_cap: false,
                    note,
                });
                continue;
            }

            let line_count = code.lines().count();
            self.write_text(&out_dir.join("src").join(&card.file), format!("{code}\n"))?;
            items.push(GenerationItemReport {
                target: target.clone(),
                file: card.file.clone(),
                wrote: true,
                blocked_reason: None,
                lines: line_count,
                approx_packet_tokens,
                over_unit_cap: line_count > 110,
                note,
            });
        }

        Ok(GenerationReport { items })
    }

    /// Execute one compiler-error repair round for `target`.
    pub fn repair(
        &self,
        design_dir: &Path,
        out_dir: &Path,
        target: &str,
        errors_path: &Path,
    ) -> Result<RepairReport, DesignForgeError> {
        let store = self.load_store(design_dir)?;
        let card = store
            .cards
            .get(target)
            .ok_or_else(|| DesignForgeError::MissingCard(target.to_string()))?;
        let packet = build_lean_repair_packet(target, &store)?;
        let file_path = out_dir.join("src").join(&card.file);
        let current = self.read_text(&file_path)?;
        let errors = self.read_text(errors_path)?;

        let max_tokens = self
            .config
            .max_tokens
            .max(2800)
            .max(2 * approx_tokens(&current));

        let user = format!(
            "{packet}\n# Your current file for this target (it has compiler errors)\n```rust\n{current}```\n# Compiler errors for this file\n{errors}\nOutput ONLY the complete corrected file for the target."
        );
        let known_modules: BTreeSet<String> = store
            .cards
            .values()
            .filter_map(|c| {
                Path::new(&c.file)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(String::from)
            })
            .collect();
        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: SYSTEM_PROMPT.to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: user,
            },
        ];

        let raw = self.call_model_with_policy(
            out_dir,
            &messages,
            &format!("repair:{target}"),
            Some(&known_modules),
            max_tokens,
        )?;
        let code = strip_fences(&raw);
        let lines = code.lines().count();
        self.write_text(&file_path, format!("{code}\n"))?;
        Ok(RepairReport {
            target: target.to_string(),
            file: card.file.clone(),
            lines,
        })
    }

    /// Timed call with memory-clear-and-single-retry policy.
    pub fn call_model_with_policy(
        &self,
        out_dir: &Path,
        messages: &[ChatMessage],
        label: &str,
        known_modules: Option<&BTreeSet<String>>,
        max_tokens: usize,
    ) -> Result<String, DesignForgeError> {
        match self.timed_call(out_dir, messages, label, known_modules, max_tokens) {
            Ok(text) => Ok(text),
            Err(err) if err.retryable_kind().is_some() => {
                let _ = self.clear_memory(out_dir, label)?;
                self.timed_call(
                    out_dir,
                    messages,
                    &format!("{label}:retry"),
                    known_modules,
                    max_tokens,
                )
            }
            Err(err) => Err(err),
        }
    }

    /// Best-effort KV-cache slot erase logged to `out/llm-log.jsonl`.
    pub fn clear_memory(&self, out_dir: &Path, label: &str) -> Result<bool, DesignForgeError> {
        let (http_status, body) = match self.llm.execute(LlmRequest::EraseSlot {
            slots_url: self.config.slots_url.clone(),
            timeout_secs: self.config.erase_timeout_secs,
        }) {
            Ok(LlmResponse::SlotErased { http_status, body }) => (http_status, body),
            Ok(_) => (None, "unexpected EraseSlot response".to_string()),
            Err(e) => (None, truncate_chars(&e.to_string(), 200)),
        };
        let ok = http_status == Some(200);
        self.append_log(
            out_dir,
            &LlmLogRecord {
                ts: utc_timestamp(),
                label: label.to_string(),
                outcome: "memory_cleared".to_string(),
                elapsed_s: None,
                prompt_tokens: None,
                resp_chars: None,
                finish_reason: None,
                detail: None,
                slot_erase_ok: Some(ok),
                http_status,
                body: Some(body),
            },
        )?;
        Ok(ok)
    }

    /// One timed LLM completion request with mechanical hallucination tripwires.
    pub fn timed_call(
        &self,
        out_dir: &Path,
        messages: &[ChatMessage],
        label: &str,
        known_modules: Option<&BTreeSet<String>>,
        max_tokens: usize,
    ) -> Result<String, DesignForgeError> {
        let prompt = messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let prompt_tokens = approx_tokens(&prompt);

        let reply = self.llm.execute(LlmRequest::ChatCompletion {
            url: self.config.api_url.clone(),
            model: self.config.model.clone(),
            messages: messages.to_vec(),
            temperature: 0.2,
            max_tokens,
            timeout_secs: self.config.abort_secs,
        });

        let (content, finish_reason, elapsed_secs) = match reply {
            Ok(LlmResponse::Completion {
                content,
                finish_reason,
                elapsed_secs,
            }) => (content, finish_reason, elapsed_secs),
            Ok(_) => {
                return Err(DesignForgeError::Transport(
                    "unexpected ChatCompletion response".into(),
                ));
            }
            Err(LlmError::Timeout { elapsed_secs }) => {
                self.append_log(
                    out_dir,
                    &LlmLogRecord {
                        ts: utc_timestamp(),
                        label: label.to_string(),
                        outcome: "timeout".to_string(),
                        elapsed_s: Some(round_tenth(elapsed_secs)),
                        prompt_tokens: Some(prompt_tokens),
                        resp_chars: None,
                        finish_reason: None,
                        detail: None,
                        slot_erase_ok: None,
                        http_status: None,
                        body: None,
                    },
                )?;
                return Err(DesignForgeError::Timeout { elapsed_secs });
            }
            Err(LlmError::Transport(msg)) | Err(LlmError::Protocol(msg)) => {
                return Err(DesignForgeError::Transport(msg));
            }
        };

        let mut record = LlmLogRecord {
            ts: utc_timestamp(),
            label: label.to_string(),
            outcome: if elapsed_secs > self.config.warn_secs as f64 {
                "slow".to_string()
            } else {
                "ok".to_string()
            },
            elapsed_s: Some(round_tenth(elapsed_secs)),
            prompt_tokens: Some(prompt_tokens),
            resp_chars: Some(content.chars().count()),
            finish_reason: finish_reason.clone(),
            detail: None,
            slot_erase_ok: None,
            http_status: None,
            body: None,
        };

        if let Some(loop_line) = find_loop_line(&content) {
            let short = truncate_chars(&loop_line, 80);
            record.outcome = "loop".to_string();
            record.detail = Some(short.clone());
            self.append_log(out_dir, &record)?;
            return Err(DesignForgeError::Hallucination {
                kind: HallucinationKind::Loop,
                detail: format!("line repeated 6+ times: {short}"),
                elapsed_secs,
            });
        }

        if finish_reason.as_deref() == Some("length") {
            record.outcome = "truncated".to_string();
            self.append_log(out_dir, &record)?;
            return Err(DesignForgeError::Hallucination {
                kind: HallucinationKind::Truncated,
                detail: "hit the token cap".to_string(),
                elapsed_secs,
            });
        }

        if let Some(known) = known_modules {
            let invented = find_invented_modules(&content, known);
            if !invented.is_empty() {
                let joined = invented.join(",");
                record.outcome = "invented".to_string();
                record.detail = Some(joined);
                self.append_log(out_dir, &record)?;
                return Err(DesignForgeError::Hallucination {
                    kind: HallucinationKind::Invented,
                    detail: format!("crate modules with no card: {invented:?}"),
                    elapsed_secs,
                });
            }
        }

        self.append_log(out_dir, &record)?;
        Ok(content)
    }

    fn read_text(&self, path: &Path) -> Result<String, DesignForgeError> {
        match self
            .fs
            .execute(FsRequest::ReadText(path.to_path_buf()))
            .map_err(|e| DesignForgeError::Io(e.to_string()))?
        {
            FsResponse::Text(text) => Ok(text),
            _ => Err(DesignForgeError::Io("unexpected ReadText response".into())),
        }
    }

    fn write_text(&self, path: &Path, content: String) -> Result<(), DesignForgeError> {
        self.fs
            .execute(FsRequest::WriteText {
                path: path.to_path_buf(),
                content,
            })
            .map(|_| ())
            .map_err(|e| DesignForgeError::Io(e.to_string()))
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), DesignForgeError> {
        self.fs
            .execute(FsRequest::CreateDirAll(path.to_path_buf()))
            .map(|_| ())
            .map_err(|e| DesignForgeError::Io(e.to_string()))
    }

    fn append_log(&self, out_dir: &Path, record: &LlmLogRecord) -> Result<(), DesignForgeError> {
        let mut line =
            serde_json::to_string(record).map_err(|e| DesignForgeError::Parse(e.to_string()))?;
        line.push('\n');
        self.fs
            .execute(FsRequest::AppendText {
                path: out_dir.join("llm-log.jsonl"),
                content: line,
            })
            .map(|_| ())
            .map_err(|e| DesignForgeError::Io(e.to_string()))
    }
}

fn round_tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}
