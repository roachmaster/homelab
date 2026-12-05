{{- define "forge-jetstream.workspace-users" -}}
{{- range $agent := (.Files.Get "files/workspace-agents.json" | fromJsonArray) }}
{
  user: "workspace-{{ $agent }}"
  password: $FORGE_JS_WORKSPACE_{{ upper $agent }}_PASSWORD
  permissions: {
    publish: ["$JS.API.STREAM.INFO.FORGE_WORKSPACES", "$JS.API.CONSUMER.INFO.FORGE_WORKSPACES.{{ $agent }}", "$JS.API.CONSUMER.MSG.NEXT.FORGE_WORKSPACES.{{ $agent }}", "$JS.ACK.FORGE_WORKSPACES.{{ $agent }}.>"]
    subscribe: ["_INBOX.FORGE.WORKSPACE.{{ upper $agent }}.>"]
  }
}
{{- end }}
{{- end }}
{{- define "forge-jetstream.roles" -}}
{{- $roles := list "admin" "publisher" "worker" "release" -}}
{{- range $agent := (.Files.Get "files/workspace-agents.json" | fromJsonArray) -}}
{{- $roles = append $roles (printf "workspace-%s" $agent) -}}
{{- end -}}
{{- $roles | toJson -}}
{{- end }}
{{- define "forge-jetstream.server-config" -}}
{{- .Files.Get "files/nats-server.conf" | replace "# workspace subscriber accounts" (include "forge-jetstream.workspace-users" .) | trimSuffix "\n" -}}
{{- end }}
