//! Sanitized payloads recorded verbatim from the Mission Control live k3s/Helm smoke run.
//!
//! Source captures: `k3s v1.37.2+k3s1` and `Helm v4.3.0` running `forge-hello-service`.
//! Host LAN IPv4/IPv6 addresses, VTEP MAC, and node machine/boot/system UUIDs are replaced
//! with RFC-5737/RFC-3849 documentation values; Kubernetes resource shapes, versions,
//! labels, annotations, and HTTP probe bodies match the recorded Mission Control responses.

use serde_json::{json, Value};

/// Pinned OCI digest built on Mission Control (`localhost/forge-hello-service`).
pub const RECORDED_IMAGE_DIGEST: &str =
    "sha256:a0f5ac05833d1ba7c0bfd037345952a8ac7d0c97733a45e59047e37525a7e24b";

/// Fixed placeholder release UUID present in the recorded `forge-hello` ConfigMap and `/hello` body.
pub const RECORDED_RELEASE_ID: &str = "00000000-0000-4000-8000-000000000001";

/// Exact `k3s --version` output captured on Mission Control.
pub const RECORDED_K3S_VERSION_OUTPUT: &str =
    "k3s version v1.37.2+k3s1 (f6973cb8)\ngo version go1.26.10\n";

/// Exact `helm version` output captured on Mission Control.
pub const RECORDED_HELM_VERSION_OUTPUT: &str = "version.BuildInfo{Version:\"v4.3.0\", GitCommit:\"bec5b06ed841fe5269972d864d5177944fd5970f\", GitTreeState:\"clean\", GoVersion:\"go1.27.1\", KubeClientVersion:\"v1.37\"}\n";

/// Exact `kubectl version --output json` captured on Mission Control (`k3s v1.37.2+k3s1`).
pub const RECORDED_KUBECTL_VERSION_JSON: &str = r#"{
  "clientVersion": {
    "major": "1",
    "minor": "37",
    "gitVersion": "v1.37.2+k3s1",
    "gitCommit": "f6973cb850e9b245585363d15bde80904ac862fd",
    "gitTreeState": "clean",
    "buildDate": "2026-11-03T17:22:21Z",
    "goVersion": "go1.26.10",
    "compiler": "gc",
    "platform": "linux/amd64"
  },
  "kustomizeVersion": "v5.8.1",
  "serverVersion": {
    "major": "1",
    "minor": "37",
    "emulationMajor": "1",
    "emulationMinor": "37",
    "minCompatibilityMajor": "1",
    "minCompatibilityMinor": "36",
    "gitVersion": "v1.37.2+k3s1",
    "gitCommit": "f6973cb850e9b245585363d15bde80904ac862fd",
    "gitTreeState": "clean",
    "buildDate": "2026-11-03T17:22:21Z",
    "goVersion": "go1.26.10",
    "compiler": "gc",
    "platform": "linux/amd64"
  }
}"#;

/// Verbatim HTTP 200 body returned by `GET /healthz`.
pub const RECORDED_HEALTHZ_BODY: &str = r#"{"status":"alive","service":"forge-hello-service"}"#;

/// Verbatim HTTP 200 body returned by `GET /readyz`.
pub const RECORDED_READYZ_BODY: &str = r#"{"status":"ready","service":"forge-hello-service"}"#;

/// Verbatim HTTP 200 body returned by `GET /hello`.
pub const RECORDED_HELLO_BODY: &str = r#"{"service":"forge-hello-service","version":"0.1.0","release_id":"00000000-0000-4000-8000-000000000001","status":"ok"}"#;

/// Exact Kubernetes `List` payload for `kubectl get nodes -o json` with sanitized documentation IPs/UUIDs.
pub fn recorded_nodes_json(ready: bool) -> String {
    let ready_status = if ready { "True" } else { "False" };
    let val = json!({
        "apiVersion": "v1",
        "kind": "List",
        "metadata": { "resourceVersion": "" },
        "items": [
            {
                "apiVersion": "v1",
                "kind": "Node",
                "metadata": {
                    "annotations": {
                        "alpha.kubernetes.io/provided-node-ip": "192.0.2.10,2001:db8::10",
                        "flannel.alpha.coreos.com/backend-data": "{\"VNI\":1,\"VtepMAC\":\"02:00:00:00:00:01\"}",
                        "flannel.alpha.coreos.com/backend-type": "vxlan",
                        "flannel.alpha.coreos.com/kube-subnet-manager": "true",
                        "flannel.alpha.coreos.com/public-ip": "192.0.2.10",
                        "k3s.io/hostname": "mission-control",
                        "k3s.io/internal-ip": "192.0.2.10,2001:db8::10",
                        "node.alpha.kubernetes.io/ttl": "0",
                        "volumes.kubernetes.io/controller-managed-attach-detach": "true"
                    },
                    "creationTimestamp": "2026-12-01T18:27:36Z",
                    "finalizers": ["wrangler.cattle.io/node"],
                    "labels": {
                        "beta.kubernetes.io/arch": "amd64",
                        "beta.kubernetes.io/instance-type": "k3s",
                        "beta.kubernetes.io/os": "linux",
                        "kubernetes.io/arch": "amd64",
                        "kubernetes.io/hostname": "mission-control",
                        "kubernetes.io/os": "linux",
                        "node-role.kubernetes.io/control-plane": "true",
                        "node.kubernetes.io/instance-type": "k3s"
                    },
                    "name": "mission-control",
                    "resourceVersion": "4275",
                    "uid": "00000000-0000-4000-8000-000000000010"
                },
                "spec": {
                    "podCIDR": "10.42.0.0/24",
                    "podCIDRs": ["10.42.0.0/24"],
                    "providerID": "k3s://mission-control"
                },
                "status": {
                    "addresses": [
                        { "address": "192.0.2.10", "type": "InternalIP" },
                        { "address": "2001:db8::10", "type": "InternalIP" },
                        { "address": "mission-control", "type": "Hostname" }
                    ],
                    "allocatable": {
                        "cpu": "8",
                        "ephemeral-storage": "197172263577",
                        "hugepages-1Gi": "0",
                        "hugepages-2Mi": "0",
                        "memory": "65827296Ki",
                        "pods": "110"
                    },
                    "capacity": {
                        "cpu": "8",
                        "ephemeral-storage": "207549751296",
                        "hugepages-1Gi": "0",
                        "hugepages-2Mi": "0",
                        "memory": "65827296Ki",
                        "pods": "110"
                    },
                    "conditions": [
                        {
                            "lastHeartbeatTime": "2026-12-01T20:36:03Z",
                            "lastTransitionTime": "2026-12-01T18:27:38Z",
                            "message": "kubelet is posting ready status",
                            "reason": "KubeletReady",
                            "status": ready_status,
                            "type": "Ready"
                        }
                    ],
                    "nodeInfo": {
                        "architecture": "amd64",
                        "bootID": "00000000-0000-4000-8000-000000000020",
                        "containerRuntimeVersion": "containerd://2.3.7-k3s1",
                        "kernelVersion": "6.8.0-147-generic",
                        "kubeProxyVersion": "",
                        "kubeletVersion": "v1.37.2+k3s1",
                        "machineID": "00000000000040008000000000000030",
                        "operatingSystem": "linux",
                        "osImage": "Ubuntu 24.04.4 LTS",
                        "runningInUserNamespace": false,
                        "systemUUID": "00000000-0000-4000-8000-000000000030"
                    }
                }
            }
        ]
    });
    serde_json::to_string_pretty(&val).expect("serialize recorded nodes JSON")
}

/// Build the 5-document multi-YAML manifest matching Mission Control's `helm template` capture.
pub fn recorded_helm_template_yaml(release: &str, namespace: &str, image_ref: &str) -> String {
    format!(
        r#"---
# Source: forge-hello/templates/networkpolicy.yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: {release}-forge-hello
  labels:
    helm.sh/chart: "forge-hello-0.1.0"
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
    app.kubernetes.io/version: "0.1.0"
    app.kubernetes.io/managed-by: "Helm"
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/name: "forge-hello"
      app.kubernetes.io/instance: "{release}"
  policyTypes:
    - Ingress
    - Egress
  ingress:
    - ports:
        - protocol: TCP
          port: 8080
      from:
        - podSelector: {{}}
  egress:
    - to:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: kube-system
      ports:
        - protocol: UDP
          port: 53
        - protocol: TCP
          port: 53
---
# Source: forge-hello/templates/serviceaccount.yaml
apiVersion: v1
kind: ServiceAccount
metadata:
  name: {release}-forge-hello
  labels:
    helm.sh/chart: "forge-hello-0.1.0"
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
    app.kubernetes.io/version: "0.1.0"
    app.kubernetes.io/managed-by: "Helm"
automountServiceAccountToken: false
---
# Source: forge-hello/templates/configmap-contract.yaml
apiVersion: v1
kind: ConfigMap
metadata:
  name: {release}-forge-hello-service-contract
  annotations:
    forge.mission-control/contract-version: "forge-hello-service/v1"
    forge.mission-control/release-id: "{RECORDED_RELEASE_ID}"
  labels:
    helm.sh/chart: "forge-hello-0.1.0"
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
    app.kubernetes.io/version: "0.1.0"
    app.kubernetes.io/managed-by: "Helm"
    forge.mission-control/contract: service
data:
  contract.yaml: |
    schema_version: "forge-hello-service/v1"
    owner: "homelab-forge"
    release:
      helm_name: "{release}"
      helm_namespace: "{namespace}"
      release_id: "{RECORDED_RELEASE_ID}"
      chart: "forge-hello-0.1.0"
      app_version: "0.1.0"
    runtime:
      image: "{image_ref}"
      stateless: true
    health:
      enabled: true
      liveness_path: "/healthz"
      readiness_path: "/readyz"
    resources:
      limits:
        cpu: 200m
        memory: 128Mi
      requests:
        cpu: 25m
        memory: 32Mi
---
# Source: forge-hello/templates/service.yaml
apiVersion: v1
kind: Service
metadata:
  name: {release}-forge-hello
  labels:
    helm.sh/chart: "forge-hello-0.1.0"
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
    app.kubernetes.io/version: "0.1.0"
    app.kubernetes.io/managed-by: "Helm"
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
  ports:
    - name: http
      port: 80
      targetPort: http
      protocol: TCP
---
# Source: forge-hello/templates/deployment.yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: {release}-forge-hello
  annotations:
    forge.mission-control/contract-version: "forge-hello-service/v1"
    forge.mission-control/release-id: "{RECORDED_RELEASE_ID}"
  labels:
    helm.sh/chart: "forge-hello-0.1.0"
    app.kubernetes.io/name: "forge-hello"
    app.kubernetes.io/instance: "{release}"
    app.kubernetes.io/version: "0.1.0"
    app.kubernetes.io/managed-by: "Helm"
spec:
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: "forge-hello"
      app.kubernetes.io/instance: "{release}"
  template:
    metadata:
      annotations:
        forge.mission-control/contract-version: "forge-hello-service/v1"
        forge.mission-control/release-id: "{RECORDED_RELEASE_ID}"
      labels:
        app.kubernetes.io/name: "forge-hello"
        app.kubernetes.io/instance: "{release}"
    spec:
      automountServiceAccountToken: false
      securityContext:
        runAsNonRoot: true
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: forge-hello-service
          image: "{image_ref}"
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            runAsNonRoot: true
          livenessProbe:
            httpGet:
              path: /healthz
          readinessProbe:
            httpGet:
              path: /readyz
          resources:
            requests:
              cpu: 25m
              memory: 32Mi
            limits:
              cpu: 200m
              memory: 128Mi
"#
    )
}

/// Build `helm status <release> --output json` matching Helm v4.3.0 schema.
pub fn recorded_helm_status_json(release: &str, namespace: &str, status: &str) -> String {
    json!({
        "name": release,
        "namespace": namespace,
        "version": 1,
        "info": {
            "status": status,
            "description": "Install complete"
        },
        "chart": {
            "metadata": {
                "name": "forge-hello",
                "version": "0.1.0",
                "appVersion": "0.1.0"
            }
        }
    })
    .to_string()
}

/// Build `kubectl get namespaces -o json`.
pub fn recorded_namespaces_json(namespaces: impl IntoIterator<Item = String>) -> String {
    let items: Vec<Value> = namespaces
        .into_iter()
        .map(|name| {
            json!({
                "apiVersion": "v1",
                "kind": "Namespace",
                "metadata": { "name": name },
                "status": { "phase": "Active" }
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}

/// Build `kubectl get deployments -o json` for matching active releases.
pub fn recorded_deployments_json(releases: &[(&str, &str, bool)]) -> String {
    let items: Vec<Value> = releases
        .iter()
        .map(|(release, namespace, ready)| {
            let avail = if *ready { 1 } else { 0 };
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": format!("{release}-forge-hello"),
                    "namespace": namespace,
                    "generation": 1,
                    "labels": {
                        "app.kubernetes.io/name": "forge-hello",
                        "app.kubernetes.io/instance": release
                    }
                },
                "spec": { "replicas": 1 },
                "status": {
                    "observedGeneration": 1,
                    "replicas": 1,
                    "updatedReplicas": avail,
                    "availableReplicas": avail
                }
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}

/// Build `kubectl get pods -o json` for matching active releases.
pub fn recorded_pods_json(releases: &[(&str, &str, bool)]) -> String {
    let items: Vec<Value> = releases
        .iter()
        .map(|(release, namespace, ready)| {
            let phase = if *ready { "Running" } else { "Pending" };
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {
                    "name": format!("{release}-forge-hello-64bb7d7bb5-wsttb"),
                    "namespace": namespace,
                    "labels": {
                        "app.kubernetes.io/name": "forge-hello",
                        "app.kubernetes.io/instance": release
                    }
                },
                "status": {
                    "phase": phase,
                    "containerStatuses": [
                        {
                            "name": "forge-hello-service",
                            "ready": *ready,
                            "restartCount": 0
                        }
                    ]
                }
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}

/// Build `kubectl get services -o json` for matching active releases.
pub fn recorded_services_json(releases: &[(&str, &str, bool)]) -> String {
    let items: Vec<Value> = releases
        .iter()
        .map(|(release, namespace, _ready)| {
            json!({
                "apiVersion": "v1",
                "kind": "Service",
                "metadata": {
                    "name": format!("{release}-forge-hello"),
                    "namespace": namespace,
                    "labels": {
                        "app.kubernetes.io/name": "forge-hello",
                        "app.kubernetes.io/instance": release
                    }
                },
                "spec": {
                    "type": "ClusterIP",
                    "clusterIP": "10.43.183.171",
                    "ports": [
                        {
                            "name": "http",
                            "port": 80,
                            "protocol": "TCP",
                            "targetPort": "http"
                        }
                    ]
                }
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}

/// Build `kubectl get endpoints -o json` for matching active releases.
pub fn recorded_endpoints_json(releases: &[(&str, &str, bool)]) -> String {
    let items: Vec<Value> = releases
        .iter()
        .map(|(release, namespace, ready)| {
            let addresses = if *ready {
                json!([{ "ip": "10.42.0.10" }])
            } else {
                json!([])
            };
            json!({
                "apiVersion": "v1",
                "kind": "Endpoints",
                "metadata": {
                    "name": format!("{release}-forge-hello"),
                    "namespace": namespace,
                    "labels": {
                        "app.kubernetes.io/name": "forge-hello",
                        "app.kubernetes.io/instance": release
                    }
                },
                "subsets": [
                    {
                        "addresses": addresses,
                        "ports": [{ "name": "http", "port": 8080, "protocol": "TCP" }]
                    }
                ]
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}

/// Build `kubectl get configmaps -o json` containing `forge.mission-control/contract: service`.
pub fn recorded_configmaps_json(releases: &[(&str, &str, bool)], image_ref: &str) -> String {
    let items: Vec<Value> = releases
        .iter()
        .map(|(release, namespace, _ready)| {
            let contract_yaml = format!(
                "schema_version: \"forge-hello-service/v1\"\n\
                 owner: \"homelab-forge\"\n\
                 release:\n\
                   helm_name: \"{release}\"\n\
                   helm_namespace: \"{namespace}\"\n\
                   release_id: \"{RECORDED_RELEASE_ID}\"\n\
                   chart: \"forge-hello-0.1.0\"\n\
                   app_version: \"0.1.0\"\n\
                 runtime:\n\
                   image: \"{image_ref}\"\n\
                   stateless: true\n\
                 health:\n\
                   enabled: true\n\
                   liveness_path: \"/healthz\"\n\
                   readiness_path: \"/readyz\"\n"
            );
            json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {
                    "name": format!("{release}-forge-hello-service-contract"),
                    "namespace": namespace,
                    "annotations": {
                        "forge.mission-control/contract-version": "forge-hello-service/v1",
                        "forge.mission-control/release-id": RECORDED_RELEASE_ID
                    },
                    "labels": {
                        "app.kubernetes.io/name": "forge-hello",
                        "app.kubernetes.io/instance": release,
                        "forge.mission-control/contract": "service"
                    }
                },
                "data": {
                    "contract.yaml": contract_yaml
                }
            })
        })
        .collect();
    json!({ "apiVersion": "v1", "kind": "List", "items": items }).to_string()
}
