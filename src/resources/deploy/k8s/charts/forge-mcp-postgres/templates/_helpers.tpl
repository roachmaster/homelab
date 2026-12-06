{{- define "forge-mcp-postgres.serviceHost" -}}
{{- printf "%s.%s.svc" .Values.postgres.service .Release.Namespace -}}
{{- end -}}
{{- define "forge-mcp-postgres.credentials" -}}
{{- printf "%s-db-credentials" .Release.Name -}}
{{- end -}}
{{- define "forge-mcp-postgres.selector" -}}
app.kubernetes.io/name: forge-mcp-postgres
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end -}}
