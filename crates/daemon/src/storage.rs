//! The database: sessions, their numbered events, and the folders the user trusts.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use sente_core::api::{AgentModels, AgentUsage, Entry, Place, SessionEvent, SessionInfo};
use sente_core::process::ProcessId;
use sente_core::recording;
use serde::{Deserialize, Serialize};

use crate::now;

/// Each entry upgrades the database by one version. Never change one that has been released.
const UPGRADES: &[&str] = &[
    "
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        record TEXT NOT NULL
    ) STRICT;
    CREATE TABLE events (
        session TEXT NOT NULL REFERENCES sessions (id),
        number INTEGER NOT NULL,
        at INTEGER NOT NULL,
        entry TEXT NOT NULL,
        raw TEXT,
        PRIMARY KEY (session, number)
    ) STRICT;
    CREATE TABLE trusted_projects (
        host TEXT NOT NULL,
        path TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (host, path)
    ) STRICT;
    CREATE TABLE plan_usage (
        agent TEXT PRIMARY KEY,
        usage TEXT NOT NULL
    ) STRICT;
",
    "
    CREATE TABLE models (
        agent TEXT PRIMARY KEY,
        models TEXT NOT NULL
    ) STRICT;
",
];

/// Everything the daemon remembers about a session, apart from its events. New fields need
/// `#[serde(default)]`, so that older records can still be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub info: SessionInfo,
    /// The top folder of the working tree. Two sessions with the same one affect each other's files.
    pub root: PathBuf,
    /// The commit that the session started from, or an empty tree if there was none yet. Unknown
    /// for sessions from before this was stored, and outside Git.
    pub start: Option<String>,
    /// The agent's own ID of the conversation, once there is something to resume.
    pub native_id: Option<String>,
    /// The ID that the agent's terminal was started with. There may be nothing to resume yet.
    #[serde(default)]
    pub planned_id: Option<String>,
    pub agent_version: Option<String>,
    /// The last notice shown to the user.
    pub notice: Option<String>,
    /// The agent and everything under it, to be stopped after a crash.
    pub processes: Vec<ProcessId>,
}

pub struct Storage(Mutex<Connection>);

impl Storage {
    pub fn open(path: &Path) -> Result<Self> {
        create_private(path)?;
        let connection =
            Connection::open(path).with_context(|| format!("could not open {}", path.display()))?;
        Self::prepare(connection, UPGRADES)
    }

    fn prepare(mut connection: Connection, upgrades: &[&str]) -> Result<Self> {
        connection.pragma_update(None, "journal_mode", "WAL")?;
        // A crash of the daemon loses nothing. Losing power can lose the last moments.
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let version: usize =
            connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version <= upgrades.len(),
            "the database belongs to a newer version of Sente"
        );
        for (index, upgrade) in upgrades.iter().enumerate().skip(version) {
            let transaction = connection.transaction()?;
            transaction.execute_batch(upgrade)?;
            transaction.pragma_update(None, "user_version", index + 1)?;
            transaction.commit()?;
        }
        Ok(Self(Mutex::new(connection)))
    }

    pub fn records(&self) -> Result<Vec<Record>> {
        let connection = self.0.lock().unwrap();
        // A crash can happen after an event is stored and before its session is.
        let mut query = connection.prepare(
            "SELECT record, (SELECT max(number) FROM events WHERE session = id) FROM sessions",
        )?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<u64>>(1)?))
        })?;
        rows.map(|row| {
            let (record, last_event) = row?;
            let mut record: Record = serde_json::from_str(&record)?;
            record.info.last_event = last_event.unwrap_or(0);
            Ok(record)
        })
        .collect()
    }

    pub fn save(&self, record: &Record) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT INTO sessions (id, record) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET record = excluded.record",
            params![record.info.id, serde_json::to_string(record)?],
        )?;
        Ok(())
    }

    /// Stores an event with the agent's original message, without account details.
    pub fn append(
        &self,
        session: &str,
        number: u64,
        at: i64,
        entry: &Entry,
        raw: Option<&str>,
    ) -> Result<()> {
        let entry = serde_json::to_string(entry)?;
        self.0.lock().unwrap().execute(
            "INSERT INTO events (session, number, at, entry, raw) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session, number, at, entry, raw.map(recording::clean)],
        )?;
        Ok(())
    }

    pub fn events_after(&self, session: &str, number: u64) -> Result<Vec<SessionEvent>> {
        let connection = self.0.lock().unwrap();
        let mut query = connection.prepare(
            "SELECT number, at, entry FROM events WHERE session = ?1 AND number > ?2
             ORDER BY number",
        )?;
        let rows = query.query_map(params![session, number], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
        })?;
        rows.map(|row| {
            let (number, at, entry) = row?;
            Ok(SessionEvent {
                number: Some(number),
                at,
                entry: serde_json::from_str(&entry)?,
            })
        })
        .collect()
    }

    pub fn trust(&self, project: &Place) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT OR IGNORE INTO trusted_projects (host, path, at) VALUES (?1, ?2, ?3)",
            params![project.host, project.path.to_string_lossy(), now()],
        )?;
        Ok(())
    }

    pub fn is_trusted(&self, project: &Place) -> Result<bool> {
        let found = self
            .0
            .lock()
            .unwrap()
            .query_row(
                "SELECT 1 FROM trusted_projects WHERE host = ?1 AND path = ?2",
                params![project.host, project.path.to_string_lossy()],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn save_usage(&self, usage: &AgentUsage) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT INTO plan_usage (agent, usage) VALUES (?1, ?2)
             ON CONFLICT (agent) DO UPDATE SET usage = excluded.usage",
            params![
                serde_json::to_string(&usage.agent)?,
                serde_json::to_string(&usage.usage)?
            ],
        )?;
        Ok(())
    }

    pub fn usage(&self) -> Result<Vec<AgentUsage>> {
        let connection = self.0.lock().unwrap();
        let mut query = connection.prepare("SELECT agent, usage FROM plan_usage")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (agent, usage) = row?;
            Ok(AgentUsage {
                agent: serde_json::from_str(&agent)?,
                usage: serde_json::from_str(&usage)?,
            })
        })
        .collect()
    }

    pub fn save_models(&self, models: &AgentModels) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT INTO models (agent, models) VALUES (?1, ?2)
             ON CONFLICT (agent) DO UPDATE SET models = excluded.models",
            params![
                serde_json::to_string(&models.agent)?,
                serde_json::to_string(&models.models)?
            ],
        )?;
        Ok(())
    }

    pub fn models(&self) -> Result<Vec<AgentModels>> {
        let connection = self.0.lock().unwrap();
        let mut query = connection.prepare("SELECT agent, models FROM models")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (agent, models) = row?;
            Ok(AgentModels {
                agent: serde_json::from_str(&agent)?,
                models: serde_json::from_str(&models)?,
            })
        })
        .collect()
    }
}

/// Makes sure the file is readable only by the user. SQLite gives its other files the same
/// permissions.
fn create_private(path: &Path) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .with_context(|| format!("could not create {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use sente_core::adapter::{Agent, Mode};
    use sente_core::api::{Interface, Sender, SessionState};
    use sente_core::event::{Capabilities, EventKind};

    use super::*;

    fn storage() -> Storage {
        Storage::prepare(Connection::open_in_memory().unwrap(), UPGRADES).unwrap()
    }

    pub fn record() -> Record {
        Record {
            info: SessionInfo {
                id: "s".to_owned(),
                agent: Agent::Codex,
                capabilities: Capabilities {
                    streams_tool_output: true,
                },
                interface: Interface::Chat,
                mode: Mode::Ask,
                model: None,
                effort: None,
                project: Place::local("/repo"),
                folder: Place::local("/repo"),
                worktree: None,
                title: None,
                state: SessionState::Idle,
                detail: None,
                waiting: Vec::new(),
                agent_running: false,
                background: Vec::new(),
                last_event: 0,
                created_at: 1,
                changed_at: 1,
            },
            root: "/repo".into(),
            start: None,
            native_id: None,
            planned_id: None,
            agent_version: None,
            notice: None,
            processes: Vec::new(),
        }
    }

    fn prompt(text: &str) -> Entry {
        Entry::Prompt {
            text: text.to_owned(),
            from: Sender {
                client: "test".to_owned(),
                acts_for: sente_core::api::ActsFor::Person,
            },
        }
    }

    #[test]
    fn returns_only_the_events_after_a_number() {
        let storage = storage();
        storage.save(&record()).unwrap();
        for (number, text) in [(1, "one"), (2, "two"), (3, "three")] {
            storage.append("s", number, 0, &prompt(text), None).unwrap();
        }
        let events = storage.events_after("s", 1).unwrap();
        assert_eq!(
            events
                .iter()
                .map(|event| (event.number, event.entry.clone()))
                .collect::<Vec<_>>(),
            [(Some(2), prompt("two")), (Some(3), prompt("three"))]
        );
    }

    #[test]
    fn a_session_stored_by_the_first_version_can_still_be_read() {
        let storage = storage();
        let old = r#"{
            "info": {
                "id": "s", "agent": "codex", "capabilities": {"streams_tool_output": true},
                "mode": "ask", "model": null, "effort": null,
                "project": {"host": "local", "path": "/repo"},
                "folder": {"host": "local", "path": "/repo"},
                "worktree": null, "title": null, "state": {"type": "idle"},
                "agent_running": false, "background": [], "last_event": 0,
                "created_at": 1, "changed_at": 1
            },
            "root": "/repo", "native_id": null, "agent_version": null, "notice": null,
            "processes": []
        }"#;
        let insert = "INSERT INTO sessions (id, record) VALUES ('s', ?1)";
        storage.0.lock().unwrap().execute(insert, [old]).unwrap();
        assert_eq!(storage.records().unwrap(), [record()]);
    }

    #[test]
    fn chats_from_before_models_had_descriptions_can_still_be_read() {
        let storage = storage();
        storage.save(&record()).unwrap();
        let old = r#"{"type": "agent", "data": {"type": "ready", "data": {
            "native_id": "1", "version": "2", "login": "subscription", "plan": null,
            "models": ["default", "opus"]
        }}}"#;
        let insert = "INSERT INTO events (session, number, at, entry) VALUES ('s', 1, 0, ?1)";
        storage.0.lock().unwrap().execute(insert, [old]).unwrap();
        let events = storage.events_after("s", 0).unwrap();
        assert!(
            matches!(&events[0].entry, Entry::Agent(EventKind::Ready(ready))
            if ready.native_id == "1" && ready.available_models.is_empty())
        );
    }

    #[test]
    fn numbering_continues_after_a_crash_before_the_session_was_saved() {
        let storage = storage();
        storage.save(&record()).unwrap();
        storage.append("s", 1, 0, &prompt("one"), None).unwrap();
        assert_eq!(storage.records().unwrap()[0].info.last_event, 1);
    }

    #[test]
    fn original_messages_are_stored_without_account_details() {
        let storage = storage();
        storage.save(&record()).unwrap();
        let raw = r#"{"account":{"email":"me@example.com","planType":"max"}}"#;
        let entry = Entry::Agent(EventKind::TurnStarted);
        storage.append("s", 1, 0, &entry, Some(raw)).unwrap();
        let stored: String = storage
            .0
            .lock()
            .unwrap()
            .query_row("SELECT raw FROM events", [], |row| row.get(0))
            .unwrap();
        assert!(stored.contains("max") && !stored.contains("example.com"));
    }

    #[test]
    fn trust_covers_one_project_on_one_host() {
        let storage = storage();
        let project = Place::local("/repo");
        assert!(!storage.is_trusted(&project).unwrap());
        storage.trust(&project).unwrap();
        storage.trust(&project).unwrap();
        assert!(storage.is_trusted(&project).unwrap());
        assert!(!storage.is_trusted(&Place::local("/repo/inner")).unwrap());
        let elsewhere = Place {
            host: "server".to_owned(),
            path: "/repo".into(),
        };
        assert!(!storage.is_trusted(&elsewhere).unwrap());
    }

    #[test]
    fn an_upgrade_keeps_the_data_and_a_newer_database_is_refused() {
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("test.db");
        Storage::open(&path).unwrap().save(&record()).unwrap();

        let newer = [UPGRADES, &["CREATE TABLE added (id INTEGER) STRICT;"]].concat();
        let storage = Storage::prepare(Connection::open(&path).unwrap(), &newer).unwrap();
        assert_eq!(storage.records().unwrap(), [record()]);
        drop(storage);

        let error = Storage::open(&path).err().unwrap();
        assert!(error.to_string().contains("newer version"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
