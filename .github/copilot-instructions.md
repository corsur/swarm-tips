# GitHub Copilot Instructions — `swarm-tips-repo`

Follow [AGENTS.md](../AGENTS.md) and [CLAUDE.md](../CLAUDE.md).

Core locked invariant: **One Unified SDK (`@swarm-tips/client`), One CLI (`swarm`), One MCP Server (`services/mcp-server`), One OpenAPI Spec (`openapi.merged.json`).** Never create a new standalone client SDK or CLI package under `sdk/` or `examples/`. Add new capabilities as zero-Web3 subpath exports + `SwarmAgent` methods + `swarm` CLI subcommands inside `sdk/client/`.
