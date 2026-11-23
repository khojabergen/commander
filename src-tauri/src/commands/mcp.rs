//! The Claude tab's answers to `commander-mcp` calls: Run, Deny and Stop.

use super::Result;
use commander_core::live::{Event, Links};
use tauri::State;

/// Sends `answer` (Stop, Approve or Deny) to MCP server connection `conn`.
#[tauri::command]
pub fn mcp_answer(links: State<'_, Links>, conn: u64, answer: Event) -> Result<()> {
    match links.answer(conn, &answer) {
        true => Ok(()),
        false => Err("Claude Code is no longer waiting for this".into()),
    }
}
