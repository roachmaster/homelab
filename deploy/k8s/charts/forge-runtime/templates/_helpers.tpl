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
{{- $release := required "specify the reviewed main release containing the role binary" .Values.release -}}
{{- if or (ne $release.sourceRef "refs/heads/main") (not (regexMatch "^[0-9a-f]{40}$" (default "" $release.commit))) -}}
{{- fail "the Forge runtime release must identify an exact main commit" -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{64}$" (default "" $release.sha256)) -}}
{{- fail "the main-release binary requires a SHA-256 checksum" -}}
{{- end -}}
{{- if not (regexMatch (printf "^/opt/homelab-forge/releases/[A-Za-z0-9][A-Za-z0-9._-]*/bin/%s$" $role.binary) (default "" $release.binaryPath)) -}}
{{- fail "use the immutable release directory and the executable for the selected role" -}}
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
