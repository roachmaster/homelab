#!/usr/bin/env bash
# Provision per-agent GitHub writer Secrets (`forge-<agent>-git-writer`) in K3s
# from four DISTINCT operator-supplied `.netrc` credential files.
#
# Fails closed if any agent credential file is missing, unreadable, world/group
# accessible, malformed, uses a placeholder token, or shares either raw file
# bytes or the extracted github.com password/token with any other agent.
#
# Never prints credential contents or tokens to stdout/stderr.
set -euo pipefail
umask 077

die() { printf 'provision-git-writer-secrets: %s\n' "$*" >&2; exit 1; }

AGENTS=(codex grok agy muse)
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

# Extract the normalized `password` token for `machine github.com` from a .netrc
# file (supporting both single-line and multi-line entries and `#` comments).
extract_github_password() {
    local file="$1"
    awk '
        {
            sub(/#.*/, "")
            for (i = 1; i <= NF; i++) {
                tokens[++n] = $i
            }
        }
        END {
            in_github = 0
            login = ""
            password = ""
            for (i = 1; i <= n; i++) {
                t = tokens[i]
                if (t == "machine") {
                    i++
                    in_github = (i <= n && tokens[i] == "github.com")
                } else if (t == "default") {
                    in_github = 0
                } else if (in_github && t == "login") {
                    i++
                    if (i <= n) login = tokens[i]
                } else if (in_github && t == "password") {
                    i++
                    if (i <= n) password = tokens[i]
                }
            }
            if (login == "" || password == "") {
                exit 2
            }
            printf "%s", password
        }
    ' "$file"
}

declare -A raw_hashes=()
declare -A token_hashes=()
declare -A file_paths=()

for agent in "${AGENTS[@]}"; do
    file="$source_dir/$agent.netrc"
    [[ ! -L "$file" && -f "$file" ]] || die "missing operator-supplied credential file for agent '$agent': $file"
    [[ -r "$file" && -s "$file" ]] || die "empty or unreadable credential file for agent '$agent': $file"
    perms=$(stat -c %a "$file")
    (( (8#$perms & 077) == 0 )) || die "unsafe permissions ($perms) on $file; require 0600 or 0400"

    if ! pw=$(extract_github_password "$file"); then
        die "credential file for agent '$agent' must declare 'machine github.com' with non-empty login and password: $file"
    fi
    case "$pw" in
        ""|CHANGE_ME*|REPLACE_ME*|TODO*|"<"*">"|example*|dummy)
            die "credential file for agent '$agent' contains a placeholder password; operator must supply a real scoped credential"
            ;;
    esac

    raw_hash=$(sha256sum -- "$file" | awk '{print $1}')
    token_hash=$(printf '%s' "$pw" | sha256sum | awk '{print $1}')
    unset pw

    for prev in "${!raw_hashes[@]}"; do
        if [[ "${raw_hashes[$prev]}" == "$raw_hash" ]]; then
            die "duplicate git-writer credential file: '$agent' and '$prev' have identical file contents"
        fi
        if [[ "${token_hashes[$prev]}" == "$token_hash" ]]; then
            die "duplicate git-writer GitHub token: '$agent' and '$prev' share the same password/token (each agent requires a distinct GitHub identity scoped to refs/heads/feature/<agent>)"
        fi
    done

    raw_hashes[$agent]="$raw_hash"
    token_hashes[$agent]="$token_hash"
    file_paths[$agent]="$file"
done

if [[ "$dry_run" == 1 ]]; then
    for agent in "${AGENTS[@]}"; do
        printf 'OK dry-run: Secret/forge-%s-git-writer (namespace=%s, source=%s, distinct=true)\n' \
            "$agent" "$namespace" "${file_paths[$agent]}"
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

for agent in "${AGENTS[@]}"; do
    secret_name="forge-${agent}-git-writer"
    file="${file_paths[$agent]}"
    "${KUBECTL[@]}" create secret generic "$secret_name" \
        --namespace "$namespace" \
        --from-file="netrc=$file" \
        --dry-run=client -o yaml | "${KUBECTL[@]}" apply -f - >/dev/null
    printf 'Provisioned Secret/%s in namespace %s from distinct operator credential.\n' \
        "$secret_name" "$namespace"
done
