# Zero-IAM Cloud Run Dockerfile for `mcp-code-sandbox`
# Build context: repository root (`corsur/swarm-tips`)
# Zero runtime downloads, zero GCP credentials, non-root distroless runtime.

FROM rust:1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY services ./services
COPY programs ./programs

RUN cargo build --release --locked -p mcp-code-sandbox --bin mcp-code-sandbox

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:2978d4a79570c044b01016d272f8b0c2e6b92279209f9686f340c034c0bc8a26

COPY --from=builder /src/target/release/mcp-code-sandbox /usr/local/bin/mcp-code-sandbox

ENV PORT=8080
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/mcp-code-sandbox"]
