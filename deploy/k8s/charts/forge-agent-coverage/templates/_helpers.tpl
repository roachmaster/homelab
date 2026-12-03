{{- define "forge-agent-coverage.crate" -}}
{{- $grok := list "forge-work-publication" "forge-clients" "forge-mcp-db" "forge-mcp-host" "forge-studio" "forge-mcp" -}}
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
