//! JSONL-backed persistence for the Newton event log.
//!
//! `TemperStore` manages a `.temper/` directory containing an append-only
//! `events.jsonl` file. On open it replays existing events; on each append
//! it writes a single JSON line.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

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
}
