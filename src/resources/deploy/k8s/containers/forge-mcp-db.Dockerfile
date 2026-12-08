FROM docker.io/library/rust:1.97.1-bookworm AS builder
WORKDIR /workspace
COPY src/rust /workspace/src/rust
COPY src/resources /workspace/src/resources
ENV CARGO_TARGET_DIR=/workspace/target
RUN cargo build --manifest-path src/rust/interfaces/Cargo.toml --locked --release -p forge-mcp --features db --bin forge-mcp-db

FROM docker.io/library/debian:bookworm-slim
COPY --from=builder /workspace/target/release/forge-mcp-db /usr/local/bin/forge-mcp-db
USER 10001:10001
EXPOSE 8791
ENTRYPOINT ["/usr/local/bin/forge-mcp-db"]
