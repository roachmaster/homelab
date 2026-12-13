#!/usr/bin/env python3
"""Capture the allowlisted fields for the Mission Control workload diagram."""

import argparse
import datetime
import json
import os
from pathlib import Path
import subprocess
import tempfile


NAMESPACES = '{{range .items}}{{.metadata.name}}{{"\\n"}}{{end}}'
DEPLOYMENTS = (
    '{{range .items}}{{.metadata.namespace}}{{"\\t"}}{{.metadata.name}}{{"\\t"}}'
    '{{.spec.replicas}}{{"\\t"}}{{if .status.readyReplicas}}{{.status.readyReplicas}}'
    '{{else}}0{{end}}{{"\\n"}}{{end}}'
)
PODS = (
    '{{range .items}}{{.metadata.namespace}}{{"\\t"}}{{.metadata.name}}{{"\\t"}}'
    '{{if .status.phase}}{{.status.phase}}{{else}}Unknown{{end}}{{"\\t"}}'
    '{{range .status.conditions}}{{if eq .type "Ready"}}{{.status}}{{end}}{{end}}{{"\\t"}}'
    '{{range .metadata.ownerReferences}}{{if .controller}}{{.kind}}{{":"}}{{.name}}{{end}}{{end}}{{"\\n"}}{{end}}'
)

CLAIMS = (
    '{{range .items}}{{.metadata.namespace}}{{"\\t"}}{{.metadata.name}}{{"\\t"}}'
    '{{if .status.phase}}{{.status.phase}}{{else}}Unknown{{end}}{{"\\n"}}{{end}}'
)
CRONJOBS = '{{range .items}}{{.metadata.namespace}}{{"\\t"}}{{.metadata.name}}{{"\\n"}}{{end}}'


def kubectl_rows(kubeconfig, resource, template):
    output = subprocess.check_output(
        [
            "kubectl", "--kubeconfig", str(kubeconfig), "--request-timeout=15s",
            "get", resource, "--all-namespaces", "-o", f"go-template={template}",
        ],
        text=True,
        timeout=30,
    )
    return [line.split("\t") for line in output.splitlines()]


def capture(kubeconfig):
    namespaces = {
        name: {"name": name, "deployments": [], "statefulsets": [], "pods": [], "claims": [], "cronjobs": []}
        for (name,) in kubectl_rows(kubeconfig, "namespaces", NAMESPACES)
    }
    for resource, key in (("deployments.apps", "deployments"), ("statefulsets.apps", "statefulsets")):
        for namespace, name, desired, ready in kubectl_rows(kubeconfig, resource, DEPLOYMENTS):
            namespaces[namespace][key].append(
                {"name": name, "desired": int(desired), "ready": int(ready)}
            )
    for namespace, name, phase in kubectl_rows(kubeconfig, "persistentvolumeclaims", CLAIMS):
        namespaces[namespace]["claims"].append({"name": name, "phase": phase})
    for namespace, name in kubectl_rows(kubeconfig, "cronjobs.batch", CRONJOBS):
        namespaces[namespace]["cronjobs"].append(name)
    for namespace, name, phase, ready, owner in kubectl_rows(kubeconfig, "pods", PODS):
        namespaces[namespace]["pods"].append(
            {
                "name": name,
                "phase": phase,
                "ready": ready == "True",
                "controller_kind": owner.partition(":")[0] if owner else None,
            }
        )
    for namespace in namespaces.values():
        for key in ("deployments", "statefulsets", "pods", "claims"):
            namespace[key].sort(key=lambda resource: resource["name"])
        namespace["cronjobs"].sort()
    return {
        "schema_version": 1,
        "captured_at_utc": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "namespaces": [namespaces[name] for name in sorted(namespaces)],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        report = capture(args.kubeconfig)
        # Preserve the previous snapshot if a cluster read or serialization fails.
        with tempfile.TemporaryDirectory(dir=args.output.parent) as stage:
            temporary = Path(stage) / "report.json"
            temporary.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            os.replace(temporary, args.output)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Cluster inventory capture failed: {type(error).__name__}\n")


if __name__ == "__main__":
    main()
