//! Shared wire protocol, domain DTOs, and MCP helper types for `osbx-code`.
//!
//! Used by both `osbx-code-agent` (in-sandbox daemon) and `osbx-code-server`
//! (host control plane).

pub const PROTOCOL_VERSION: u32 = 1;

pub mod mcp;
pub mod models;
pub mod ws;

pub use mcp::*;
pub use models::*;
pub use ws::*;
