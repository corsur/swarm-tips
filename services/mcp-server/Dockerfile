FROM rust:1-bookworm AS builder
# cmake + libclang required to build BoringSSL via the listings-scraper
# crate's rquest/boring-sys2 deps. The scraper crate is split out from
# mcp-server (separate workspace member, separate binary) so BoringSSL
# stays out of mcp-server's link graph — solana-sdk transitively requires
# OpenSSL 3.0 symbols (ERR_get_error_all, SSL_get1_peer_certificate, ...)
# that BoringSSL doesn't ship, and Cargo's -L ordering shadows -lssl. The
# subprocess split makes both stacks coexist. cmake compiles BoringSSL,
# libclang-dev is needed by bindgen for the BoringSSL C-header FFI (macOS
# Xcode ships it locally, Debian doesn't). Adds ~2 min to cold build.
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev cmake libclang-dev && rm -rf /var/lib/apt/lists/*
RUN rustup component add rustfmt clippy
WORKDIR /app
COPY . .
RUN cargo build --release --locked -p mcp-server -p listings-scraper

FROM builder AS test
RUN cargo fmt --check
RUN cargo clippy --release --locked --no-deps -p mcp-server -p listings-scraper -- -D warnings
RUN cargo test --release --locked -p mcp-server -p listings-scraper -p shillbot-chain

FROM node:22-bookworm-slim AS node-assets
RUN npm install -g tsx@4.23.15
WORKDIR /home/appuser
# Install the unified client and thin Switchboard wrapper as one workspace so
# the server uses the same package graph as tests and publishing.
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY sdk/client ./sdk/client
COPY services/mcp-server/scripts ./services/mcp-server/scripts
# pnpm version comes from package.json's packageManager (single source).
RUN npm install -g "$(node -p "require('./package.json').packageManager")" \
    && pnpm install --frozen-lockfile \
    && pnpm --filter @swarm-tips/client build \
    && CI=true pnpm install --prod --frozen-lockfile --ignore-scripts
# Missing arguments must reach the wrapper's own validation, proving all
# dependencies load without making a blockchain call.
RUN node -e 'const cp=require("node:child_process"); const r=cp.spawnSync("tsx",["services/mcp-server/scripts/build-verify-client.ts"],{encoding:"utf8"}); if(r.status!==1 || !r.stderr.includes("missing required --task-id")) throw Error("MCP transaction builder smoke test failed");'

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 libstdc++6 libatomic1 && rm -rf /var/lib/apt/lists/*
RUN useradd -r -m -s /bin/false appuser
COPY --from=node-assets /usr/local/bin/node /usr/local/bin/node
COPY --from=node-assets /usr/local/lib/node_modules/tsx /usr/local/lib/node_modules/tsx
RUN ln -s /usr/local/lib/node_modules/tsx/dist/cli.mjs /usr/local/bin/tsx
COPY --from=test /app/target/release/mcp-server /usr/local/bin/mcp-server
# listings-scraper is invoked as a subprocess by mcp-server's
# fetch_moltlaunch (Cloudflare-blocked upstream needing JA3 impersonation).
COPY --from=test /app/target/release/listings-scraper /usr/local/bin/listings-scraper
COPY --from=node-assets --chown=appuser:appuser /home/appuser/node_modules /home/appuser/node_modules
COPY --from=node-assets --chown=appuser:appuser /home/appuser/sdk/client /home/appuser/sdk/client
COPY --from=node-assets --chown=appuser:appuser /home/appuser/services/mcp-server/scripts /home/appuser/services/mcp-server/scripts
COPY --from=node-assets --chown=appuser:appuser /home/appuser/package.json /home/appuser/package.json
ENV BUILD_VERIFY_SCRIPT=/home/appuser/services/mcp-server/scripts/build-verify-client.ts
USER appuser
WORKDIR /home/appuser
EXPOSE 8080
CMD ["mcp-server"]
