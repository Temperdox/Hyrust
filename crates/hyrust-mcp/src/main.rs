//! `hyrust-mcp`: stdio MCP server for AI agents. Configure it in the agent
//! (Claude Desktop, Claude Code, any MCP client) with the daemon url and an
//! access key whose permissions bound what the agent may do.

use clap::Parser;

#[derive(Parser)]
#[command(name = "hyrust-mcp", version = hyrust_core::VERSION, about = "Hyrust MCP server over stdio")]
struct Args {
    /// Daemon url, e.g. http://your-server:8787
    #[arg(long, env = "HYRUST_SERVER", default_value = "http://127.0.0.1:8787")]
    server: String,
    /// Access key; its permissions decide which tools exist.
    #[arg(long, env = "HYRUST_KEY")]
    key: Option<String>,
    /// Print the tools this key gets and exit.
    #[arg(long)]
    check: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let server = hyrust_mcp::Server::connect(&args.server, args.key.as_deref())?;
    if args.check {
        let list = server
            .handle(&serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .unwrap_or_default();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .map(|t| t.iter().filter_map(|x| x["name"].as_str()).collect())
            .unwrap_or_default();
        println!(
            "connected to {} as a key with {} permission(s); {} tool(s): {}",
            args.server,
            server.permissions().len(),
            names.len(),
            names.join(", ")
        );
        return Ok(());
    }
    server.run_stdio()
}
