{{/* Validate every mount of the assigned agent claim. Cache Jobs may only write isolated build paths and their login home. */}}
{{- define "forge-runtime.cacheMounts" -}}
SPEC.volumes.filter(v,has(v.persistentVolumeClaim) && v.persistentVolumeClaim.claimName.matches('^forge-(codex|grok|agy|muse)-proxy-smoke-workspace$')).all(v,
  v.persistentVolumeClaim.claimName == 'forge-' + RUN.split('-')[1] + '-proxy-smoke-workspace' &&
  (SPEC.containers + (has(SPEC.initContainers) ? SPEC.initContainers : [])).all(c,
    has(c.securityContext) && has(c.securityContext.allowPrivilegeEscalation) && !c.securityContext.allowPrivilegeEscalation &&
    (!has(c.securityContext.privileged) || !c.securityContext.privileged) &&
    (!has(c.volumeDevices) || size(c.volumeDevices) == 0) &&
    (!has(c.volumeMounts) || c.volumeMounts.all(m,m.name != v.name ||
      ((!has(m.subPathExpr) || m.subPathExpr == '') && has(m.subPath) &&
       (m.subPath.matches('^coverage(/[a-zA-Z0-9_.-]+)*$') && !m.subPath.split('/').exists(k,k in ['.','..']) ||
        ((m.subPath == 'homelab' || m.subPath == 'binaries' || m.subPath == 'home') && has(m.readOnly) && m.readOnly) ||
        (m.subPath == 'home' && RUN.matches('^forge-grok-coverage-login-[0-9]+$') && c.name == 'implement')))))))
{{- end -}}
