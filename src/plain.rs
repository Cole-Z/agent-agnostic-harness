use crate::{
    cli::Cli,
    shell::{Action, Shell},
};
use agent_agnostic_harness::{
    config::ServerSpec,
    mcp, printable,
    runtime::{Reporter, Update},
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};

fn prompt(label: &str) -> Result<Option<String>> {
    if io::stdin().is_terminal() {
        eprint!("{label}");
        io::stderr().flush()?;
    }
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().into()))
}

pub fn output(json_mode: bool, value: &impl serde::Serialize) -> Result<()> {
    if json_mode {
        println!("{}", serde_json::to_string(value)?);
    } else {
        println!("{}", serde_json::to_string_pretty(value)?);
    }
    Ok(())
}

pub fn is_allowed(grants: &[String], agent: &str, tool: &str) -> bool {
    grants.iter().any(|g| g == &format!("{agent}:{tool}"))
}

/// Keep the approval display valid JSON while making hidden controls visible.
/// The tool receives the original arguments, never this display string.
pub fn approval_args(args: &Value) -> String {
    use std::fmt::Write;
    let mut visible = String::new();
    for c in args.to_string().chars() {
        match c {
            '\u{7f}'..='\u{9f}'
            | '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => {
                write!(visible, "\\u{:04x}", c as u32).unwrap();
            }
            _ => visible.push(c),
        }
    }
    visible
}

pub async fn run(shell: &mut Shell, cli: &Cli, action: Action, chatting: bool) -> Result<()> {
    let (reporter, mut updates) = Reporter::channel();
    let mut events = vec![];
    let job = shell.execute(action.clone(), reporter);
    tokio::pin!(job);
    // Drain the channel before printing the final result so a fast provider
    // cannot lose its last usage or completion event.
    let monitor = async {
        while let Some(event) = updates.recv().await {
            match event {
                Update::Event(event) => {
                    let demo_progress = matches!(action, Action::Demo(_))
                        && matches!(
                            event.kind.as_str(),
                            "discovered" | "stage" | "approved" | "denied" | "finished"
                        );
                    if (cli.trace || demo_progress) && !cli.json {
                        eprintln!(
                            "{:>6} ms  {:<12} {:<15} {}",
                            event.ms,
                            printable(&event.agent),
                            event.kind,
                            printable(&event.detail)
                        );
                    }
                    events.push(event);
                }
                Update::Approval {
                    agent,
                    tool,
                    args,
                    answer,
                } => {
                    let grant = is_allowed(&cli.allow_tool, &agent, &tool)
                        || (io::stdin().is_terminal()
                            && !cli.json
                            && prompt(&format!(
                                "Allow {} to call {} with {}? [y/N] ",
                                printable(&agent),
                                printable(&tool),
                                approval_args(&args)
                            ))?
                            .is_some_and(|a| {
                                matches!(a.to_ascii_lowercase().as_str(), "y" | "yes")
                            }));
                    if !grant && !cli.json {
                        eprintln!("Declined {}", printable(&tool));
                    }
                    let _ = answer.send(grant);
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = tokio::try_join!(job, monitor)?;
    if cli.json {
        let agent = match &action {
            Action::Chat(_) => &shell.name,
            Action::Workflow { flow, .. } => flow,
            Action::Demo(_) => "release",
        };
        output(
            true,
            &json!({"agent":agent,"reply":result.reply,"events":events}),
        )?;
    } else if chatting {
        println!("agent> {}", printable(&result.reply.text));
    } else {
        println!("{}", printable(&result.reply.text));
    }
    shell.apply(&action, result, &events)?;
    Ok(())
}

pub async fn chat(shell: &mut Shell, cli: &Cli) -> Result<()> {
    if !cli.json {
        println!(
            "Chat · {}    /clear resets history    /quit exits",
            shell.name
        );
    }
    let mut failed = false;
    while let Some(line) = prompt("you> ")? {
        match line.as_str() {
            "/quit" | "/exit" => break,
            "/clear" => {
                shell.clear();
                continue;
            }
            "" => continue,
            _ => {}
        }
        if let Err(err) = run(shell, cli, Action::Chat(line), true).await {
            failed = true;
            if cli.json {
                output(true, &json!({"error":format!("{err:#}")}))?;
            } else {
                eprintln!("Error: {}", printable(&format!("{err:#}")));
            }
        }
    }
    if failed && !io::stdin().is_terminal() {
        anyhow::bail!("One or more chat turns failed");
    }
    Ok(())
}

pub async fn manual_mcp(command: &[String], env: &[String], json_mode: bool) -> Result<()> {
    let spec = ServerSpec {
        command: command.first().context("Missing MCP command")?.clone(),
        args: command[1..].to_vec(),
        env: env.to_vec(),
    };
    let mut client = mcp::Client::connect(&spec).await?;
    if json_mode {
        output(true, &json!({"server":client.info,"tools":client.tools}))?;
    } else {
        println!("Connected: {}", client.info["serverInfo"]);
        output(false, &client.tools)?;
        println!("Enter a tool name, then a JSON object. /quit exits.");
    }
    let mut failed = false;
    while let Some(name) = prompt("tool> ")? {
        if name.is_empty() || name == "/quit" {
            break;
        }
        let Some(args) = prompt("arguments> ")? else {
            break;
        };
        let result = async {
            let args =
                serde_json::from_str::<Value>(&args).context("Arguments must be a JSON object")?;
            client.invoke(&name, args).await
        }
        .await;
        match result {
            Ok(response) => output(json_mode, &response)?,
            Err(err) => {
                failed = true;
                if json_mode {
                    output(true, &json!({"error":format!("{err:#}")}))?;
                } else {
                    eprintln!("Error: {}", printable(&err.to_string()));
                }
            }
        }
    }
    client.close().await;
    if failed && !io::stdin().is_terminal() {
        anyhow::bail!("One or more MCP calls failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_json_round_trips_invisible_controls() {
        let args = json!({"path": "file\u{202e}txt\u{2066} \u{0085}文", "line":"a\nb"});
        let display = approval_args(&args);
        assert!(display.contains("\\u202e"));
        assert!(!display.contains(['\u{202e}', '\u{2066}', '\u{0085}', '\n']));
        assert_eq!(serde_json::from_str::<Value>(&display).unwrap(), args);
    }
}
