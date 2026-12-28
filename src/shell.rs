use agent_agnostic_harness::{
    agent::Conversation,
    config::AgentSpec,
    demo,
    runtime::{Event, Outcome, Reporter, Runtime},
    store::Session,
};
use anyhow::{ensure, Context, Result};

#[derive(Clone)]
pub enum Action {
    Chat(String),
    Workflow { flow: String, goal: String },
    Demo(String),
}

impl Action {
    pub fn label(&self) -> String {
        match self {
            Self::Demo(version) => demo::goal(version),
            Self::Chat(prompt) => prompt.clone(),
            Self::Workflow { goal, .. } => goal.clone(),
        }
    }
    pub fn is_chat(&self) -> bool {
        matches!(self, Self::Chat(_))
    }
}

pub struct Shell {
    pub runtime: Runtime,
    pub name: String,
    pub spec: AgentSpec,
    pub session: Option<Session>,
    pub conversation: Conversation,
}

impl Shell {
    pub fn new(
        runtime: Runtime,
        name: String,
        spec: AgentSpec,
        session: Option<String>,
    ) -> Result<Self> {
        let mut shell = Self {
            runtime,
            name,
            spec,
            session: None,
            conversation: Conversation::default(),
        };
        if let Some(session) = session {
            shell.resume(&session)?;
        }
        Ok(shell)
    }

    pub fn resume(&mut self, name: &str) -> Result<()> {
        if let Some(url) = &self.spec.url {
            ensure!(
                !url.contains('?'),
                "Saving sessions with query strings in the URL is disabled"
            );
        }
        let target = format!(
            "{} ({})",
            self.name,
            [
                Some(self.spec.provider.clone()),
                self.spec.model.clone(),
                self.spec.command.as_ref().map(|c| c.command.clone()),
                self.spec.url.clone(),
                self.spec
                    .url
                    .as_ref()
                    .map(|_| self.spec.protocol.label().into()),
                self.spec
                    .workspace
                    .as_ref()
                    .map(|p| p.display().to_string())
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        );
        let (session, conv) = Session::open(name, target)?;
        self.session = Some(session);
        self.conversation = conv;
        Ok(())
    }

    pub fn switch(&mut self, name: &str, spec: AgentSpec) {
        self.name = name.to_owned();
        self.spec = spec;
        self.clear();
    }
    pub fn clear(&mut self) {
        self.conversation = Conversation::default();
        self.session = None;
    }

    pub fn apply(&mut self, action: &Action, mut result: Outcome, events: &[Event]) -> Result<()> {
        if let Some(conv) = result.conversation.take() {
            self.conversation = conv;
        }
        if let Some(session) = &mut self.session {
            session.save(
                &self.conversation,
                &action.label(),
                &result.reply.text,
                events,
            )?;
        }
        Ok(())
    }

    pub fn execute(
        &self,
        action: Action,
        reporter: Reporter,
    ) -> impl std::future::Future<Output = Result<Outcome>> + Send + 'static {
        let (runtime, name, spec, conversation) = (
            self.runtime.clone(),
            self.name.clone(),
            self.spec.clone(),
            if action.is_chat() {
                self.conversation.clone()
            } else {
                Conversation::default()
            },
        );
        async move {
            match action {
                Action::Chat(prompt) => {
                    runtime
                        .chat(&name, &spec, conversation, &prompt, &reporter)
                        .await
                }
                Action::Workflow { flow, goal } => runtime.run(&flow, &goal, &reporter).await,
                Action::Demo(version) => demo::run(&version, &reporter).await,
            }
        }
    }
}

pub fn parse_workflow(input: &str) -> Result<Action> {
    let (flow, goal) = input
        .trim()
        .split_once(char::is_whitespace)
        .context("Usage  /run WORKFLOW GOAL")?;
    ensure!(!goal.trim().is_empty(), "Supply a goal");
    Ok(Action::Workflow {
        flow: flow.into(),
        goal: goal.trim().into(),
    })
}
