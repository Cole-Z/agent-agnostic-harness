//! Opt-in local transcripts. A session is bound to one destination so a named
//! history cannot accidentally follow a switch to another provider or model.
use crate::{agent::Conversation, config::valid_name, runtime::Event};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub struct Store(Connection);

#[derive(Debug, Serialize)]
pub struct Summary {
    pub name: String,
    pub target: String,
    pub turns: u64,
    pub updated: String,
}

#[derive(Debug, Serialize)]
pub struct Run {
    pub time: String,
    pub prompt: String,
    pub answer: String,
    pub events: Vec<Event>,
}

pub fn path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("HARNESS_DB") {
        return Ok(PathBuf::from(p));
    }
    let home = PathBuf::from(std::env::var_os("HOME").context("Set HOME or HARNESS_DB")?);
    Ok(home.join(".local/share/agent-agnostic-harness/history.db"))
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(parent)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS sessions(
                name TEXT PRIMARY KEY, target TEXT NOT NULL, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                version INTEGER NOT NULL DEFAULT 0, conversation TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS runs(
                id INTEGER PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(name) ON DELETE CASCADE,
                time TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, prompt TEXT NOT NULL, answer TEXT NOT NULL, events TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS runs_session ON runs(session,id);")?;
        Ok(Self(db))
    }
    pub fn load(&self, name: &str, target: &str) -> Result<(Conversation, u64)> {
        ensure!(
            valid_name(name),
            "Invalid session name. Use letters, digits, hyphens and underscores"
        );
        let row = self
            .0
            .query_row(
                "SELECT target,conversation,version FROM sessions WHERE name=?1",
                [name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((stored, conversation, version)) = row {
            ensure!(
                stored == target,
                "Session '{name}' belongs to {stored}. Use a different session name"
            );
            return Ok((serde_json::from_str(&conversation)?, version));
        }
        Ok((Conversation::default(), 0))
    }
    pub fn save(
        &mut self,
        session: &mut Session,
        conversation: &Conversation,
        prompt: &str,
        answer: &str,
        events: &[Event],
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        let encoded = serde_json::to_string(conversation)?;
        let writes = if session.version == 0 {
            tx.execute("INSERT OR IGNORE INTO sessions(name,target,version,conversation) VALUES(?1,?2,1,?3)",
                params![session.name,session.target,encoded])?
        } else {
            tx.execute("UPDATE sessions SET version=version+1,updated=CURRENT_TIMESTAMP,conversation=?1 WHERE name=?2 AND target=?3 AND version=?4",
                params![encoded,session.name,session.target,session.version])?
        };
        ensure!(
            writes == 1,
            "Session changed in another process. Reopen the session before saving"
        );
        tx.execute(
            "INSERT INTO runs(session,prompt,answer,events) VALUES(?1,?2,?3,?4)",
            params![session.name, prompt, answer, serde_json::to_string(events)?],
        )?;
        tx.commit()?;
        session.version += 1;
        Ok(())
    }
    pub fn list(&self) -> Result<Vec<Summary>> {
        let mut stmt = self.0.prepare(
            "SELECT name,target,version,updated FROM sessions ORDER BY updated DESC,name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Summary {
                name: r.get(0)?,
                target: r.get(1)?,
                turns: r.get(2)?,
                updated: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
    pub fn show(&self, name: &str) -> Result<Vec<Run>> {
        let mut stmt = self
            .0
            .prepare("SELECT time,prompt,answer,events FROM runs WHERE session=?1 ORDER BY id")?;
        let mut rows = stmt.query([name])?;
        let mut runs = vec![];
        while let Some(row) = rows.next()? {
            runs.push(Run {
                time: row.get(0)?,
                prompt: row.get(1)?,
                answer: row.get(2)?,
                events: serde_json::from_str(&row.get::<_, String>(3)?)?,
            });
        }
        ensure!(!runs.is_empty(), "Session '{name}' not found");
        Ok(runs)
    }
    pub fn delete(&self, name: &str) -> Result<()> {
        ensure!(
            self.0
                .execute("DELETE FROM sessions WHERE name=?1", [name])?
                == 1,
            "Session '{name}' not found"
        );
        Ok(())
    }
}

pub struct Session {
    pub name: String,
    pub target: String,
    version: u64,
}
impl Session {
    pub fn open(name: &str, target: String) -> Result<(Self, Conversation)> {
        let (conversation, version) = Store::open(&path()?)?.load(name, &target)?;
        Ok((
            Self {
                name: name.into(),
                target,
                version,
            },
            conversation,
        ))
    }
    pub fn save(
        &mut self,
        conv: &Conversation,
        prompt: &str,
        answer: &str,
        events: &[Event],
    ) -> Result<()> {
        Store::open(&path()?)?.save(self, conv, prompt, answer, events)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_and_bound_to_agent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("history.db"))?;
        let mut session = Session {
            name: "alpha".into(),
            target: "echo".into(),
            version: 0,
        };
        let mut conv = Conversation::default();
        conv.push(crate::agent::Role::User, "hi".into());
        store.save(&mut session, &conv, "hi", "hi", &[])?;
        assert_eq!(store.load("alpha", "echo")?.0.prompt()?, "hi");
        assert!(store.load("alpha", "grok").is_err());
        session.version = 0;
        assert!(store.save(&mut session, &conv, "bad", "bad", &[]).is_err());
        assert_eq!(store.show("alpha")?.len(), 1);
        store.delete("alpha")?;
        assert!(store.show("alpha").is_err());
        Ok(())
    }
}
