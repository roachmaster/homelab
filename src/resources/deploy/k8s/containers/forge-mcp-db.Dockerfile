FROM docker.io/library/rust:1.97.1-bookworm AS builder
WORKDIR /workspace
COPY src/rust /workspace/src/rust
ENV CARGO_TARGET_DIR=/workspace/src/rust/target
RUN manifest=src/rust/Cargo.toml \
 && if [ ! -f "$manifest" ]; then manifest=src/rust/interfaces/Cargo.toml; fi \
 && cargo build --manifest-path "$manifest" --locked --release -p forge-mcp --features db --bin forge-mcp-db

FROM docker.io/library/debian:bookworm-slim
COPY --from=builder /workspace/src/rust/target/release/forge-mcp-db /usr/local/bin/forge-mcp-db
USER 10001:10001
EXPOSE 8791
ENTRYPOINT ["/usr/local/bin/forge-mcp-db"]
