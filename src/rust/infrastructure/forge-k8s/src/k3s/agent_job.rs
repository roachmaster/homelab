//! Render and apply a one-off writer Job and its companion brief.

use super::operator_process::{checked, named_flags};
use forge_clients::process::ProcessOps;

const TEMPLATE: &str = include_str!("agent-job.yaml");
const CLOSING_RULES: &str = include_str!("agent-job-closing-rules.md");
const IMAGE: &str = "localhost/forge-base:latest";
const IMAGE_DIGEST: &str =
    "localhost/forge-base@sha256:628773f2cb7ae66b767fd4a21f600998211c0cb53e200b2a79c35eeeff4edd49";

struct WriterJob<'a> {
    agent: &'a str,
    name: &'a str,
    results: &'a str,
    branch_checkout: bool,
}

impl<'a> WriterJob<'a> {
    fn new(
        agent: &'a str,
        name: &'a str,
        results: &'a str,
        checkout: &str,
    ) -> Result<Self, String> {
        if !matches!(agent, "agy" | "codex" | "grok" | "muse") {
            return Err("agent must be agy, codex, grok or muse".into());
        }
        if name.len() > 63
            || !name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            || name.ends_with('-')
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err("job name must be a DNS label of at most 63 characters".into());
        }
        if !results.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !results
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err("results must be a plain filename".into());
        }
        let branch_checkout = match (agent, checkout) {
            ("codex", "main") => return Err("codex requires --ref branch".into()),
            ("agy", "branch") => return Err("agy requires --ref main".into()),
            (_, "main") => false,
            (_, "branch") => true,
            _ => return Err("--ref must be main or branch".into()),
        };
        Ok(Self {
            agent,
            name,
            results,
            branch_checkout,
        })
    }

    fn manifest(&self) -> String {
        let agent = self.agent;
        let checkout = if self.branch_checkout {
            format!(
                "git checkout feature/{agent} || exit 12\n              git merge --ff-only origin/main || exit 15"
            )
        } else {
            "git checkout --detach origin/main || exit 12".into()
        };
        let argv = match agent {
            "codex" => r#"exec --json --dangerously-bypass-approvals-and-sandbox "$BRIEF""#.into(),
            "grok" => {
                r#"-p "$BRIEF" --always-approve --no-plan --add-dir /workspace/homelab"#.into()
            }
            _ => format!(
                r#"--print "$BRIEF" --dangerously-skip-permissions --mode accept-edits --add-dir /workspace/homelab --log-file /tmp/{agent}-session-$i.log"#
            ),
        };
        TEMPLATE
            .replace("{job}", self.name)
            .replace("{agent}", agent)
            .replace("{results}", self.results)
            .replace("{cargo_home}", "/workspace/coverage/cargo")
            .replace("{checkout}", &checkout)
            .replace("{argv}", &argv)
    }

    fn documents(&self, brief: &str) -> Result<(String, String), String> {
        let brief = if brief.ends_with(CLOSING_RULES) {
            brief.to_owned()
        } else {
            format!("{brief}{CLOSING_RULES}")
        };
        let config_map = serde_yaml_ng::to_string(&serde_json::json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {"name": format!("{}-brief", self.name), "namespace": "cicd"},
            "data": {"brief.md": brief},
        }))
        .map_err(|err| err.to_string())?;
        Ok((config_map, self.manifest()))
    }
}

/// Execute `agent-job launch` using the operator's local K3s credentials.
/// `--dry-run` renders both documents without calling the cluster.
pub fn run(args: &[String], process: &dyn ProcessOps) -> Result<String, String> {
    let Some((action, args)) = args.split_first() else {
        return Err("expected agent-job launch".into());
    };
    if action != "launch" {
        return Err("expected agent-job launch".into());
    }
    let (dry_run, args) = match args.split_last() {
        Some((last, rest)) if last == "--dry-run" => (true, rest),
        _ => (false, args),
    };
    let flags = named_flags(args, &["--agent", "--job", "--brief", "--results", "--ref"])?;
    let required = |flag| {
        flags
            .get(flag)
            .copied()
            .ok_or_else(|| format!("missing {flag}"))
    };
    let agent = required("--agent")?;
    let checkout =
        flags
            .get("--ref")
            .copied()
            .unwrap_or(if agent == "codex" { "branch" } else { "main" });
    let job = WriterJob::new(agent, required("--job")?, required("--results")?, checkout)?;
    let brief = std::fs::read_to_string(required("--brief")?).map_err(|err| err.to_string())?;
    let (config_map, manifest) = job.documents(&brief)?;
    if dry_run {
        return Ok(format!("{config_map}---\n{manifest}"));
    }
    checked(process.call("k3s").args([
        "ctr",
        "-n",
        "k8s.io",
        "images",
        "tag",
        "--force",
        IMAGE_DIGEST,
        IMAGE,
    ]))?;
    checked(process.call("k3s").args([
        "kubectl",
        "-n",
        "cicd",
        "delete",
        "job",
        job.name,
        "--ignore-not-found",
    ]))?;
    for document in [config_map, manifest] {
        checked(
            process
                .call("k3s")
                .args(["kubectl", "apply", "-f", "-"])
                .stdin_bytes(document.into_bytes()),
        )?;
    }
    let selector = format!("app.kubernetes.io/name={}", job.name);
    let pods = checked(
        process
            .call("k3s")
            .args(["kubectl", "-n", "cicd", "get", "pods", "-l", &selector]),
    )?;
    Ok(String::from_utf8_lossy(&pods.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_job_renders_valid_yaml_and_appends_rules() {
        let job = WriterJob::new("codex", "forge-codex-sample", "RESULTS.md", "branch").unwrap();
        let (brief, manifest) = job.documents("Sample brief.\n").unwrap();
        let document: serde_yaml_ng::Value = serde_yaml_ng::from_str(&manifest).unwrap();
        let container = &document["spec"]["template"]["spec"]["containers"][0];
        assert_eq!(container["image"].as_str(), Some(IMAGE));
        assert_eq!(
            container["env"][1]["value"].as_str(),
            Some("/workspace/coverage/cargo")
        );
        let script = container["args"][0].as_str().unwrap();
        assert!(script.contains("rm -f ./*_RESULTS.md\ngit checkout feature/codex"));
        assert!(script.contains(concat!(
            "git merge --ff-only origin/main || exit 15\n",
            "rm -f /workspace/homelab/RESULTS.md\n",
            "BASE_SHA=$(git rev-parse HEAD) || exit 16\n",
            "echo \"$BASE_SHA\" >> $STATUS"
        )));
        assert!(script.contains("exec --json"));
        assert!(script.contains(concat!(
            r#"if grep -qE "^Verdict:" /workspace/homelab/RESULTS.md 2>/dev/null "#,
            r#"&& [ "$(git rev-parse HEAD)" != "$BASE_SHA" ]; then echo MARKER_DONE >> $STATUS; break; fi"#
        )));
        let brief: serde_yaml_ng::Value = serde_yaml_ng::from_str(&brief).unwrap();
        assert_eq!(
            brief["data"]["brief.md"].as_str().unwrap(),
            format!("Sample brief.\n{CLOSING_RULES}")
        );
        let agy = WriterJob::new("agy", "forge-agy-sample", "RESULTS.md", "main").unwrap();
        assert!(agy.manifest().contains(concat!(
            "rm -f ./*_RESULTS.md\n",
            "              git checkout --detach origin/main || exit 12\n",
            "              rm -f /workspace/homelab/RESULTS.md"
        )));
    }

    #[test]
    fn rejects_unsafe_job_inputs_before_rendering() {
        assert!(WriterJob::new("codex", "job", "RESULTS.md", "main").is_err());
        assert!(WriterJob::new("agy", "job", "../RESULTS.md", "main").is_err());
        assert!(WriterJob::new("agy", "job;false", "RESULTS.md", "main").is_err());
    }
}
