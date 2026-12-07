{{- define "forge-agent-coverage.crate" -}}
{{- $grok := list "forge-work-publication" "forge-clients" "forge-mcp-db" "forge-mcp-host" "forge-studio" "forge-mcp" "forge-postgres" -}}
{{- $agy := list "forge-work-worker" "forge-ci-verifier" "forge-asset-cook" "forge-agent-driver" "forge-services" "forge-host" "forge-design-forge" "forge-postgres" -}}
{{- $assignments := dict "grok" $grok "agy" $agy -}}
{{- $agent := default "" .Values.agent -}}
{{- if not (hasKey $assignments $agent) -}}
{{- fail "coverage requires a known agent" -}}
{{- end -}}
{{- $allowed := get $assignments $agent -}}
{{- $crate := default (first $allowed) .Values.crate -}}
{{- if not (has $crate $allowed) -}}
{{- fail "coverage crate must be assigned to the selected agent" -}}
{{- end -}}
{{- $crate -}}
{{- end -}}

{{- define "forge-agent-coverage.package" -}}
{{- $packages := dict
    "forge-asset-cook" "forge-asset-pipeline"
    "forge-agent-driver" "forge-agent"
    "forge-ci-verifier" "forge-ci"
    "forge-design-forge" "forge-doc-tools"
    "forge-mcp-db" "forge-mcp"
    "forge-mcp-host" "forge-mcp"
    "forge-services" "forge-host"
    "forge-work-publication" "forge-work"
    "forge-work-worker" "forge-work"
-}}
{{- default . (get $packages .) -}}
{{- end -}}

{{- define "forge-agent-coverage.sourceDir" -}}
{{- $directories := dict
    "forge-asset-cook" "game/forge-asset-pipeline"
    "forge-studio" "studio/forge-studio"
    "forge-agent-driver" "authoring/forge-agent/src/driver"
    "forge-ci-verifier" "control-plane/forge-ci/src/verifier"
    "forge-clients" "kernel/forge-clients"
    "forge-design-forge" "authoring/forge-doc-tools/src/design_forge"
    "forge-host" "control-plane/forge-host/src/host"
    "forge-mcp" "control-plane/forge-mcp/src/api"
    "forge-mcp-db" "control-plane/forge-mcp/src/db"
    "forge-mcp-host" "control-plane/forge-mcp/src/host"
    "forge-postgres" "runtime/forge-postgres"
    "forge-services" "control-plane/forge-host/src/services"
    "forge-work-publication" "runtime/forge-work/publication"
    "forge-work-worker" "runtime/forge-work/worker"
-}}
{{- default . (get $directories .) -}}
{{- end -}}

{{- define "forge-agent-coverage.startDelay" -}}
{{- $seconds := "0" -}}
{{- if hasKey .Values "startDelaySeconds" -}}
{{- $seconds = toString .Values.startDelaySeconds -}}
{{- end -}}
{{- if or (not (regexMatch "^(0|[1-9][0-9]{0,4})$" $seconds)) (gt (int $seconds) 86400) -}}
{{- fail "startDelaySeconds must be a whole number between 0 and 86400" -}}
{{- end -}}
{{- if and (eq .Values.phase "login") (ne $seconds "0") -}}
{{- fail "interactive login must start immediately" -}}
{{- end -}}
{{- $seconds -}}
{{- end -}}

{{- define "forge-agent-coverage.wait" -}}
- name: wait-for-start
  image: {{ .image | quote }}
  imagePullPolicy: Never
  command: {{ list "/usr/bin/sleep" (toString .seconds) | toJson }}
  securityContext:
    allowPrivilegeEscalation: false
    readOnlyRootFilesystem: true
    capabilities: {drop: [ALL]}
  resources:
    requests: {cpu: 5m, memory: 8Mi}
    limits: {cpu: 50m, memory: 16Mi}
{{- end -}}
