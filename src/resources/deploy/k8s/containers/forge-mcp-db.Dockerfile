FROM docker.io/library/rust:1.97.1-bookworm AS builder
WORKDIR /workspace
COPY src/rust /workspace/src/rust
RUN ["cargo", "build", "--manifest-path", "src/rust/Cargo.toml", "--locked", "--release", "-p", "forge-mcp", "--features", "db", "--bin", "forge-mcp-db"]

FROM docker.io/library/debian:bookworm-slim
COPY --from=builder /workspace/src/rust/target/release/forge-mcp-db /usr/local/bin/forge-mcp-db
USER 10001:10001
EXPOSE 8791
ENTRYPOINT ["/usr/local/bin/forge-mcp-db"]
