//! Presentation state types and workspace helpers for the Rustman UI shell.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_model::{
    Collection, CollectionFolder, CollectionItem, Environment, HttpMethod, KeyValueRow,
    RequestSpec, ResponseData,
};
use core_runner::{
    FunctionalConfig, IterationData, PerformanceConfig, RequestRole, RunnerConfig,
    RunnerProgressSnapshot, RunnerRequestItem, ThresholdMetric, ThresholdOp,
};
use core_script::ScriptRunResult;
use core_storage::{HistoryEntry, WorkspaceStore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::response_model::ParsedResponseBody;

/// Background tabs inactive longer than this drop their parsed AST/highlight buffers.
pub const TAB_SUSPEND_AFTER: Duration = Duration::from_secs(300);

/// Active view displayed in the center workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveWorkspaceView {
    /// A request tab (`RequestTab::id`).
    Request(Uuid),
    /// An environment editor tab (`Environment::id`).
    Environment(Uuid),
    /// A Collection Runner / Load Test tab (`RunnerTab::id`).
    Runner(Uuid),
}

/// Active sub-view inside a Runner tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerViewMode {
    Configure,
    Results,
}

/// Active sub-tab inside Performance results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerfResultTab {
    Summary,
    Errors,
}

/// Filter for Functional runner item results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionalResultFilter {
    All,
    Passed,
    Failed,
}

/// State owned by an open Collection Runner tab (`[RUN]`).
#[derive(Debug)]
pub struct RunnerTab {
    pub id: Uuid,
    pub collection_id: Uuid,
    pub title: String,
    pub original_requests: Vec<RunnerRequestItem>,
    pub requests: Vec<RunnerRequestItem>,
    pub is_performance: bool,
    pub functional_cfg: FunctionalConfig,
    pub performance_cfg: PerformanceConfig,
    /// Optional CSV/JSON dataset for data-driven runs.
    pub iteration_data: Option<IterationData>,
    /// Whether the Performance SLA thresholds (`Pass test if`) section is expanded.
    pub thresholds_expanded: bool,
    pub draft_threshold_metric: ThresholdMetric,
    pub draft_threshold_op: ThresholdOp,
    pub draft_threshold_value: f64,
    /// Duration unit in Performance UI: `false` = seconds, `true` = minutes.
    pub duration_in_minutes: bool,
    pub view_mode: RunnerViewMode,
    pub perf_result_tab: PerfResultTab,
    pub functional_filter: FunctionalResultFilter,
    pub in_flight: bool,
    pub cancel_token: Option<CancellationToken>,
    pub snapshot: Option<RunnerProgressSnapshot>,
    pub error: Option<String>,
}

impl RunnerTab {
    pub fn new(collection_id: Uuid, title: String, requests: Vec<RunnerRequestItem>) -> Self {
        Self {
            id: Uuid::new_v4(),
            collection_id,
            title,
            original_requests: requests.clone(),
            requests,
            is_performance: false,
            functional_cfg: FunctionalConfig::default(),
            performance_cfg: PerformanceConfig::default(),
            iteration_data: None,
            thresholds_expanded: false,
            draft_threshold_metric: ThresholdMetric::P95ResponseTimeMs,
            draft_threshold_op: ThresholdOp::LessThan,
            draft_threshold_value: 500.0,
            duration_in_minutes: false,
            view_mode: RunnerViewMode::Configure,
            perf_result_tab: PerfResultTab::Summary,
            functional_filter: FunctionalResultFilter::All,
            in_flight: false,
            cancel_token: None,
            snapshot: None,
            error: None,
        }
    }

    pub fn enabled_count(&self) -> usize {
        self.requests.iter().filter(|r| r.enabled).count()
    }

    pub fn enabled_main_count(&self) -> usize {
        self.requests
            .iter()
            .filter(|r| r.enabled && r.role == RequestRole::Main)
            .count()
    }

    pub fn build_config(&self) -> RunnerConfig {
        RunnerConfig {
            collection_id: self.collection_id,
            collection_name: self.title.clone(),
            requests: self.requests.clone(),
            mode: if self.is_performance {
                core_runner::RunMode::Performance(self.performance_cfg.clone())
            } else {
                core_runner::RunMode::Functional(self.functional_cfg.clone())
            },
            iteration_data: self.iteration_data.clone(),
        }
    }
}

/// Active panel mode inside the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Collections,
    Environments,
    History,
}

/// Active tab inside the Request Editor pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestEditorTab {
    Params,
    Headers,
    Auth,
    Body,
    Scripts,
    Settings,
}

/// Where an open request tab originated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabSource {
    /// Linked to a persisted collection request.
    Collection {
        collection_id: Uuid,
        request_id: Uuid,
    },
    /// Unsaved scratch tab created with `+`.
    Scratch,
    /// Snapshot opened from the SQLite history list.
    HistorySnapshot,
}

/// State owned by a single floating tab in the titlebar strip.
#[derive(Debug)]
pub struct RequestTab {
    pub id: Uuid,
    pub source: TabSource,
    pub spec: RequestSpec,
    pub dirty: bool,
    pub response: Option<ResponseData>,
    pub parsed_body: Option<Arc<ParsedResponseBody>>,
    pub parsing_response: bool,
    pub response_search_matches: Vec<usize>,
    pub response_search_index: usize,
    pub pre_script_result: Option<ScriptRunResult>,
    pub script_result: Option<ScriptRunResult>,
    pub error: Option<String>,
    pub unresolved_vars: Vec<String>,
    pub in_flight: bool,
    pub cancel_token: Option<CancellationToken>,
    /// Timestamp when this tab was last viewed/active (used for background suspension).
    pub last_active_at: Instant,
}

impl Drop for RequestTab {
    fn drop(&mut self) {
        cleanup_response_temp_file(self.response.as_ref());
    }
}

fn cleanup_response_temp_file(response: Option<&ResponseData>) {
    if let Some(path) = response.and_then(|r| r.temp_file_path.as_ref()) {
        let _ = std::fs::remove_file(path);
    }
}

impl RequestTab {
    pub fn new_scratch() -> Self {
        let mut spec = RequestSpec::new(HttpMethod::Get, "https://httpbin.org/get");
        spec.name = "New Request".to_owned();
        spec.headers
            .push(KeyValueRow::new("Accept", "application/json"));
        Self {
            id: Uuid::new_v4(),
            source: TabSource::Scratch,
            spec,
            dirty: false,
            response: None,
            parsed_body: None,
            parsing_response: false,
            response_search_matches: Vec::new(),
            response_search_index: 0,
            pre_script_result: None,
            script_result: None,
            error: None,
            unresolved_vars: Vec::new(),
            in_flight: false,
            cancel_token: None,
            last_active_at: Instant::now(),
        }
    }

    pub fn from_collection_request(collection_id: Uuid, spec: RequestSpec) -> Self {
        let request_id = spec.id;
        Self {
            id: Uuid::new_v4(),
            source: TabSource::Collection {
                collection_id,
                request_id,
            },
            spec,
            dirty: false,
            response: None,
            parsed_body: None,
            parsing_response: false,
            response_search_matches: Vec::new(),
            response_search_index: 0,
            pre_script_result: None,
            script_result: None,
            error: None,
            unresolved_vars: Vec::new(),
            in_flight: false,
            cancel_token: None,
            last_active_at: Instant::now(),
        }
    }

    pub fn from_history(entry: &HistoryEntry) -> Self {
        Self::from_history_spec(entry.request_spec.clone())
    }

    pub fn from_history_spec(spec: RequestSpec) -> Self {
        Self {
            id: Uuid::new_v4(),
            source: TabSource::HistorySnapshot,
            spec,
            dirty: false,
            response: None,
            parsed_body: None,
            parsing_response: false,
            response_search_matches: Vec::new(),
            response_search_index: 0,
            pre_script_result: None,
            script_result: None,
            error: None,
            unresolved_vars: Vec::new(),
            in_flight: false,
            cancel_token: None,
            last_active_at: Instant::now(),
        }
    }

    /// Replaces the tab's response and deletes any previous spilled temp file.
    pub fn set_response(&mut self, response: ResponseData) {
        cleanup_response_temp_file(self.response.as_ref());
        self.response = Some(response);
        self.parsed_body = None;
        self.response_search_matches.clear();
        self.response_search_index = 0;
        self.last_active_at = Instant::now();
    }

    /// Releases parsed JSON AST and syntax-highlight buffers while preserving raw bytes / temp path.
    pub fn suspend_parsed_state(&mut self) -> bool {
        let had_data = self.parsed_body.is_some() || !self.response_search_matches.is_empty();
        self.parsed_body = None;
        self.response_search_matches.clear();
        self.response_search_index = 0;
        had_data
    }

    /// Returns `true` when raw response data is present but its parsed buffer was suspended.
    pub fn needs_lazy_reparse(&self) -> bool {
        self.response.is_some() && self.parsed_body.is_none() && !self.parsing_response
    }

    /// Short display label for the tab strip.
    pub fn display_title(&self) -> String {
        let name = self.spec.name.trim();
        if !name.is_empty() && name != "New Request" {
            return truncate_chars(name, 26);
        }
        let url = self.spec.url.trim();
        if let Some(idx) = url.find("://") {
            let rest = &url[idx + 3..];
            if let Some(slash) = rest.find('/') {
                let path = &rest[slash..];
                let clean = path.split('?').next().unwrap_or(path);
                if !clean.is_empty() && clean != "/" {
                    return truncate_chars(clean, 24);
                }
            }
            if !rest.is_empty() {
                return truncate_chars(rest, 24);
            }
        }
        if name.is_empty() {
            "Untitled".to_owned()
        } else {
            truncate_chars(name, 24)
        }
    }

    /// Count of enabled query parameters on this tab.
    pub fn active_param_count(&self) -> usize {
        self.spec
            .params
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .count()
    }

    /// Count of enabled headers on this tab.
    pub fn active_header_count(&self) -> usize {
        self.spec
            .headers
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .count()
    }
}

/// Target action for the lightweight inline prompt modal.
#[derive(Debug, Clone)]
pub enum PromptAction {
    NewCollection,
    NewFolder {
        collection_id: Uuid,
        parent_folder_id: Option<Uuid>,
    },
    NewRequest {
        collection_id: Uuid,
        folder_id: Option<Uuid>,
    },
    RenameCollection {
        collection_id: Uuid,
    },
    RenameFolder {
        collection_id: Uuid,
        folder_id: Uuid,
    },
    RenameRequest {
        collection_id: Uuid,
        request_id: Uuid,
    },
    NewEnvironment,
    RenameEnvironment {
        env_id: Uuid,
    },
}

impl PromptAction {
    pub fn title(&self) -> &'static str {
        match self {
            Self::NewCollection => "New Collection",
            Self::NewFolder { .. } => "New Folder",
            Self::NewRequest { .. } => "New Request",
            Self::RenameCollection { .. } => "Rename Collection",
            Self::RenameFolder { .. } => "Rename Folder",
            Self::RenameRequest { .. } => "Rename Request",
            Self::NewEnvironment => "New Environment",
            Self::RenameEnvironment { .. } => "Rename Environment",
        }
    }

    pub fn placeholder(&self) -> &'static str {
        match self {
            Self::NewCollection => "e.g. Payments API",
            Self::NewFolder { .. } => "e.g. Webhooks",
            Self::NewRequest { .. } => "e.g. List Invoices",
            Self::NewEnvironment => "e.g. Staging",
            Self::RenameCollection { .. }
            | Self::RenameFolder { .. }
            | Self::RenameRequest { .. }
            | Self::RenameEnvironment { .. } => "Enter new name",
        }
    }
}

/// Resolves the default Rustman workspace directory (`%APPDATA%\Rustman\workspace` on Windows).
pub fn default_workspace_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Rustman").join("workspace");
    }

    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("rustman").join("workspace");
    }

    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home)
            .join(".config")
            .join("rustman")
            .join("workspace");
    }

    PathBuf::from(".").join(".rustman-workspace")
}

/// Loads collections and environments from disk without seeding starter data.
/// SQLite history is loaded asynchronously after the first frame paints.
pub fn load_workspace(store: &WorkspaceStore) -> (Vec<Collection>, Vec<Environment>) {
    let collections = store.list_collections().unwrap_or_default();
    let environments = store.list_environments().unwrap_or_default();
    (collections, environments)
}

/// Formats a byte length cleanly (e.g., `420 B`, `4.5 KB`, `1.2 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.2} MB", b / MB)
    }
}

/// Truncates a string to at most `max_chars` Unicode scalar values, adding `…` if clipped.
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_owned();
    }
    let prefix: String = input.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{prefix}…")
}

/// Recursively finds a request inside a collection by ID.
pub fn find_request_in_collection(
    collection: &Collection,
    request_id: Uuid,
) -> Option<&RequestSpec> {
    find_request_in_items(&collection.items, request_id)
}

fn find_request_in_items(items: &[CollectionItem], request_id: Uuid) -> Option<&RequestSpec> {
    for item in items {
        match item {
            CollectionItem::Request(req) if req.id == request_id => return Some(req),
            CollectionItem::Folder(folder) => {
                if let Some(found) = find_request_in_items(&folder.items, request_id) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// Recursively finds a folder inside a collection by ID (mutable).
pub fn find_folder_mut(
    items: &mut [CollectionItem],
    folder_id: Uuid,
) -> Option<&mut CollectionFolder> {
    for item in items {
        if let CollectionItem::Folder(folder) = item {
            if folder.id == folder_id {
                return Some(folder);
            }
            if let Some(found) = find_folder_mut(&mut folder.items, folder_id) {
                return Some(found);
            }
        }
    }
    None
}

/// Recursively finds a request inside a collection by ID (mutable).
pub fn find_request_mut(
    items: &mut [CollectionItem],
    request_id: Uuid,
) -> Option<&mut RequestSpec> {
    for item in items {
        match item {
            CollectionItem::Request(req) if req.id == request_id => return Some(req),
            CollectionItem::Folder(folder) => {
                if let Some(found) = find_request_mut(&mut folder.items, request_id) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// Recursively removes a folder by ID from `items`. Returns `true` if removed.
pub fn remove_folder(items: &mut Vec<CollectionItem>, folder_id: Uuid) -> bool {
    if let Some(pos) = items
        .iter()
        .position(|i| matches!(i, CollectionItem::Folder(f) if f.id == folder_id))
    {
        items.remove(pos);
        return true;
    }
    for item in items.iter_mut() {
        if let CollectionItem::Folder(folder) = item
            && remove_folder(&mut folder.items, folder_id)
        {
            return true;
        }
    }
    false
}

/// Recursively removes a request by ID from `items`. Returns `true` if removed.
pub fn remove_request(items: &mut Vec<CollectionItem>, request_id: Uuid) -> bool {
    if let Some(pos) = items
        .iter()
        .position(|i| matches!(i, CollectionItem::Request(r) if r.id == request_id))
    {
        items.remove(pos);
        return true;
    }
    for item in items.iter_mut() {
        if let CollectionItem::Folder(folder) = item
            && remove_request(&mut folder.items, request_id)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_scales_cleanly() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(1024 * 1024 * 3 / 2), "1.50 MB");
    }

    #[test]
    fn tab_display_title_prefers_custom_name_or_url_path() {
        let mut tab = RequestTab::new_scratch();
        assert_eq!(tab.display_title(), "/get");
        tab.spec.name = "List Notifications".to_owned();
        assert_eq!(tab.display_title(), "List Notifications");
    }

    #[test]
    fn load_workspace_returns_empty_without_seeding() {
        let dir = std::env::temp_dir().join(format!("rustman-empty-ws-{}", Uuid::new_v4()));
        let store = WorkspaceStore::open(&dir).expect("open temp workspace");
        let (collections, environments) = load_workspace(&store);
        assert!(collections.is_empty());
        assert!(environments.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_request_in_collection_finds_nested_request() {
        let mut col = Collection::new("Test Collection");
        let mut folder = CollectionFolder::new("Nested");
        let req = RequestSpec::new(HttpMethod::Get, "https://example.com/items");
        let req_id = req.id;
        folder.items.push(CollectionItem::Request(Box::new(req)));
        col.items.push(CollectionItem::Folder(folder));
        assert!(find_request_in_collection(&col, req_id).is_some());
    }

    #[test]
    fn tab_suspension_releases_parsed_buffers_and_keeps_raw_response() {
        let mut tab = RequestTab::new_scratch();
        let resp = ResponseData {
            status: 200,
            status_text: "OK".to_owned(),
            headers: Vec::new(),
            cookies: Vec::new(),
            body_bytes: bytes::Bytes::from_static(br#"{"ok":true}"#),
            content_type: Some("application/json".to_owned()),
            size_bytes: 11,
            is_truncated_preview: false,
            temp_file_path: None,
            timing: core_model::TimingBreakdown::default(),
        };
        tab.parsed_body = Some(Arc::new(ParsedResponseBody::from_bytes(
            &resp.body_bytes,
            resp.content_type.as_deref(),
            false,
        )));
        tab.response_search_matches = vec![0];
        tab.response = Some(resp);

        assert!(tab.suspend_parsed_state());
        assert!(tab.parsed_body.is_none());
        assert!(tab.response_search_matches.is_empty());
        assert!(tab.response.is_some());
        assert!(tab.needs_lazy_reparse());
    }

    #[test]
    fn dropping_tab_removes_spilled_temp_file() {
        let tmp = std::env::temp_dir().join(format!("rustman-tab-drop-{}.tmp", Uuid::new_v4()));
        std::fs::write(&tmp, b"large payload").expect("write temp file");
        assert!(tmp.exists());

        {
            let mut tab = RequestTab::new_scratch();
            tab.set_response(ResponseData {
                status: 200,
                status_text: "OK".to_owned(),
                headers: Vec::new(),
                cookies: Vec::new(),
                body_bytes: bytes::Bytes::from_static(b"large"),
                content_type: Some("text/plain".to_owned()),
                size_bytes: 13,
                is_truncated_preview: true,
                temp_file_path: Some(tmp.clone()),
                timing: core_model::TimingBreakdown::default(),
            });
        }

        assert!(!tmp.exists(), "temp file should be cleaned up on tab drop");
    }
}
