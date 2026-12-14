#!/usr/bin/env bash
# Provision the runner from the operator-selected immutable native release.
set +x
set -euo pipefail
umask 077
die() { printf '%s\n' "$*" >&2; exit 1; }
[[ "$(hostname -s)" == mission-control && "$EUID" == 0 ]] || die 'Run on Mission Control with sudo.'
mode=${1:-install}
[[ $# -le 1 && ( $mode == install || $mode == --check ) ]] || die "Usage: $0 [install|--check]"

directory=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
selected=/opt/homelab-forge/event-current
release=$(realpath -e -- "$selected") || die 'Select a qualified native event release first.'
[[ "$(dirname -- "$release")" == /opt/homelab-forge/releases ]] || die 'Unexpected native release root.'
for dir in /opt/homelab-forge /opt/homelab-forge/releases "$release" "$release/bin"; do
    [[ ! -L $dir && -d $dir && $(stat -c %u "$dir") == 0 ]] || die "Untrusted release directory $dir"
    (( (8#$(stat -c %a "$dir") & 022) == 0 )) || die "Writable release directory $dir"
done
for binary in forge-runner forge-coding-worker forge-portal-release-actor \
              forge-external-delivery forge-report-progress forge-build-info forge-attempt-checks; do
    file="$release/bin/$binary"
    [[ ! -L $file && -f $file && -x $file && $(stat -c '%u:%g:%h' "$file") == 0:0:1 ]] ||
        die "Missing or unsafe native executable $binary"
    (( (8#$(stat -c %a "$file") & 06022) == 0 )) || die "Unsafe native executable permissions $binary"
    [[ $(od -An -tx1 -N4 "$file" | tr -d ' \n') == 7f454c46 ]] || die "Expected ELF executable $binary"
done
"$directory/../setup-postgres.sh" --check

# Existing installations have per-provider configuration, revision-bound
# overrides and reservations. The coordinated rollout owns their restart.
unit=forge-agent-runner.service
if systemctl is-active --quiet "$unit"; then
    pid=$(systemctl show -p MainPID --value "$unit")
    [[ "$(readlink -e "/proc/$pid/exe")" == "$release/bin/forge-runner" ]] ||
        die 'Running event services require the coordinated drained cohort upgrade.'
fi
if [[ $mode == --check ]]; then
    printf 'Qualified native runner files verified in %s\n' "$release"
    exit 0
fi
secrets=/etc/homelab-forge/agent-runner
install -d -m 0700 -o root -g root "$secrets"
ensure_disjoint_token() {
    local target="$1"
    shift
    local peers=("$@")
    if [[ ! -e "$target" ]]; then
        local temporary peer
        temporary=$(mktemp "$secrets/.token.XXXXXXXX")
        trap 'rm -f -- "$temporary"' RETURN
        openssl rand -hex 32 > "$temporary"
        for peer in "${peers[@]}"; do
            if [[ -n "$peer" && -s "$peer" ]] && cmp -s -- "$temporary" "$peer"; then
                openssl rand -hex 32 > "$temporary"
            fi
        done
        # Concurrent provisioners may only install the first token.
        ln -- "$temporary" "$target" || [[ -s "$target" ]]
        rm -f -- "$temporary"
        trap - RETURN
    fi
    [[ ! -L "$target" && -s "$target" ]] || die "Invalid credential $target."
    local peer
    for peer in "${peers[@]}"; do
        if [[ -n "$peer" && -s "$peer" ]] && cmp -s -- "$target" "$peer"; then
            die "Credential $target must be disjoint from $peer."
        fi
    done
}

# Order-2 uses a separate commit/tree launcher, supplied in the qualified release.
# The action-ID native verifier implements a different command contract.
provision_order2_verifier() {
    local launcher="$1" config_dir=/etc/homelab-forge/ci-order2
    local binary="$release/bin/forge-ci-service" file
    [[ $launcher =~ ^[a-zA-Z0-9_-]+$ ]] || die 'Set FORGE_ORDER2_LAUNCHER to a launcher basename in the qualified release bin directory.'
    launcher="$release/bin/$launcher"
    for file in "$binary" "$launcher"; do
        [[ ! -L $file && -f $file && -x $file && $(stat -c '%u:%g:%h' "$file") == 0:0:1 ]] ||
            die "Missing or unsafe Order-2 executable $file"
        (( (8#$(stat -c %a "$file") & 06022) == 0 )) || die "Unsafe executable permissions $file"
    done
    id jenkins >/dev/null || die 'The native CI service account jenkins is required.'

    local token="$secrets/ci-order2.token"
    ensure_disjoint_token "$token" "$secrets/token" "$secrets/branch-guardian.token" \
        "$secrets/release-publish.token" "$secrets/service-stager.token" "$secrets/coding-worker.token"
    local bearer
    bearer=$(<"$token")
    [[ $bearer =~ ^[0-9a-f]{64}$ ]] || die 'Invalid Order-2 bearer token.'

    install -d -m 0750 -o root -g jenkins "$config_dir"
    jq -n --arg launcher "$launcher" '{
        mode: "planning",
        bind_addr: "127.0.0.1:18092",
        state_dir: "/var/lib/forge-ci-order2",
        results_root: "/var/lib/forge-ci-order2/results",
        order2_command: $launcher,
        token_file: "/run/credentials/forge-ci-order2.service/token"
    }' | install -m 0640 -o root -g jenkins /dev/stdin "$config_dir/config.json"

    cat > /etc/systemd/system/forge-ci-order2.service <<EOF
[Unit]
Description=Forge host Order-2 verifier
[Service]
User=jenkins
Group=jenkins
Environment=FORGE_ROLE=ci
StateDirectory=forge-ci-order2
UMask=0077
LoadCredential=token:$token
ExecStart=$binary --config $config_dir/config.json
Restart=on-failure
[Install]
WantedBy=multi-user.target
EOF
    cat > /etc/systemd/system/forge-ci-order2-proxy.socket <<'EOF'
[Unit]
Description=Mission Control LAN/K3s socket for Forge Order-2 dispatch
Requires=forge-ci-order2.service
After=forge-ci-order2.service network-online.target
[Socket]
ListenStream=192.168.4.162:18092
Accept=no
Backlog=64
[Install]
WantedBy=sockets.target
EOF
    cat > /etc/systemd/system/forge-ci-order2-proxy.service <<'EOF'
[Unit]
Description=Forward K3s Order-2 dispatch to the loopback verifier
Requires=forge-ci-order2.service forge-ci-order2-proxy.socket
After=forge-ci-order2.service forge-ci-order2-proxy.socket
[Service]
DynamicUser=yes
ExecStart=/usr/lib/systemd/systemd-socket-proxyd --exit-idle-time=infinity 127.0.0.1:18092
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
NoNewPrivileges=yes
CapabilityBoundingSet=
RestrictAddressFamilies=AF_INET
EOF
    systemctl daemon-reload
    systemctl enable forge-ci-order2.service
    systemctl restart forge-ci-order2.service
    systemctl enable --now forge-ci-order2-proxy.socket

    # Verify the host proxy and service with the same credential before projecting it.
    if ! printf 'Authorization: Bearer %s\n' "$bearer" |
        curl -fsS --retry 10 --retry-connrefused --retry-delay 1 --max-time 2 \
            --header @- http://192.168.4.162:18092/health >/dev/null; then
        die 'Forge host Order-2 dispatch did not become ready.'
    fi

    # Both consumers read the same dedicated token. Keep it out of argv and diagnostics.
    if ! {
        printf '%s' "$bearer" |
            k3s kubectl create secret generic forge-branch-guardian-ci-dispatch \
                --namespace cicd --from-file=token=/dev/stdin \
                --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
    } 2>/dev/null; then
        die 'Could not provision the guardian Order-2 dispatch Secret in namespace cicd.'
    fi

    # Project the Stage-1 verifier PostgreSQL credential at Order-2 cutover (fail closed).
    # Credential values never enter git; operator provisions the host password file
    # matching the live forge_ci_verifier DB login role before running cutover.
    local verifier_db_file="${FORGE_CI_VERIFIER_DB_PASSWORD_FILE:-$secrets/ci-verifier-db.password}"
    [[ ! -L "$verifier_db_file" && -f "$verifier_db_file" && -s "$verifier_db_file" && $(stat -c %u "$verifier_db_file") == 0 ]] ||
        die "Missing or invalid Stage-1 verifier DB credential file: $verifier_db_file"
    (( (8#$(stat -c %a "$verifier_db_file") & 077) == 0 )) ||
        die "Unsafe permissions on Stage-1 verifier DB credential file: $verifier_db_file"
    local verifier_db_pass peer
    verifier_db_pass=$(<"$verifier_db_file")
    [[ -n "$verifier_db_pass" && "$verifier_db_pass" != *[[:space:]:\\]* ]] ||
        die 'Invalid Stage-1 verifier DB password (must be non-empty without whitespace, colons, or backslashes).'
    for peer in "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" \
        "$secrets/github-observer.hmac" "$secrets/github-ingress.token" "$secrets/github-ingress.hmac" \
        "$secrets/github-webhook.hmac" "$secrets/jetstream-release-github-ingress.password" \
        "$secrets/release-publish.token" "$secrets/service-stager.token" \
        "$secrets/branch-guardian.token" "$secrets/coding-worker.token" "$token"; do
        if [[ -n "$peer" && -s "$peer" ]] && cmp -s -- "$verifier_db_file" "$peer"; then
            die "Stage-1 verifier DB password must be disjoint from $peer."
        fi
    done
    local verifier_db_dir
    verifier_db_dir=$(mktemp -d "$secrets/.verifier-db.XXXXXXXX")
    trap 'rm -rf -- "$verifier_db_dir"' EXIT RETURN
    printf '%s' "$verifier_db_pass" > "$verifier_db_dir/password"
    printf '/run/postgresql:5432:forge_agent:forge_ci_verifier:%s\nlocalhost:5432:forge_agent:forge_ci_verifier:%s\n' \
        "$verifier_db_pass" "$verifier_db_pass" > "$verifier_db_dir/pgpass"
    chmod 0600 "$verifier_db_dir/password" "$verifier_db_dir/pgpass"
    if ! {
        k3s kubectl create secret generic forge-ci-verifier-db-credentials \
            --namespace cicd \
            --from-file="password=$verifier_db_dir/password" \
            --from-file="pgpass=$verifier_db_dir/pgpass" \
            --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
    } 2>/dev/null; then
        rm -rf -- "$verifier_db_dir"
        trap - EXIT RETURN
        unset verifier_db_pass
        die 'Could not provision the Stage-1 verifier DB credentials Secret in namespace cicd.'
    fi
    rm -rf -- "$verifier_db_dir"
    trap - EXIT RETURN
    unset verifier_db_pass
}

ensure_disjoint_token "$secrets/token"
ensure_disjoint_token "$secrets/drive-packet.token" "$secrets/token"
ensure_disjoint_token "$secrets/github-observer.token" "$secrets/token" "$secrets/drive-packet.token"
ensure_disjoint_token "$secrets/github-observer.hmac" "$secrets/github-observer.token"
ensure_disjoint_token "$secrets/github-ingress.token" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token"
ensure_disjoint_token "$secrets/github-ingress.hmac" "$secrets/github-ingress.token" "$secrets/github-observer.hmac"
ensure_disjoint_token "$secrets/release-publish.token" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-observer.hmac" "$secrets/github-ingress.token" "$secrets/github-ingress.hmac"
ensure_disjoint_token "$secrets/service-stager.token" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-observer.hmac" "$secrets/github-ingress.token" "$secrets/github-ingress.hmac" "$secrets/release-publish.token"
ensure_disjoint_token "$secrets/branch-guardian.token" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-ingress.token" "$secrets/release-publish.token" "$secrets/service-stager.token"
ensure_disjoint_token "$secrets/coding-worker.token" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-ingress.token" "$secrets/release-publish.token" "$secrets/service-stager.token" "$secrets/branch-guardian.token"
ensure_disjoint_token "$secrets/github-webhook.hmac" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-observer.hmac" "$secrets/github-ingress.token" "$secrets/github-ingress.hmac" "$secrets/release-publish.token" "$secrets/service-stager.token" "$secrets/branch-guardian.token" "$secrets/coding-worker.token"
# JetStream passwords are interpolated unquoted in nats-server.conf ($FORGE_JS_*_PASSWORD),
# so mint with a leading letter (matching forge-jetstream/templates/credentials.yaml).
if [[ ! -e "$secrets/jetstream-release-github-ingress.password" ]]; then
    js_pw_tmp=$(mktemp "$secrets/.token.XXXXXXXX")
    trap 'rm -f -- "$js_pw_tmp"' EXIT
    printf 'f%s\n' "$(openssl rand -hex 31)" > "$js_pw_tmp"
    ln -- "$js_pw_tmp" "$secrets/jetstream-release-github-ingress.password" || [[ -s "$secrets/jetstream-release-github-ingress.password" ]]
    rm -f -- "$js_pw_tmp"
    trap - EXIT
    unset js_pw_tmp
fi
ensure_disjoint_token "$secrets/jetstream-release-github-ingress.password" "$secrets/token" "$secrets/drive-packet.token" "$secrets/github-observer.token" "$secrets/github-observer.hmac" "$secrets/github-ingress.token" "$secrets/github-ingress.hmac" "$secrets/github-webhook.hmac" "$secrets/release-publish.token" "$secrets/service-stager.token" "$secrets/branch-guardian.token" "$secrets/coding-worker.token"

# Provision Kubernetes Secrets from this sole host owner:
# 1. Paired observer credentials (`Secret/forge-github-observer-credentials` in `cicd`)
#    matching `/etc/homelab-forge/agent-runner/github-observer.{token,hmac}` loaded by forge-runner.
# 2. Edge ingress credentials (`Secret/forge-github-ingress-credentials` in `cicd`)
#    matching `/etc/homelab-forge/agent-runner/{github-webhook.hmac,github-ingress.{token,hmac}}`,
#    plus its JetStream release consumer credential (`Secret/forge-jetstream-release-github-ingress` in `cicd`).
# 3. Four distinct per-agent GitHub writer Secrets (`Secret/forge-<agent>-git-writer` in `cicd`)
#    from operator-supplied SSH ed25519 deploy keypairs (fails closed if any are missing or duplicated).
# 4. Publisher dispatch credential (`Secret/forge-release-publish` in `cicd`) and
#    service-stager dispatch credential (`Secret/forge-service-stager-dispatch` in `cicd`, `mission-control`, `database`).
if command -v k3s >/dev/null 2>&1; then
    k3s kubectl create secret generic forge-github-observer-credentials \
        --namespace cicd \
        --from-file="github-observer.token=$secrets/github-observer.token" \
        --from-file="github-observer.hmac=$secrets/github-observer.hmac" \
        --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
    if ! {
        k3s kubectl create secret generic forge-github-ingress-credentials \
            --namespace cicd \
            --from-file="github-webhook.hmac=$secrets/github-webhook.hmac" \
            --from-file="github-ingress.token=$secrets/github-ingress.token" \
            --from-file="github-ingress.hmac=$secrets/github-ingress.hmac" \
            --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
    } 2>/dev/null; then
        die 'Could not provision the github-ingress credentials Secret in namespace cicd.'
    fi
    if k3s kubectl get secret forge-jetstream-release-github-ingress --namespace cicd >/dev/null 2>&1; then
        existing_js_user=$(k3s kubectl get secret forge-jetstream-release-github-ingress \
            --namespace cicd -o jsonpath='{.data.username}' 2>/dev/null || true)
        existing_js_pass=$(k3s kubectl get secret forge-jetstream-release-github-ingress \
            --namespace cicd -o jsonpath='{.data.password}' 2>/dev/null || true)
        expected_js_user=$(printf '%s' 'release-github-ingress' | base64 | tr -d '\n')
        [[ "$existing_js_user" == "$expected_js_user" && -n "$existing_js_pass" ]] ||
            die 'Existing forge-jetstream-release-github-ingress Secret in namespace cicd has invalid credentials.'
        unset existing_js_user existing_js_pass expected_js_user
    else
        js_ingress_pass=$(<"$secrets/jetstream-release-github-ingress.password")
        [[ $js_ingress_pass =~ ^[A-Za-z][A-Za-z0-9]+$ ]] ||
            die 'Invalid github-ingress JetStream release password.'
        js_ingress_dir=$(mktemp -d "$secrets/.js-ingress.XXXXXXXX")
        trap 'rm -rf -- "$js_ingress_dir"' EXIT
        printf '%s' 'release-github-ingress' > "$js_ingress_dir/username"
        printf '%s' "$js_ingress_pass" > "$js_ingress_dir/password"
        if ! {
            k3s kubectl create secret generic forge-jetstream-release-github-ingress \
                --namespace cicd \
                --from-file="username=$js_ingress_dir/username" \
                --from-file="password=$js_ingress_dir/password" \
                --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
        } 2>/dev/null; then
            rm -rf -- "$js_ingress_dir"
            die 'Could not provision the github-ingress JetStream release Secret in namespace cicd.'
        fi
        rm -rf -- "$js_ingress_dir"
        trap - EXIT
        unset js_ingress_pass js_ingress_dir
    fi
    # Bash strips trailing newlines. Keep the token out of the command line.
    release_publish_token=$(<"$secrets/release-publish.token")
    [[ -n $release_publish_token && $release_publish_token != *[[:space:]]* ]] ||
        die 'Invalid release publisher credential.'
    # Suppress raw diagnostics too. A failed apply can include the submitted data.
    if ! {
        printf '%s' "$release_publish_token" |
            k3s kubectl create secret generic forge-release-publish \
                --namespace cicd --from-file=token=/dev/stdin \
                --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
    } 2>/dev/null; then
        die 'Could not provision the release publisher Secret in namespace cicd.'
    fi
    unset release_publish_token
    service_stager_token=$(<"$secrets/service-stager.token")
    [[ -n $service_stager_token && $service_stager_token != *[[:space:]]* ]] ||
        die 'Invalid service stager credential.'
    for stager_ns in cicd mission-control database; do
        if ! {
            printf '%s' "$service_stager_token" |
                k3s kubectl create secret generic forge-service-stager-dispatch \
                    --namespace "$stager_ns" --from-file=token=/dev/stdin \
                    --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
        } 2>/dev/null; then
            die "Could not provision the service-stager dispatch Secret in namespace $stager_ns."
        fi
    done
    unset service_stager_token
    for proxy_agent in codex grok agy muse; do
        proxy_token_file="/etc/homelab-forge/agent-runner/github-tokens/$proxy_agent.token"
        if [[ ! -f "$proxy_token_file" ]]; then
            printf 'Missing GitHub token file for the %s proxy: %s\n' "$proxy_agent" "$proxy_token_file" >&2
            continue
        fi
        proxy_token=$(<"$proxy_token_file")
        [[ -n $proxy_token && $proxy_token != *[[:space:]]* ]] ||
            die "Invalid GitHub token for the $proxy_agent proxy."
        if ! {
            printf '%s' "$proxy_token" |
                k3s kubectl create secret generic "forge-$proxy_agent-github-token" \
                    --namespace cicd --type=Opaque --from-file=token=/dev/stdin \
                    --dry-run=client -o yaml | k3s kubectl apply -f - >/dev/null
        } 2>/dev/null; then
            die "Could not provision the GitHub token Secret for the $proxy_agent proxy."
        fi
        unset proxy_token
    done

else
    die 'k3s is required to provision runner Secrets in namespace cicd.'
fi
# Provision the broker's setup-owned responder Secret, then project its current
# password to systemd. Create is atomic if two provisioners race.
recovery_role=release-recovery-responder
recovery_secret=forge-jetstream-release-recovery-responder
if ! k3s kubectl get secret "$recovery_secret" --namespace cicd >/dev/null 2>&1; then
    recovery_tmp=$(mktemp -d "$secrets/.js-recovery.XXXXXXXX")
    trap 'rm -rf -- "$recovery_tmp"' EXIT
    printf '%s' "$recovery_role" > "$recovery_tmp/username"
    printf 'f%s' "$(openssl rand -hex 31)" > "$recovery_tmp/password"
    k3s kubectl create secret generic "$recovery_secret" --namespace cicd \
        --from-file="username=$recovery_tmp/username" \
        --from-file="password=$recovery_tmp/password" >/dev/null 2>&1 ||
        k3s kubectl get secret "$recovery_secret" --namespace cicd >/dev/null 2>&1 ||
        die 'Could not provision the release recovery responder Secret in namespace cicd.'
    rm -rf -- "$recovery_tmp"
    trap - EXIT
    unset recovery_tmp
fi
recovery_user=$(k3s kubectl get secret "$recovery_secret" --namespace cicd \
    -o jsonpath='{.data.username}' | base64 -d)
recovery_password=$(k3s kubectl get secret "$recovery_secret" --namespace cicd \
    -o jsonpath='{.data.password}' | base64 -d)
[[ "$recovery_user" == "$recovery_role" && "$recovery_password" =~ ^[A-Za-z][A-Za-z0-9]+$ ]] ||
    die 'Invalid release recovery responder Secret in namespace cicd.'
# Mission Control is already admitted by the broker NetworkPolicy. A native
# service uses the K3s ClusterIP because its resolver is outside cluster DNS.
recovery_ip=$(k3s kubectl get service forge-jetstream --namespace cicd -o jsonpath='{.spec.clusterIP}')
[[ "$recovery_ip" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
    die 'Missing IPv4 ClusterIP for the forge-jetstream Service in namespace cicd.'
printf '%s' "$recovery_password" |
    install -m 0600 -o root -g root /dev/stdin "$secrets/jetstream-release-recovery-responder.password"
printf 'FORGE_RELEASE_RECOVERY_NATS_URL=nats://%s:4222\n' "$recovery_ip" |
    install -m 0600 -o root -g root /dev/stdin "$secrets/release-recovery.env"
unset recovery_user recovery_password

"$directory/provision-git-writer-secrets.sh" \
    --source-dir "${FORGE_GIT_WRITERS_DIR:-/etc/homelab-forge/git-writers}" \
    --namespace cicd

runner_cfg_dir=/etc/homelab-forge/agent-runner-config
install -d -m 0750 -o root -g forge_agent "$runner_cfg_dir"
if [[ ! -f "$runner_cfg_dir/work.json" && -f /etc/homelab-forge/coding-worker/work.json ]]; then
    install -m 0640 -o root -g forge_agent /etc/homelab-forge/coding-worker/work.json "$runner_cfg_dir/work.json"
fi
if [[ ! -f "$runner_cfg_dir/work.json" ]]; then
    # Consolidated topology: no legacy coding-worker config exists to copy,
    # so seed the runner work config from the tracked WorkApiConfig template
    # (strict schema; project/profile policy only, no DSN field - the runner
    # reaches Postgres through runner_pg_config's /var/run/postgresql socket).
    install -m 0640 -o root -g forge_agent "$directory/work-config.example.json" "$runner_cfg_dir/work.json"
fi
if [[ ! -e "$secrets/runner.env" && -f "$runner_cfg_dir/work.json" ]]; then
    printf 'FORGE_RUNNER_WORK_CONFIG=%s\n' "$runner_cfg_dir/work.json" > "$secrets/runner.env"
    chmod 0600 "$secrets/runner.env"
fi
install -m 0644 -o root -g root "$directory/forge-agent-runner-dispatch.service" "/etc/systemd/system/$unit"
install -m 0644 -o root -g root "$directory/forge-agent-runner-dispatch-proxy.socket" /etc/systemd/system/forge-agent-runner-dispatch-proxy.socket
install -m 0644 -o root -g root "$directory/forge-agent-runner-dispatch-proxy.service" /etc/systemd/system/forge-agent-runner-dispatch-proxy.service
# Archive any legacy drop-ins (the Nov-16 Python runner's ExecStart overrides
# and admission hold) outside the live drop-in directory so they cannot leak
# into the native unit; the renamed directory is not a systemd drop-in path.
dropin_dir="/etc/systemd/system/$unit.d"
if [[ -d "$dropin_dir" ]] && [[ -n "$(ls -A "$dropin_dir")" ]]; then
    mv "$dropin_dir" "/etc/systemd/system/$unit.d.legacy-$(date -u +%Y%m%dT%H%M%SZ)"
fi
# Install the native queue unit from the selected release. The coordinated
# rollout still owns restarts of any already running workers.
publication_unit=forge-publication-worker.service
install -m 0644 -o root -g root "$directory/$publication_unit" "/etc/systemd/system/$publication_unit"
systemctl daemon-reload
if [[ -f /etc/homelab-forge/coding-worker/publication.json ]]; then
    systemctl enable --now "$publication_unit"
fi
start=$(systemctl show -p ExecStart --value "$unit")
[[ $start == "{ path=$selected/bin/forge-runner ;"* ]] || die 'A service override selects a different runner.'
# Systemd and the runner load credentials at service startup. Refresh an active
# runner even when a credential was rotated before invoking this script.
systemctl try-reload-or-restart "$unit"
systemctl enable --now "$unit"
systemctl enable --now forge-agent-runner-dispatch-proxy.socket
for ((attempt=0; attempt<40; attempt++)); do
    # curl reads the authorization header from a pipe, never from argv.
    if { printf 'Authorization: Bearer '; cat "$secrets/token"; } |
        curl -fsS --max-time 1 --header @- http://127.0.0.1:18083/health 2>/dev/null |
        jq -e '.worker_ready == true' >/dev/null; then
        if [[ ! -v FORGE_ORDER2_LAUNCHER && -e "$release/bin/forge-order2-check" ]]; then
            FORGE_ORDER2_LAUNCHER=forge-order2-check
        fi
        if [[ -n ${FORGE_ORDER2_LAUNCHER:-} ]]; then
            provision_order2_verifier "$FORGE_ORDER2_LAUNCHER"
        fi
        printf 'Forge runner is ready.\n'
        exit 0
    fi
    sleep 0.25
done
die 'Forge runner did not become ready.'
