{{- define "forge-runtime.validateBaseImage" -}}
{{- if or (and (hasSuffix ":latest" .) (ne . "localhost/forge-base:latest")) (contains "@sha256:" .) (not (regexMatch "^localhost/forge-base:[A-Za-z0-9][A-Za-z0-9._-]*$" .)) -}}
{{- fail "the shared Forge base image must be localhost/forge-base:latest or another localhost/forge-base tag without a digest" -}}
{{- end -}}
{{- end -}}

{{- define "forge-runtime.validate" -}}
{{- $roles := dict "pg-proxy" (dict "namespace" "database" "binary" "forge-pg-proxy") "portal" (dict "namespace" "mission-control" "binary" "forge-ide-web-host") "ci" (dict "namespace" "cicd" "binary" "forge-ci-service") "mcp" (dict "namespace" "mission-control" "binary" "forge-mcp-db") "source-agent" (dict "namespace" "mission-control" "binary" "forge-agent") "event-relay" (dict "namespace" "cicd" "binary" "forge-event-relay") -}}
{{- $role := get $roles (default "" .Values.role) -}}
{{- if not $role -}}
{{- fail "unsupported FORGE_ROLE" -}}
{{- end -}}
{{- if ne .Release.Namespace $role.namespace -}}
{{- fail "FORGE_ROLE does not match its configured namespace" -}}
{{- end -}}
{{- if and (eq .Values.role "ci") (eq .Release.Name "forge-ci") -}}
{{- fail "the forge-ci release uses the native CI execution chart" -}}
{{- end -}}
{{- include "forge-runtime.validateBaseImage" (default "" .Values.image) -}}
{{- $artifact := default .Values.release .Values.preview -}}
{{- if .Values.preview -}}
{{- if or .Values.release (ne .Values.role "ci") (ne .Release.Name "forge-ci-preview") -}}
{{- fail "a preview artifact is only allowed in the isolated forge-ci-preview release" -}}
{{- end -}}
{{- if not (regexMatch "^refs/heads/feature/[a-z0-9][a-z0-9-]*$" (default "" $artifact.sourceRef)) -}}
{{- fail "the CI preview must name its feature branch" -}}
{{- end -}}
{{- if not (regexMatch "^/mnt/data/homelab-build/forge-ci-preview-[a-zA-Z0-9-]+/output/target/release/forge-ci-service$" (default "" $artifact.binaryPath)) -}}
{{- fail "use an isolated CI preview build directory" -}}
{{- end -}}
{{- else -}}
{{- $artifact = required "specify the reviewed main release containing the role binary" $artifact -}}
{{- if ne $artifact.sourceRef "refs/heads/main" -}}
{{- fail "the runtime release must come from main" -}}
{{- end -}}
{{- if $artifact.claim -}}
{{- $releases := dict "pg-proxy" "forge-pg-proxy" "ci" "forge-ci-planner" "event-relay" "forge-event-relay" -}}
{{- if or (ne (get $releases .Values.role) .Release.Name) (ne $artifact.claim (printf "%s-artifacts" .Release.Name)) (not (regexMatch "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$" (default "" $artifact.claimUid))) -}}
{{- fail "select the bound artifact PVC for the declared runtime role" -}}
{{- end -}}
{{- else -}}
{{- $binary := printf "^/opt/homelab-forge/releases/[A-Za-z0-9][A-Za-z0-9._-]*/bin/%s$" $role.binary -}}
{{- if eq .Values.role "mcp" -}}
{{- $binary = "^/opt/homelab-forge/mcp/releases/[A-Za-z0-9][A-Za-z0-9._-]*/forge-mcp-db$" -}}
{{- end -}}
{{- if not (regexMatch $binary (default "" $artifact.binaryPath)) -}}
{{- fail "use the immutable release directory and the executable for the selected role" -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{40}$" (default "" $artifact.commit)) -}}
{{- fail "the Forge runtime artifact must identify an exact source commit" -}}
{{- end -}}
{{- if and $artifact.sha256 (not (regexMatch "^[0-9a-f]{64}$" (default "" $artifact.sha256))) -}}
{{- fail "the Forge runtime binary SHA-256 checksum is malformed" -}}
{{- end -}}
{{- if eq .Values.role "event-relay" -}}
{{- $relay := .Values.relay | default dict -}}
{{- if not (and (kindIs "string" $relay.owner) (ne (trim $relay.owner) "")) -}}
{{- fail "configure the enrolled PostgreSQL owner for the relay" -}}
{{- end -}}
{{- end -}}
{{- if eq .Values.role "portal" -}}
{{- if and .Values.portal.assetsManifestSha256 (not (regexMatch "^[0-9a-f]{64}$" (default "" .Values.portal.assetsManifestSha256))) -}}
{{- fail "the portal asset manifest SHA-256 checksum is malformed" -}}
{{- end -}}
{{- $portalBridge := default "" .Values.portal.bridgeImage -}}
{{- if or (hasSuffix ":latest" $portalBridge) (not (regexMatch "^docker[.]io/library/haproxy:[A-Za-z0-9][A-Za-z0-9._-]*$" $portalBridge)) -}}
{{- fail "the portal tunnel bridge requires a version-tagged HAProxy image (never :latest)" -}}
{{- end -}}
{{- $configMounted := false -}}
{{- range .Values.portal.files -}}
{{- if not (regexMatch "^/etc/homelab-forge/web/[A-Za-z0-9][A-Za-z0-9._-]*$" (default "" .path)) -}}
{{- fail "mount individual files from the selected portal configuration directory" -}}
{{- end -}}
{{- if eq .path $.Values.portal.configPath -}}
{{- $configMounted = true -}}
{{- end -}}
{{- end -}}
{{- if not $configMounted -}}
{{- fail "mount the selected portal configuration file" -}}
{{- end -}}
{{- end -}}
{{- if has .Values.role (list "mcp" "source-agent") -}}
{{- if ne .Release.Name (printf "forge-%s" .Values.role) -}}
{{- fail "use the named Forge release for the existing loopback endpoint" -}}
{{- end -}}
{{- $epBridge := default "" .Values.endpoint.bridgeImage -}}
{{- if or (hasSuffix ":latest" $epBridge) (not (regexMatch "^docker[.]io/library/haproxy:[A-Za-z0-9][A-Za-z0-9._-]*$" $epBridge)) -}}
{{- fail "the endpoint bridge requires a version-tagged HAProxy image (never :latest)" -}}
{{- end -}}
{{- if and (eq .Values.role "source-agent") (not (regexMatch "^/etc/homelab-forge/agent/server-[A-Za-z0-9-]+[.]json$" (default "" .Values.endpoint.configPath))) -}}
{{- fail "pin the existing source agent configuration file" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "forge-runtime.operatorSecret" -}}
{{- if eq .Values.role "ci" -}}
{{- printf "%s-credentials" .Release.Name -}}
{{- else -}}
{{- required "configure the pg-proxy credentials Secret" .Values.postgres.credentialsSecret -}}
{{- end -}}
{{- end -}}

{{/* The shared publisher cannot be backed by an agent-owned checkout or evidence claim. */}}
{{- define "forge-runtime.distributionClaim" -}}
{{- $claim := required "configure the shared binary distribution claim" .Values.proxyInfrastructure.distributionClaim -}}
{{- if regexMatch "^forge-(agy|codex|grok|muse)-(proxy-smoke-workspace|writer-evidence)$" $claim -}}
{{- fail "agent-owned claims cannot provide the shared binary distribution" -}}
{{- end -}}
{{- $declared := values (.Values.proxyInfrastructure.distributionClaims | default dict) -}}
{{- if not (has $claim $declared) -}}
{{- fail "distributionClaim must name one of the declared distribution stage claims (proxyInfrastructure.distributionClaims)" -}}
{{- end -}}
{{- $claim -}}
{{- end -}}

{{- define "forge-runtime.proxyBootstrapSubPath" -}}
{{- $subPath := required "configure proxyInfrastructure.proxyBootstrapSubPath" .Values.proxyInfrastructure.proxyBootstrapSubPath -}}
{{- if or (hasPrefix "/" $subPath) (contains ".." $subPath) (ne (base $subPath) "forge-proxy-bootstrap") -}}
{{- fail "proxyBootstrapSubPath must be a clean relative path under /distribution ending in forge-proxy-bootstrap" -}}
{{- end -}}
{{- $subPath -}}
{{- end -}}

{{- define "forge-runtime.workspaceControlSubPath" -}}
{{- $subPath := required "configure proxyInfrastructure.workspaceControlSubPath" .Values.proxyInfrastructure.workspaceControlSubPath -}}
{{- if or (hasPrefix "/" $subPath) (contains ".." $subPath) (ne (base $subPath) "forge-workspace-control") -}}
{{- fail "workspaceControlSubPath must be a clean relative path under /distribution ending in forge-workspace-control" -}}
{{- end -}}
{{- $subPath -}}
{{- end -}}

{{- define "forge-runtime.validateInteractiveAgents" -}}
{{- range (.Values.proxyInfrastructure.interactiveAgents | default list) -}}
{{- if not (has . (list "codex" "muse")) -}}
{{- fail (printf "unsupported interactive workbench agent %q (only codex and muse are eligible)" .) -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{/* CEL predicate matching any Kubernetes Secret reference across direct volumes,
     projected volumes, env.valueFrom.secretKeyRef, and envFrom.secretRef on all
     container lists (containers, initContainers, ephemeralContainers). */}}
{{- define "forge-runtime.secretRefCheck" -}}
{{- $spec := .spec -}}
{{- $pred := .pred -}}
((has({{ $spec }}.volumes) && {{ $spec }}.volumes.exists(v, (has(v.secret) && {{ replace "NAME" "v.secret.secretName" $pred }}) || (has(v.projected) && has(v.projected.sources) && v.projected.sources.exists(s, has(s.secret) && {{ replace "NAME" "s.secret.name" $pred }})))) || (has({{ $spec }}.containers) && {{ $spec }}.containers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && {{ replace "NAME" "ef.secretRef.name" $pred }})))) || (has({{ $spec }}.initContainers) && {{ $spec }}.initContainers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && {{ replace "NAME" "ef.secretRef.name" $pred }})))) || (has({{ $spec }}.ephemeralContainers) && {{ $spec }}.ephemeralContainers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && {{ replace "NAME" "ef.secretRef.name" $pred }})))))
{{- end -}}
