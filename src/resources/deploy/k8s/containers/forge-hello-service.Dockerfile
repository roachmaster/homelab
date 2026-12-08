FROM docker.io/library/rust:1.97.1-bookworm AS builder

WORKDIR /workspace
COPY src/rust /workspace/src/rust
ENV CARGO_TARGET_DIR=/workspace/target
RUN cargo build --manifest-path src/rust/infrastructure/Cargo.toml --locked --release -p forge-host --no-default-features --features hello-service --bin forge-hello-service

FROM docker.io/library/debian:bookworm-slim AS runtime

RUN apt-get update \
 && apt-get install --no-install-recommends -y ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 10001 forge \
 && useradd --uid 10001 --gid forge --create-home --shell /usr/sbin/nologin forge

COPY --from=builder --chown=forge:forge \
    /workspace/target/release/forge-hello-service \
    /usr/local/bin/forge-hello-service

USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/forge-hello-service"]
