//! Main Obsidian Glass UI shell for Rustman (Phase 04).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use core_codegen::{SnippetLanguage, looks_like_curl, parse_curl};
use core_http::HttpEngine;
use core_model::{
    Collection, CollectionFolder, CollectionItem, EnvVariable, Environment, HttpMethod,
    KeyValueRow, RequestSpec,
};
use core_script::{ScriptLimits, ScriptResponse, env_to_map, run_script};
use core_storage::{
    HistoryEntry, SqliteStore, VariableContext, WorkspaceStore, import_postman_collection,
    import_postman_environment, resolve_variables,
};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, actions,
    assets::IconName,
    component::{
        button::{Button, ButtonVariants},
        h_resizable,
        input::{EditorState, Input, InputEvent, InputState},
        menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
        resizable_panel, v_resizable,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::data_table::TableLayouts;
use crate::editor_panel::RequestEditorInputs;
use crate::env_manager::EnvManagerState;
use crate::request_editor::{parse_url_query_params, strip_url_query};
use crate::response_model::{ResponseBodyMode, ResponseTab};
use crate::runner_panel::RunnerInputs;
use crate::runtime;
use crate::session::{SavedTab, SessionState};
use crate::state::{
    ActiveWorkspaceView, PromptAction, RequestEditorTab, RequestTab, RunnerTab, SidebarMode,
    TAB_SUSPEND_AFTER, TabSource, default_workspace_dir, find_folder_mut,
    find_request_in_collection, find_request_mut, load_workspace, remove_folder, remove_request,
    truncate_chars,
};
use crate::theme::ObsidianTheme;

actions!(
    rustman_shell,
    [
        SendRequest,
        SaveRequest,
        NewTab,
        CloseTab,
        ToggleDrawer,
        OpenCommandPalette,
        FocusResponseSearch
    ]
);

pub const APP_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", SendRequest, None),
        KeyBinding::new("cmd-enter", SendRequest, None),
        KeyBinding::new("ctrl-s", SaveRequest, None),
        KeyBinding::new("cmd-s", SaveRequest, None),
        KeyBinding::new("ctrl-t", NewTab, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        KeyBinding::new("ctrl-f", FocusResponseSearch, None),
        KeyBinding::new("cmd-f", FocusResponseSearch, None),
    ]);
}

pub struct RustmanShell {
    pub(crate) theme: ObsidianTheme,
    pub(crate) workspace: WorkspaceStore,
    sqlite: Option<SqliteStore>,
    http_engine: Option<Arc<HttpEngine>>,

    // Domain data loaded from workspace
    pub(crate) collections: Vec<Collection>,
    pub(crate) environments: Vec<Environment>,
    pub(crate) active_env_id: Option<Uuid>,
    history: Vec<HistoryEntry>,

    // UI navigation state
    sidebar_mode: SidebarMode,
    pub(crate) sidebar_open: bool,
    pub(crate) drawer_open: bool,
    pub(crate) expanded_collections: HashSet<Uuid>,
    expanded_folders: HashSet<Uuid>,
    pub(crate) active_request_tab: RequestEditorTab,
    pub(crate) status_notice: Option<String>,

    // Open request, environment, & runner tabs
    pub(crate) tabs: Vec<RequestTab>,
    pub(crate) active_tab_id: Uuid,
    pub(crate) open_env_tabs: Vec<Uuid>,
    pub(crate) runner_tabs: Vec<RunnerTab>,
    pub(crate) active_view: ActiveWorkspaceView,

    // Response Viewer & Snippet Drawer state
    pub(crate) active_response_tab: ResponseTab,
    pub(crate) response_body_mode: ResponseBodyMode,
    pub(crate) response_search_open: bool,
    pub(crate) response_search_input: Entity<InputState>,
    pub(crate) response_editor: Entity<EditorState>,
    pub(crate) response_editor_lang: &'static str,
    pub(crate) pending_response_sync: bool,
    pub(crate) pending_response_scroll_line: Option<usize>,
    pub(crate) response_copied: bool,
    pub(crate) snippet_language: SnippetLanguage,
    pub(crate) snippet_copied: bool,

    // Command Palette & Environment Manager state
    pub(crate) palette_open: bool,
    pub(crate) palette_selected_index: usize,
    pub(crate) palette_input: Entity<InputState>,
    pub(crate) env_manager: EnvManagerState,
    pub(crate) pending_env_sync: bool,
    pub(crate) runner_inputs: RunnerInputs,
    pub(crate) syncing_runner_inputs: bool,
    pub(crate) table_layouts: TableLayouts,

    // Inputs
    url_input: Entity<InputState>,
    prompt_action: Option<PromptAction>,
    prompt_input: Entity<InputState>,
    syncing_url: bool,
    pending_url_sync: Option<String>,
    pending_params_sync: Option<String>,
    pub(crate) editor: RequestEditorInputs,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RustmanShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = ObsidianTheme::dark();
        let workspace_dir = default_workspace_dir();
        let workspace = WorkspaceStore::open(&workspace_dir).unwrap_or_else(|err| {
            tracing::error!(
                "Failed to open workspace at {}: {err}",
                workspace_dir.display()
            );
            WorkspaceStore::open(PathBuf::from(".rustman-workspace"))
                .expect("fallback workspace creation")
        });

        let sqlite = SqliteStore::open(workspace.db_path())
            .map_err(|err| tracing::error!("Failed to open SQLite history store: {err}"))
            .ok();

        let http_engine = HttpEngine::new()
            .map(Arc::new)
            .map_err(|err| tracing::error!("Failed to initialize HttpEngine: {err}"))
            .ok();

        let (collections, environments) = load_workspace(&workspace);
        let session = SessionState::load(workspace.root());
        let active_env_id = session
            .as_ref()
            .and_then(|s| s.active_env_id)
            .filter(|id| environments.iter().any(|e| e.id == *id))
            .or_else(|| environments.first().map(|e| e.id));
        let sidebar_open = session.as_ref().is_none_or(|s| s.sidebar_open);
        let drawer_open = session.as_ref().is_none_or(|s| s.drawer_open);

        let mut expanded_collections = HashSet::new();
        let mut expanded_folders = HashSet::new();
        if let Some(first_col) = collections.first() {
            expanded_collections.insert(first_col.id);
            for item in &first_col.items {
                if let CollectionItem::Folder(folder) = item {
                    expanded_folders.insert(folder.id);
                }
            }
        }

        let (tabs, active_tab_id) = restore_tabs_from_session(session.as_ref(), &collections);
        let open_env_tabs: Vec<Uuid> = session
            .as_ref()
            .map(|s| {
                s.open_env_tabs
                    .iter()
                    .copied()
                    .filter(|id| environments.iter().any(|e| e.id == *id))
                    .collect()
            })
            .unwrap_or_default();
        let initial_url = tabs
            .iter()
            .find(|t| t.id == active_tab_id)
            .map(|t| t.spec.url.clone())
            .unwrap_or_default();

        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Enter request URL or {{baseUrl}}/path")
                .default_value(initial_url)
        });
        let prompt_input = cx.new(|cx| InputState::new(window, cx).placeholder("Enter name"));
        let palette_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search requests, environments, commands...")
        });
        let response_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search in response..."));

        let palette_sub = cx.subscribe(&palette_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.palette_selected_index = 0;
                cx.notify();
            }
        });

        let response_search_sub = cx.subscribe(
            &response_search_input,
            |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.refresh_response_search(cx),
                InputEvent::PressEnter { .. } => this.step_response_search(true, cx),
                _ => {}
            },
        );

        let url_sub = cx.subscribe(&url_input, |this, input, event: &InputEvent, cx| {
            if this.syncing_url {
                return;
            }
            match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    let changed = if let Some(tab) = this.active_tab_mut()
                        && tab.spec.url != value
                    {
                        tab.spec.url = value.clone();
                        tab.dirty = true;
                        true
                    } else {
                        false
                    };
                    if changed {
                        this.pending_params_sync = Some(value);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.send_active_request(cx);
                }
                _ => {}
            }
        });

        let prompt_sub = cx.subscribe(&prompt_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.confirm_prompt(cx);
            }
        });

        let shell_entity = cx.entity().downgrade();
        let ctrl_k_sub = cx.intercept_keystrokes(move |event, window, cx| {
            let ks = &event.keystroke;
            let is_cmd_k = ks.key.eq_ignore_ascii_case("k")
                && !ks.modifiers.alt
                && !ks.modifiers.shift
                && (ks.modifiers.control || ks.modifiers.platform);
            if is_cmd_k && let Some(entity) = shell_entity.upgrade() {
                cx.stop_propagation();
                entity.update(cx, |this, cx| {
                    if this.palette_open {
                        this.close_command_palette(cx);
                    } else {
                        this.open_command_palette(window, cx);
                    }
                });
            }
        });

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let editor = RequestEditorInputs::new(window, cx);
        let env_manager = EnvManagerState::new(window, cx);
        let (runner_inputs, runner_subs) = RunnerInputs::new(window, cx);
        let response_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .folding(true)
                .searchable(true)
        });

        let mut shell = Self {
            theme,
            workspace,
            sqlite,
            http_engine,
            collections,
            environments,
            active_env_id,
            history: Vec::new(),
            sidebar_mode: SidebarMode::Collections,
            sidebar_open,
            drawer_open,
            expanded_collections,
            expanded_folders,
            active_request_tab: RequestEditorTab::Params,
            status_notice: None,
            tabs,
            active_tab_id,
            open_env_tabs,
            runner_tabs: Vec::new(),
            active_view: ActiveWorkspaceView::Request(active_tab_id),
            active_response_tab: ResponseTab::Body,
            response_body_mode: ResponseBodyMode::Json,
            response_search_open: false,
            response_search_input,
            response_editor,
            response_editor_lang: "json",
            pending_response_sync: false,
            pending_response_scroll_line: None,
            response_copied: false,
            snippet_language: SnippetLanguage::Curl,
            snippet_copied: false,
            palette_open: false,
            palette_selected_index: 0,
            palette_input,
            env_manager,
            pending_env_sync: false,
            runner_inputs,
            syncing_runner_inputs: false,
            table_layouts: TableLayouts::default(),
            url_input,
            prompt_action: None,
            prompt_input,
            syncing_url: false,
            pending_url_sync: None,
            pending_params_sync: None,
            editor,
            focus_handle,
            _subscriptions: {
                let mut subs = vec![
                    url_sub,
                    prompt_sub,
                    response_search_sub,
                    palette_sub,
                    ctrl_k_sub,
                ];
                subs.extend(runner_subs);
                subs
            },
        };
        shell.sync_editor_inputs(window, cx);
        shell.sync_env_manager_inputs(window, cx);
        // Lazy-load SQLite history after the first frame paints to keep cold startup fast.
        shell.spawn_initial_history_load(cx);
        shell
    }

    fn spawn_initial_history_load(&self, cx: &mut Context<Self>) {
        if self.sqlite.is_none() {
            return;
        }
        let db_path = self.workspace.db_path();
        let Ok(rt) = runtime::handle() else {
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            let loaded = tokio::task::spawn_blocking(move || {
                SqliteStore::open(db_path)
                    .ok()
                    .and_then(|db| db.list_history(100).ok())
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            let _ = tx.send(loaded);
        });
        cx.spawn(async move |this, cx| {
            let Ok(entries) = rx.await else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                if !entries.is_empty() && shell.history.is_empty() {
                    shell.history = entries;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn persist_session(&self) {
        let state = SessionState::from_shell(
            &self.tabs,
            self.active_tab_id,
            self.active_env_id,
            &self.open_env_tabs,
            self.sidebar_open,
            self.drawer_open,
        );
        let root = self.workspace.root().to_path_buf();
        if let Ok(rt) = runtime::handle() {
            rt.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || state.save_atomic(&root)).await;
            });
        } else {
            let _ = state.save_atomic(&root);
        }
    }

    /// Drops parsed JSON/highlight buffers for background tabs inactive > 5 minutes.
    fn sweep_suspended_tabs(&mut self) {
        let active_id = self.active_tab_id;
        let now = std::time::Instant::now();
        for tab in &mut self.tabs {
            if tab.id != active_id
                && !tab.in_flight
                && now.duration_since(tab.last_active_at) >= TAB_SUSPEND_AFTER
            {
                tab.suspend_parsed_state();
            }
        }
    }

    pub(crate) fn active_tab(&self) -> Option<&RequestTab> {
        self.tabs.iter().find(|t| t.id == self.active_tab_id)
    }

    pub(crate) fn active_tab_mut(&mut self) -> Option<&mut RequestTab> {
        let id = self.active_tab_id;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub(crate) fn set_url_input_silently(&mut self, url: String, cx: &mut Context<Self>) {
        self.pending_url_sync = Some(url);
        cx.notify();
    }

    pub(crate) fn active_env(&self) -> Option<&Environment> {
        self.active_env_id
            .and_then(|id| self.environments.iter().find(|e| e.id == id))
    }

    fn any_in_flight(&self) -> bool {
        self.tabs.iter().any(|t| t.in_flight)
    }

    fn sync_url_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .active_tab()
            .map(|t| t.spec.url.clone())
            .unwrap_or_default();
        self.syncing_url = true;
        self.url_input.update(cx, |state, cx| {
            state.set_value(url, window, cx);
        });
        self.syncing_url = false;
    }

    fn sync_active_tab_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_url_sync = None;
        self.pending_params_sync = None;
        self.sync_url_input(window, cx);
        self.sync_editor_inputs(window, cx);
    }

    fn select_tab(&mut self, tab_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_view == ActiveWorkspaceView::Request(tab_id) && self.active_tab_id == tab_id
        {
            return;
        }
        let mut reparse_target = None;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.last_active_at = std::time::Instant::now();
            if tab.needs_lazy_reparse() {
                reparse_target = tab.response.clone();
            }
        } else {
            return;
        }
        self.active_tab_id = tab_id;
        self.active_view = ActiveWorkspaceView::Request(tab_id);
        self.sweep_suspended_tabs();
        self.sync_active_tab_views(window, cx);
        self.pending_response_sync = true;
        if let Some(resp) = reparse_target {
            self.spawn_response_parse(tab_id, &resp, cx);
        }
        self.persist_session();
        cx.notify();
    }

    pub(crate) fn open_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = RequestTab::new_scratch();
        self.active_tab_id = tab.id;
        self.active_view = ActiveWorkspaceView::Request(tab.id);
        self.tabs.push(tab);
        self.sweep_suspended_tabs();
        self.sync_active_tab_views(window, cx);
        self.persist_session();
        cx.notify();
    }

    pub(crate) fn open_environment_tab(
        &mut self,
        env_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.environments.iter().any(|e| e.id == env_id) {
            return;
        }
        if !self.open_env_tabs.contains(&env_id) {
            self.open_env_tabs.push(env_id);
        }
        self.active_view = ActiveWorkspaceView::Environment(env_id);
        self.sync_env_manager_inputs(window, cx);
        self.persist_session();
        cx.notify();
    }

    pub(crate) fn close_environment_tab(
        &mut self,
        env_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.open_env_tabs.iter().position(|id| *id == env_id) else {
            return;
        };
        self.open_env_tabs.remove(pos);
        if self.active_view == ActiveWorkspaceView::Environment(env_id) {
            if let Some(&next_env_id) = self
                .open_env_tabs
                .get(pos.min(self.open_env_tabs.len().saturating_sub(1)))
            {
                self.active_view = ActiveWorkspaceView::Environment(next_env_id);
                self.sync_env_manager_inputs(window, cx);
            } else {
                self.active_view = ActiveWorkspaceView::Request(self.active_tab_id);
                self.sync_active_tab_views(window, cx);
                self.pending_response_sync = true;
            }
        }
        self.persist_session();
        cx.notify();
    }

    pub(crate) fn set_active_environment(&mut self, env_id: Option<Uuid>, cx: &mut Context<Self>) {
        self.active_env_id = env_id;
        self.status_notice =
            match env_id.and_then(|id| self.environments.iter().find(|e| e.id == id)) {
                Some(env) => Some(format!("Active environment: '{}'", env.name)),
                None => Some("No active environment".to_owned()),
            };
        self.persist_session();
        cx.notify();
    }

    pub(crate) fn duplicate_environment(
        &mut self,
        env_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.environments.iter().find(|e| e.id == env_id).cloned() else {
            return;
        };
        let mut candidate = format!("{} Copy", source.name);
        let mut suffix = 2usize;
        while self
            .environments
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&candidate))
        {
            candidate = format!("{} Copy {suffix}", source.name);
            suffix += 1;
        }
        let mut copy = Environment::new(candidate);
        copy.variables = source
            .variables
            .into_iter()
            .map(|mut v| {
                v.id = Uuid::new_v4();
                v
            })
            .collect();
        let copy_id = copy.id;
        let copy_name = copy.name.clone();
        match self.workspace.save_environment(&copy) {
            Ok(_) => {
                self.environments.push(copy);
                self.environments.sort_by_key(|e| e.name.to_lowercase());
                self.status_notice = Some(format!("Duplicated environment '{copy_name}'"));
                self.open_environment_tab(copy_id, window, cx);
            }
            Err(err) => {
                self.status_notice = Some(format!("Duplicate failed: {err}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn delete_environment(
        &mut self,
        env_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.environments.iter().position(|e| e.id == env_id) else {
            return;
        };
        let name = self.environments[pos].name.clone();
        match self.workspace.delete_environment(&name) {
            Ok(_) => {
                self.environments.remove(pos);
                if self.active_env_id == Some(env_id) {
                    self.active_env_id = self.environments.first().map(|e| e.id);
                }
                if self.open_env_tabs.contains(&env_id) {
                    self.close_environment_tab(env_id, window, cx);
                } else {
                    self.persist_session();
                }
                self.status_notice = Some(format!("Deleted environment '{name}'"));
                cx.notify();
            }
            Err(err) => {
                self.status_notice = Some(format!("Delete failed: {err}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn open_collection_request(
        &mut self,
        collection_id: Uuid,
        req: &RequestSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.tabs.iter().find(|t| {
            matches!(
                t.source,
                TabSource::Collection {
                    collection_id: cid,
                    request_id: rid
                } if cid == collection_id && rid == req.id
            )
        }) {
            let id = existing.id;
            self.select_tab(id, window, cx);
            return;
        }
        let tab = RequestTab::from_collection_request(collection_id, req.clone());
        self.active_tab_id = tab.id;
        self.active_view = ActiveWorkspaceView::Request(tab.id);
        self.tabs.push(tab);
        self.sweep_suspended_tabs();
        self.sync_active_tab_views(window, cx);
        self.persist_session();
        cx.notify();
    }

    fn open_history_entry(
        &mut self,
        entry: &HistoryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = RequestTab::from_history(entry);
        self.active_tab_id = tab.id;
        self.active_view = ActiveWorkspaceView::Request(tab.id);
        self.tabs.push(tab);
        self.sweep_suspended_tabs();
        self.sync_active_tab_views(window, cx);
        self.persist_session();
        cx.notify();
    }

    fn close_tab(&mut self, tab_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        if let Some(token) = self.tabs[pos].cancel_token.take() {
            token.cancel();
        }
        self.tabs.remove(pos);
        if self.tabs.is_empty() {
            let tab = RequestTab::new_scratch();
            self.active_tab_id = tab.id;
            self.tabs.push(tab);
        } else if self.active_tab_id == tab_id {
            let next_idx = pos.min(self.tabs.len() - 1);
            self.active_tab_id = self.tabs[next_idx].id;
        }
        if self.active_view == ActiveWorkspaceView::Request(tab_id) {
            self.active_view = ActiveWorkspaceView::Request(self.active_tab_id);
        }
        self.sync_active_tab_views(window, cx);
        self.persist_session();
        cx.notify();
    }

    fn set_active_method(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut()
            && tab.spec.method != method
        {
            tab.spec.method = method;
            tab.dirty = true;
            cx.notify();
        }
    }

    fn try_paste_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !looks_like_curl(text) {
            return false;
        }
        match parse_curl(text) {
            Ok(parsed) => {
                let method = parsed.spec.method;
                let header_count = parsed.spec.headers.len();
                let param_count = parsed.spec.params.len();
                let has_proxy = parsed.spec.proxy.is_some();
                let has_warnings = !parsed.warnings.is_empty();

                if let Some(tab) = self.active_tab_mut() {
                    tab.spec.method = parsed.spec.method;
                    tab.spec.url = parsed.spec.url;
                    tab.spec.params = parsed.spec.params;
                    tab.spec.headers = parsed.spec.headers;
                    tab.spec.auth = parsed.spec.auth;
                    tab.spec.body = parsed.spec.body;
                    tab.spec.follow_redirects = parsed.spec.follow_redirects;
                    tab.spec.timeout_ms = parsed.spec.timeout_ms;
                    tab.spec.proxy = parsed.spec.proxy;
                    tab.dirty = true;
                    tab.error = None;
                }

                self.sync_active_tab_views(window, cx);

                let mut summary = format!(
                    "Imported cURL: {method} · {header_count} headers · {param_count} params"
                );
                if has_proxy {
                    summary.push_str(" · proxy set");
                }
                if has_warnings {
                    summary.push_str(&format!(" · {}", parsed.warnings.join("; ")));
                }
                self.status_notice = Some(summary);
                cx.notify();
                true
            }
            Err(err) => {
                self.status_notice = Some(format!("Failed to parse cURL: {err}"));
                cx.notify();
                true
            }
        }
    }

    fn cancel_active_request(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut()
            && let Some(token) = tab.cancel_token.take()
        {
            token.cancel();
            tab.in_flight = false;
            tab.error = Some("Request cancelled".to_owned());
            cx.notify();
        }
    }

    fn apply_script_env_updates(
        &mut self,
        target_env_id: Option<Uuid>,
        updates: &std::collections::BTreeMap<String, String>,
    ) {
        if updates.is_empty() {
            return;
        }
        let Some(env_id) = target_env_id else {
            return;
        };
        let mut changed_env = None;
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
            for (k, v) in updates {
                if let Some(existing) = env.variables.iter_mut().find(|var| var.key == *k) {
                    if existing.value != *v {
                        existing.value = v.clone();
                    }
                } else {
                    env.variables.push(EnvVariable::new(k.clone(), v.clone()));
                }
            }
            changed_env = Some(env.clone());
        }
        if let Some(env) = changed_env {
            if let Err(err) = self.workspace.save_environment(&env) {
                self.status_notice = Some(format!("Failed to persist env update: {err}"));
            }
            if self.editing_env_id() == Some(env_id) {
                self.pending_env_sync = true;
            }
        }
    }

    fn send_active_request(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.http_engine.clone() else {
            if let Some(tab) = self.active_tab_mut() {
                tab.error = Some("HTTP engine failed to initialize".to_owned());
                cx.notify();
            }
            return;
        };

        let rt = match runtime::handle() {
            Ok(h) => h,
            Err(err) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.error = Some(err);
                    cx.notify();
                }
                return;
            }
        };

        let active_env = self.active_env().cloned();
        let active_env_id = active_env.as_ref().map(|e| e.id);
        let tab_id = self.active_tab_id;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };

        if tab.in_flight {
            if let Some(token) = tab.cancel_token.take() {
                token.cancel();
            }
            tab.in_flight = false;
            cx.notify();
            return;
        }

        let raw_url = self.url_input.read(cx).value().to_string();
        if raw_url.trim().is_empty() {
            tab.error = Some("Please enter a URL before sending.".to_owned());
            cx.notify();
            return;
        }
        if self.pending_params_sync.take().is_some() || tab.spec.url != raw_url {
            let synced_params = parse_url_query_params(&raw_url, &tab.spec.params);
            tab.spec.params = synced_params;
        }
        tab.spec.url = raw_url;
        tab.error = None;
        tab.pre_script_result = None;
        tab.script_result = None;
        tab.in_flight = true;

        let cancel_token = CancellationToken::new();
        tab.cancel_token = Some(cancel_token.clone());
        let spec_raw = tab.spec.clone();
        let spec_for_history = spec_raw.clone();
        let pre_script = spec_raw.pre_request_script.clone();
        let post_script = spec_raw.post_response_script.clone();
        cx.notify();

        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            // 1. Pre-request script off the UI thread
            let mut env_for_send = active_env;
            let pre_env_map = env_to_map(env_for_send.as_ref());
            let pre_result = if pre_script.trim().is_empty() {
                None
            } else {
                let s = pre_script;
                let map = pre_env_map.clone();
                tokio::task::spawn_blocking(move || {
                    run_script(&s, &map, None, ScriptLimits::default())
                })
                .await
                .ok()
            };

            if let Some(ref pre) = pre_result
                && !pre.updated_env_vars.is_empty()
                && let Some(env) = env_for_send.as_mut()
            {
                for (k, v) in &pre.updated_env_vars {
                    if let Some(existing) = env.variables.iter_mut().find(|var| var.key == *k) {
                        existing.value = v.clone();
                    } else {
                        env.variables.push(EnvVariable::new(k.clone(), v.clone()));
                    }
                }
            }

            // 2. Variable interpolation using updated environment
            let var_ctx = VariableContext {
                global_env: None,
                active_env: env_for_send.as_ref(),
                runtime_vars: None,
            };
            let resolved = resolve_variables(&spec_raw, &var_ctx);
            let mut spec_for_http = resolved.spec;
            let unresolved_vars = resolved.unresolved;
            let resolved_url = spec_for_http.url.clone();
            // `tab.spec.url` mirrors enabled `tab.spec.params`; strip the query string here
            // so `core-http::build_target_url` does not append duplicate query parameters.
            spec_for_http.url = strip_url_query(&spec_for_http.url);

            // 3. Execute HTTP request
            let http_result = engine.execute(&spec_for_http, cancel_token).await;

            // 4. Post-response script off the UI thread
            let post_result = match (&http_result, post_script.trim().is_empty()) {
                (Ok(response), false) => {
                    let resp_snap = ScriptResponse::from_response_data(response);
                    let map = env_to_map(env_for_send.as_ref());
                    let s = post_script;
                    tokio::task::spawn_blocking(move || {
                        run_script(&s, &map, Some(&resp_snap), ScriptLimits::default())
                    })
                    .await
                    .ok()
                }
                _ => None,
            };

            let _ = tx.send((
                http_result,
                resolved_url,
                unresolved_vars,
                pre_result,
                post_result,
            ));
        });

        cx.spawn(async move |this, cx| {
            let Ok((result, resolved_url, unresolved_vars, pre_result, post_result)) = rx.await
            else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                if let Some(ref pre) = pre_result {
                    shell.apply_script_env_updates(active_env_id, &pre.updated_env_vars);
                }
                if let Some(ref post) = post_result {
                    shell.apply_script_env_updates(active_env_id, &post.updated_env_vars);
                }

                let auto_switch_tests = post_result.as_ref().is_some_and(|p| !p.tests.is_empty());

                let Some(tab) = shell.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.in_flight = false;
                tab.cancel_token = None;
                tab.unresolved_vars = unresolved_vars;
                tab.pre_script_result = pre_result;
                tab.script_result = post_result;

                match result {
                    Ok(response) => {
                        let status = response.status;
                        let total_ms = response.timing.total_ms;
                        let size_bytes = response.size_bytes;
                        let resp_for_parse = response.clone();
                        tab.set_response(response);
                        tab.error = None;

                        if let Some(db) = shell.sqlite.as_ref() {
                            let mut hist_spec = spec_for_history;
                            hist_spec.url = resolved_url.clone();
                            if db
                                .record_history(
                                    hist_spec.method,
                                    &resolved_url,
                                    status,
                                    total_ms,
                                    size_bytes,
                                    &hist_spec,
                                )
                                .is_ok()
                                && let Ok(latest) = db.list_history(100)
                            {
                                shell.history = latest;
                            }
                        }

                        if auto_switch_tests && shell.active_tab_id == tab_id {
                            shell.active_response_tab = ResponseTab::TestResults;
                        }
                        shell.spawn_response_parse(tab_id, &resp_for_parse, cx);
                    }
                    Err(err) => {
                        tab.error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Collection / Folder / Request CRUD & Postman Import
    // -----------------------------------------------------------------------

    fn reload_collections(&mut self) {
        self.collections = self.workspace.list_collections().unwrap_or_default();
    }

    fn reload_environments(&mut self) {
        self.environments = self.workspace.list_environments().unwrap_or_default();
        if self.active_env_id.is_none()
            || !self
                .environments
                .iter()
                .any(|e| Some(e.id) == self.active_env_id)
        {
            self.active_env_id = self.environments.first().map(|e| e.id);
        }
        self.pending_env_sync = true;
    }

    pub(crate) fn open_prompt(
        &mut self,
        action: PromptAction,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = initial.to_owned();
        let placeholder = action.placeholder();
        self.prompt_input.update(cx, |state, cx| {
            state.set_value(initial, window, cx);
            let _ = placeholder;
        });
        self.prompt_action = Some(action);
        cx.notify();
    }

    fn confirm_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.prompt_action.take() else {
            return;
        };
        let value = self.prompt_input.read(cx).value().trim().to_owned();
        if value.is_empty() {
            cx.notify();
            return;
        }

        match action {
            PromptAction::NewCollection => {
                let col = Collection::new(value);
                match self.workspace.save_collection(&col) {
                    Ok(_) => {
                        self.expanded_collections.insert(col.id);
                        self.reload_collections();
                        self.status_notice = Some(format!("Created collection '{}'", col.name));
                    }
                    Err(err) => self.status_notice = Some(format!("Save failed: {err}")),
                }
            }
            PromptAction::NewFolder {
                collection_id,
                parent_folder_id,
            } => {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id) {
                    let folder = CollectionFolder::new(value);
                    let folder_id = folder.id;
                    let inserted = match parent_folder_id {
                        Some(pid) => {
                            if let Some(parent) = find_folder_mut(&mut col.items, pid) {
                                parent.items.push(CollectionItem::Folder(folder));
                                true
                            } else {
                                false
                            }
                        }
                        None => {
                            col.items.push(CollectionItem::Folder(folder));
                            true
                        }
                    };
                    if inserted && self.workspace.save_collection(col).is_ok() {
                        self.expanded_collections.insert(collection_id);
                        self.expanded_folders.insert(folder_id);
                    }
                }
            }
            PromptAction::NewRequest {
                collection_id,
                folder_id,
            } => {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id) {
                    let mut req = RequestSpec::new(HttpMethod::Get, "{{baseUrl}}/");
                    req.name = value;
                    req.headers
                        .push(KeyValueRow::new("Accept", "application/json"));
                    let inserted = match folder_id {
                        Some(fid) => {
                            if let Some(folder) = find_folder_mut(&mut col.items, fid) {
                                folder.items.push(CollectionItem::Request(Box::new(req)));
                                true
                            } else {
                                false
                            }
                        }
                        None => {
                            col.items.push(CollectionItem::Request(Box::new(req)));
                            true
                        }
                    };
                    if inserted && self.workspace.save_collection(col).is_ok() {
                        self.expanded_collections.insert(collection_id);
                    }
                }
            }
            PromptAction::RenameCollection { collection_id } => {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id) {
                    let old_name = col.name.clone();
                    col.name = value;
                    if let Err(err) = self.workspace.rename_collection(&old_name, col) {
                        col.name = old_name;
                        self.status_notice = Some(format!("Rename failed: {err}"));
                    }
                }
            }
            PromptAction::RenameFolder {
                collection_id,
                folder_id,
            } => {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id)
                    && let Some(folder) = find_folder_mut(&mut col.items, folder_id)
                {
                    folder.name = value;
                    let _ = self.workspace.save_collection(col);
                }
            }
            PromptAction::RenameRequest {
                collection_id,
                request_id,
            } => {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id)
                    && let Some(req) = find_request_mut(&mut col.items, request_id)
                {
                    req.name = value.clone();
                    let _ = self.workspace.save_collection(col);
                    for tab in &mut self.tabs {
                        if matches!(
                            tab.source,
                            TabSource::Collection {
                                collection_id: cid,
                                request_id: rid
                            } if cid == collection_id && rid == request_id
                        ) {
                            tab.spec.name = value.clone();
                        }
                    }
                }
            }
            PromptAction::NewEnvironment => {
                if self
                    .environments
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&value))
                {
                    self.status_notice = Some(format!("Environment '{value}' already exists"));
                } else {
                    let env = Environment::new(value);
                    let env_id = env.id;
                    let env_name = env.name.clone();
                    match self.workspace.save_environment(&env) {
                        Ok(_) => {
                            self.environments.push(env);
                            self.environments.sort_by_key(|e| e.name.to_lowercase());
                            if self.active_env_id.is_none() {
                                self.active_env_id = Some(env_id);
                            }
                            if !self.open_env_tabs.contains(&env_id) {
                                self.open_env_tabs.push(env_id);
                            }
                            self.active_view = ActiveWorkspaceView::Environment(env_id);
                            self.pending_env_sync = true;
                            self.persist_session();
                            self.status_notice = Some(format!("Created environment '{env_name}'"));
                        }
                        Err(err) => self.status_notice = Some(format!("Save failed: {err}")),
                    }
                }
            }
            PromptAction::RenameEnvironment { env_id } => {
                self.rename_environment_by_id(env_id, value, cx);
            }
        }
        cx.notify();
    }

    fn delete_collection(&mut self, collection_id: Uuid, cx: &mut Context<Self>) {
        if let Some(pos) = self.collections.iter().position(|c| c.id == collection_id) {
            let name = self.collections[pos].name.clone();
            if self.workspace.delete_collection(&name).is_ok() {
                self.collections.remove(pos);
                self.expanded_collections.remove(&collection_id);
                cx.notify();
            }
        }
    }

    fn delete_folder(&mut self, collection_id: Uuid, folder_id: Uuid, cx: &mut Context<Self>) {
        if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id)
            && remove_folder(&mut col.items, folder_id)
        {
            let _ = self.workspace.save_collection(col);
            self.expanded_folders.remove(&folder_id);
            cx.notify();
        }
    }

    fn delete_request(&mut self, collection_id: Uuid, request_id: Uuid, cx: &mut Context<Self>) {
        if let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id)
            && remove_request(&mut col.items, request_id)
        {
            let _ = self.workspace.save_collection(col);
            cx.notify();
        }
    }

    pub(crate) fn import_postman_json(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Postman JSON".into()),
        });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(selected))) = paths.await else {
                return;
            };
            let Some(path) = selected.first() else {
                return;
            };
            let content = match std::fs::read_to_string(path) {
                Ok(c) => c,
                Err(err) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.status_notice = Some(format!("Failed to read file: {err}"));
                        cx.notify();
                    });
                    return;
                }
            };

            let _ = this.update(cx, |shell, cx| {
                if let Ok((col, _)) = import_postman_collection(&shell.workspace, &content) {
                    shell.expanded_collections.insert(col.id);
                    shell.reload_collections();
                    shell.status_notice = Some(format!("Imported collection '{}'", col.name));
                } else if let Ok((env, _)) = import_postman_environment(&shell.workspace, &content)
                {
                    shell.reload_environments();
                    shell.status_notice = Some(format!("Imported environment '{}'", env.name));
                } else {
                    shell.status_notice =
                        Some("Unrecognized Postman JSON (expected v2.1 collection or env)".into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let active_env_name = self
            .active_env()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| "No Environment".to_owned());

        div()
            .h(px(44.0))
            .w_full()
            .flex_shrink_0()
            .bg(t.bg_surface)
            .border_b_1()
            .border_color(t.border_hairline)
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            // Left: Brand mark + version badge
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(26.0))
                            .rounded(px(7.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_focus)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(t.accent_cyan)
                            .child(IconName::Settings),
                    )
                    .child(
                        div()
                            .text_size(px(ObsidianTheme::TEXT_TITLE_PX))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child("RUSTMAN"),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_hairline)
                            .text_size(px(10.5))
                            .text_color(t.text_secondary)
                            .child(APP_VERSION),
                    ),
            )
            // Center: Floating rounded tabs + `+` button
            .child(
                div()
                    .id("tab-strip")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().map(|tab| {
                        let tab_id = tab.id;
                        let is_active = self.active_view == ActiveWorkspaceView::Request(tab_id);
                        let method = tab.spec.method;
                        let method_color = t.method_color(method);
                        let title = tab.display_title();
                        let dirty = tab.dirty;

                        div()
                            .id(SharedString::from(format!("tab-{tab_id}")))
                            .flex_shrink_0()
                            .h(px(30.0))
                            .px_2p5()
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .bg(if is_active {
                                t.bg_elevated
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .border_1()
                            .border_color(if is_active {
                                t.border_focus
                            } else {
                                t.border_hairline
                            })
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_tab(tab_id, window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(method_color)
                                    .child(method.as_str()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if is_active {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(title),
                            )
                            .when(dirty, |this| {
                                this.child(div().size(px(6.0)).rounded_full().bg(t.accent_cyan))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("tab-close-{tab_id}")))
                                    .size(px(16.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(tab_id, window, cx);
                                    }))
                                    .child(IconName::Close),
                            )
                    }))
                    .children(self.open_env_tabs.iter().filter_map(|&env_id| {
                        let env = self.environments.iter().find(|e| e.id == env_id)?;
                        let is_viewing =
                            self.active_view == ActiveWorkspaceView::Environment(env_id);
                        let is_active_env = self.active_env_id == Some(env_id);
                        let title = truncate_chars(&env.name, 22);

                        Some(
                            div()
                                .id(SharedString::from(format!("env-tab-{env_id}")))
                                .flex_shrink_0()
                                .h(px(30.0))
                                .px_2p5()
                                .rounded(px(7.0))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .bg(if is_viewing {
                                    t.bg_elevated
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .border_1()
                                .border_color(if is_viewing {
                                    t.border_focus
                                } else {
                                    t.border_hairline
                                })
                                .hover(|s| s.bg(t.bg_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_environment_tab(env_id, window, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_active_env {
                                            t.status_success
                                        } else {
                                            t.accent_cyan
                                        })
                                        .child("ENV"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(if is_viewing {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .child(title),
                                )
                                .when(is_active_env, |this| {
                                    this.child(
                                        div().size(px(6.0)).rounded_full().bg(t.status_success),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("env-tab-close-{env_id}")))
                                        .size(px(16.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(t.text_muted)
                                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_environment_tab(env_id, window, cx);
                                        }))
                                        .child(IconName::Close),
                                ),
                        )
                    }))
                    .children(self.runner_tabs.iter().map(|rtab| {
                        let runner_id = rtab.id;
                        let is_viewing = self.active_view == ActiveWorkspaceView::Runner(runner_id);
                        let is_running = rtab.in_flight;
                        let title = truncate_chars(&rtab.title, 20);

                        div()
                            .id(SharedString::from(format!("runner-tab-{runner_id}")))
                            .flex_shrink_0()
                            .h(px(28.0))
                            .px_2p5()
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .bg(if is_viewing {
                                t.bg_elevated
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .border_1()
                            .border_color(if is_viewing {
                                t.border_focus
                            } else {
                                t.border_hairline
                            })
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_runner_tab(runner_id, window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_running {
                                        t.status_warning
                                    } else {
                                        t.accent_indigo
                                    })
                                    .child("RUN"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if is_viewing {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(title),
                            )
                            .when(is_running, |this| {
                                this.child(div().size(px(6.0)).rounded_full().bg(t.status_warning))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("runner-tab-close-{runner_id}")))
                                    .size(px(16.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_runner_tab(runner_id, window, cx);
                                    }))
                                    .child(IconName::Close),
                            )
                    }))
                    .children(self.runner_tabs.iter().map(|rtab| {
                        let runner_id = rtab.id;
                        let is_viewing = self.active_view == ActiveWorkspaceView::Runner(runner_id);
                        let is_running = rtab.in_flight;
                        let title = truncate_chars(&rtab.title, 20);

                        div()
                            .id(SharedString::from(format!("runner-tab-{runner_id}")))
                            .flex_shrink_0()
                            .h(px(28.0))
                            .px_2p5()
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .bg(if is_viewing {
                                t.bg_elevated
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .border_1()
                            .border_color(if is_viewing {
                                t.border_focus
                            } else {
                                t.border_hairline
                            })
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_runner_tab(runner_id, window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_running {
                                        t.status_warning
                                    } else {
                                        t.accent_indigo
                                    })
                                    .child("RUN"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if is_viewing {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(title),
                            )
                            .when(is_running, |this| {
                                this.child(div().size(px(6.0)).rounded_full().bg(t.status_warning))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("runner-tab-close-{runner_id}")))
                                    .size(px(16.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_runner_tab(runner_id, window, cx);
                                    }))
                                    .child(IconName::Close),
                            )
                    }))
                    .child(
                        div()
                            .id("new-tab-btn")
                            .flex_shrink_0()
                            .size(px(28.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(t.text_secondary)
                            .border_1()
                            .border_color(t.border_hairline)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_tab(window, cx);
                            }))
                            .child(IconName::Plus),
                    ),
            )
            // Right: Environment selector, Ctrl+K stub, drawer toggle
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child({
                        let envs: Vec<(Uuid, String)> = self
                            .environments
                            .iter()
                            .map(|e| (e.id, e.name.clone()))
                            .collect();
                        let active_env_id = self.active_env_id;
                        let entity = cx.entity();

                        Button::new("env-selector-btn")
                            .outline()
                            .compact()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(px(12.0))
                                    .child(div().size(px(6.0)).rounded_full().bg(
                                        if active_env_id.is_some() {
                                            t.status_success
                                        } else {
                                            t.text_muted
                                        },
                                    ))
                                    .child(truncate_chars(&active_env_name, 18)),
                            )
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let mut m = menu.item(
                                    PopupMenuItem::new("No Environment")
                                        .checked(active_env_id.is_none())
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.set_active_environment(None, cx);
                                                });
                                            }
                                        }),
                                );
                                if !envs.is_empty() {
                                    m = m.separator();
                                }
                                for (id, name) in &envs {
                                    let env_id = *id;
                                    let entity = entity.clone();
                                    m = m.item(
                                        PopupMenuItem::new(name.clone())
                                            .checked(active_env_id == Some(env_id))
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.set_active_environment(Some(env_id), cx);
                                                });
                                            }),
                                    );
                                }
                                m
                            })
                    })
                    .child(
                        div()
                            .id("cmd-k-trigger")
                            .h(px(28.0))
                            .px_2p5()
                            .rounded(px(6.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child(IconName::Search)
                            .child("Ctrl+K"),
                    )
                    .child(
                        div()
                            .id("drawer-toggle-btn")
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .bg(if self.drawer_open {
                                ObsidianTheme::tint(t.accent_cyan, 0.14)
                            } else {
                                t.bg_elevated
                            })
                            .border_1()
                            .border_color(if self.drawer_open {
                                t.border_focus
                            } else {
                                t.border_hairline
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(if self.drawer_open {
                                t.accent_cyan
                            } else {
                                t.text_secondary
                            })
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.drawer_open = !this.drawer_open;
                                cx.notify();
                            }))
                            .child(IconName::PanelRight),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let active_env_name = self
            .active_env()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| "None".to_owned());

        div()
            .size_full()
            .bg(t.bg_surface)
            .border_r_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_col()
            // Mode switcher
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.render_sidebar_tab(
                        "Collections",
                        IconName::Folder,
                        SidebarMode::Collections,
                        cx,
                    ))
                    .child(self.render_sidebar_tab(
                        "Envs",
                        IconName::Layers,
                        SidebarMode::Environments,
                        cx,
                    ))
                    .child(self.render_sidebar_tab(
                        "History",
                        IconName::Clock,
                        SidebarMode::History,
                        cx,
                    )),
            )
            // Content area
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(match self.sidebar_mode {
                        SidebarMode::Collections => {
                            self.render_collections_tree(cx).into_any_element()
                        }
                        SidebarMode::Environments => {
                            self.render_environments_list(cx).into_any_element()
                        }
                        SidebarMode::History => self.render_history_list(cx).into_any_element(),
                    }),
            )
            // Footer
            .child(
                div()
                    .h(px(38.0))
                    .px_3()
                    .border_t_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .child(div().size(px(6.0)).rounded_full().bg(t.status_success))
                            .child(truncate_chars(&active_env_name, 18)),
                    )
                    .child(
                        div()
                            .id("sidebar-collapse-btn")
                            .size(px(24.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(t.text_muted)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = false;
                                cx.notify();
                            }))
                            .child(IconName::PanelLeftClose),
                    ),
            )
    }

    fn render_sidebar_tab(
        &self,
        label: &'static str,
        icon: IconName,
        mode: SidebarMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let is_active = self.sidebar_mode == mode;
        div()
            .id(SharedString::from(format!("sidebar-mode-{label}")))
            .flex_1()
            .py_1p5()
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .bg(if is_active {
                t.bg_elevated
            } else {
                gpui_kit::transparent_black()
            })
            .border_1()
            .border_color(if is_active {
                t.border_hairline
            } else {
                gpui_kit::transparent_black()
            })
            .text_color(if is_active {
                t.accent_cyan
            } else {
                t.text_secondary
            })
            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_mode = mode;
                cx.notify();
            }))
            .child(icon)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(if is_active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(label),
            )
    }

    fn render_collections_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let entity = cx.entity();

        div()
            .flex()
            .flex_col()
            .gap_1()
            // Section toolbar
            .child(
                div()
                    .px_1()
                    .pb_1p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_muted)
                            .child("COLLECTIONS"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("import-postman-btn")
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_postman_json(cx);
                                    }))
                                    .child("Import"),
                            )
                            .child(
                                div()
                                    .id("add-collection-btn")
                                    .size(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_prompt(
                                            PromptAction::NewCollection,
                                            "",
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(IconName::Plus),
                            ),
                    ),
            )
            .children(self.collections.iter().map(|col| {
                let col_id = col.id;
                let col_name = col.name.clone();
                let is_expanded = self.expanded_collections.contains(&col_id);
                let entity_ctx = entity.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("col-{col_id}")))
                            .px_1p5()
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_collections.remove(&col_id) {
                                    this.expanded_collections.insert(col_id);
                                }
                                cx.notify();
                            }))
                            .context_menu(move |menu, _, _| {
                                let e_run = entity_ctx.clone();
                                let e1 = entity_ctx.clone();
                                let e2 = entity_ctx.clone();
                                let e3 = entity_ctx.clone();
                                let e4 = entity_ctx.clone();
                                let e5 = entity_ctx.clone();
                                let rename_initial = col_name.clone();
                                menu.item(
                                    PopupMenuItem::new("Run Collection")
                                        .icon(IconName::Play)
                                        .on_click(move |_, window, cx| {
                                            e_run.update(cx, |this, cx| {
                                                this.open_collection_runner(col_id, window, cx);
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("New Request")
                                        .icon(IconName::Plus)
                                        .on_click(move |_, window, cx| {
                                            e1.update(cx, |this, cx| {
                                                this.open_prompt(
                                                    PromptAction::NewRequest {
                                                        collection_id: col_id,
                                                        folder_id: None,
                                                    },
                                                    "New Request",
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("New Folder")
                                        .icon(IconName::FolderPlus)
                                        .on_click(move |_, window, cx| {
                                            e2.update(cx, |this, cx| {
                                                this.open_prompt(
                                                    PromptAction::NewFolder {
                                                        collection_id: col_id,
                                                        parent_folder_id: None,
                                                    },
                                                    "",
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Import Postman JSON")
                                        .icon(IconName::Upload)
                                        .on_click(move |_, _, cx| {
                                            e5.update(cx, |this, cx| {
                                                this.import_postman_json(cx);
                                            });
                                        }),
                                )
                                .item(PopupMenuItem::new("Rename").on_click(
                                    move |_, window, cx| {
                                        let initial = rename_initial.clone();
                                        e3.update(cx, |this, cx| {
                                            this.open_prompt(
                                                PromptAction::RenameCollection {
                                                    collection_id: col_id,
                                                },
                                                &initial,
                                                window,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                                .separator()
                                .item(
                                    PopupMenuItem::new("Delete")
                                        .danger()
                                        .icon(IconName::Trash)
                                        .on_click(move |_, _, cx| {
                                            e4.update(cx, |this, cx| {
                                                this.delete_collection(col_id, cx);
                                            });
                                        }),
                                )
                            })
                            .child(div().text_color(t.text_muted).child(if is_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            }))
                            .child(div().text_color(t.text_secondary).child(IconName::Folder))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child(col.name.clone()),
                            ),
                    )
                    .when(is_expanded, |this| {
                        this.children(
                            col.items
                                .iter()
                                .map(|item| self.render_collection_item(col_id, item, 1, cx)),
                        )
                    })
            }))
    }

    fn render_collection_item(
        &self,
        collection_id: Uuid,
        item: &CollectionItem,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let indent = px((depth as f32) * 14.0 + 6.0);
        let entity = cx.entity();

        match item {
            CollectionItem::Folder(folder) => {
                let folder_id = folder.id;
                let folder_name = folder.name.clone();
                let is_expanded = self.expanded_folders.contains(&folder_id);
                let entity_ctx = entity.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("folder-{folder_id}")))
                            .pl(indent)
                            .pr_1p5()
                            .py(px(4.5))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_folders.remove(&folder_id) {
                                    this.expanded_folders.insert(folder_id);
                                }
                                cx.notify();
                            }))
                            .context_menu(move |menu, _, _| {
                                let e1 = entity_ctx.clone();
                                let e2 = entity_ctx.clone();
                                let e3 = entity_ctx.clone();
                                let e4 = entity_ctx.clone();
                                let rename_initial = folder_name.clone();
                                menu.item(
                                    PopupMenuItem::new("New Request")
                                        .icon(IconName::Plus)
                                        .on_click(move |_, window, cx| {
                                            e1.update(cx, |this, cx| {
                                                this.open_prompt(
                                                    PromptAction::NewRequest {
                                                        collection_id,
                                                        folder_id: Some(folder_id),
                                                    },
                                                    "New Request",
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("New Folder")
                                        .icon(IconName::FolderPlus)
                                        .on_click(move |_, window, cx| {
                                            e2.update(cx, |this, cx| {
                                                this.open_prompt(
                                                    PromptAction::NewFolder {
                                                        collection_id,
                                                        parent_folder_id: Some(folder_id),
                                                    },
                                                    "",
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Run Folder")
                                        .icon(IconName::Play)
                                        .on_click({
                                            let e_run = entity_ctx.clone();
                                            move |_, window, cx| {
                                                e_run.update(cx, |this, cx| {
                                                    this.open_folder_runner(
                                                        collection_id,
                                                        folder_id,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }),
                                )
                                .item(PopupMenuItem::new("Rename").on_click(
                                    move |_, window, cx| {
                                        let initial = rename_initial.clone();
                                        e3.update(cx, |this, cx| {
                                            this.open_prompt(
                                                PromptAction::RenameFolder {
                                                    collection_id,
                                                    folder_id,
                                                },
                                                &initial,
                                                window,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                                .separator()
                                .item(
                                    PopupMenuItem::new("Delete")
                                        .danger()
                                        .icon(IconName::Trash)
                                        .on_click(move |_, _, cx| {
                                            e4.update(cx, |this, cx| {
                                                this.delete_folder(collection_id, folder_id, cx);
                                            });
                                        }),
                                )
                            })
                            .child(div().text_color(t.text_muted).child(if is_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            }))
                            .child(div().text_color(t.text_muted).child(IconName::FolderClosed))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(t.text_secondary)
                                    .child(folder.name.clone()),
                            ),
                    )
                    .when(is_expanded, |this| {
                        this.children(folder.items.iter().map(|child| {
                            self.render_collection_item(collection_id, child, depth + 1, cx)
                        }))
                    })
                    .into_any_element()
            }
            CollectionItem::Request(req) => {
                let req_clone = (**req).clone();
                let req_id = req.id;
                let req_name = req.name.clone();
                let method = req.method;
                let method_color = t.method_color(method);
                let is_active = self.active_tab().is_some_and(|tab| {
                    matches!(
                        tab.source,
                        TabSource::Collection {
                            collection_id: cid,
                            request_id: rid
                        } if cid == collection_id && rid == req_id
                    )
                });
                let entity_ctx = entity.clone();

                div()
                    .id(SharedString::from(format!("req-{req_id}")))
                    .pl(indent)
                    .pr_2()
                    .py(px(4.5))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .bg(if is_active {
                        t.bg_elevated
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .border_1()
                    .border_color(if is_active {
                        t.border_hairline
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_collection_request(collection_id, &req_clone, window, cx);
                    }))
                    .context_menu(move |menu, _, _| {
                        let e1 = entity_ctx.clone();
                        let e2 = entity_ctx.clone();
                        let rename_initial = req_name.clone();
                        menu.item(PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                            let initial = rename_initial.clone();
                            e1.update(cx, |this, cx| {
                                this.open_prompt(
                                    PromptAction::RenameRequest {
                                        collection_id,
                                        request_id: req_id,
                                    },
                                    &initial,
                                    window,
                                    cx,
                                );
                            });
                        }))
                        .separator()
                        .item(
                            PopupMenuItem::new("Delete")
                                .danger()
                                .icon(IconName::Trash)
                                .on_click(move |_, _, cx| {
                                    e2.update(cx, |this, cx| {
                                        this.delete_request(collection_id, req_id, cx);
                                    });
                                }),
                        )
                    })
                    .child(
                        div()
                            .w(px(36.0))
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(method_color)
                            .child(format!("[{}]", method.as_str())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(if is_active {
                                t.text_primary
                            } else {
                                t.text_secondary
                            })
                            .child(req.name.clone()),
                    )
                    .when(is_active, |this| {
                        this.child(div().size(px(6.0)).rounded_full().bg(t.accent_cyan))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_environments_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let entity = cx.entity();

        div()
            .flex()
            .flex_col()
            .gap_1()
            // Section toolbar
            .child(
                div()
                    .px_1()
                    .pb_1p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_muted)
                            .child("ENVIRONMENTS"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("import-env-btn")
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_postman_json(cx);
                                    }))
                                    .child("Import"),
                            )
                            .child(
                                div()
                                    .id("add-env-btn")
                                    .size(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_prompt(
                                            PromptAction::NewEnvironment,
                                            "",
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(IconName::Plus),
                            ),
                    ),
            )
            .when(self.environments.is_empty(), |this| {
                this.child(
                    div()
                        .px_2()
                        .py_4()
                        .text_size(px(12.0))
                        .text_color(t.text_muted)
                        .child("No environments yet. Click + to create one."),
                )
            })
            .children(self.environments.iter().map(|env| {
                let env_id = env.id;
                let env_name = env.name.clone();
                let is_active = self.active_env_id == Some(env_id);
                let is_viewing = self.active_view == ActiveWorkspaceView::Environment(env_id);
                let var_count = env.variables.len();
                let entity_ctx = entity.clone();

                div()
                    .id(SharedString::from(format!("env-item-{env_id}")))
                    .px_2p5()
                    .py_2()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .bg(if is_viewing {
                        t.bg_elevated
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .border_1()
                    .border_color(if is_viewing {
                        t.border_focus
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_environment_tab(env_id, window, cx);
                    }))
                    .context_menu(move |menu, _, _| {
                        let e1 = entity_ctx.clone();
                        let e2 = entity_ctx.clone();
                        let e3 = entity_ctx.clone();
                        let e4 = entity_ctx.clone();
                        let e5 = entity_ctx.clone();
                        let rename_initial = env_name.clone();
                        menu.item(
                            PopupMenuItem::new("Open in Tab")
                                .icon(IconName::Layers)
                                .on_click(move |_, window, cx| {
                                    e1.update(cx, |this, cx| {
                                        this.open_environment_tab(env_id, window, cx);
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new(if is_active {
                                "Active Environment"
                            } else {
                                "Set as Active"
                            })
                            .icon(IconName::Check)
                            .checked(is_active)
                            .on_click(move |_, _, cx| {
                                e2.update(cx, |this, cx| {
                                    this.set_active_environment(Some(env_id), cx);
                                });
                            }),
                        )
                        .separator()
                        .item(PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                            let initial = rename_initial.clone();
                            e3.update(cx, |this, cx| {
                                this.open_prompt(
                                    PromptAction::RenameEnvironment { env_id },
                                    &initial,
                                    window,
                                    cx,
                                );
                            });
                        }))
                        .item(
                            PopupMenuItem::new("Duplicate").on_click(move |_, window, cx| {
                                e4.update(cx, |this, cx| {
                                    this.duplicate_environment(env_id, window, cx);
                                });
                            }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("Delete")
                                .danger()
                                .icon(IconName::Trash)
                                .on_click(move |_, window, cx| {
                                    e5.update(cx, |this, cx| {
                                        this.delete_environment(env_id, window, cx);
                                    });
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("env-set-active-{env_id}")))
                                    .size(px(18.0))
                                    .flex_shrink_0()
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_elevated))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let next = if is_active { None } else { Some(env_id) };
                                        this.set_active_environment(next, cx);
                                    }))
                                    .child(div().size(px(7.0)).rounded_full().bg(if is_active {
                                        t.status_success
                                    } else {
                                        ObsidianTheme::tint(t.text_muted, 0.45)
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(if is_viewing || is_active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_viewing || is_active {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(env.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child(format!("{var_count} vars")),
                    )
            }))
    }

    fn render_history_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_1()
                    .pb_1p5()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_muted)
                    .child("HISTORY"),
            )
            .when(self.history.is_empty(), |this| {
                this.child(
                    div()
                        .px_2()
                        .py_4()
                        .text_size(px(12.0))
                        .text_color(t.text_muted)
                        .child("No requests sent yet."),
                )
            })
            .children(self.history.iter().map(|entry| {
                let entry_clone = entry.clone();
                let method = entry
                    .method
                    .parse::<HttpMethod>()
                    .unwrap_or(HttpMethod::Get);
                let method_color = t.method_color(method);
                let status_color = t.status_color(entry.status);

                div()
                    .id(SharedString::from(format!("hist-{}", entry.id)))
                    .px_2()
                    .py_1p5()
                    .rounded(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_history_entry(&entry_clone, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(method_color)
                                    .child(method.as_str()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(status_color)
                                    .child(format!("{} · {} ms", entry.status, entry.total_ms)),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .child(entry.url.clone()),
                    )
            }))
    }

    fn render_url_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let active_method = self
            .active_tab()
            .map(|tab| tab.spec.method)
            .unwrap_or(HttpMethod::Get);
        let method_color = t.method_color(active_method);
        let param_count = self
            .active_tab()
            .map(RequestTab::active_param_count)
            .unwrap_or(0);
        let in_flight = self.active_tab().is_some_and(|tab| tab.in_flight);
        let entity = cx.entity();
        let paste_entity = entity.clone();

        div()
            .w_full()
            .flex_shrink_0()
            .px_4()
            .pt_3()
            .pb_2()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .h(px(48.0))
                    .w_full()
                    .max_w(px(1040.0))
                    .px_2()
                    .rounded(px(8.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .gap_2()
                    // Re-open sidebar button if collapsed
                    .when(!self.sidebar_open, |this| {
                        this.child(
                            div()
                                .id("sidebar-reopen-btn")
                                .size(px(30.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(t.text_secondary)
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar_open = true;
                                    cx.notify();
                                }))
                                .child(IconName::PanelLeftOpen),
                        )
                    })
                    // Colored HTTP method dropdown
                    .child(
                        Button::new("method-dropdown-btn")
                            .ghost()
                            .compact()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_1()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(method_color)
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .child(format!("[{}]", active_method.as_str()))
                                    .child(IconName::ChevronDown),
                            )
                            .dropdown_menu(move |mut menu, _, _| {
                                for m in HttpMethod::ALL {
                                    let entity = entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(m.as_str())
                                            .checked(m == active_method)
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.set_active_method(m, cx);
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    )
                    .child(div().w(px(1.0)).h(px(22.0)).bg(t.border_hairline))
                    // URL input
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(ObsidianTheme::TEXT_BODY_PX))
                            .child(
                                Input::new(&self.url_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .on_paste(move |clipboard, window, cx| {
                                        let Some(text) = clipboard.text() else {
                                            return false;
                                        };
                                        paste_entity.update(cx, |this, cx| {
                                            this.try_paste_curl(&text, window, cx)
                                        })
                                    }),
                            ),
                    )
                    // Params count badge
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2p5()
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(t.bg_surface)
                            .border_1()
                            .border_color(t.border_hairline)
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .child(format!("params: {param_count}")),
                    )
                    // Gradient Send / Cancel button
                    .child(if in_flight {
                        div()
                            .id("cancel-request-btn")
                            .flex_shrink_0()
                            .h(px(34.0))
                            .px_4()
                            .rounded(px(7.0))
                            .bg(ObsidianTheme::tint(t.status_danger, 0.2))
                            .border_1()
                            .border_color(t.status_danger)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.status_danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_active_request(cx);
                            }))
                            .child(IconName::Square)
                            .child("Cancel")
                            .into_any_element()
                    } else {
                        div()
                            .id("send-request-btn")
                            .flex_shrink_0()
                            .h(px(34.0))
                            .px_4()
                            .rounded(px(7.0))
                            .bg(t.send_button_gradient())
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(gpui_kit::rgb(0x0B0D12))
                            .hover(|s| s.opacity(0.92))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.send_active_request(cx);
                            }))
                            .child(IconName::Zap)
                            .child("Send")
                            .into_any_element()
                    }),
            )
    }

    fn render_status_bar(&self) -> impl IntoElement {
        let t = self.theme;
        let is_sending = self.any_in_flight();
        let left_text = if is_sending {
            "Workspace: Local · Sending...".to_owned()
        } else if let Some(notice) = &self.status_notice {
            format!("Workspace: Local · {notice}")
        } else {
            "Workspace: Local · Ready".to_owned()
        };

        div()
            .h(px(26.0))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .bg(t.bg_surface)
            .border_t_1()
            .border_color(t.border_hairline)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(ObsidianTheme::TEXT_MICRO_PX))
            // Left: Emerald dot + workspace readiness
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(t.text_secondary)
                    .child(div().size(px(7.0)).rounded_full().bg(if is_sending {
                        t.status_warning
                    } else {
                        t.status_success
                    }))
                    .child(left_text),
            )
            // Center: Shortcut hint
            .child(
                div()
                    .text_color(t.text_muted)
                    .child("Press Ctrl+K to open command palette"),
            )
            // Right: Encoding / format / connection (ZERO memory/CPU metrics)
            .child(
                div()
                    .text_color(t.text_secondary)
                    .child("UTF-8 · JSON · Connected"),
            )
    }

    fn render_prompt_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let action = self.prompt_action.as_ref()?;
        let t = self.theme;
        let title = action.title();

        Some(
            div()
                .absolute()
                .inset_0()
                .bg(t.backdrop)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(380.0))
                        .p_4()
                        .rounded(px(10.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_focus)
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(6.0))
                                .bg(t.bg_canvas)
                                .border_1()
                                .border_color(t.border_hairline)
                                .child(
                                    Input::new(&self.prompt_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("prompt-cancel-btn")
                                        .ghost()
                                        .compact()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.prompt_action = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("prompt-confirm-btn")
                                        .primary()
                                        .compact()
                                        .label("Confirm")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_prompt(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for RustmanShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(url) = self.pending_url_sync.take() {
            self.syncing_url = true;
            self.url_input.update(cx, |state, cx| {
                state.set_value(url, window, cx);
            });
            self.syncing_url = false;
        }
        if let Some(new_url) = self.pending_params_sync.take() {
            self.sync_params_from_url(&new_url, window, cx);
        }
        if self.pending_env_sync {
            self.pending_env_sync = false;
            self.sync_env_manager_inputs(window, cx);
        }
        if self.pending_response_sync {
            self.pending_response_sync = false;
            self.sync_response_editor(window, cx);
        }
        if let Some(line_idx) = self.pending_response_scroll_line.take() {
            self.scroll_response_editor_to_line(line_idx, window, cx);
        }

        let t = self.theme;

        let mut workspace_split = h_resizable("main-workspace-split");
        if self.sidebar_open {
            workspace_split = workspace_split.child(
                resizable_panel()
                    .size(px(240.0))
                    .size_range(px(180.0)..px(420.0))
                    .child(self.render_sidebar(cx)),
            );
        }

        let content_area = match self.active_view {
            ActiveWorkspaceView::Environment(env_id) => {
                self.render_center_env_editor(env_id, cx).into_any_element()
            }
            ActiveWorkspaceView::Runner(runner_id) => {
                self.render_runner_view(runner_id, cx).into_any_element()
            }
            ActiveWorkspaceView::Request(_) => {
                let center_split = v_resizable("center-req-res-split")
                    .child(
                        resizable_panel()
                            .size(px(300.0))
                            .size_range(px(180.0)..px(760.0))
                            .child(self.render_request_editor(cx)),
                    )
                    .child(
                        resizable_panel()
                            .size_range(px(160.0)..px(900.0))
                            .child(self.render_response_viewer(cx)),
                    );

                if self.drawer_open {
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(self.render_url_bar(cx))
                        .child(
                            div().flex_1().min_h_0().px_4().pb_3().child(
                                h_resizable("editor-drawer-split")
                                    .child(
                                        resizable_panel()
                                            .size_range(px(420.0)..px(2400.0))
                                            .child(div().size_full().pr_2().child(center_split)),
                                    )
                                    .child(
                                        resizable_panel()
                                            .size(px(340.0))
                                            .size_range(px(240.0)..px(640.0))
                                            .child(
                                                div()
                                                    .size_full()
                                                    .pl_2()
                                                    .child(self.render_right_drawer(cx)),
                                            ),
                                    ),
                            ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(self.render_url_bar(cx))
                        .child(div().flex_1().min_h_0().px_4().pb_3().child(center_split))
                        .into_any_element()
                }
            }
        };

        workspace_split = workspace_split.child(resizable_panel().child(content_area));

        div()
            .relative()
            .size_full()
            .bg(t.bg_canvas)
            .text_color(t.text_primary)
            .font_family(ObsidianTheme::FONT_UI)
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SendRequest, _, cx| {
                this.send_active_request(cx);
            }))
            .on_action(cx.listener(|this, _: &SaveRequest, _, cx| {
                this.save_active_request(cx);
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.open_new_tab(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| match this.active_view {
                    ActiveWorkspaceView::Request(id) => this.close_tab(id, window, cx),
                    ActiveWorkspaceView::Environment(env_id) => {
                        this.close_environment_tab(env_id, window, cx)
                    }
                    ActiveWorkspaceView::Runner(runner_id) => {
                        this.close_runner_tab(runner_id, window, cx)
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleDrawer, _, cx| {
                this.drawer_open = !this.drawer_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                if this.palette_open {
                    this.close_command_palette(cx);
                } else {
                    this.open_command_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusResponseSearch, window, cx| {
                if this
                    .active_tab()
                    .and_then(|t| t.response.as_ref())
                    .is_some()
                {
                    this.open_response_search(window, cx);
                }
            }))
            .child(self.render_titlebar(cx))
            .child(div().flex_1().min_h_0().child(workspace_split))
            .child(self.render_status_bar())
            .children(self.render_prompt_modal(cx))
            .children(self.render_command_palette(cx))
    }
}

impl Drop for RustmanShell {
    fn drop(&mut self) {
        let state = SessionState::from_shell(
            &self.tabs,
            self.active_tab_id,
            self.active_env_id,
            &self.open_env_tabs,
            self.sidebar_open,
            self.drawer_open,
        );
        let _ = state.save_atomic(self.workspace.root());
    }
}

fn restore_tabs_from_session(
    session: Option<&SessionState>,
    collections: &[Collection],
) -> (Vec<RequestTab>, Uuid) {
    if let Some(session) = session {
        let mut restored = Vec::new();
        for saved in &session.tabs {
            match saved {
                SavedTab::Collection {
                    collection_id,
                    request_id,
                    dirty,
                    spec,
                } => {
                    if let Some(col) = collections.iter().find(|c| c.id == *collection_id) {
                        if let Some(inline_spec) = spec {
                            let mut tab = RequestTab::from_collection_request(
                                *collection_id,
                                inline_spec.clone(),
                            );
                            tab.dirty = *dirty;
                            restored.push(tab);
                        } else if let Some(req) = find_request_in_collection(col, *request_id) {
                            restored.push(RequestTab::from_collection_request(
                                *collection_id,
                                req.clone(),
                            ));
                        }
                    }
                }
                SavedTab::Scratch { spec, dirty } => {
                    let mut tab = RequestTab::new_scratch();
                    tab.spec = spec.clone();
                    tab.dirty = *dirty;
                    restored.push(tab);
                }
                SavedTab::HistorySnapshot { spec } => {
                    restored.push(RequestTab::from_history_spec(spec.clone()));
                }
            }
        }
        if !restored.is_empty() {
            let active_idx = session.active_tab_index.min(restored.len() - 1);
            let active_id = restored[active_idx].id;
            return (restored, active_id);
        }
    }

    let initial_tab = collections
        .first()
        .and_then(|c| {
            c.items.iter().find_map(|item| match item {
                CollectionItem::Request(req) => {
                    Some(RequestTab::from_collection_request(c.id, (**req).clone()))
                }
                _ => None,
            })
        })
        .unwrap_or_else(RequestTab::new_scratch);
    let active_id = initial_tab.id;
    (vec![initial_tab], active_id)
}
