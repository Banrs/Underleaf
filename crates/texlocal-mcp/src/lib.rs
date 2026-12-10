//! The MCP server through which agents read the projects open in TeXLocal. The app listens on a socket in its state
//! folder that only its user can open; agents start the `texlocal-mcp` helper, which carries their MCP messages to
//! it. `docs/mcp.md` has the design.

mod listen;
mod text;
mod tools;

use rmcp::model::{CallToolResult, ContentBlock, DiscoverResult, ProtocolVersion};
use serde_json::{Value, json};

pub use listen::{ALWAYS_FILE, SOCKET_FILE, folder, start};

/// What the helper answers for the app while TeXLocal can't be reached, so that an agent's client starts and lists
/// the tools, and each call says what to do. A test keeps `offline.json` in step with this.
pub fn offline() -> Value {
    let mut info = tools::info();
    info.protocol_version = ProtocolVersion::LATEST_WITH_INITIALIZE;
    let versions = ProtocolVersion::KNOWN_VERSIONS.to_vec();
    let closed = CallToolResult::error(vec![ContentBlock::text(CLOSED)]);
    json!({
        "initialize": info,
        "discover": DiscoverResult::from_server_info(versions, tools::info()),
        "tools": tools::listed(),
        "closed": closed,
    })
}

/// Said for every tool call while TeXLocal can't be reached.
pub const CLOSED: &str = "TeXLocal isn’t open, or it doesn’t let agents in. Ask the person using this Mac to open \
TeXLocal and choose who may use it in TeXLocal › Settings › Agents, then try again.";
