{{- define "forge-runtime.validate" -}}
{{- $roles := dict "pg-proxy" (dict "namespace" "database" "binary" "forge-pg-proxy") "portal" (dict "namespace" "mission-control" "binary" "forge-ide-web-host") "ci" (dict "namespace" "cicd" "binary" "forge-ci-service") -}}
{{- $role := get $roles (default "" .Values.role) -}}
{{- if not $role -}}
{{- fail "unsupported FORGE_ROLE" -}}
{{- end -}}
{{- if ne .Release.Namespace $role.namespace -}}
{{- fail "FORGE_ROLE does not match its configured namespace" -}}
{{- end -}}
{{- if not (regexMatch "^localhost/forge-base@sha256:[0-9a-f]{64}$" (default "" .Values.image)) -}}
{{- fail "the shared Forge base image must be pinned by manifest digest" -}}
{{- end -}}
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
{{- if not (regexMatch (printf "^/opt/homelab-forge/releases/[A-Za-z0-9][A-Za-z0-9._-]*/bin/%s$" $role.binary) (default "" $artifact.binaryPath)) -}}
{{- fail "use the immutable release directory and the executable for the selected role" -}}
{{- end -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{40}$" (default "" $artifact.commit)) -}}
{{- fail "the Forge runtime artifact must identify an exact source commit" -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{64}$" (default "" $artifact.sha256)) -}}
{{- fail "the Forge runtime binary requires a SHA-256 checksum" -}}
{{- end -}}
{{- if eq .Values.role "portal" -}}
{{- if not (regexMatch "^[0-9a-f]{64}$" (default "" .Values.portal.assetsManifestSha256)) -}}
{{- fail "the portal asset manifest requires a SHA-256 checksum" -}}
{{- end -}}
{{- if not (regexMatch "^docker[.]io/library/haproxy:[A-Za-z0-9._-]+@sha256:[0-9a-f]{64}$" (default "" .Values.portal.bridgeImage)) -}}
{{- fail "the portal tunnel bridge requires a digest-pinned HAProxy image" -}}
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
{{- end -}}

{{- define "forge-runtime.operatorSecret" -}}
{{- if eq .Values.role "ci" -}}
{{- printf "%s-credentials" .Release.Name -}}
{{- else -}}
{{- required "configure the pg-proxy credentials Secret" .Values.postgres.credentialsSecret -}}
{{- end -}}
{{- end -}}
