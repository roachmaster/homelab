{{- define "forge-runtime.workspaceWriterSpec" -}}
{{- $agent := .agent -}}
{{- $security := dict "allowPrivilegeEscalation" false "readOnlyRootFilesystem" true "capabilities" (dict "drop" (list "ALL")) -}}
{{/* The writer runs the agent CLI, whose shell sandbox (bwrap) must create a user namespace. Hosts with AppArmor-restricted unprivileged user namespaces refuse that for a fully confined process, so the writer alone gets SYS_ADMIN plus unconfined seccomp and AppArmor profiles (AppArmor confinement also blocks bwrap at the mount-propagation step: Failed to make / slave); the init containers keep the locked-down profile. The Muse additionally needs two more layers, proven in its pod on 2026-12-06: bwrap configuring its loopback interface fails with RTM_NEWADDR Operation not permitted for a uid-1000 process (capabilities do not attach to non-root processes, so NET_ADMIN or privileged alone do not help), and Ubuntu's apparmor_restrict_unprivileged_userns mediation denies the user-namespace creation itself. Running the muse writer as root with a privileged container removes both: user-namespace creation by root is not unprivileged, and capabilities attach. The other agents' CLIs sandbox differently and keep the confined profile. */}}
{{- $writerSecurity := dict "allowPrivilegeEscalation" true "readOnlyRootFilesystem" true "seccompProfile" (dict "type" "Unconfined") "appArmorProfile" (dict "type" "Unconfined") "capabilities" (dict "drop" (list "ALL") "add" (list "SYS_ADMIN")) -}}
{{- if eq $agent "muse" -}}
{{- $writerSecurity = dict "allowPrivilegeEscalation" true "privileged" true "readOnlyRootFilesystem" true "seccompProfile" (dict "type" "Unconfined") "appArmorProfile" (dict "type" "Unconfined") "capabilities" (dict "drop" (list "ALL") "add" (list "SYS_ADMIN" "NET_ADMIN")) -}}
{{- end -}}
{{- $identity := list (dict "name" "FORGE_ROLE" "value" "workspace-job") (dict "name" "FORGE_AGENT" "value" $agent) -}}
{{- range $env, $field := dict "FORGE_JOB_LEASE" "metadata.labels['forge.thedevex.com/workspace-lease']" "FORGE_JOB_UID" "metadata.labels['batch.kubernetes.io/controller-uid']" "FORGE_POD_UID" "metadata.uid" "FORGE_JOB_ACTION" "metadata.annotations['forge.thedevex.com/workspace-action']" -}}
{{- $identity = append $identity (dict "name" $env "valueFrom" (dict "fieldRef" (dict "apiVersion" "v1" "fieldPath" $field))) -}}
{{- end -}}
restartPolicy: Never
serviceAccountName: default
automountServiceAccountToken: false
enableServiceLinks: false
securityContext:
{{- if eq $agent "muse" }}
  runAsUser: 0
  runAsGroup: 0
  runAsNonRoot: false
  fsGroup: 0
{{- else }}
  runAsUser: 1000
  runAsGroup: 1000
  runAsNonRoot: true
  fsGroup: 1000
{{- end }}
  fsGroupChangePolicy: OnRootMismatch
  seccompProfile: {type: RuntimeDefault}
initContainers:
  - name: stage-writer-tools
    image: {{ .image | quote }}
    imagePullPolicy: Never
    command:
      - /usr/bin/install
      - -m
      - "0555"
      - {{ printf "/distribution/%s" .bootstrapSubPath | quote }}
      - /run/forge-tools/forge-proxy-bootstrap
    env:
      - {name: FORGE_AGENT, value: {{ $agent | quote }}}
      - {name: FORGE_AGENT_BRANCH, value: {{ printf "feature/%s" $agent | quote }}}
    securityContext: {{ $security | toJson }}
    resources: {requests: {cpu: 10m, memory: 16Mi}, limits: {cpu: 200m, memory: 128Mi}}
    volumeMounts:
      - {name: distribution, mountPath: /distribution, readOnly: true}
      - {name: tools, mountPath: /run/forge-tools}
  - name: verify-writer
    image: {{ .image | quote }}
    imagePullPolicy: Never
    command: ["/run/forge-tools/forge-proxy-bootstrap", "--writer"]
    env:
      - {name: FORGE_AGENT, value: {{ $agent | quote }}}
      - {name: FORGE_AGENT_BRANCH, value: {{ printf "feature/%s" $agent | quote }}}
    securityContext: {{ $security | toJson }}
    resources: {requests: {cpu: 20m, memory: 32Mi}, limits: {cpu: "1", memory: 256Mi}}
    volumeMounts:
      - {name: tools, mountPath: /run/forge-tools, readOnly: true}
      - {name: distribution, mountPath: /distribution, readOnly: true}
      - {name: workspace, mountPath: /workspace/binaries, subPath: binaries, readOnly: true}
      - {name: executable, mountPath: /run/forge-version}
  - name: await-writer-grant
    image: {{ .image | quote }}
    imagePullPolicy: Never
    command: ["/run/forge-version/forge-workspace-job", "--await-grant"]
    env: {{ $identity | toJson }}
    securityContext: {{ $security | toJson }}
    resources: {requests: {cpu: 10m, memory: 8Mi}, limits: {cpu: 100m, memory: 32Mi}}
    volumeMounts:
      - {name: executable, mountPath: /run/forge-version, readOnly: true}
      - {name: projected, mountPath: /run/forge-projected, readOnly: true}
      - {name: grant, mountPath: /run/forge-job}
containers:
  - name: writer
    image: {{ .image | quote }}
    imagePullPolicy: Never
    command: ["/run/forge-version/forge-workspace-job"]
    env: {{ append $identity (dict "name" "HOME" "value" "/home/forge") | toJson }}
    securityContext: {{ $writerSecurity | toJson }}
    resources: {requests: {cpu: 100m, memory: 64Mi}, limits: {cpu: "2", memory: 1Gi}}
    volumeMounts:
      - {name: workspace, mountPath: /workspace/homelab, subPath: homelab}
      - {name: evidence, mountPath: /run/forge-reports}
      - {name: executable, mountPath: /run/forge-version, readOnly: true}
      - {name: grant, mountPath: /run/forge-job, readOnly: true}
      - {name: git-writer, mountPath: /home/forge, readOnly: true}
      - {name: tmp, mountPath: /tmp}
volumes:
  - {name: evidence, persistentVolumeClaim: {claimName: forge-{{ $agent }}-writer-evidence}}
  - {name: workspace, persistentVolumeClaim: {claimName: {{ printf "forge-%s-proxy-smoke-workspace" $agent | quote }}}}
  - {name: distribution, persistentVolumeClaim: {claimName: {{ .distribution | quote }}, readOnly: true}}
  - {name: projected, configMap: {name: {{ printf "forge-%s-writer-grant" $agent | quote }}}}
  - name: git-writer
    secret:
      secretName: {{ printf "forge-%s-git-writer" $agent | quote }}
      defaultMode: 0444
      items:
        - {key: id_ed25519, path: .ssh/id_ed25519, mode: 0400}
        - {key: known_hosts, path: .ssh/known_hosts, mode: 0444}
        - {key: config, path: .ssh/config, mode: 0444}
  - {name: grant, emptyDir: {sizeLimit: 2Mi}}
  - {name: tools, emptyDir: {sizeLimit: 64Mi}}
  - {name: tmp, emptyDir: {sizeLimit: 64Mi}}
  - {name: executable, emptyDir: {sizeLimit: 128Mi}}
{{- end -}}
