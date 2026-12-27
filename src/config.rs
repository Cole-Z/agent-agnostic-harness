use crate::{a2a::Version, transport::validate_url};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const BUILTINS: &[&str] = &[
    "echo",
    "grok",
    "agy",
    "opencode",
    "codex",
    "claude",
    "openai",
    "anthropic",
    "ollama",
];

#[derive(Default, Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub default_agent: Option<String>,
    pub agents: BTreeMap<String, AgentSpec>,
    pub mcp: BTreeMap<String, ServerSpec>,
    pub workflows: BTreeMap<String, Workflow>,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentSpec {
    pub provider: String,
    pub model: Option<String>,
    pub url: Option<String>,
    pub protocol: Version,
    pub token_env: Option<String>,
    pub description: String,
    pub instructions: String,
    pub tools: Vec<String>,
    pub workspace: Option<PathBuf>,
    /// An explicit stdin/stdout executable, only for the command adapter.
    pub command: Option<ServerSpec>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    /// Each inner list runs concurrently. The next stage receives every result.
    pub stages: Vec<Vec<String>>,
    /// Wrap local providers in temporary authenticated A2A servers for the run.
    #[serde(default)]
    pub via_a2a: bool,
    #[serde(default)]
    pub description: String,
}

impl ServerSpec {
    fn is_valid(&self) -> bool {
        !self.command.trim().is_empty() && self.env.iter().all(|v| valid_name(v))
    }
    pub(crate) fn process(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.command);
        cmd.args(&self.args).env_clear();
        for key in [
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "LANG",
            "SystemRoot",
            "TEMP",
        ]
        .iter()
        .copied()
        .chain(self.env.iter().map(String::as_str))
        {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let data =
            std::fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?;
        let config: Self = toml::from_str(&data).context("Invalid harness configuration")?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        for name in self
            .agents
            .keys()
            .chain(self.mcp.keys())
            .chain(self.workflows.keys())
        {
            ensure!(
                valid_name(name),
                "Invalid name '{name}'. Use letters, digits, hyphens or underscores"
            );
        }
        for (name, spec) in &self.agents {
            ensure!(
                !BUILTINS.contains(&name.as_str()),
                "Choose a distinct alias for built-in '{name}'"
            );
            spec.validate().with_context(|| format!("Agent {name}"))?;
            for tool in &spec.tools {
                let (server, method) = tool
                    .split_once('.')
                    .context("Expected server.tool in tools")?;
                ensure!(
                    self.mcp.contains_key(server)
                        && !method.is_empty()
                        && method
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                    "Invalid or unknown MCP tool {tool}"
                );
            }
        }
        for (name, server) in &self.mcp {
            ensure!(server.is_valid(), "Invalid server {name}");
        }
        if let Some(name) = &self.default_agent {
            self.resolve(name, None)?;
        }
        for (name, flow) in &self.workflows {
            ensure!(
                !flow.stages.is_empty()
                    && flow.stages.len() <= 8
                    && flow.stages.iter().map(Vec::len).sum::<usize>() <= 16,
                "Workflow {name} must have 1–8 stages with up to 16 agents total"
            );
            for stage in &flow.stages {
                ensure!(
                    (1..=4).contains(&stage.len()),
                    "Workflow {name} must have 1–4 agents per stage"
                );
                for agent in stage {
                    self.resolve(agent, None)?;
                }
            }
        }
        Ok(())
    }

    pub fn default_name(&self) -> &str {
        self.default_agent.as_deref().unwrap_or("echo")
    }

    pub fn resolve(&self, name: &str, model: Option<&str>) -> Result<AgentSpec> {
        let mut spec = if let Some(spec) = self.agents.get(name) {
            spec.clone()
        } else if BUILTINS.contains(&name) {
            AgentSpec {
                provider: name.into(),
                ..AgentSpec::default()
            }
        } else {
            bail!("Unknown agent '{name}'. Run 'agents list' to see available names")
        };
        if let Some(m) = model {
            spec.model = Some(m.into());
        }
        spec.validate()?;
        Ok(spec)
    }
}

impl AgentSpec {
    pub fn validate(&self) -> Result<()> {
        let provider = self.provider.as_str();
        ensure!(
            BUILTINS.contains(&provider) || matches!(provider, "a2a" | "command"),
            "Unknown provider '{provider}'"
        );
        ensure!(
            self.command.is_some() == (provider == "command"),
            "Set command only for the command provider"
        );
        if let Some(command) = &self.command {
            ensure!(command.is_valid(), "Invalid custom command");
            if command.command.contains('/') {
                ensure!(
                    std::path::Path::new(&command.command).is_absolute(),
                    "Use an absolute executable path or a name in PATH"
                );
            }
        }
        if let Some(model) = &self.model {
            ensure!(
                !model.trim().is_empty() && !model.starts_with('-'),
                "Invalid model"
            );
        }
        if matches!(provider, "openai" | "anthropic" | "ollama") {
            ensure!(self.model.is_some(), "Supply a model for {provider}");
        }
        if matches!(provider, "echo" | "a2a" | "command") {
            ensure!(self.model.is_none(), "{provider} does not take a model");
        }
        if provider == "a2a" {
            ensure!(self.url.is_some(), "Supply an A2A URL");
        }
        if let Some(url) = &self.url {
            ensure!(
                matches!(provider, "a2a" | "ollama"),
                "Only A2A and Ollama accept a custom URL"
            );
            validate_url(url)?;
        }
        if let Some(key) = &self.token_env {
            ensure!(
                provider == "a2a" && valid_name(key),
                "token_env must name an environment variable for A2A"
            );
        }
        if let Some(dir) = &self.workspace {
            ensure!(
                matches!(
                    provider,
                    "grok" | "agy" | "opencode" | "codex" | "claude" | "command"
                ) && dir.is_dir(),
                "workspace must be a directory for a CLI provider"
            );
        }
        ensure!(self.tools.len() <= 24, "Too many tools for agent");
        Ok(())
    }
}
