//! Lightweight local session persistence (`session.json`) for fast tab restoration.

use std::path::Path;

use core_model::RequestSpec;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::state::{RequestTab, TabSource};

pub const SESSION_FILE_NAME: &str = "session.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionState {
    pub version: u32,
    pub tabs: Vec<SavedTab>,
    pub active_tab_index: usize,
    pub active_env_id: Option<Uuid>,
    #[serde(default)]
    pub open_env_tabs: Vec<Uuid>,
    pub sidebar_open: bool,
    pub drawer_open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedTab {
    Collection {
        collection_id: Uuid,
        request_id: Uuid,
        #[serde(default)]
        dirty: bool,
        #[serde(default)]
        spec: Option<RequestSpec>,
    },
    Scratch {
        spec: RequestSpec,
        #[serde(default)]
        dirty: bool,
    },
    HistorySnapshot {
        spec: RequestSpec,
    },
}

impl SessionState {
    pub fn from_shell(
        tabs: &[RequestTab],
        active_tab_id: Uuid,
        active_env_id: Option<Uuid>,
        open_env_tabs: &[Uuid],
        sidebar_open: bool,
        drawer_open: bool,
    ) -> Self {
        let mut active_tab_index = 0;
        let saved_tabs = tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                if tab.id == active_tab_id {
                    active_tab_index = idx;
                }
                match tab.source {
                    TabSource::Collection {
                        collection_id,
                        request_id,
                    } => SavedTab::Collection {
                        collection_id,
                        request_id,
                        dirty: tab.dirty,
                        // Persist inline edits only when dirty to keep session.json tiny.
                        spec: tab.dirty.then(|| tab.spec.clone()),
                    },
                    TabSource::Scratch => SavedTab::Scratch {
                        spec: tab.spec.clone(),
                        dirty: tab.dirty,
                    },
                    TabSource::HistorySnapshot => SavedTab::HistorySnapshot {
                        spec: tab.spec.clone(),
                    },
                }
            })
            .collect();

        Self {
            version: 1,
            tabs: saved_tabs,
            active_tab_index,
            active_env_id,
            open_env_tabs: open_env_tabs.to_vec(),
            sidebar_open,
            drawer_open,
        }
    }

    pub fn load(workspace_root: &Path) -> Option<Self> {
        let path = workspace_root.join(SESSION_FILE_NAME);
        let content = std::fs::read_to_string(path).ok()?;
        let state: Self = serde_json::from_str(&content).ok()?;
        if state.version != 1 {
            return None;
        }
        Some(state)
    }

    pub fn save_atomic(&self, workspace_root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(workspace_root)?;
        let path = workspace_root.join(SESSION_FILE_NAME);
        let tmp = workspace_root.join(format!("{SESSION_FILE_NAME}.tmp"));
        let json = serde_json::to_vec(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        std::fs::write(&tmp, json)?;
        // Windows `rename` fails if the destination exists; remove first if needed.
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
        std::fs::rename(&tmp, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_model::HttpMethod;

    #[test]
    fn session_roundtrips_tabs_and_flags() {
        let dir = std::env::temp_dir().join(format!("rustman-session-test-{}", Uuid::new_v4()));
        let mut scratch = RequestTab::new_scratch();
        scratch.spec = RequestSpec::new(HttpMethod::Post, "https://example.com/items");
        scratch.dirty = true;

        let col_id = Uuid::new_v4();
        let req_spec = RequestSpec::new(HttpMethod::Get, "https://example.com/users");
        let col_tab = RequestTab::from_collection_request(col_id, req_spec.clone());
        let active_id = col_tab.id;
        let env_id = Uuid::new_v4();

        let state = SessionState::from_shell(
            &[scratch, col_tab],
            active_id,
            Some(env_id),
            &[env_id],
            true,
            false,
        );
        state.save_atomic(&dir).expect("save session");

        let loaded = SessionState::load(&dir).expect("load session");
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.active_tab_index, 1);
        assert_eq!(loaded.active_env_id, Some(env_id));
        assert_eq!(loaded.open_env_tabs, vec![env_id]);
        assert!(loaded.sidebar_open);
        assert!(!loaded.drawer_open);

        match &loaded.tabs[1] {
            SavedTab::Collection {
                collection_id,
                request_id,
                dirty,
                spec,
            } => {
                assert_eq!(*collection_id, col_id);
                assert_eq!(*request_id, req_spec.id);
                assert!(!dirty);
                assert!(spec.is_none());
            }
            _ => panic!("expected collection tab"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
