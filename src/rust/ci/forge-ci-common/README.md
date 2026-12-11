# `forge-ci-common`

Pure zero-I/O L4 CI contracts shared across `forge-ci`, `forge-work`,
`forge-postgres`, `forge-host`, and `forge-k8s`.

## Modules

- `events`: bounded CI lifecycle and stage event wire contracts and UTC timestamp validation.
- `hmac`: RFC 2104 HMAC-SHA256 computation and constant-time `sha256=<hex>` webhook signature verification.
- `native_policy`: closed v4 native and peer-workspace verifier gate contracts and SHA-256 policy descriptors.
- `pipeline_policy`: closed multi-stage `main` -> `rc` -> `release` pipeline plans.
- `release_inputs`: closed runtime binary role and portal asset build specifications.
- `strict_json`: strict RFC 8259 JSON parser rejecting duplicate keys, NUL bytes, and non-finite numbers.
- `workspace_coverage`: workspace line-coverage threshold and scope contracts.

Live CI execution, supervision, verifier bundle staging, offline Cargo registry
sealing, and cache clearing live in `forge-ci`.
