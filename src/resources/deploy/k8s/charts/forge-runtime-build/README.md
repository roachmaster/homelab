# Release publisher provisioning

Run on Mission Control with the reviewed `localhost/forge-base:latest` image
already imported into K3s and the existing `cicd` distribution claims installed
by their owning Forge runtime release.

| Input | Provisioning |
| --- | --- |
| Web claim | A `role=release-publisher` install declares `cicd/forge-release-web` with 2 GiB, ReadWriteOnce and `forge-workspace-local`. For a previously hand-created claim, reconcile Helm ownership before installing. |
| Dispatch Secret | Run `sudo src/resources/deploy/mission-control/agent-runner/setup-runner.sh`. It supplies `cicd/forge-release-publish`, key `token`, and refreshes the runner. The publisher defaults to this Secret. |
| Build snapshot | From a clean checkout on Mission Control, as UID/GID 1000 with write access to `/mnt/data/homelab-build`, run `forge-k8s release-snapshot stage --commit "$commit" --name "$name"` once the CLI dispatcher exposes the in-tree handler. Use a full commit SHA. The build mounts the staged source read-only and uses the adjacent output for Cargo, including the dependencies fetched from all six locked workspace manifests. |

Use `sourceCommit=$commit`, `sourcePath=/mnt/data/homelab-build/$name/source`,
and `outputPath=/mnt/data/homelab-build/$name/output`. Set `role=release-publisher`,
`image=localhost/forge-base:latest`, and the reviewed publisher promotion sequence,
ABI epochs and dispatch origin. Install the release in the `cicd` namespace.

## Verify dispatch after runner setup

Run the following on Mission Control after setup returns ready. The expected
result is HTTP 400 because the authenticated request omits the event and
manifest. An HTTP 403 indicates the runner did not admit the credential.
The probe leaves the token out of curl's arguments and discards the response body.

```bash
sudo bash -ec '
    set +x
    token=$(</etc/homelab-forge/agent-runner/release-publish.token)
    code=$(printf "Authorization: Bearer %s\n" "$token" |
        curl -sS --max-time 5 --header @- --output /dev/null --write-out "%{http_code}" \
            --header "Content-Type: application/json" \
            --header "Forge-Destination: release.bundle.publish" \
            --header "Forge-Envelope-Version: 1" \
            --header "Forge-Contract-Version: 1" \
            --header "Forge-Request-Id: $(cat /proc/sys/kernel/random/uuid)" \
            --data "{}" http://127.0.0.1:18083/forge/v1/dispatch)
    printf "Publisher probe returned HTTP %s\n" "$code"
    test "$code" = 400
'
```
