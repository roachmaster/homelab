{{- define "forge-hello.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "forge-hello.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := include "forge-hello.name" . -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "forge-hello.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | quote }}
{{ include "forge-hello.selectorLabels" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service | quote }}
{{- end -}}

{{- define "forge-hello.selectorLabels" -}}
app.kubernetes.io/name: {{ include "forge-hello.name" . | quote }}
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end -}}

{{- define "forge-hello.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "forge-hello.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "forge-hello.image" -}}
{{- $digest := required "image.digest (@sha256:...) must be specified; mutable tags like :latest are forbidden" .Values.image.digest -}}
{{- printf "%s@%s" .Values.image.repository $digest -}}
{{- end -}}

{{- define "forge-hello.contractAnnotations" -}}
forge.mission-control/contract-version: {{ .Values.contract.schemaVersion | quote }}
forge.mission-control/release-id: {{ .Values.release.id | quote }}
{{- end -}}
