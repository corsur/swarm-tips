//! Zero-IAM Wasmtime + pinned QuickJS-NG WebSocket sandbox crate for Swarm Tips
//! MCP Code Mode (Phase 3, Option 2).
//!
//! - Always available (even with `default-features = false`): [`auth`], [`protocol`],
//!   [`client`], and [`slots`] (zero Wasmtime/Cranelift dependency for callers
//!   such as `services/mcp-server`).
//! - Enabled by default (`feature = "runtime"`): [`engine`] and [`server`].

pub mod auth;
pub mod client;
#[cfg(feature = "runtime")]
pub mod engine;
pub mod protocol;
#[cfg(feature = "runtime")]
pub mod server;
pub mod slots;
