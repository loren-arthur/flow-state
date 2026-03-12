//! JSONL-backed persistence for the Newton event log.
//!
//! `TemperStore` manages a `.temper/` directory containing an append-only
//! `events.jsonl` file. On open it replays existing events; on each append
//! it writes a single JSON line.
//!
//! `ProposalStore` manages `.temper/proposals/{id}/` directories, each with
//! its own `events.jsonl` and a `meta.toml` describing the proposal.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::event_log::{Event, EventLog, EventLogError};

/// Errors produced by the persistence layer.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON parse error on line {line}: {source}")]
    JsonParse {
        line: usize,
        source: serde_json::Error,
    },
    #[error("event log error during replay on line {line}: {source}")]
    Replay {
        line: usize,
        source: EventLogError,
    },
    #[error("serialization error: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("event log error: {0}")]
    EventLog(#[from] EventLogError),
    #[error("proposal not found: {0}")]
    ProposalNotFound(String),
    #[error("TOML serialization error: {0}")]
    TomlSerialize(#[from] toml::ser::Error),
    #[error("TOML parse error: {0}")]
    TomlParse(#[from] toml::de::Error),
}

/// JSONL-backed store living inside a data directory.
///
/// Layout:
/// ```text
/// <data_dir>/
///   events.jsonl   — append-only event log
/// ```
#[derive(Debug)]
pub struct TemperStore {
    /// Root data directory (e.g. `.temper/`).
    data_dir: PathBuf,
    /// Path to the JSONL file.
    events_path: PathBuf,
    /// Replayed + live event log.
    event_log: EventLog,
    /// Number of events that were replayed from disk (everything before this is already persisted).
    replay_count: u64,
}

impl TemperStore {
    /// Open (or create) a store rooted at `data_dir`.
    ///
    /// Creates the directory and `events.jsonl` if they don't exist.
    /// Replays all existing events into a fresh `EventLog`.
    pub fn open(data_dir: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(data_dir)?;
        let events_path = data_dir.join("events.jsonl");

        let mut event_log = EventLog::new();
        let mut line_number: usize = 0;

        if events_path.exists() {
            let file = fs::File::open(&events_path)?;
            let reader = BufReader::new(file);
            for line_result in reader.lines() {
                line_number += 1;
                let line = line_result?;
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let event: Event = serde_json::from_str(trimmed).map_err(|e| {
                    StoreError::JsonParse {
                        line: line_number,
                        source: e,
                    }
                })?;
                event_log.append(event).map_err(|e| StoreError::Replay {
                    line: line_number,
                    source: e,
                })?;
            }
        }

        let replay_count = event_log.current_position();

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            events_path,
            event_log,
            replay_count,
        })
    }

    /// Append an event: writes to the in-memory log and persists a JSONL line.
    pub fn append(&mut self, event: Event) -> Result<u64, StoreError> {
        // Serialize first so we don't mutate the log on serialization failure.
        let json_line = serde_json::to_string(&event)?;

        let position = self.event_log.append(event)?;

        // Append to JSONL file.
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.events_path)?;
        writeln!(file, "{json_line}")?;

        Ok(position)
    }

    /// Borrow the in-memory event log (read-only).
    pub fn event_log(&self) -> &EventLog {
        &self.event_log
    }

    /// Borrow the in-memory event log (mutable — for ordering checks during replay, etc.).
    pub fn event_log_mut(&mut self) -> &mut EventLog {
        &mut self.event_log
    }

    /// Number of events replayed from disk on open.
    pub fn replay_count(&self) -> u64 {
        self.replay_count
    }

    /// Total events (replayed + appended this session).
    pub fn total_events(&self) -> u64 {
        self.event_log.current_position()
    }

    /// Root data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Path to the JSONL file.
    pub fn events_path(&self) -> &Path {
        &self.events_path
    }

    /// Summary for the `graph_status` tool.
    pub fn status(&self) -> BTreeMap<String, serde_json::Value> {
        let mut map = BTreeMap::new();
        map.insert(
            "data_dir".to_string(),
            serde_json::Value::String(self.data_dir.display().to_string()),
        );
        map.insert(
            "events_path".to_string(),
            serde_json::Value::String(self.events_path.display().to_string()),
        );
        map.insert(
            "replay_count".to_string(),
            serde_json::json!(self.replay_count),
        );
        map.insert(
            "total_events".to_string(),
            serde_json::json!(self.total_events()),
        );
        map.insert(
            "session_events".to_string(),
            serde_json::json!(self.total_events() - self.replay_count),
        );
        map
    }
}

// ---------------------------------------------------------------------------
// ProposalStore
// ---------------------------------------------------------------------------

/// Status of a proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProposalStatus {
    Open,
    Closed,
}

/// Metadata stored in each proposal's `meta.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalMeta {
    pub id: String,
    pub name: String,
    pub status: ProposalStatus,
    pub based_on_ref: u64,
    pub created_at: String,
    pub rationale: Option<String>,
}

/// Manages `.temper/proposals/{id}/` directories.
///
/// Each proposal directory contains:
/// - `meta.toml` — proposal metadata
/// - `events.jsonl` — append-only event log (same format as the base log)
#[derive(Debug)]
pub struct ProposalStore {
    proposals_dir: PathBuf,
}

impl ProposalStore {
    /// Create a new `ProposalStore` rooted at `proposals_dir`.
    pub fn new(proposals_dir: PathBuf) -> Self {
        Self { proposals_dir }
    }

    /// Root directory for all proposals.
    pub fn proposals_dir(&self) -> &Path {
        &self.proposals_dir
    }

    /// Create a new proposal, writing its `meta.toml`.
    pub fn create(
        &self,
        name: &str,
        rationale: Option<&str>,
        base_ref: u64,
    ) -> Result<ProposalMeta, StoreError> {
        fs::create_dir_all(&self.proposals_dir)?;

        let now = chrono::Utc::now();
        let short_uuid = &uuid::Uuid::new_v4().to_string()[..8];
        let id = format!("proposal-{}-{}", now.format("%Y%m%d%H%M%S"), short_uuid);

        let meta = ProposalMeta {
            id: id.clone(),
            name: name.to_string(),
            status: ProposalStatus::Open,
            based_on_ref: base_ref,
            created_at: now.to_rfc3339(),
            rationale: rationale.map(|s| s.to_string()),
        };

        let dir = self.proposals_dir.join(&id);
        fs::create_dir_all(&dir)?;

        let toml_str = toml::to_string_pretty(&meta)?;
        fs::write(dir.join("meta.toml"), toml_str)?;

        Ok(meta)
    }

    /// Replay a proposal's `events.jsonl` into an `EventLog`.
    pub fn open_log(&self, id: &str) -> Result<EventLog, StoreError> {
        let dir = self.proposals_dir.join(id);
        if !dir.exists() {
            return Err(StoreError::ProposalNotFound(id.to_string()));
        }

        let events_path = dir.join("events.jsonl");
        let mut event_log = EventLog::new();

        if events_path.exists() {
            let file = fs::File::open(&events_path)?;
            let reader = BufReader::new(file);
            let mut line_number: usize = 0;
            for line_result in reader.lines() {
                line_number += 1;
                let line = line_result?;
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let event: Event = serde_json::from_str(trimmed).map_err(|e| {
                    StoreError::JsonParse {
                        line: line_number,
                        source: e,
                    }
                })?;
                event_log.append(event).map_err(|e| StoreError::Replay {
                    line: line_number,
                    source: e,
                })?;
            }
        }

        Ok(event_log)
    }

    /// Append an event to a proposal's `events.jsonl`, returning the line position.
    pub fn append(&self, id: &str, event: &Event) -> Result<u64, StoreError> {
        let dir = self.proposals_dir.join(id);
        if !dir.exists() {
            return Err(StoreError::ProposalNotFound(id.to_string()));
        }

        let json_line = serde_json::to_string(event)?;

        let events_path = dir.join("events.jsonl");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&events_path)?;
        writeln!(file, "{json_line}")?;

        // Count lines to return position (0-indexed).
        let count = BufReader::new(fs::File::open(&events_path)?)
            .lines()
            .filter(|l| l.as_ref().is_ok_and(|s| !s.trim().is_empty()))
            .count();

        Ok(count as u64 - 1)
    }

    /// List all proposals by reading `meta.toml` from each subdirectory.
    pub fn list(&self) -> Result<Vec<ProposalMeta>, StoreError> {
        if !self.proposals_dir.exists() {
            return Ok(Vec::new());
        }

        let mut metas = Vec::new();
        for entry in fs::read_dir(&self.proposals_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let meta_path = entry.path().join("meta.toml");
            if meta_path.exists() {
                let content = fs::read_to_string(&meta_path)?;
                let meta: ProposalMeta = toml::from_str(&content)?;
                metas.push(meta);
            }
        }
        metas.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(metas)
    }

    /// Load metadata for a single proposal.
    pub fn load_meta(&self, id: &str) -> Result<ProposalMeta, StoreError> {
        let meta_path = self.proposals_dir.join(id).join("meta.toml");
        if !meta_path.exists() {
            return Err(StoreError::ProposalNotFound(id.to_string()));
        }
        let content = fs::read_to_string(&meta_path)?;
        let meta: ProposalMeta = toml::from_str(&content)?;
        Ok(meta)
    }

    /// Close a proposal (set status to Closed in `meta.toml`).
    pub fn close(&self, id: &str) -> Result<(), StoreError> {
        let mut meta = self.load_meta(id)?;
        meta.status = ProposalStatus::Closed;
        let toml_str = toml::to_string_pretty(&meta)?;
        fs::write(self.proposals_dir.join(id).join("meta.toml"), toml_str)?;
        Ok(())
    }

    /// Discard a proposal by deleting its directory.
    pub fn discard(&self, id: &str) -> Result<(), StoreError> {
        let dir = self.proposals_dir.join(id);
        if !dir.exists() {
            return Err(StoreError::ProposalNotFound(id.to_string()));
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_log::Event;

    fn node_created(id: &str) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: None,
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn test_open_creates_dir_and_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");
        let store = TemperStore::open(&data_dir).expect("open");
        assert!(data_dir.exists());
        assert_eq!(store.replay_count(), 0);
        assert_eq!(store.total_events(), 0);
    }

    #[test]
    fn test_append_persists_and_replays() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");

        // First session: write 3 events.
        {
            let mut store = TemperStore::open(&data_dir).expect("open");
            store.append(node_created("n1")).expect("append");
            store.append(node_created("n2")).expect("append");
            store.append(node_created("n3")).expect("append");
            assert_eq!(store.total_events(), 3);
            assert_eq!(store.replay_count(), 0);
        }

        // Second session: should replay all 3.
        {
            let store = TemperStore::open(&data_dir).expect("open");
            assert_eq!(store.replay_count(), 3);
            assert_eq!(store.total_events(), 3);
        }
    }

    #[test]
    fn test_append_after_replay() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");

        {
            let mut store = TemperStore::open(&data_dir).expect("open");
            store.append(node_created("n1")).expect("append");
        }

        {
            let mut store = TemperStore::open(&data_dir).expect("open");
            assert_eq!(store.replay_count(), 1);
            store.append(node_created("n2")).expect("append");
            assert_eq!(store.total_events(), 2);
        }

        // Third session sees both.
        {
            let store = TemperStore::open(&data_dir).expect("open");
            assert_eq!(store.replay_count(), 2);
        }
    }

    #[test]
    fn test_ordering_enforced_on_replay() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");
        let events_path = data_dir.join("events.jsonl");

        fs::create_dir_all(&data_dir).expect("mkdir");

        // Write a bad JSONL: NodeConfidenceSet without prior NodeCreated.
        let bad_event = serde_json::json!({
            "event_type": "NodeConfidenceSet",
            "node_id": "nonexistent",
            "score": 0.5,
            "reason": null
        });
        fs::write(&events_path, format!("{}\n", bad_event)).expect("write");

        let result = TemperStore::open(&data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, StoreError::Replay { line: 1, .. }),
            "expected Replay error on line 1, got: {err:?}"
        );
    }

    #[test]
    fn test_status() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");
        let mut store = TemperStore::open(&data_dir).expect("open");
        store.append(node_created("n1")).expect("append");
        let status = store.status();
        assert_eq!(status["total_events"], serde_json::json!(1));
        assert_eq!(status["session_events"], serde_json::json!(1));
        assert_eq!(status["replay_count"], serde_json::json!(0));
    }

    // -----------------------------------------------------------------------
    // ProposalStore tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_proposal_create_and_list() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let proposals_dir = tmp.path().join("proposals");
        let store = ProposalStore::new(proposals_dir);

        let p1 = store.create("First proposal", Some("reason one"), 10).expect("create p1");
        let p2 = store.create("Second proposal", None, 20).expect("create p2");

        assert_eq!(p1.status, ProposalStatus::Open);
        assert_eq!(p2.status, ProposalStatus::Open);
        assert!(p1.id.starts_with("proposal-"));
        assert!(p2.id.starts_with("proposal-"));

        let list = store.list().expect("list");
        assert_eq!(list.len(), 2);
        let names: Vec<&str> = list.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"First proposal"));
        assert!(names.contains(&"Second proposal"));
    }

    #[test]
    fn test_proposal_append_and_open_log() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let proposals_dir = tmp.path().join("proposals");
        let store = ProposalStore::new(proposals_dir);

        let meta = store.create("Test", None, 0).expect("create");

        let e1 = node_created("pn1");
        let e2 = node_created("pn2");
        let e3 = node_created("pn3");

        store.append(&meta.id, &e1).expect("append 1");
        store.append(&meta.id, &e2).expect("append 2");
        let pos = store.append(&meta.id, &e3).expect("append 3");
        assert_eq!(pos, 2);

        let log = store.open_log(&meta.id).expect("open_log");
        assert_eq!(log.current_position(), 3);

        let events: Vec<_> = log.read_from(0).collect();
        assert_eq!(events.len(), 3);
        assert!(matches!(&events[0].1, Event::NodeCreated { id, .. } if id == "pn1"));
        assert!(matches!(&events[2].1, Event::NodeCreated { id, .. } if id == "pn3"));
    }

    #[test]
    fn test_proposal_close_and_discard() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let proposals_dir = tmp.path().join("proposals");
        let store = ProposalStore::new(proposals_dir);

        let p1 = store.create("To close", None, 5).expect("create p1");
        let p2 = store.create("To discard", None, 5).expect("create p2");

        // Close p1
        store.close(&p1.id).expect("close");
        let meta1 = store.load_meta(&p1.id).expect("load_meta p1");
        assert_eq!(meta1.status, ProposalStatus::Closed);

        // Discard p2
        store.discard(&p2.id).expect("discard");
        assert!(store.load_meta(&p2.id).is_err());

        // List should only contain the closed one
        let list = store.list().expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, p1.id);
        assert_eq!(list[0].status, ProposalStatus::Closed);
    }
}
