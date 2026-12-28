use super::{App, Editor};
use agent_agnostic_harness::{
    config::{Config, BUILTINS},
    printable,
};
use anyhow::{ensure, Context, Result};
use std::cell::OnceCell;

pub const COMMANDS: &[(&str, &str)] = &[
    ("/agents", "Choose an agent"),
    ("/demo", "Try an offline release review"),
    ("/use", "Switch agent or model"),
    ("/run", "Start a workflow"),
    ("/workflows", "Show configured stages"),
    ("/tools", "Show allowed MCP tools"),
    ("/session", "Save or resume a session"),
    ("/trace", "Inspect the last run"),
    ("/clear", "Clear context and detach saved history"),
    ("/help", "Commands and shortcuts"),
    ("/quit", "Close the workspace"),
];

#[derive(Default)]
pub struct Menu {
    pub selected: usize,
    pub hidden: bool,
    // A filter must never become a prompt, or replace the original draft.
    draft: Option<Editor>,
    agents: OnceCell<Vec<(String, String)>>,
}

fn agents(config: &Config) -> Vec<(String, String)> {
    let aliases = config.agents.iter().map(|(name, spec)| {
        let mut detail = spec.provider.clone();
        if let Some(model) = &spec.model {
            detail.push_str(&format!(" · {model}"));
        }
        if !spec.description.is_empty() {
            detail.push_str(&format!(" · {}", spec.description));
        }
        (name.clone(), printable(&detail))
    });
    let builtins = crate::agent_order().map(|name| {
        let kind = crate::agent_kind(name);
        let detail = match name {
            "agy" => format!("{kind} · Antigravity"),
            "echo" => "Offline · repeats input".to_owned(),
            _ => kind.to_owned(),
        };
        (name.into(), detail)
    });
    aliases.chain(builtins).collect()
}

impl Menu {
    pub fn picking(&self) -> bool {
        self.draft.is_some()
    }

    pub fn reset(&mut self) {
        self.selected = 0;
        self.hidden = false;
    }
}

impl App<'_> {
    pub(super) fn supports_model(&self, name: &str) -> bool {
        let provider = self
            .shell
            .runtime
            .config
            .agents
            .get(name)
            .map_or(name, |spec| spec.provider.as_str());
        BUILTINS.contains(&provider) && provider != "echo"
    }

    pub(super) fn toggle_picker(&mut self) {
        if let Some(draft) = self.menu.draft.take() {
            self.editor = draft;
        } else {
            self.menu.draft = Some(std::mem::take(&mut self.editor));
        }
        self.menu.reset();
        self.warning = None;
    }

    pub(super) fn choices(&self) -> Vec<(String, String)> {
        if self.menu.hidden || self.job.is_some() {
            return vec![];
        }
        let text = &self.editor.text;
        let config = &self.shell.runtime.config;
        let picking = self.menu.picking();
        let filter = if picking {
            Some(text.as_str())
        } else {
            text.strip_prefix("/use ")
        };
        let mut list = Vec::new();
        if let Some(filter) = filter {
            if filter.contains(char::is_whitespace) {
                return list;
            }
            let query = filter.to_ascii_lowercase();
            for (name, detail) in self.menu.agents.get_or_init(|| agents(config)) {
                let matches = if picking {
                    name.to_ascii_lowercase().contains(&query)
                        || (name == "agy" && "antigravity".contains(&query))
                } else {
                    name.starts_with(filter)
                };
                if matches {
                    let command = if picking {
                        name.clone()
                    } else {
                        format!("/use {name}")
                    };
                    let detail = if name == &self.shell.name {
                        format!("Current · {detail}")
                    } else {
                        detail.clone()
                    };
                    list.push((command, detail));
                }
            }
        } else if let Some(prefix) = text.strip_prefix("/run ") {
            for (name, flow) in &config.workflows {
                if name.starts_with(prefix) {
                    let detail = if flow.description.is_empty() {
                        route(&flow.stages)
                    } else {
                        printable(&flow.description)
                    };
                    list.push((format!("/run {name}"), detail));
                }
            }
        } else if text.starts_with('/') && !text.contains(char::is_whitespace) {
            for &(name, description) in COMMANDS.iter().filter(|(n, _)| n.starts_with(text)) {
                list.push((name.into(), description.into()));
            }
        }
        // A fully typed name wins over a longer alias with the same prefix.
        if let Some(index) = list.iter().position(|(cmd, _)| cmd == text) {
            list[..=index].rotate_right(1);
        }
        list
    }

    pub(super) fn complete(&mut self) {
        if let Some((command, _)) = self.choices().get(self.menu.selected) {
            let add_space = if self.menu.picking() {
                self.supports_model(command)
            } else if let Some(name) = command.strip_prefix("/use ") {
                self.supports_model(name)
            } else {
                matches!(command.as_str(), "/use" | "/run" | "/session" | "/demo")
                    || command.starts_with("/run ")
            };
            self.set(&format!("{command}{}", if add_space { " " } else { "" }));
        }
    }

    pub(super) fn switch(&mut self, target: &str) -> Result<()> {
        let mut fields = target.split_whitespace();
        let name = fields.next().context("Choose an agent")?;
        let model = fields.next();
        ensure!(fields.next().is_none(), "Usage  /use AGENT [MODEL]");
        if model.is_none() && matches!(name, "openai" | "anthropic" | "ollama") {
            let prefix = if self.menu.picking() { "" } else { "/use " };
            self.set(&format!("{prefix}{name} "));
            return Ok(());
        }
        if self.menu.picking() && name == self.shell.name && model.is_none() {
            self.toggle_picker();
            return Ok(());
        }
        let spec = self.shell.runtime.config.resolve(name, model)?;
        let provider = spec.provider.as_str();
        if crate::is_cli(provider) {
            ensure!(
                crate::installed(provider),
                "{provider} missing from PATH. Choose another agent."
            );
        }
        self.shell.switch(name, spec);
        self.restore();
        if let Some(mut draft) = self.menu.draft.take() {
            draft.forget_history();
            self.editor = draft;
        }
        self.menu.reset();
        self.banner = Some(format!("Switched to {name} · fresh context"));
        Ok(())
    }
}

pub fn route(stages: &[Vec<String>]) -> String {
    stages
        .iter()
        .map(|s| s.join(" + "))
        .collect::<Vec<_>>()
        .join(" → ")
}
