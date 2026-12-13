//! Static `DescribeCommand` catalog for `forge-k8s` operations without executing I/O.

use forge_core::command::{
    ArgumentDescriptor, CommandDescriptor, DataType, DescribeCommand, Presence,
};

static NO_ARGS: &[ArgumentDescriptor] = &[];

static KUBECONFIG_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "source_path",
        help: "Path to cluster kubeconfig file (e.g. /etc/rancher/k3s/k3s.yaml).",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "api_host",
        help: "API host or LAN IP replacing loopback 127.0.0.1.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
];

static NAMESPACES_ARGS: &[ArgumentDescriptor] = &[ArgumentDescriptor {
    name: "namespaces",
    help: "Comma-separated baseline namespaces (empty uses Mission Control default list).",
    data_type: DataType::Text,
    presence: Presence::Optional { default: Some("") },
}];

static INSTALL_K3S_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "installer_url",
        help: "HTTPS URL for k3s install binary/script.",
        data_type: DataType::Text,
        presence: Presence::Optional {
            default: Some("https://get.k3s.io"),
        },
    },
    ArgumentDescriptor {
        name: "installer_sha256",
        help: "Optional expected SHA-256 hex digest of fetched installer.",
        data_type: DataType::Text,
        presence: Presence::Optional { default: None },
    },
    ArgumentDescriptor {
        name: "version",
        help: "Optional exact stable K3s release tag.",
        data_type: DataType::Text,
        presence: Presence::Optional { default: None },
    },
];

static TCP_FORWARD_ARGS: &[ArgumentDescriptor] = &[ArgumentDescriptor {
    name: "file",
    help: "Mission Control PostgreSQL YAML with hostTcpForward configuration.",
    data_type: DataType::Path,
    presence: Presence::Required,
}];

static RUNTIME_RELEASE_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "role",
        help: "Select the pg-proxy, ci, or event-relay runtime role.",
        data_type: DataType::Text,
        presence: Presence::Optional {
            default: Some("pg-proxy"),
        },
    },
    ArgumentDescriptor {
        name: "artifact",
        help: "Verified main role executable.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "commit",
        help: "Exact main source commit.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "sha256",
        help: "Expected artifact digest.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
];

static BASE_IMAGE_ARGS: &[ArgumentDescriptor] = &[ArgumentDescriptor {
    name: "file",
    help: "YAML with a pinned base image, local name and working directory.",
    data_type: DataType::Path,
    presence: Presence::Required,
}];

static BASE_IMAGE_BUILD_ARGS: &[ArgumentDescriptor] = &[
    BASE_IMAGE_ARGS[0],
    ArgumentDescriptor {
        name: "archive",
        help: "Absolute path for the resulting OCI tar archive.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
];

static LOAD_BALANCER_PLAN_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "file",
        help: "Shared Helm values and load-balancer declaration.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "check_cluster",
        help: "Check the declared address against K3s Service CIDRs and allocation.",
        data_type: DataType::Bool,
        presence: Presence::Optional {
            default: Some("false"),
        },
    },
];

static HELM_TEMPLATE_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "release",
        help: "Helm release name (RFC-1123 DNS label).",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "chart_dir",
        help: "Chart directory relative to configured chart_root.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "namespace",
        help: "Target Kubernetes namespace.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
];

static HELM_UPGRADE_INSTALL_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "release",
        help: "Helm release name (RFC-1123 DNS label).",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "chart_dir",
        help: "Chart directory relative to configured chart_root.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "namespace",
        help: "Target Kubernetes namespace.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "dry_run",
        help: "When true, run dry-run only without mutating cluster state.",
        data_type: DataType::Bool,
        presence: Presence::Optional {
            default: Some("false"),
        },
    },
];

static HELM_UNINSTALL_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "release",
        help: "Helm release name to uninstall.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "namespace",
        help: "Target Kubernetes namespace.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
];

static RELEASE_NS_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "release",
        help: "Helm release name.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "namespace",
        help: "Target Kubernetes namespace.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
];

static LIVE_SMOKE_ARGS: &[ArgumentDescriptor] = &[
    ArgumentDescriptor {
        name: "opt_in_live_cluster",
        help: "Explicit opt-in boolean required before touching a live cluster.",
        data_type: DataType::Bool,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "namespace",
        help: "Isolated ephemeral timestamped smoke namespace.",
        data_type: DataType::Text,
        presence: Presence::Required,
    },
    ArgumentDescriptor {
        name: "chart_dir",
        help: "Chart directory relative to configured chart_root.",
        data_type: DataType::Path,
        presence: Presence::Required,
    },
];

static MAC_NODE_CONFIG_ARGS: &[ArgumentDescriptor] = &[ArgumentDescriptor {
    name: "file",
    help: "Path to Mac node egress YAML configuration.",
    data_type: DataType::Path,
    presence: Presence::Required,
}];

static POD_GC_ARGS: &[ArgumentDescriptor] = &[ArgumentDescriptor {
    name: "file",
    help: "Optional pod-gc YAML configuration overriding default namespace and age floors.",
    data_type: DataType::Path,
    presence: Presence::Optional { default: None },
}];

static DESCRIPTORS: &[CommandDescriptor] = &[
    CommandDescriptor {
        name: "k3s.jetstream_configure",
        help: "Configure durable task and release streams on the private K3s JetStream broker.",
        arguments: &[ArgumentDescriptor {
            name: "file",
            help: "Path to the JetStream topology declaration.",
            data_type: DataType::Path,
            presence: Presence::Required,
        }],
    },
    CommandDescriptor {
        name: "k3s.orchestrator_dlq_list",
        help: "List durable forge-release-orchestrator dead-letter records stored in FORGE_DEFECTS.",
        arguments: &[ArgumentDescriptor {
            name: "limit",
            help: "Maximum number of dead-letter records to return (1..=256).",
            data_type: DataType::U64,
            presence: Presence::Optional { default: Some("50") },
        }],
    },
    CommandDescriptor {
        name: "k3s.host_service_control",
        help: "Control a replaced Mission Control host application service.",
        arguments: &[
            ArgumentDescriptor {
                name: "service",
                help: "Host service role: ci, mcp, or source-agent.",
                data_type: DataType::Text,
                presence: Presence::Required,
            },
            ArgumentDescriptor {
                name: "enabled",
                help: "Desired running and enabled state of the host application.",
                data_type: DataType::Bool,
                presence: Presence::Required,
            },
        ],
    },
    CommandDescriptor {
        name: "k3s.status",
        help: "Inspect host k3s systemd status, nodes, and CLI version.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "k3s.resources",
        help:
            "Inspect nodes, namespaces, storageclasses, pods, and services across all namespaces.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "k3s.agent_smoke_check",
        help: "Run fixed CLI and Git probes inside the selected agent smoke pod.",
        arguments: &[ArgumentDescriptor {
            name: "agent",
            help: "Agent smoke workspace identity (grok or agy).",
            data_type: DataType::Text,
            presence: Presence::Required,
        }],
    },
    CommandDescriptor {
        name: "k3s.namespaces",
        help: "Create or update baseline cluster namespaces cleanly over kubectl.",
        arguments: NAMESPACES_ARGS,
    },
    CommandDescriptor {
        name: "k3s.kubeconfig",
        help: "Read cluster kubeconfig via FsOps and rewrite loopback 127.0.0.1 to LAN API host.",
        arguments: KUBECONFIG_ARGS,
    },
    CommandDescriptor {
        name: "k3s.install",
        help: "Install single-node k3s server with explicit checksum and Ready node polling.",
        arguments: INSTALL_K3S_ARGS,
    },
    CommandDescriptor {
        name: "helm.install_cli",
        help: "Install Helm CLI via apt and GPG keyring without shell pipelines.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "runtime.release_stage",
        help: "Install the verified main role binary into a new Mission Control release directory.",
        arguments: RUNTIME_RELEASE_ARGS,
    },
    CommandDescriptor {
        name: "runtime.release_promote",
        help: "Promote verified main history and activate the role from its bound artifact claim.",
        arguments: &[
            RUNTIME_RELEASE_ARGS[0], RUNTIME_RELEASE_ARGS[1], RUNTIME_RELEASE_ARGS[2], RUNTIME_RELEASE_ARGS[3],
            ArgumentDescriptor { name: "main_action", help: "Protected main receipt action ID.", data_type: DataType::Text, presence: Presence::Required },
            ArgumentDescriptor { name: "claim_uid", help: "UID of the role artifact PVC.", data_type: DataType::Text, presence: Presence::Required },
            ArgumentDescriptor { name: "values", help: "Runtime role YAML.", data_type: DataType::Path, presence: Presence::Required },
        ],
    },
    CommandDescriptor {
        name: "runtime.release_verify_ci",
        help: "Verify the planner's exact main binary in a disposable K3s namespace and record confirmed cleanup.",
        arguments: &[
            ArgumentDescriptor {
                name: "main_action",
                help: "Protected full main verification action ID for the selected commit.",
                data_type: DataType::Text,
                presence: Presence::Required,
            },
            RUNTIME_RELEASE_ARGS[1],
            RUNTIME_RELEASE_ARGS[2],
            RUNTIME_RELEASE_ARGS[3],
        ],
    },
    CommandDescriptor {
        name: "postgres.manager_clean_draft",
        help: "Remove an unmounted claim or released volume left by the retired PostgreSQL manager draft.",
        arguments: &[ArgumentDescriptor {
            name: "claim_uid",
            help: "Expected UID of the abandoned claim.",
            data_type: DataType::Text,
            presence: Presence::Required,
        }],
    },
    CommandDescriptor {
        name: "postgres.manager_credentials",
        help: "Read the private PostgreSQL manager handoff from its namespace-scoped Secret.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "postgres.tcp_forward_plan",
        help: "Resolve the declared private PostgreSQL TCP route to its ready K3s Service.",
        arguments: TCP_FORWARD_ARGS,
    },
    CommandDescriptor {
        name: "postgres.tcp_forward_apply",
        help: "Install and activate the declared Mission Control PostgreSQL TCP socket.",
        arguments: TCP_FORWARD_ARGS,
    },
    CommandDescriptor {
        name: "postgres.host_fence",
        help: "Verify matching K3s data and stop the quiesced Mission Control PostgreSQL service.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "postgres.host_migrate",
        help: "Back up the quiesced Mission Control database and restore it to its PostgreSQL 16 K3s target.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "postgres.host_clients_stop",
        help: "Stop the Mission Control host services that use the legacy PostgreSQL database.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "k3s.postgres_render",
        help: "Render a declarative PostgreSQL file to SQL without connecting to the database.",
        arguments: &[ArgumentDescriptor {
            name: "file",
            help: "Path to YAML table definitions to render.",
            data_type: DataType::Path,
            presence: Presence::Required,
        }],
    },
    CommandDescriptor {
        name: "k3s.postgres_schema_preview",
        help: "Validate the declared schema pipeline or render one phase locally.",
        arguments: &[ArgumentDescriptor {
            name: "sql-root",
            help: "Root directory containing the declared Mission Control SQL files.",
            data_type: DataType::Path,
            presence: Presence::Optional {
                default: Some("src/resources/deploy/mission-control/sql"),
            },
        }],
    },
    CommandDescriptor {
        name: "k3s.postgres_schema_apply",
        help: "Apply the declared schema pipeline. Verify phases use a catalogue-sized timeout. A verify timeout after commit names the committed version and exits 2.",
        arguments: &[
            ArgumentDescriptor {
                name: "pod",
                help: "Name of the PostgreSQL 16 pod in the database namespace.",
                data_type: DataType::Text,
                presence: Presence::Required,
            },
            ArgumentDescriptor {
                name: "sql-root",
                help: "Root directory containing the declared Mission Control SQL files.",
                data_type: DataType::Path,
                presence: Presence::Optional {
                    default: Some("src/resources/deploy/mission-control/sql"),
                },
            },
        ],
    },
    CommandDescriptor {
        name: "k3s.postgres_sql",
        help: "Run a SQL or YAML script against PostgreSQL in the database namespace.",
        arguments: &[ArgumentDescriptor {
            name: "file",
            help: "Path to UTF-8 SQL or YAML containing tables or SQL and an optional database.",
            data_type: DataType::Path,
            presence: Presence::Required,
        }],
    },
    CommandDescriptor {
        name: "helm.postgres_plan",
        help: "Find the latest PostgreSQL chart and stage its lock, overrides, and render.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "helm.postgres_install",
        help: "Preflight and install the PostgreSQL release pinned by the chart lock.",
        arguments: NO_ARGS,
    },
    CommandDescriptor {
        name: "k3s.base_image_plan",
        help: "Render a pinned base image declaration locally.",
        arguments: BASE_IMAGE_ARGS,
    },
    CommandDescriptor {
        name: "k3s.base_image_build",
        help: "Build the declared OCI image and import it into the local K3s node.",
        arguments: BASE_IMAGE_BUILD_ARGS,
    },
    CommandDescriptor {
        name: "k3s.load_balancer_plan",
        help: "Validate the shared K3s Service and Cloudflare route declaration.",
        arguments: LOAD_BALANCER_PLAN_ARGS,
    },
    CommandDescriptor {
        name: "helm.template",
        help: "Render Helm chart manifests locally with validated arguments.",
        arguments: HELM_TEMPLATE_ARGS,
    },
    CommandDescriptor {
        name: "helm.upgrade_install",
        help: "Run dry-run preflight and install or upgrade a Helm release.",
        arguments: HELM_UPGRADE_INSTALL_ARGS,
    },
    CommandDescriptor {
        name: "helm.uninstall",
        help: "Uninstall a Helm release from an allowed namespace.",
        arguments: HELM_UNINSTALL_ARGS,
    },
    CommandDescriptor {
        name: "helm.status",
        help: "Inspect deployed Helm release status as structured JSON.",
        arguments: RELEASE_NS_ARGS,
    },
    CommandDescriptor {
        name: "helm.contract_check",
        help: "Lint and template a chart and verify Forge security, probe, and contract metadata.",
        arguments: HELM_TEMPLATE_ARGS,
    },
    CommandDescriptor {
        name: "k3s.service_health",
        help: "Inspect read-only deployed workload, pod, endpoint, and service-contract health.",
        arguments: RELEASE_NS_ARGS,
    },
    CommandDescriptor {
        name: "k3s.live_smoke",
        help: "Run gated ephemeral live-cluster smoke test with guaranteed namespace cleanup.",
        arguments: LIVE_SMOKE_ARGS,
    },
    CommandDescriptor {
        name: "k3s.mac_node_validate_config",
        help: "Validate Mac node Google Drive egress configuration and per-repo SSH deploy key rules.",
        arguments: MAC_NODE_CONFIG_ARGS,
    },
    CommandDescriptor {
        name: "k3s.pod_gc",
        help: "Reap aged terminal K3s pods across managed namespaces while protecting active pods.",
        arguments: POD_GC_ARGS,
    },
];

/// Static command descriptor catalog for `forge-k8s` operations.
#[derive(Clone, Copy, Debug, Default)]
pub struct K8sCommandCatalog;

impl DescribeCommand for K8sCommandCatalog {
    fn descriptors(&self) -> &'static [CommandDescriptor] {
        DESCRIPTORS
    }
}
