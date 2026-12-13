#!/usr/bin/env python3
"""Deterministic launcher for one-off Forge agent jobs on Mission Control.

Renders the Job manifest from fixed conventions — never hand-edit a manifest:
  - forge-base image referenced by TAG, and the tag is (re)asserted from the
    pinned import digest before every apply (the tag keeps getting lost;
    the digest survives).
  - CARGO_HOME=/workspace/coverage/cargo (the workspace PVC registry cache).
  - Proven writer pod profile, disk-pressure toleration, session loop keyed
    on a line starting with "Verdict:" in the results file.

Usage:
  forge-job-launch.py --agent agy --job forge-agy-main-tests-68 \
      --brief ~/workspace/brief.md --results FORGE_MAIN_TEST_RESULTS.md \
      --ref main|branch
"""
import argparse
import subprocess
import sys

SSH = ["ssh", "-o", "UserKnownHostsFile=/home/hatch/.ssh/known_hosts",
       "-i", "/home/hatch/.ssh/id_ed25519", "-o", "ConnectTimeout=15",
       "lrocha@47.163.80.211"]
SCP = ["scp", "-o", "UserKnownHostsFile=/home/hatch/.ssh/known_hosts",
       "-i", "/home/hatch/.ssh/id_ed25519"]
IMAGE_TAG = "localhost/forge-base:rust-1.97.1-bookworm-v2"
# The single forge-base image (Base recipe incl. nodejs), built and imported
# via forge-k8s base-image build/import; digest declared in forge-base.yaml.
IMAGE_DIGEST = ("localhost/forge-base@sha256:628773f2cb7ae66b767fd4a21f60099821"
                "1c0cb53e200b2a79c35eeeff4edd49")
CARGO_HOME = "/workspace/coverage/cargo"

TEMPLATE = """apiVersion: batch/v1
kind: Job
metadata:
  name: {job}
  namespace: cicd
  labels:
    app.kubernetes.io/name: {job}
    forge.thedevex.com/workspace-agent: {agent}
spec:
  backoffLimit: 0
  activeDeadlineSeconds: 28800
  ttlSecondsAfterFinished: 86400
  template:
    metadata:
      labels:
        app.kubernetes.io/name: {job}
        forge.thedevex.com/workspace-agent: {agent}
    spec:
      restartPolicy: Never
      tolerations:
        - {{key: node.kubernetes.io/disk-pressure, operator: Exists, effect: NoSchedule}}
      securityContext:
        runAsUser: 1000
        runAsGroup: 1000
        fsGroup: 1000
        runAsNonRoot: true
      containers:
        - name: writer
          image: {image}
          securityContext:
            allowPrivilegeEscalation: true
            seccompProfile: {{type: Unconfined}}
            appArmorProfile: {{type: Unconfined}}
            capabilities: {{add: ["SYS_ADMIN"]}}
          command: ["/bin/bash", "-c"]
          args:
            - |
              set -x
              mkdir -p /workspace/tmp
              STATUS=/workspace/{job}.status
              echo "job started $(date -u)" > $STATUS
              cd /workspace/homelab || exit 11
              if git fetch origin; then echo FETCH_OK >> $STATUS; else echo FETCH_FAILED >> $STATUS; exit 10; fi
              git fetch origin main:refs/remotes/origin/main || exit 14
              rm -f ./*_RESULTS.md
{checkout}
              git rev-parse HEAD >> $STATUS
              BASE_SHA=$(git rev-parse HEAD)
              rm -f /workspace/homelab/{results}
              echo "results hygiene: cleared {results}; base=$BASE_SHA" >> $STATUS
              cp /run/brief/brief.md /tmp/brief.md || exit 13
              export HOME=/workspace/home
              export CARGO_HOME={cargo_home}
              export PATH=/workspace/bin:/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin
              rm -f /workspace/{job}.log
              BRIEF=$(cat /tmp/brief.md)
              for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do
                echo "=== session $i $(date -u) ===" >> /workspace/{job}.log
                timeout 1500 /workspace/bin/{agent} {argv} >> /workspace/{job}.log 2>&1
                echo "session $i exit: $?" >> $STATUS
                if grep -qE "^Verdict:" /workspace/homelab/{results} 2>/dev/null && [ "$(git rev-parse HEAD)" != "$BASE_SHA" ]; then echo MARKER_DONE >> $STATUS; break; fi
              done
              git log --format="%h %s" origin/main..HEAD >> $STATUS 2>&1
              git status --short >> $STATUS 2>&1
              echo DONE >> $STATUS
          env:
            - {{name: HOME, value: /workspace/home}}
            - {{name: CARGO_HOME, value: {cargo_home}}}
          volumeMounts:
            - {{name: workspace, mountPath: /workspace}}
            - {{name: brief, mountPath: /run/brief, readOnly: true}}
            - {{name: tmp, mountPath: /tmp}}
      volumes:
        - name: workspace
          persistentVolumeClaim: {{claimName: forge-{agent}-proxy-smoke-workspace}}
        - name: brief
          configMap: {{name: {job}-brief}}
        - name: tmp
          emptyDir: {{}}
"""

CHECKOUTS = {
    "main": "              git checkout --detach origin/main || exit 12",
    "branch": ("              git checkout feature/{agent} || exit 12\n"
               "              git merge --ff-only origin/main || exit 15"),
}


def run(cmd, check=True):
    print("+", " ".join(cmd[:3]), "...")
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.stdout.strip():
        print(r.stdout.strip()[-600:])
    if check and r.returncode != 0:
        print(r.stderr.strip()[-600:], file=sys.stderr)
        sys.exit(f"FAILED: {cmd[0]} rc={r.returncode}")
    return r


HISTORY_HYGIENE = """

---

STANDING CLOSING RULES (apply to every job):
- Write the results file ONCE, at the end, with the final verification
  record. Do not append a new confirmation after every gate re-run, and
  do not commit per-pass results updates.
- Before writing the Verdict line, clean your own history: squash any
  results-file-only, re-verification, or work-in-progress commits into
  the logical commits they belong to (for example `git reset --soft
  <your base>` and re-commit logically, or an equivalent rebase). When
  the Verdict is written, your branch must contain only substantive
  commits — the harvest publishes your history as-is.
- Before writing the Verdict line, delete your job's cargo build
  outputs: the CARGO_TARGET_DIR you used (custom tmp/target-* dirs
  included) and the checkout's target/ directory. The shared crate
  registry cache (CARGO_HOME) stays — only build outputs go. A job
  that leaves tens of GB of target dirs behind fails this rule even
  when its code is correct (Leonardo's direction, 2026-12-12: agents
  clean up their own stale cargo build outputs).
"""


def agent_argv(agent):
    # Grok CLI 2.0.9 dropped --print / --mode accept-edits / --dangerously-skip-permissions;
    # headless work is -p with --always-approve and plan mode disabled.
    if agent == "grok":
        return '-p "$BRIEF" --always-approve --no-plan --add-dir /workspace/homelab'
    # Codex 0.160.0 exec takes the prompt positionally and rejects the agy flags
    # outright (every session exit 2, forge-codex-slice2-review-01). The pod is
    # the sandbox, so bypass approvals+sandbox; events stream as JSONL.
    # Code Mode also needs the companion codex-code-mode-host binary beside
    # bin/codex (the staged bundle carried only codex itself; without the host
    # binary every tool call fails closed). Staged 2026-12-10 from the host's
    # 0.175.0 package into the codex PVC bin/ — version skew vs the 0.160.0
    # codex is probe-verified; the durable fix is re-staging the bundle with
    # the companion included.
    if agent == "codex":
        return 'exec --json --dangerously-bypass-approvals-and-sandbox "$BRIEF"'
    return ('--print "$BRIEF" --dangerously-skip-permissions --mode accept-edits '
            f'--add-dir /workspace/homelab --log-file /tmp/{agent}-session-$i.log')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--agent", required=True)
    ap.add_argument("--job", required=True)
    ap.add_argument("--brief", required=True)
    ap.add_argument("--results", required=True)
    ap.add_argument("--ref", choices=["main", "branch"], default="main")
    ap.add_argument("--image", default=IMAGE_TAG,
                    help="container image for the job (default: forge-base tag)")
    a = ap.parse_args()

    manifest = TEMPLATE.format(
        job=a.job, agent=a.agent, image=a.image, cargo_home=CARGO_HOME,
        results=a.results, argv=agent_argv(a.agent),
        checkout=CHECKOUTS[a.ref].format(agent=a.agent))
    local_yaml = f"/tmp/{a.job}.yaml"
    with open(local_yaml, "w") as f:
        f.write(manifest)

    brief_text = open(a.brief).read()
    if "STANDING CLOSING RULES" not in brief_text:
        brief_text += HISTORY_HYGIENE
    staged_brief = f"/tmp/{a.job}-brief-full.md"
    with open(staged_brief, "w") as f:
        f.write(brief_text)

    run(SCP + [staged_brief, f"lrocha@47.163.80.211:/home/lrocha/{a.job}-brief.md"])
    run(SCP + [local_yaml, f"lrocha@47.163.80.211:/home/lrocha/{a.job}.yaml"])
    remote = " && ".join([
        # Assert the image tag from the pinned digest (idempotent).
        f"sudo -n k3s ctr -n k8s.io images tag {IMAGE_DIGEST} {IMAGE_TAG}",
        # Replace any prior job of the same name (specs are immutable).
        f"sudo -n k3s kubectl delete job {a.job} -n cicd --ignore-not-found",
        (f"sudo -n k3s kubectl create configmap {a.job}-brief -n cicd "
         f"--from-file=brief.md=/home/lrocha/{a.job}-brief.md "
         "--dry-run=client -o yaml | sudo -n k3s kubectl apply -f -"),
        f"sudo -n k3s kubectl apply -f /home/lrocha/{a.job}.yaml",
        "sleep 25",
        f"sudo -n k3s kubectl get pods -n cicd -l app.kubernetes.io/name={a.job}",
    ])
    run(SSH + [remote])


if __name__ == "__main__":
    main()
