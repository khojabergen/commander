//! `commander-mcp`: an MCP server on stdio that lets Claude Code and other MCP clients run
//! commands and move files on the hosts saved in Commander. It opens the app's database and
//! vault itself, so it works while the app is closed; secrets never leave the process.

mod live;
mod server;

use commander_core::{Vault, db};
use live::Live;
use rmcp::ServiceExt;
use rmcp::transport::stdio;
use server::Commander;
use std::process::ExitCode;
use tracing_subscriber::filter::LevelFilter;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // stdout carries MCP frames only.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_max_level(LevelFilter::WARN)
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("commander-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let path = db::default_path()?;
    let conn = db::open(&path)?;
    let read_only = std::env::var("COMMANDER_MCP_READ_ONLY").is_ok_and(|v| v == "1");
    let log = path.with_file_name("mcp.log");
    let vault = Vault::from_keychain(&conn)?;
    let live = Live::new(path.with_file_name(commander_core::live::FILE));
    let server = Commander::new(conn, vault, read_only, log, live);
    server.serve(stdio()).await?.waiting().await?;
    Ok(())
}
