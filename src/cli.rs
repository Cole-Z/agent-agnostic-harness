use agent_agnostic_harness::a2a::Version;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    name = "agent-agnostic-harness",
    about = "Chat, delegate work and serve agents over A2A",
    after_help = "Start without a registry for offline Echo. Press Ctrl+G to choose an agent.

Examples
  agent-agnostic-harness demo
  agent-agnostic-harness chat grok
  agent-agnostic-harness run --agent agy 'Summarize the A2A protocol'
  agent-agnostic-harness chat codex
  agent-agnostic-harness serve echo --port 8001"
)]
pub struct Cli {
    /// Load a trusted TOML registry
    #[arg(long, global = true, env = "HARNESS_CONFIG", value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// Use the line interface even in a terminal
    #[arg(long, global = true)]
    pub plain: bool,
    /// Produce machine-readable output (NDJSON for chats and streams)
    #[arg(long, global = true)]
    pub json: bool,
    /// Save or reopen a named local history
    #[arg(long, global = true, value_name = "NAME")]
    pub session: Option<String>,
    /// Pre-approve an exact AGENT:SERVER.TOOL for this invocation
    #[arg(long, global = true, value_name = "GRANT")]
    pub allow_tool: Vec<String>,
    /// Open the run timeline or print it to stderr in plain mode
    #[arg(long, global = true)]
    pub trace: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Open the terminal workspace or chat through stdin
    Chat {
        agent: Option<String>,
        model: Option<String>,
    },
    /// Send a single goal to one agent or a configured workflow
    Run {
        #[arg(short, long, conflicts_with = "workflow")]
        agent: Option<String>,
        #[arg(short, long, conflicts_with = "workflow")]
        model: Option<String>,
        #[arg(short, long)]
        workflow: Option<String>,
        #[arg(required=true,num_args=1..)]
        goal: Vec<String>,
    },
    /// Run a local three-agent release review with fictional data
    Demo {
        #[arg(long,default_value="2.4.1",value_parser=["2.4.1","2.4.0"])]
        release: String,
        /// Allow only the demo's local read-only release_stats call
        #[arg(long)]
        approve: bool,
    },
    /// List agents, configured workflows and local CLI availability
    Agents {
        #[command(subcommand)]
        action: Option<Agents>,
    },
    /// Expose a provider at a loopback A2A endpoint
    Serve {
        agent: String,
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short, long, default_value_t = 8001)]
        port: u16,
        /// Read a bearer token from this environment variable
        #[arg(long)]
        token_env: Option<String>,
    },
    /// Discover, message, stream, inspect or cancel remote A2A tasks
    A2a {
        #[arg(long, global = true, value_enum, default_value = "0.3")]
        protocol: Version,
        /// Name of an environment variable holding a bearer token
        #[arg(long, global = true)]
        token_env: Option<String>,
        #[command(subcommand)]
        action: A2a,
    },
    /// Connect to a trusted local MCP stdio server
    Mcp {
        /// Forward a named environment variable to the server
        #[arg(long)]
        env: Vec<String>,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Inspect or remove saved sessions
    Sessions {
        #[command(subcommand)]
        action: Option<Sessions>,
    },
    #[command(hide = true)]
    DemoMcp,
}

#[derive(Subcommand)]
pub enum Agents {
    List,
    Inspect { name: String },
    Doctor,
}

#[derive(Subcommand)]
pub enum Sessions {
    List,
    Show {
        name: String,
    },
    /// Print saved workflow events in order, without contacting any agent
    Replay {
        name: String,
    },
    Delete {
        name: String,
        #[arg(long, required = true)]
        yes: bool,
    },
}

#[derive(Args)]
pub struct Message {
    pub url: String,
    #[arg(long)]
    pub context: Option<String>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(required=true,num_args=1..)]
    pub text: Vec<String>,
}

#[derive(Subcommand)]
pub enum A2a {
    /// Inspect the well-known Agent Card without messaging its URL
    Discover { url: String },
    /// Send text and return a message or task
    Send {
        #[command(flatten)]
        message: Message,
        #[arg(long)]
        no_wait: bool,
    },
    /// Print each SSE result as a line of JSON
    Stream(Message),
    /// Open a conversation using remote context and task IDs
    Chat { url: String },
    /// Check a task and optionally poll for completion
    Status {
        url: String,
        id: String,
        #[arg(long)]
        wait: bool,
    },
    /// Request cancellation of a task
    Cancel { url: String, id: String },
    /// List tasks on a 1.0 agent
    List {
        url: String,
        #[arg(long)]
        context: Option<String>,
        #[arg(long)]
        page_token: Option<String>,
    },
    #[command(external_subcommand)]
    Legacy(Vec<String>),
}
