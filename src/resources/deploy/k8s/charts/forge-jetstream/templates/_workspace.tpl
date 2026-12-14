{{- define "forge-jetstream.workspace-users" -}}
{{- range $agent := (.Files.Get "files/workspace-agents.json" | fromJsonArray) }}
{
  user: "workspace-{{ $agent }}"
  password: $FORGE_JS_WORKSPACE_{{ upper $agent }}_PASSWORD
  permissions: {
    publish: ["$JS.API.STREAM.INFO.FORGE_WORKSPACES", "$JS.API.CONSUMER.INFO.FORGE_WORKSPACES.{{ $agent }}", "$JS.API.CONSUMER.MSG.NEXT.FORGE_WORKSPACES.{{ $agent }}", "$JS.ACK.FORGE_WORKSPACES.{{ $agent }}.>", "$JS.API.CONSUMER.INFO.FORGE_WORKSPACES.pvc-ready-{{ $agent }}", "$JS.API.CONSUMER.MSG.NEXT.FORGE_WORKSPACES.pvc-ready-{{ $agent }}", "$JS.ACK.FORGE_WORKSPACES.pvc-ready-{{ $agent }}.>", "forge.workspaces.pvc-ready.{{ $agent }}", "forge.workspaces.pr-ready.{{ $agent }}"]
    subscribe: ["_INBOX.FORGE.WORKSPACE.{{ upper $agent }}.>"]
  }
}
{{- end }}
{{- end }}
{{- define "forge-jetstream.all-release-roles" -}}
{{- $all := .Files.Get "files/release-roles.json" | fromJsonArray -}}
{{- range $extra := (.Files.Get "files/owned-release-consumers.json" | fromJsonArray) -}}
{{- $all = append $all $extra -}}
{{- end -}}
{{- $all | toJson -}}
{{- end }}
{{- define "forge-jetstream.release-users" -}}
{{- range $target := (include "forge-jetstream.all-release-roles" . | fromJsonArray) }}
{{- $role := $target.name }}
{
  user: "release-{{ $role }}"
  password: $FORGE_JS_RELEASE_{{ $role | replace "-" "_" | upper }}_PASSWORD
  permissions: {
    publish: ["$JS.API.STREAM.INFO.FORGE_RELEASES", "$JS.API.CONSUMER.INFO.FORGE_RELEASES.{{ $role }}", "$JS.API.CONSUMER.MSG.NEXT.FORGE_RELEASES.{{ $role }}", "$JS.ACK.FORGE_RELEASES.{{ $role }}.>"]
    subscribe: ["_INBOX.FORGE.RELEASE.{{ upper $role }}.>", "_INBOX.stager.{{ $role }}.>"]
  }
}
{{- end }}
{{- end }}
{{- define "forge-jetstream.roles" -}}
{{- $roles := list "admin" "publisher" "worker" "guardian" "orchestrator" -}}
{{- $roles = append $roles "release-recovery-responder" -}}
{{- range $agent := (.Files.Get "files/workspace-agents.json" | fromJsonArray) -}}
{{- $roles = append $roles (printf "workspace-%s" $agent) -}}
{{- end -}}
{{- range $role := (include "forge-jetstream.all-release-roles" . | fromJsonArray) -}}
{{- $roles = append $roles (printf "release-%s" $role.name) -}}
{{- end -}}
{{- $roles | toJson -}}
{{- end }}
{{- define "forge-jetstream.server-config" -}}
{{- .Files.Get "files/nats-server.conf" | replace "# workspace subscriber accounts" (include "forge-jetstream.workspace-users" .) | replace "# release subscriber accounts" (include "forge-jetstream.release-users" .) | trimSuffix "\n" -}}
{{- end }}
