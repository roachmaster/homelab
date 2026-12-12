#!/usr/bin/env bash
# Provision per-agent GitHub writer Secrets (`forge-<agent>-git-writer`) in K3s
# from four DISTINCT operator-supplied SSH ed25519 deploy keypairs.
#
# Expected source layout under `$FORGE_GIT_WRITERS_DIR` (default
# `/etc/homelab-forge/git-writers`):
#   <source-dir>/<agent>/id_ed25519      (mode 0600 or 0400, unencrypted ed25519)
#   <source-dir>/<agent>/id_ed25519.pub  (matching ssh-ed25519 public key)
#
# Emits Secret `forge-<agent>-git-writer` with the exact key set:
#   - `id_ed25519`  (operator private key file)
#   - `known_hosts` (pinned GitHub ed25519 host key constant)
#   - `config`      (pinned OpenSSH client configuration for github.com)
#
# Fails closed if any key file is missing, unreadable, symlinked, has unsafe
# private-key permissions (group/world accessible), cannot be parsed as a
# matching unencrypted ed25519 keypair, or shares a key/fingerprint with any
# other agent.
#
# Never prints private or public key material to stdout/stderr.
set -euo pipefail
umask 077

die() { printf 'provision-git-writer-secrets: %s\n' "$*" >&2; exit 1; }

AGENTS=(codex grok agy muse)
GITHUB_KNOWN_HOSTS='github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl'
SSH_CONFIG='Host github.com
  User git
  IdentityFile /home/forge/.ssh/id_ed25519
  IdentitiesOnly yes
  StrictHostKeyChecking yes
  UserKnownHostsFile /home/forge/.ssh/known_hosts'

source_dir="${FORGE_GIT_WRITERS_DIR:-/etc/homelab-forge/git-writers}"
namespace="cicd"
dry_run=0
kubectl_bin=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --source-dir)
            [[ $# -ge 2 ]] || die "--source-dir requires a path"
            source_dir="$2"
            shift 2
            ;;
        --namespace)
            [[ $# -ge 2 ]] || die "--namespace requires a value"
            namespace="$2"
            shift 2
            ;;
        --kubectl)
            [[ $# -ge 2 ]] || die "--kubectl requires a command"
            kubectl_bin="$2"
            shift 2
            ;;
        --dry-run)
            dry_run=1
            shift
            ;;
        -h|--help)
            printf 'Usage: %s [--source-dir <dir>] [--namespace <ns>] [--kubectl <cmd>] [--dry-run]\n' "$0"
            exit 0
            ;;
        *)
            die "unknown argument: $1"
            ;;
    esac
done

[[ -n "$namespace" && "$namespace" =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?$ ]] || die "invalid namespace: $namespace"
[[ ! -L "$source_dir" && -d "$source_dir" ]] || die "missing operator credential source directory: $source_dir"
command -v ssh-keygen >/dev/null 2>&1 || die "ssh-keygen not found in PATH"

# Probe once up front whether ssh-keygen can resolve the calling UID in
# /etc/passwd. On hosts and CI environments with mapped UIDs, real ssh-keygen
# handles all parsing and fingerprinting. Only when running inside an
# unmapped-UID container (OpenSSH exits 255 with "No user exists for uid")
# do we fall back to strict OpenSSH-v1 + OpenSSL cryptographic verification.
ssh_keygen_mode="ssh-keygen"
sk_probe_err=$(ssh-keygen -l -f /dev/null 2>&1 || true)
if [[ "$sk_probe_err" == *"No user exists for uid"* ]]; then
    command -v python3 >/dev/null 2>&1 || die "ssh-keygen failed (unmapped uid) and python3 fallback unavailable"
    command -v openssl >/dev/null 2>&1 || die "ssh-keygen failed (unmapped uid) and openssl fallback unavailable"
    ssh_keygen_mode="openssl-fallback"
fi

# Verify that priv_key and pub_key form a valid, unencrypted, matching
# ssh-ed25519 keypair and echo ONLY the canonical SHA256 fingerprint.
# Exit codes: 2 = parse error, 3 = keypair mismatch, 4 = unsupported key type.
verify_ed25519_keypair() {
    local priv_key="$1"
    local pub_key="$2"

    if [[ "$ssh_keygen_mode" == "ssh-keygen" ]]; then
        local derived_pub pub_line derived_type derived_blob pub_type pub_blob pub_extra
        local priv_fp_out pub_fp_out priv_fp pub_fp pub_lines

        derived_pub=$(SSH_ASKPASS_REQUIRE=never ssh-keygen -y -P "" -f "$priv_key" </dev/null 2>/dev/null) || return 2
        [[ -n "$derived_pub" ]] || return 2
        [[ "$(printf '%s\n' "$derived_pub" | wc -l)" -eq 1 ]] || return 2

        read -r derived_type derived_blob _ <<< "$derived_pub"
        [[ "$derived_type" == "ssh-ed25519" && -n "$derived_blob" ]] || return 4

        pub_lines=$(awk 'NF > 0 { c++ } END { print c + 0 }' "$pub_key")
        [[ "$pub_lines" -eq 1 ]] || return 2
        pub_line=$(awk 'NF > 0 { print; exit }' "$pub_key")
        read -r pub_type pub_blob pub_extra <<< "$pub_line"
        [[ -n "$pub_type" && -n "$pub_blob" ]] || return 2

        pub_fp_out=$(ssh-keygen -l -E sha256 -f "$pub_key" 2>/dev/null) || return 2
        [[ "$(printf '%s\n' "$pub_fp_out" | wc -l)" -eq 1 ]] || return 2
        priv_fp_out=$(printf '%s\n' "$derived_pub" | ssh-keygen -l -E sha256 -f - 2>/dev/null) || return 2
        [[ "$(printf '%s\n' "$priv_fp_out" | wc -l)" -eq 1 ]] || return 2

        priv_fp=$(printf '%s\n' "$priv_fp_out" | awk '{print $2}')
        pub_fp=$(printf '%s\n' "$pub_fp_out" | awk '{print $2}')
        unset derived_pub pub_line

        if [[ "$pub_type" != "ssh-ed25519" || "$pub_blob" != "$derived_blob" || -z "$priv_fp" || "$priv_fp" != "$pub_fp" ]]; then
            unset derived_blob pub_blob
            return 3
        fi
        unset derived_blob pub_blob
        [[ "$priv_fp" == SHA256:* ]] || return 2
        printf '%s' "$priv_fp"
        return 0
    fi

    python3 - "$priv_key" "$pub_key" <<'PY'
import base64
import hashlib
import struct
import subprocess
import sys

def read_u32(buf, off):
    if off + 4 > len(buf):
        sys.exit(2)
    return struct.unpack(">I", buf[off:off + 4])[0], off + 4

def read_str(buf, off):
    n, off = read_u32(buf, off)
    if off + n > len(buf):
        sys.exit(2)
    return buf[off:off + n], off + n

def ssh_str(data):
    return struct.pack(">I", len(data)) + data

priv_path, pub_path = sys.argv[1], sys.argv[2]
try:
    priv_text = open(priv_path, "r", encoding="ascii").read()
    pub_text = open(pub_path, "r", encoding="ascii").read()
except Exception:
    sys.exit(2)

lines = [ln.strip() for ln in priv_text.splitlines() if ln.strip()]
if (
    len(lines) < 3
    or lines[0] != "-----BEGIN OPENSSH PRIVATE KEY-----"
    or lines[-1] != "-----END OPENSSH PRIVATE KEY-----"
):
    sys.exit(2)

try:
    raw = base64.b64decode("".join(lines[1:-1]), validate=True)
except Exception:
    sys.exit(2)

magic = b"openssh-key-v1\x00"
if not raw.startswith(magic):
    sys.exit(2)
off = len(magic)
cipher, off = read_str(raw, off)
kdf, off = read_str(raw, off)
kdfopts, off = read_str(raw, off)
nkeys, off = read_u32(raw, off)
if cipher != b"none" or kdf != b"none" or kdfopts != b"" or nkeys != 1:
    sys.exit(2)

pub_blob, off = read_str(raw, off)
priv_block, off = read_str(raw, off)
if off != len(raw):
    sys.exit(2)

# Parse outer public key blob
po = 0
pub_alg, po = read_str(pub_blob, po)
pub32, po = read_str(pub_blob, po)
if po != len(pub_blob):
    sys.exit(2)
if pub_alg != b"ssh-ed25519":
    sys.exit(4)
if len(pub32) != 32:
    sys.exit(2)

# Parse unencrypted private block
bo = 0
if len(priv_block) % 8 != 0:
    sys.exit(2)
c1, bo = read_u32(priv_block, bo)
c2, bo = read_u32(priv_block, bo)
if c1 != c2:
    sys.exit(2)
priv_alg, bo = read_str(priv_block, bo)
priv_pub32, bo = read_str(priv_block, bo)
sk64, bo = read_str(priv_block, bo)
_comment, bo = read_str(priv_block, bo)
pad = priv_block[bo:]
if pad != bytes(range(1, len(pad) + 1)):
    sys.exit(2)
if priv_alg != b"ssh-ed25519":
    sys.exit(4)
if len(priv_pub32) != 32 or len(sk64) != 64:
    sys.exit(2)
if priv_pub32 != pub32 or sk64[32:] != pub32:
    sys.exit(2)

# Cryptographically derive Ed25519 public key from 32-byte seed via OpenSSL
pkcs8_der = bytes.fromhex("302e020100300506032b657004220420") + sk64[:32]
proc = subprocess.run(
    ["openssl", "pkey", "-inform", "DER", "-pubout", "-outform", "DER"],
    input=pkcs8_der,
    stdout=subprocess.PIPE,
    stderr=subprocess.DEVNULL,
    check=False,
)
if proc.returncode != 0 or len(proc.stdout) != 44:
    sys.exit(2)
if proc.stdout[:12] != bytes.fromhex("302a300506032b6570032100"):
    sys.exit(2)
if proc.stdout[12:] != pub32:
    sys.exit(2)

# Parse .pub file and verify exact wire-blob match
pub_lines = [ln.strip() for ln in pub_text.splitlines() if ln.strip()]
if len(pub_lines) != 1:
    sys.exit(2)
parts = pub_lines[0].split()
if len(parts) < 2:
    sys.exit(2)
try:
    file_blob = base64.b64decode(parts[1], validate=True)
except Exception:
    sys.exit(2)
fo = 0
file_alg, fo = read_str(file_blob, fo)
file_pub, fo = read_str(file_blob, fo)
if fo != len(file_blob) or parts[0].encode("ascii") != file_alg:
    sys.exit(2)

expected_blob = ssh_str(b"ssh-ed25519") + ssh_str(pub32)
if parts[0] != "ssh-ed25519" or file_blob != expected_blob or file_pub != pub32:
    sys.exit(3)

fp = "SHA256:" + base64.b64encode(hashlib.sha256(expected_blob).digest()).rstrip(b"=").decode("ascii")
sys.stdout.write(fp)
PY
}

declare -A raw_hashes=()
declare -A fp_hashes=()
declare -A priv_paths=()

for agent in "${AGENTS[@]}"; do
    agent_dir="$source_dir/$agent"
    [[ ! -L "$agent_dir" && -d "$agent_dir" ]] || die "missing SSH key directory for agent '$agent': $agent_dir"

    priv_key="$agent_dir/id_ed25519"
    pub_key="$agent_dir/id_ed25519.pub"

    [[ ! -L "$priv_key" && -f "$priv_key" ]] || die "missing SSH private key for agent '$agent': $priv_key"
    [[ -r "$priv_key" && -s "$priv_key" ]] || die "empty or unreadable SSH private key for agent '$agent': $priv_key"
    perms=$(stat -c %a "$priv_key")
    (( (8#$perms & 077) == 0 )) || die "unsafe permissions ($perms) on $priv_key; require 0600 or 0400"

    [[ ! -L "$pub_key" && -f "$pub_key" ]] || die "missing SSH public key for agent '$agent': $pub_key"
    [[ -r "$pub_key" && -s "$pub_key" ]] || die "empty or unreadable SSH public key for agent '$agent': $pub_key"

    kp_rc=0
    fp=$(verify_ed25519_keypair "$priv_key" "$pub_key") || kp_rc=$?
    if [[ "$kp_rc" -eq 3 ]]; then
        die "SSH public key does not match private key for agent '$agent': $pub_key"
    elif [[ "$kp_rc" -eq 4 ]]; then
        die "SSH keypair for agent '$agent' must be ssh-ed25519: $priv_key"
    elif [[ "$kp_rc" -ne 0 || -z "$fp" ]]; then
        die "cannot parse SSH keypair for agent '$agent' (corrupt, malformed, or passphrase-protected): $priv_key"
    fi

    raw_hash=$(sha256sum -- "$priv_key" | awk '{print $1}')
    fp_hash=$(printf '%s' "$fp" | sha256sum | awk '{print $1}')
    unset fp

    for prev in "${!raw_hashes[@]}"; do
        if [[ "${raw_hashes[$prev]}" == "$raw_hash" ]]; then
            die "duplicate git-writer SSH private key file: '$agent' and '$prev' have identical file contents"
        fi
        if [[ "${fp_hashes[$prev]}" == "$fp_hash" ]]; then
            die "duplicate git-writer SSH key fingerprint: '$agent' and '$prev' share the same public-key fingerprint (each agent requires a distinct deploy key)"
        fi
    done

    raw_hashes[$agent]="$raw_hash"
    fp_hashes[$agent]="$fp_hash"
    priv_paths[$agent]="$priv_key"
done

if [[ "$dry_run" == 1 ]]; then
    for agent in "${AGENTS[@]}"; do
        printf 'OK dry-run: Secret/forge-%s-git-writer (namespace=%s, source=%s, keys=id_ed25519,known_hosts,config, distinct=true)\n' \
            "$agent" "$namespace" "${priv_paths[$agent]}"
    done
    exit 0
fi

if [[ -n "$kubectl_bin" ]]; then
    read -r -a KUBECTL <<< "$kubectl_bin"
elif command -v k3s >/dev/null 2>&1; then
    KUBECTL=(k3s kubectl)
elif command -v kubectl >/dev/null 2>&1; then
    KUBECTL=(kubectl)
else
    die "neither k3s nor kubectl found in PATH"
fi

stage_dir=$(mktemp -d)
trap 'rm -rf "$stage_dir"' EXIT
printf '%s\n' "$GITHUB_KNOWN_HOSTS" > "$stage_dir/known_hosts"
printf '%s\n' "$SSH_CONFIG" > "$stage_dir/config"
chmod 0444 "$stage_dir/known_hosts" "$stage_dir/config"

for agent in "${AGENTS[@]}"; do
    secret_name="forge-${agent}-git-writer"
    priv_key="${priv_paths[$agent]}"
    "${KUBECTL[@]}" create secret generic "$secret_name" \
        --namespace "$namespace" \
        --from-file="id_ed25519=$priv_key" \
        --from-file="known_hosts=$stage_dir/known_hosts" \
        --from-file="config=$stage_dir/config" \
        --dry-run=client -o yaml | "${KUBECTL[@]}" apply -f - >/dev/null
    printf 'Provisioned Secret/%s in namespace %s (keys=id_ed25519,known_hosts,config) from distinct operator SSH deploy key.\n' \
        "$secret_name" "$namespace"
done
