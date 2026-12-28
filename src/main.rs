mod cli;
mod plain;
mod shell;
mod tui;

use agent_agnostic_harness::{
    a2a::{self, Remote, Version},
    agent::Thread,
    config::{AgentSpec, Config, BUILTINS},
    demo, printable,
    runtime::Runtime,
    store, transport,
};
use anyhow::{ensure, Context, Result};
use clap::Parser;
use cli::{A2a, Agents, Cli, Command, Sessions};
use plain::output;
use serde_json::json;
use shell::{Action, Shell};

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let json_mode = cli.json;
    if let Err(err) = execute(cli).await {
        if json_mode {
            eprintln!("{}", json!({"error":format!("{err:#}")}));
        } else {
            eprintln!("Error: {}", printable(&format!("{err:#}")));
        }
        std::process::exit(1);
    }
}

async fn execute(mut cli: Cli) -> Result<()> {
    let command = cli.command.take().unwrap_or(Command::Chat {
        agent: None,
        model: None,
    });
    if matches!(command, Command::DemoMcp) {
        return demo::mcp_server();
    }
    if let Command::Sessions { action } = command {
        return sessions(action.unwrap_or(Sessions::List), cli.json);
    }
    let config = if matches!(command, Command::Demo { .. }) {
        Config::default()
    } else {
        Config::load(cli.config.as_deref())?
    };
    let default = config.default_name().to_owned();
    let runtime = Runtime::new(config)?;
    match command {
        Command::Chat { agent, model } => {
            let name = agent.unwrap_or(default);
            let spec = runtime.config.resolve(&name, model.as_deref())?;
            let mut shell = Shell::new(runtime, name, spec, cli.session.clone())?;
            interactive(&mut shell, &cli, None).await
        }
        Command::Run {
            agent,
            model,
            workflow,
            goal,
        } => {
            let goal = goal.join(" ");
            let (name, spec, action) = if let Some(flow) = workflow {
                (
                    format!("flow-{flow}"),
                    runtime.config.resolve("echo", None)?,
                    Action::Workflow { flow, goal },
                )
            } else {
                let name = agent.unwrap_or(default);
                let spec = runtime.config.resolve(&name, model.as_deref())?;
                (name, spec, Action::Chat(goal))
            };
            let mut shell = Shell::new(runtime, name, spec, cli.session.clone())?;
            plain::run(&mut shell, &cli, action, false).await
        }
        Command::Demo { release, approve } => {
            if approve {
                cli.allow_tool.push(format!("metrics:{}", demo::TOOL));
            }
            let spec = runtime.config.resolve("echo", None)?;
            let mut shell = Shell::new(runtime, "echo".into(), spec, cli.session.clone())?;
            interactive(&mut shell, &cli, Some(Action::Demo(release))).await
        }
        Command::Agents { action } => {
            agents(&runtime.config, action.unwrap_or(Agents::List), cli.json)
        }
        Command::Serve {
            agent,
            model,
            port,
            token_env,
        } => {
            let spec = runtime.config.resolve(&agent, model.as_deref())?;
            ensure!(
                spec.provider == "echo" || token_env.is_some(),
                "Serving a connected provider requires --token-env NAME"
            );
            let token = token_env.as_deref().map(transport::secret).transpose()?;
            let adapter = runtime.hosted_agent(&spec)?;
            let description = if spec.description.is_empty() {
                format!("{} text agent", spec.provider)
            } else {
                spec.description
            };
            let mut server = a2a::serve(agent.clone(), description, adapter, port, token).await?;
            if cli.json {
                output(
                    true,
                    &json!({"agent":agent,"url":server.url,"protocols":["0.3","1.0"]}),
                )?;
            } else {
                println!(
                    "Serving {agent} on {}\nA2A 0.3 + 1.0  ·  loopback only  ·  Ctrl+C to stop",
                    server.url
                );
            }
            tokio::select! {result=server.wait()=>result,signal=tokio::signal::ctrl_c()=>Ok(signal?)}
        }
        Command::A2a {
            protocol,
            token_env,
            action,
        } => remote(runtime, &cli, action, protocol, token_env).await,
        Command::Mcp { command, env } => plain::manual_mcp(&command, &env, cli.json).await,
        Command::DemoMcp | Command::Sessions { .. } => unreachable!(),
    }
}

async fn interactive(shell: &mut Shell, cli: &Cli, action: Option<Action>) -> Result<()> {
    use std::io::IsTerminal;
    if !cli.plain
        && std::env::var_os("NO_COLOR").is_none()
        && !cli.json
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb")
    {
        return tui::run(shell, cli, action).await;
    }
    if let Some(action) = action {
        plain::run(shell, cli, action, false).await
    } else {
        plain::chat(shell, cli).await
    }
}

async fn remote(
    runtime: Runtime,
    cli: &Cli,
    action: A2a,
    version: Version,
    token_env: Option<String>,
) -> Result<()> {
    let connect = |url: &str| Remote::new(transport::client()?, url, version, token_env.clone());
    let result = match action {
        A2a::Discover { url } => connect(&url)?.discover().await?,
        A2a::Send {
            message: m,
            no_wait,
        } => {
            let client = connect(&m.url)?;
            let value = client
                .send(
                    &m.text.join(" "),
                    &Thread {
                        context_id: m.context,
                        task_id: m.task,
                    },
                    !no_wait,
                )
                .await?;
            if no_wait {
                value
            } else {
                client.wait(value).await?
            }
        }
        A2a::Chat { url } => {
            let spec = AgentSpec {
                provider: "a2a".into(),
                url: Some(url),
                token_env,
                protocol: version,
                ..AgentSpec::default()
            };
            spec.validate()?;
            let mut shell = Shell::new(runtime, "a2a".into(), spec, cli.session.clone())?;
            return interactive(&mut shell, cli, None).await;
        }
        A2a::Status { url, id, wait } => {
            let client = connect(&url)?;
            let value = client.get(&id).await?;
            if wait {
                client.wait(value).await?
            } else {
                value
            }
        }
        A2a::Cancel { url, id } => connect(&url)?.cancel(&id).await?,
        A2a::List {
            url,
            context,
            page_token,
        } => {
            connect(&url)?
                .list(context.as_deref(), page_token.as_deref())
                .await?
        }
        A2a::Stream(m) => {
            return connect(&m.url)?
                .stream(
                    &m.text.join(" "),
                    &Thread {
                        context_id: m.context,
                        task_id: m.task,
                    },
                    |event| println!("{event}"),
                )
                .await;
        }
        A2a::Legacy(args) => {
            ensure!(args.len() > 1, "Usage  a2a URL MESSAGE");
            connect(&args[0])?
                .send(&args[1..].join(" "), &Thread::default(), true)
                .await?
        }
    };
    output(cli.json, &result)
}

fn sessions(action: Sessions, json_mode: bool) -> Result<()> {
    let store = store::Store::open(&store::path()?)?;
    match action {
        Sessions::List => {
            let sessions = store.list()?;
            if json_mode {
                return output(true, &sessions);
            }
            if sessions.is_empty() {
                println!("No saved sessions. Add --session NAME to a chat or run.");
            }
            for s in sessions {
                println!(
                    "{:<18} {:>3} turns  {} UTC  {}",
                    s.name,
                    s.turns,
                    s.updated,
                    printable(&s.target)
                );
            }
        }
        Sessions::Show { name } => {
            let runs = store.show(&name)?;
            if json_mode {
                return output(true, &runs);
            }
            for run in runs {
                println!(
                    "{} UTC\nyou> {}\nagent> {}\n",
                    run.time,
                    printable(&run.prompt),
                    printable(&run.answer)
                );
            }
        }
        Sessions::Replay { name } => {
            for run in store.show(&name)? {
                if !json_mode {
                    println!("{} UTC  ·  {}", run.time, printable(&run.prompt));
                }
                for event in run.events {
                    if json_mode {
                        output(true, &event)?;
                    } else {
                        println!(
                            "{:>6} ms  {:<12} {:<15} {}",
                            event.ms,
                            printable(&event.agent),
                            printable(&event.kind),
                            printable(&event.detail)
                        );
                    }
                }
                if !json_mode {
                    println!("{}\n", printable(&run.answer));
                }
            }
        }
        Sessions::Delete { name, yes } => {
            ensure!(yes, "Confirm with --yes");
            store.delete(&name)?;
            if json_mode {
                return output(true, &json!({"deleted":name}));
            }
            println!("Deleted {name}");
        }
    }
    Ok(())
}

pub fn installed(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let path = dir.join(name);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                path.is_file() || path.with_extension("exe").is_file()
            }
        })
    })
}

// Presentation order is independent of the registry, JSON and offline default.
fn agent_order() -> impl Iterator<Item = &'static str> {
    const FIRST: [&str; 3] = ["grok", "agy", "codex"];
    FIRST
        .into_iter()
        .chain(BUILTINS.iter().copied().filter(|n| !FIRST.contains(n)))
}

fn is_cli(name: &str) -> bool {
    BUILTINS.contains(&name) && !matches!(name, "echo" | "ollama" | "openai" | "anthropic")
}

fn agent_kind(name: &str) -> &'static str {
    match name {
        "echo" => "offline",
        "ollama" => "local HTTP · model required",
        "openai" | "anthropic" => "API · model required",
        _ if installed(name) => "CLI on PATH",
        _ => "CLI missing",
    }
}

fn agents(config: &Config, action: Agents, json_mode: bool) -> Result<()> {
    match action {
        Agents::List => {
            if json_mode {
                return output(
                    true,
                    &json!({"builtins":BUILTINS,"agents":config.agents,"workflows":config.workflows,"default":config.default_name()}),
                );
            }
            println!("Agents  ·  default {}", config.default_name());
            for name in agent_order() {
                println!("  {name:<16} {}", agent_kind(name));
            }
            for (name, spec) in &config.agents {
                println!(
                    "  {name:<16} {:<10} {}",
                    spec.provider,
                    printable(&spec.description)
                );
            }
            for (name, flow) in &config.workflows {
                println!(
                    "  {name:<16} {}",
                    flow.stages
                        .iter()
                        .map(|s| s.join(" + "))
                        .collect::<Vec<_>>()
                        .join(" → ")
                );
            }
        }
        Agents::Inspect { name } => {
            let spec = config
                .agents
                .get(&name)
                .cloned()
                .or_else(|| {
                    BUILTINS.contains(&name.as_str()).then(|| AgentSpec {
                        provider: name,
                        ..AgentSpec::default()
                    })
                })
                .context("Unknown agent")?;
            return output(json_mode, &spec);
        }
        Agents::Doctor => {
            let keys = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
            let checks = agent_order()
                .filter(|name| is_cli(name))
                .map(|name| (name, installed(name)))
                .chain(keys.map(|key| (key, transport::secret(key).is_ok())));
            if json_mode {
                return output(true, &checks.collect::<std::collections::BTreeMap<_, _>>());
            }
            println!("Local checks · no prompts sent");
            for (name, ok) in checks {
                println!("  {:<20} {}", name, if ok { "present" } else { "missing" });
            }
        }
    }
    Ok(())
}
