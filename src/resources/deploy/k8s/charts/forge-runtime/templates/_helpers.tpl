{{- define "forge-runtime.validateBaseImage" -}}
{{- if or (and (hasSuffix ":latest" .) (ne . "localhost/forge-base:latest")) (contains "@sha256:" .) (not (regexMatch "^localhost/forge-base:[A-Za-z0-9][A-Za-z0-9._-]*$" .)) -}}
{{- fail "the shared Forge base image must be localhost/forge-base:latest or another localhost/forge-base tag without a digest" -}}
{{- end -}}
{{- end -}}

{{- define "forge-runtime.validate" -}}
{{- $roles := dict "pg-proxy" (dict "namespace" "database" "binary" "forge-pg-proxy") "portal" (dict "namespace" "mission-control" "binary" "forge-ide-web-host") "ci" (dict "namespace" "cicd" "binary" "forge-ci-service") "mcp" (dict "namespace" "mission-control" "binary" "forge-mcp-db") "source-agent" (dict "namespace" "mission-control" "binary" "forge-agent") "event-relay" (dict "namespace" "cicd" "binary" "forge-event-relay") "branch-guardian" (dict "namespace" "cicd" "binary" "forge-branch-guardian") "github-observer" (dict "namespace" "cicd" "binary" "forge-github-observer") "github-ingress" (dict "namespace" "cicd" "binary" "forge-github-ingress") -}}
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
{{- $releases := dict "pg-proxy" "forge-pg-proxy" "ci" "forge-ci-planner" "event-relay" "forge-event-relay" "branch-guardian" "forge-branch-guardian" "github-observer" "forge-github-observer" "github-ingress" "forge-github-ingress" -}}
{{- if or (ne (get $releases .Values.role) .Release.Name) (ne $artifact.claim (printf "%s-artifacts" .Release.Name)) (not (regexMatch "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$" (default "" $artifact.claimUid))) -}}
{{- fail "select the bound artifact PVC for the declared runtime role" -}}
{{- end -}}
{{- else if $artifact.owned -}}
{{- if or (ne (default "" $artifact.binaryPath) "") (ne (default "" $artifact.commit) "") -}}
{{- fail "an owned PVC runtime selects /owned/latest and must not pin a host release path or commit" -}}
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
{{- if and (not $artifact.owned) (not (regexMatch "^[0-9a-f]{40}$" (default "" $artifact.commit))) -}}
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
{{- if eq .Values.role "branch-guardian" -}}
{{- $g := .Values.guardian | default dict -}}
{{- if $g.githubTokenSecret -}}
{{- if regexMatch "(workspace-writer|github-observer|github-ingress)" $g.githubTokenSecret -}}
{{- fail "branch-guardian githubTokenSecret must be an edge-only guardian Secret, never co-bundled with writer or ingress credentials" -}}
{{- end -}}
{{- end -}}
{{- range $cidr := ($g.githubCidrs | default list) -}}
{{- if or (not (regexMatch "^(([0-9]{1,3}\\.){3}[0-9]{1,3}/(2[0-9]|3[0-2])|[a-fA-F0-9:]+/128)$" $cidr)) (regexMatch "^(0\\.|10\\.|127\\.|169\\.254\\.|172\\.(1[6-9]|2[0-9]|3[01])\\.|192\\.168\\.)" $cidr) -}}
{{- fail "guardian.githubCidrs requires bounded public IPv4 /20-/32 or IPv6 /128 GitHub CIDRs" -}}
{{- end -}}
{{- end -}}
{{- range $cidr := ($g.runnerCidrs | default list) -}}
{{- if not (regexMatch "^([0-9.]+/32|[a-fA-F0-9:]+/128)$" $cidr) -}}
{{- fail "guardian.runnerCidrs requires explicit /32 or /128 endpoint addresses" -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if eq .Values.role "github-observer" -}}
{{- $obs := .Values.observer | default dict -}}
{{- if not (regexMatch "^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$" (default "" $obs.repository)) -}}
{{- fail "configure observer.repository as owner/repo" -}}
{{- end -}}
{{- if not (regexMatch "^[A-Za-z0-9_.-]{1,64}$" (default "" $obs.projectAlias)) -}}
{{- fail "configure observer.projectAlias" -}}
{{- end -}}
{{- if not (regexMatch "^https?://[A-Za-z0-9._:-]+$" (default "" $obs.dispatchBaseUrl)) -}}
{{- fail "configure observer.dispatchBaseUrl" -}}
{{- end -}}
{{- $port := int (default 0 $obs.dispatchPort) -}}
{{- if or (lt $port 1) (gt $port 65535) -}}
{{- fail "configure observer.dispatchPort between 1 and 65535" -}}
{{- end -}}
{{- $poll := int (default 15 $obs.pollIntervalSecs) -}}
{{- if or (lt $poll 1) (gt $poll 300) -}}
{{- fail "configure observer.pollIntervalSecs between 1 and 300" -}}
{{- end -}}
{{- $ghCidrs := $obs.githubCidrs | default list -}}
{{- if eq (len $ghCidrs) 0 -}}
{{- fail "configure observer.githubCidrs with bounded public GitHub API ranges" -}}
{{- end -}}
{{- range $cidr := $ghCidrs -}}
{{- if or (not (regexMatch "^(([0-9]{1,3}\\.){3}[0-9]{1,3}/(2[0-9]|3[0-2])|[a-fA-F0-9:]+/128)$" $cidr)) (regexMatch "^(0\\.|10\\.|127\\.|169\\.254\\.|172\\.(1[6-9]|2[0-9]|3[01])\\.|192\\.168\\.)" $cidr) -}}
{{- fail "observer.githubCidrs requires bounded public IPv4 /20-/32 or IPv6 /128 GitHub CIDRs" -}}
{{- end -}}
{{- end -}}
{{- $runnerCidrs := $obs.runnerCidrs | default list -}}
{{- if eq (len $runnerCidrs) 0 -}}
{{- fail "configure observer.runnerCidrs with explicit /32 or /128 runner endpoint addresses" -}}
{{- end -}}
{{- range $cidr := $runnerCidrs -}}
{{- if not (regexMatch "^([0-9.]+/32|[a-fA-F0-9:]+/128)$" $cidr) -}}
{{- fail "observer.runnerCidrs requires explicit /32 or /128 endpoint addresses" -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if eq .Values.role "github-ingress" -}}
{{- $ing := .Values.ingress | default dict -}}
{{- if not (regexMatch "^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$" (default "" $ing.repository)) -}}
{{- fail "configure ingress.repository as owner/repo" -}}
{{- end -}}
{{- if not (regexMatch "^[A-Za-z0-9_.-]{1,64}$" (default "" $ing.projectAlias)) -}}
{{- fail "configure ingress.projectAlias" -}}
{{- end -}}
{{- $listenPort := int (default 0 $ing.listenPort) -}}
{{- if ne $listenPort 18084 -}}
{{- fail "configure ingress.listenPort as 18084 to match role-readiness.yaml" -}}
{{- end -}}
{{- if not (regexMatch "^https?://[A-Za-z0-9._:-]+$" (default "" $ing.dispatchBaseUrl)) -}}
{{- fail "configure ingress.dispatchBaseUrl" -}}
{{- end -}}
{{- $dispPort := int (default 0 $ing.dispatchPort) -}}
{{- if or (lt $dispPort 1) (gt $dispPort 65535) -}}
{{- fail "configure ingress.dispatchPort between 1 and 65535" -}}
{{- end -}}
{{- $connCidrs := $ing.connectorCidrs | default list -}}
{{- if eq (len $connCidrs) 0 -}}
{{- fail "configure ingress.connectorCidrs with explicit /32 or /128 connector addresses" -}}
{{- end -}}
{{- range $cidr := $connCidrs -}}
{{- if not (regexMatch "^([0-9.]+/32|[a-fA-F0-9:]+/128)$" $cidr) -}}
{{- fail "ingress.connectorCidrs requires explicit /32 or /128 connector addresses" -}}
{{- end -}}
{{- end -}}
{{- $ingRunnerCidrs := $ing.runnerCidrs | default list -}}
{{- if eq (len $ingRunnerCidrs) 0 -}}
{{- fail "configure ingress.runnerCidrs with explicit /32 or /128 runner endpoint addresses" -}}
{{- end -}}
{{- range $cidr := $ingRunnerCidrs -}}
{{- if not (regexMatch "^([0-9.]+/32|[a-fA-F0-9:]+/128)$" $cidr) -}}
{{- fail "ingress.runnerCidrs requires explicit /32 or /128 endpoint addresses" -}}
{{- end -}}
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
{{- if and (eq .Values.role "source-agent") $artifact.owned -}}
{{- $source := default "" (index (default dict .Values.endpoint) "sourcePath") -}}
{{- if or (not (regexMatch "^/var/lib/homelab-forge/source-agent/[A-Za-z0-9][A-Za-z0-9._/-]*$" $source)) (contains "/opt/homelab-forge/releases" $source) -}}
{{- fail "pin the owned source-agent tree outside the legacy release directory" -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "forge-runtime.operatorSecret" -}}
{{- if eq .Values.role "ci" -}}
{{- printf "%s-credentials" .Release.Name -}}
{{- else if eq .Values.role "github-observer" -}}
{{- default (printf "%s-credentials" .Release.Name) ((.Values.observer | default dict).credentialsSecret) -}}
{{- else if eq .Values.role "github-ingress" -}}
{{- default (printf "%s-credentials" .Release.Name) ((.Values.ingress | default dict).credentialsSecret) -}}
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

{{/* Verify that a role's global release claim exists in its namespace:
     cicd owns the primary global release claims; non-cicd namespaces must have
     a matching read-only projection declared in ownedRelease.databaseProjection
     or ownedRelease.projections. */}}
{{- define "forge-runtime.validateGlobalReleaseClaim" -}}
{{- $root := .root -}}
{{- $ns := .namespace -}}
{{- $role := .role -}}
{{- $field := .field -}}
{{- $requireEnabled := default false .requireEnabled -}}
{{- $claim := required (printf "%s must name a global release claim" $field) .claim -}}
{{- $owned := $root.Values.ownedRelease | default dict -}}
{{- if eq $ns "cicd" -}}
{{- $allowed := list -}}
{{- if $owned.globalBinariesClaim -}}
{{- $allowed = append $allowed $owned.globalBinariesClaim -}}
{{- end -}}
{{- if $owned.globalWebClaim -}}
{{- $allowed = append $allowed $owned.globalWebClaim -}}
{{- end -}}
{{- range $v := values (($root.Values.proxyInfrastructure | default dict).distributionClaims | default dict) -}}
{{- $allowed = append $allowed $v -}}
{{- end -}}
{{- if not (has $claim $allowed) -}}
{{- fail (printf "role %q in namespace %q references undeclared %s %q (no matching claim in cicd)" $role $ns $field $claim) -}}
{{- end -}}
{{- else -}}
{{- $matched := false -}}
{{- $dbProj := $owned.databaseProjection | default dict -}}
{{- if and (eq (default "" $dbProj.namespace) $ns) (eq (default "" $dbProj.pvcName) $claim) (or (not $requireEnabled) (default false $dbProj.enabled)) -}}
{{- $matched = true -}}
{{- end -}}
{{- range $proj := ($owned.projections | default list) -}}
{{- if and (kindIs "map" $proj) (eq (default "" $proj.namespace) $ns) (eq (default "" $proj.pvcName) $claim) (or (not $requireEnabled) (default false $proj.enabled)) -}}
{{- $matched = true -}}
{{- end -}}
{{- end -}}
{{- if not $matched -}}
{{- fail (printf "role %q in namespace %q references undeclared %s %q (no matching projection declared in ownedRelease.databaseProjection or ownedRelease.projections for namespace %q)" $role $ns $field $claim $ns) -}}
{{- end -}}
{{- end -}}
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

{{- define "forge-runtime.verificationResultsPath" -}}
{{- $path := required "configure proxyInfrastructure.verificationResultsPath" .Values.proxyInfrastructure.verificationResultsPath -}}
{{- if or (not (hasPrefix "/" $path)) (contains ".." $path) (contains "/mnt/data" $path) (eq $path "/") -}}
{{- fail "verificationResultsPath must be a clean absolute host path outside /mnt/data" -}}
{{- end -}}
{{- $path -}}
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
((has({{ $spec }}.volumes) && {{ $spec }}.volumes.exists(v, (has(v.secret) && has(v.secret.secretName) && {{ replace "NAME" "v.secret.secretName" $pred }}) || (has(v.projected) && has(v.projected.sources) && v.projected.sources.exists(s, has(s.secret) && has(s.secret.name) && {{ replace "NAME" "s.secret.name" $pred }})))) || (has({{ $spec }}.containers) && {{ $spec }}.containers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && has(e.valueFrom.secretKeyRef.name) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && has(ef.secretRef.name) && {{ replace "NAME" "ef.secretRef.name" $pred }})))) || (has({{ $spec }}.initContainers) && {{ $spec }}.initContainers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && has(e.valueFrom.secretKeyRef.name) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && has(ef.secretRef.name) && {{ replace "NAME" "ef.secretRef.name" $pred }})))) || (has({{ $spec }}.ephemeralContainers) && {{ $spec }}.ephemeralContainers.exists(c, (has(c.env) && c.env.exists(e, has(e.valueFrom) && has(e.valueFrom.secretKeyRef) && has(e.valueFrom.secretKeyRef.name) && {{ replace "NAME" "e.valueFrom.secretKeyRef.name" $pred }})) || (has(c.envFrom) && c.envFrom.exists(ef, has(ef.secretRef) && has(ef.secretRef.name) && {{ replace "NAME" "ef.secretRef.name" $pred }})))))
{{- end -}}
