{{- define "forge-runtime.validate" -}}
{{- if ne .Values.role "pg-proxy" -}}
{{- fail "unsupported FORGE_ROLE" -}}
{{- end -}}
{{- if ne .Release.Namespace "database" -}}
{{- fail "the pg-proxy role must run in the database namespace" -}}
{{- end -}}
{{- if not (regexMatch "^localhost/forge-base@sha256:[0-9a-f]{64}$" (default "" .Values.image)) -}}
{{- fail "the shared Forge base image must be pinned by manifest digest" -}}
{{- end -}}
{{- $release := required "specify the reviewed main release containing forge-pg-proxy" .Values.release -}}
{{- if or (ne $release.sourceRef "refs/heads/main") (not (regexMatch "^[0-9a-f]{40}$" (default "" $release.commit))) -}}
{{- fail "the Forge runtime release must identify an exact main commit" -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{64}$" (default "" $release.sha256)) -}}
{{- fail "the main-release binary requires a SHA-256 checksum" -}}
{{- end -}}
{{- if not (regexMatch "^/opt/homelab-forge/releases/[A-Za-z0-9][A-Za-z0-9._-]*/bin/forge-pg-proxy$" (default "" $release.binaryPath)) -}}
{{- fail "use the immutable release directory and the forge-pg-proxy executable" -}}
{{- end -}}
{{- end -}}
