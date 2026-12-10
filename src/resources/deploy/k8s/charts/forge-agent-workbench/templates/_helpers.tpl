{{- define "forge-agent-workbench.validate" -}}
{{- if ne .Release.Namespace "cicd" -}}
{{- fail "Forge agent workbenches belong in cicd" -}}
{{- end -}}
{{- $agent := required "specify workbench agent (codex or muse)" .Values.agent -}}
{{- if not (has $agent (list "codex" "muse")) -}}
{{- fail "interactive workbenches are only supported for codex and muse (agy and grok remain headless-Job-only)" -}}
{{- end -}}
{{- $expectedRelease := printf "forge-%s-workbench" $agent -}}
{{- if ne .Release.Name $expectedRelease -}}
{{- fail (printf "release name must match %s" $expectedRelease) -}}
{{- end -}}
{{- $expectedBranch := printf "feature/%s" $agent -}}
{{- $branch := default $expectedBranch .Values.branch -}}
{{- if ne $branch $expectedBranch -}}
{{- fail "workbench branch must match the agent's assigned feature/<agent> branch" -}}
{{- end -}}
{{- $image := required "specify the shared Forge base image" .Values.image -}}
{{- if or (and (hasSuffix ":latest" $image) (ne $image "localhost/forge-base:latest")) (contains "@sha256:" $image) (not (regexMatch "^localhost/forge-base:[A-Za-z0-9][A-Za-z0-9._-]*$" $image)) -}}
{{- fail "image must be localhost/forge-base:latest or another localhost/forge-base tag without a digest" -}}
{{- end -}}
{{- $expectedClaim := printf "forge-%s-proxy-smoke-workspace" $agent -}}
{{- $workspaceClaim := default $expectedClaim .Values.workspaceClaim -}}
{{- if ne $workspaceClaim $expectedClaim -}}
{{- fail "workbench must mount only its own agent's persistent workspace PVC" -}}
{{- end -}}
{{- if .Values.mountDistribution -}}
{{- $distClaim := required "specify distributionClaim when mountDistribution is enabled" .Values.distributionClaim -}}
{{- if regexMatch "^forge-(agy|codex|grok|muse)-(proxy-smoke-workspace|writer-evidence)$" $distClaim -}}
{{- fail "agent-owned claims cannot provide the shared binary distribution" -}}
{{- end -}}
{{- end -}}
{{- end -}}
