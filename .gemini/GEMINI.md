# Gemini Agent Instructions — `swarm-tips-repo`

Read and obey [AGENTS.md](../AGENTS.md) and [CLAUDE.md](../CLAUDE.md).

Never create a new standalone client SDK or CLI package. Extend `@swarm-tips/client` (`sdk/client/`), the `swarm` CLI, `services/mcp-server`, and `openapi.merged.json` together. Run `cargo test --locked -p lean-check -p xtask -p mcp-server` before committing.
