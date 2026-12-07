//! Fixed driver identity, paths, model list, and system prompt.

pub const DRIVER: &str = "forge-agent-driver";
pub const MODELS: [&str; 2] = ["gpt-oss-20b", "qwen2.5-coder-7b"];
pub const TOKEN_PATH: &str = "/etc/homelab-forge/web/llama.token";
pub const RESULTS_PATH: &str = "/mnt/data/forge-homelab/agent-driver/runs";
pub const LOCK_PATH: &str = "/run/forge-agent-benchmark.lock";
pub const SYSTEM: &str = "Output exactly one plain-text shell command on one line, with no explanation or Markdown. Use only wc -l, sort (optionally -u), head -n, grep (optionally -n or -F), or cut -d, -f2. You may pipe to uniq. Use only the supplied fixture filename and no path prefix.";
