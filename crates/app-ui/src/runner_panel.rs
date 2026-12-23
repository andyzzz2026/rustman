//! Collection Runner & Performance (Load) Testing view (Phase 1).
//!
//! Strictly adheres to `DESIGN_SYSTEM.md` (Obsidian Glass) and `AGENTS.md`:
//! - Never blocks the UI thread; executes `core_runner::RunnerEngine` on Tokio.
//! - Displays only API / load-test metrics (VUs, RPS, Latency, Errors) — zero RAM/CPU telemetry.

use core_model::{CollectionFolder, CollectionItem, EnvVariable};
use core_runner::{
    FunctionalReport, IterationData, LoadProfile, MAX_DURATION_SECS, MAX_VIRTUAL_USERS,
    PerformanceReport, PerformanceThreshold, RequestRole, RunnerEngine, RunnerProgressSnapshot,
    ThresholdMetric, ThresholdOp, export_snapshot_csv, export_snapshot_json,
    flatten_collection_requests, flatten_folder_requests,
};
use core_storage::atomic_write;
use gpui_kit::{
    Anchor, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window,
    assets::IconName,
    component::{
        button::Button,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px, relative,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::data_table::{DataTableConfig, TableId, TableRow};
use crate::runtime;
use crate::shell::RustmanShell;
use crate::state::{
    ActiveWorkspaceView, FunctionalResultFilter, PerfResultTab, RunnerTab, RunnerViewMode,
    format_bytes, truncate_chars,
};
use crate::theme::ObsidianTheme;

/// Reusable numeric text inputs for the currently focused Runner tab.
pub struct RunnerInputs {
    pub iterations: Entity<InputState>,
    pub delay_ms: Entity<InputState>,
    pub virtual_users: Entity<InputState>,
    pub duration: Entity<InputState>,
    pub initial_vus: Entity<InputState>,
    pub ramp_up_secs: Entity<InputState>,
    pub base_vus: Entity<InputState>,
    pub spike_start_secs: Entity<InputState>,
    pub spike_duration_secs: Entity<InputState>,
    pub hold_secs: Entity<InputState>,
    pub ramp_down_secs: Entity<InputState>,
    pub threshold_value: Entity<InputState>,
}

impl RunnerInputs {
    pub fn new(window: &mut Window, cx: &mut Context<RustmanShell>) -> (Self, Vec<Subscription>) {
        let iterations = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let delay_ms = cx.new(|cx| InputState::new(window, cx).default_value("0"));
        let virtual_users = cx.new(|cx| InputState::new(window, cx).default_value("10"));
        let duration = cx.new(|cx| InputState::new(window, cx).default_value("30"));
        let initial_vus = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let ramp_up_secs = cx.new(|cx| InputState::new(window, cx).default_value("10"));
        let base_vus = cx.new(|cx| InputState::new(window, cx).default_value("2"));
        let spike_start_secs = cx.new(|cx| InputState::new(window, cx).default_value("10"));
        let spike_duration_secs = cx.new(|cx| InputState::new(window, cx).default_value("5"));
        let hold_secs = cx.new(|cx| InputState::new(window, cx).default_value("10"));
        let ramp_down_secs = cx.new(|cx| InputState::new(window, cx).default_value("10"));
        let threshold_value = cx.new(|cx| InputState::new(window, cx).default_value("500"));

        let s1 = cx.subscribe(&iterations, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u32>()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                tab.functional_cfg.iterations = val.clamp(1, 10_000);
                cx.notify();
            }
        });

        let s2 = cx.subscribe(&delay_ms, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                tab.functional_cfg.delay_ms = val.min(60_000);
                cx.notify();
            }
        });

        let s3 = cx.subscribe(&virtual_users, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u32>()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                tab.performance_cfg.virtual_users = val.clamp(1, MAX_VIRTUAL_USERS);
                cx.notify();
            }
        });

        let s4 = cx.subscribe(&duration, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                let secs = if tab.duration_in_minutes {
                    val.saturating_mul(60)
                } else {
                    val
                };
                tab.performance_cfg.duration_secs = secs.clamp(1, MAX_DURATION_SECS);
                cx.notify();
            }
        });

        let s5 = cx.subscribe(&initial_vus, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u32>()
                && let Some(tab) = this.active_runner_tab_mut()
                && let LoadProfile::RampUp {
                    ref mut initial_vus,
                    ..
                } = tab.performance_cfg.profile
            {
                *initial_vus = val.clamp(1, MAX_VIRTUAL_USERS);
                cx.notify();
            }
        });

        let s6 = cx.subscribe(&ramp_up_secs, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                match tab.performance_cfg.profile {
                    LoadProfile::RampUp {
                        ref mut ramp_up_secs,
                        ..
                    }
                    | LoadProfile::Peak {
                        ref mut ramp_up_secs,
                        ..
                    } => {
                        *ramp_up_secs = val.min(MAX_DURATION_SECS);
                        cx.notify();
                    }
                    _ => {}
                }
            }
        });

        let s7 = cx.subscribe(&base_vus, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u32>()
                && let Some(tab) = this.active_runner_tab_mut()
                && let LoadProfile::Spike {
                    ref mut base_vus, ..
                } = tab.performance_cfg.profile
            {
                *base_vus = val.clamp(1, MAX_VIRTUAL_USERS);
                cx.notify();
            }
        });

        let s8 = cx.subscribe(&spike_start_secs, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
                && let LoadProfile::Spike {
                    ref mut spike_start_secs,
                    ..
                } = tab.performance_cfg.profile
            {
                *spike_start_secs = val.min(MAX_DURATION_SECS);
                cx.notify();
            }
        });

        let s9 = cx.subscribe(
            &spike_duration_secs,
            |this, input, event: &InputEvent, cx| {
                if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                    return;
                }
                let raw = input.read(cx).value().to_string();
                if let Ok(val) = raw.trim().parse::<u64>()
                    && let Some(tab) = this.active_runner_tab_mut()
                    && let LoadProfile::Spike {
                        ref mut spike_duration_secs,
                        ..
                    } = tab.performance_cfg.profile
                {
                    *spike_duration_secs = val.clamp(1, MAX_DURATION_SECS);
                    cx.notify();
                }
            },
        );

        let s10 = cx.subscribe(&hold_secs, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
                && let LoadProfile::Peak {
                    ref mut hold_secs, ..
                } = tab.performance_cfg.profile
            {
                *hold_secs = val.min(MAX_DURATION_SECS);
                cx.notify();
            }
        });

        let s11 = cx.subscribe(&ramp_down_secs, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<u64>()
                && let Some(tab) = this.active_runner_tab_mut()
                && let LoadProfile::Peak {
                    ref mut ramp_down_secs,
                    ..
                } = tab.performance_cfg.profile
            {
                *ramp_down_secs = val.min(MAX_DURATION_SECS);
                cx.notify();
            }
        });

        let s12 = cx.subscribe(&threshold_value, |this, input, event: &InputEvent, cx| {
            if this.syncing_runner_inputs || !matches!(event, InputEvent::Change) {
                return;
            }
            let raw = input.read(cx).value().to_string();
            if let Ok(val) = raw.trim().parse::<f64>()
                && val.is_finite()
                && let Some(tab) = this.active_runner_tab_mut()
            {
                tab.draft_threshold_value = val;
            }
        });

        (
            Self {
                iterations,
                delay_ms,
                virtual_users,
                duration,
                initial_vus,
                ramp_up_secs,
                base_vus,
                spike_start_secs,
                spike_duration_secs,
                hold_secs,
                ramp_down_secs,
                threshold_value,
            },
            vec![s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12],
        )
    }
}

impl RustmanShell {
    pub(crate) fn active_runner_tab_mut(&mut self) -> Option<&mut RunnerTab> {
        let ActiveWorkspaceView::Runner(id) = self.active_view else {
            return None;
        };
        self.runner_tabs.iter_mut().find(|t| t.id == id)
    }

    pub(crate) fn open_collection_runner(
        &mut self,
        collection_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(col) = self.collections.iter().find(|c| c.id == collection_id) else {
            return;
        };
        let requests = flatten_collection_requests(col);
        let title = col.name.clone();
        let tab = RunnerTab::new(collection_id, title, requests);
        let id = tab.id;
        self.runner_tabs.push(tab);
        self.active_view = ActiveWorkspaceView::Runner(id);
        self.sync_runner_inputs(id, window, cx);
        cx.notify();
    }

    pub(crate) fn open_folder_runner(
        &mut self,
        collection_id: Uuid,
        folder_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(col) = self.collections.iter().find(|c| c.id == collection_id) else {
            return;
        };
        let Some(folder) = find_folder_ref(&col.items, folder_id) else {
            return;
        };
        let requests = flatten_folder_requests(folder);
        let title = format!("{} / {}", col.name, folder.name);
        let tab = RunnerTab::new(collection_id, title, requests);
        let id = tab.id;
        self.runner_tabs.push(tab);
        self.active_view = ActiveWorkspaceView::Runner(id);
        self.sync_runner_inputs(id, window, cx);
        cx.notify();
    }

    pub(crate) fn select_runner_tab(
        &mut self,
        runner_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runner_tabs.iter().any(|t| t.id == runner_id) {
            self.active_view = ActiveWorkspaceView::Runner(runner_id);
            self.sync_runner_inputs(runner_id, window, cx);
            cx.notify();
        }
    }

    pub(crate) fn close_runner_tab(
        &mut self,
        runner_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.runner_tabs.iter().find(|t| t.id == runner_id)
            && let Some(token) = tab.cancel_token.as_ref()
        {
            token.cancel();
        }
        self.runner_tabs.retain(|t| t.id != runner_id);
        if self.active_view == ActiveWorkspaceView::Runner(runner_id) {
            if let Some(last) = self.runner_tabs.last() {
                let next_id = last.id;
                self.active_view = ActiveWorkspaceView::Runner(next_id);
                self.sync_runner_inputs(next_id, window, cx);
            } else {
                self.active_view = ActiveWorkspaceView::Request(self.active_tab_id);
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_runner_inputs(
        &mut self,
        runner_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.runner_tabs.iter().find(|t| t.id == runner_id) else {
            return;
        };
        let iter_val = tab.functional_cfg.iterations.to_string();
        let delay_val = tab.functional_cfg.delay_ms.to_string();
        let vus_val = tab.performance_cfg.virtual_users.to_string();
        let dur_display = if tab.duration_in_minutes {
            (tab.performance_cfg.duration_secs / 60).max(1)
        } else {
            tab.performance_cfg.duration_secs.max(1)
        }
        .to_string();
        let (
            init_vus_val,
            ramp_val,
            base_vus_val,
            spike_start_val,
            spike_dur_val,
            hold_val,
            ramp_down_val,
        ) = match tab.performance_cfg.profile {
            LoadProfile::Fixed => (
                "1".to_owned(),
                "10".to_owned(),
                "2".to_owned(),
                "10".to_owned(),
                "5".to_owned(),
                "10".to_owned(),
                "10".to_owned(),
            ),
            LoadProfile::RampUp {
                initial_vus,
                ramp_up_secs,
            } => (
                initial_vus.to_string(),
                ramp_up_secs.to_string(),
                "2".to_owned(),
                "10".to_owned(),
                "5".to_owned(),
                "10".to_owned(),
                "10".to_owned(),
            ),
            LoadProfile::Spike {
                base_vus,
                spike_start_secs,
                spike_duration_secs,
            } => (
                "1".to_owned(),
                "10".to_owned(),
                base_vus.to_string(),
                spike_start_secs.to_string(),
                spike_duration_secs.to_string(),
                "10".to_owned(),
                "10".to_owned(),
            ),
            LoadProfile::Peak {
                ramp_up_secs,
                hold_secs,
                ramp_down_secs,
            } => (
                "1".to_owned(),
                ramp_up_secs.to_string(),
                "2".to_owned(),
                "10".to_owned(),
                "5".to_owned(),
                hold_secs.to_string(),
                ramp_down_secs.to_string(),
            ),
        };
        let threshold_val = format!("{}", tab.draft_threshold_value);

        self.syncing_runner_inputs = true;
        self.runner_inputs
            .iterations
            .update(cx, |s, cx| s.set_value(iter_val, window, cx));
        self.runner_inputs
            .delay_ms
            .update(cx, |s, cx| s.set_value(delay_val, window, cx));
        self.runner_inputs
            .virtual_users
            .update(cx, |s, cx| s.set_value(vus_val, window, cx));
        self.runner_inputs
            .duration
            .update(cx, |s, cx| s.set_value(dur_display, window, cx));
        self.runner_inputs
            .initial_vus
            .update(cx, |s, cx| s.set_value(init_vus_val, window, cx));
        self.runner_inputs
            .ramp_up_secs
            .update(cx, |s, cx| s.set_value(ramp_val, window, cx));
        self.runner_inputs
            .base_vus
            .update(cx, |s, cx| s.set_value(base_vus_val, window, cx));
        self.runner_inputs
            .spike_start_secs
            .update(cx, |s, cx| s.set_value(spike_start_val, window, cx));
        self.runner_inputs
            .spike_duration_secs
            .update(cx, |s, cx| s.set_value(spike_dur_val, window, cx));
        self.runner_inputs
            .hold_secs
            .update(cx, |s, cx| s.set_value(hold_val, window, cx));
        self.runner_inputs
            .ramp_down_secs
            .update(cx, |s, cx| s.set_value(ramp_down_val, window, cx));
        self.runner_inputs
            .threshold_value
            .update(cx, |s, cx| s.set_value(threshold_val, window, cx));
        self.syncing_runner_inputs = false;
    }

    fn pick_iteration_data(&mut self, runner_id: Uuid, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select CSV or JSON iteration data file".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(selected))) = paths.await else {
                return;
            };
            let Some(path) = selected.first().cloned() else {
                return;
            };
            let parsed = cx
                .background_executor()
                .spawn(async move { IterationData::from_path(&path) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Some(rt) = shell.runner_tabs.iter_mut().find(|r| r.id == runner_id) {
                    match parsed {
                        Ok(data) => {
                            rt.iteration_data = Some(data);
                            rt.error = None;
                        }
                        Err(err) => {
                            rt.error = Some(format!("Data file error: {err}"));
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn export_runner_report(&mut self, runner_id: Uuid, as_csv: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.runner_tabs.iter().find(|t| t.id == runner_id) else {
            return;
        };
        let Some(snap) = tab.snapshot.clone() else {
            return;
        };
        let cfg = tab.build_config();
        let slug: String = tab
            .title
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let ext = if as_csv { "csv" } else { "json" };
        let suggested = format!("rustman_runner_{slug}.{ext}");
        let start_dir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&start_dir, Some(&suggested));

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest_path))) = rx.await else {
                return;
            };
            let content_res = if as_csv {
                Ok(export_snapshot_csv(&snap))
            } else {
                export_snapshot_json(&cfg, &snap).map_err(|e| e.to_string())
            };
            let write_res = cx
                .background_executor()
                .spawn(async move {
                    let content = content_res?;
                    atomic_write(&dest_path, content.as_bytes()).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match write_res {
                    Ok(()) => {
                        shell.status_notice =
                            Some(format!("Runner report exported ({})", ext.to_uppercase()));
                    }
                    Err(err) => {
                        if let Some(rt) = shell.runner_tabs.iter_mut().find(|r| r.id == runner_id) {
                            rt.error = Some(format!("Export failed: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_runner(&mut self, runner_id: Uuid, cx: &mut Context<Self>) {
        let Some(tab) = self.runner_tabs.iter_mut().find(|t| t.id == runner_id) else {
            return;
        };
        if tab.in_flight {
            return;
        }
        if tab.enabled_main_count() == 0 {
            tab.error = Some("Select at least one MAIN request to run.".to_owned());
            cx.notify();
            return;
        }

        let config = tab.build_config();
        let persist_env = !tab.is_performance && tab.functional_cfg.persist_env_updates;
        let cancel = CancellationToken::new();
        tab.in_flight = true;
        tab.cancel_token = Some(cancel.clone());
        tab.error = None;
        tab.snapshot = Some(RunnerProgressSnapshot {
            is_running: true,
            ..Default::default()
        });
        tab.view_mode = RunnerViewMode::Results;
        cx.notify();

        let active_env = self.active_env().cloned();
        let active_env_id = self.active_env_id;
        let Ok(rt) = runtime::handle() else {
            if let Some(tab) = self.runner_tabs.iter_mut().find(|t| t.id == runner_id) {
                tab.in_flight = false;
                tab.cancel_token = None;
                tab.error = Some("Async runtime unavailable.".to_owned());
            }
            cx.notify();
            return;
        };

        let (progress_tx, mut progress_rx) = watch::channel(RunnerProgressSnapshot::default());
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();

        rt.spawn(async move {
            let res = RunnerEngine::run(config, active_env, cancel, progress_tx).await;
            let _ = done_tx.send(res);
        });

        cx.spawn(async move |this, cx| {
            // Stream live snapshots while the run is in progress
            while progress_rx.changed().await.is_ok() {
                let snap = progress_rx.borrow().clone();
                let keep_going = snap.is_running;
                let updated = this.update(cx, |shell, cx| {
                    if let Some(tab) = shell.runner_tabs.iter_mut().find(|t| t.id == runner_id) {
                        tab.snapshot = Some(snap);
                        cx.notify();
                    }
                });
                if updated.is_err() || !keep_going {
                    break;
                }
            }

            // Finalize with the authoritative RunnerEngine return value
            if let Ok(final_res) = done_rx.await {
                let _ = this.update(cx, |shell, cx| {
                    let mut env_mutations = None;
                    if let Some(tab) = shell.runner_tabs.iter_mut().find(|t| t.id == runner_id) {
                        tab.in_flight = false;
                        tab.cancel_token = None;
                        match final_res {
                            Ok(snap) => {
                                if persist_env
                                    && let Some(func) = snap.functional.as_ref()
                                    && !func.updated_env_vars.is_empty()
                                {
                                    env_mutations = Some(func.updated_env_vars.clone());
                                }
                                tab.snapshot = Some(snap);
                                tab.error = None;
                            }
                            Err(err) => {
                                tab.error = Some(err.to_string());
                            }
                        }
                    }

                    if let (Some(env_id), Some(mutations)) = (active_env_id, env_mutations)
                        && let Some(env) = shell.environments.iter_mut().find(|e| e.id == env_id)
                    {
                        for (k, v) in mutations {
                            if let Some(existing) =
                                env.variables.iter_mut().find(|var| var.key == k)
                            {
                                existing.value = v;
                                existing.enabled = true;
                            } else {
                                env.variables.push(EnvVariable::new(k, v));
                            }
                        }
                        let _ = shell.workspace.save_environment(env);
                        shell.pending_env_sync = true;
                    }

                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn stop_runner(&mut self, runner_id: Uuid, cx: &mut Context<Self>) {
        if let Some(tab) = self.runner_tabs.iter_mut().find(|t| t.id == runner_id)
            && let Some(token) = tab.cancel_token.as_ref()
        {
            token.cancel();
            cx.notify();
        }
    }

    pub(crate) fn render_runner_view(
        &self,
        runner_id: Uuid,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let Some(tab) = self.runner_tabs.iter().find(|t| t.id == runner_id) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .child("Runner tab not found.")
                .into_any_element();
        };

        let active_env_name = self
            .active_env()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| "No Environment".to_owned());
        let in_flight = tab.in_flight;
        let view_mode = tab.view_mode;
        let has_results = tab.snapshot.is_some();
        let enabled_count = tab.enabled_main_count();
        let export_entity = cx.entity();

        div()
            .size_full()
            .bg(t.bg_canvas)
            .flex()
            .flex_col()
            // Top Runner toolbar
            .child(
                div()
                    .h(px(52.0))
                    .flex_shrink_0()
                    .px_5()
                    .bg(t.bg_surface)
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .min_w_0()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(ObsidianTheme::tint(t.accent_indigo, 0.18))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.accent_cyan)
                                    .child("RUNNER"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(tab.title.clone()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .child(format!("Env: {active_env_name}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            // Configure / Results segmented toggle
                            .child(
                                div()
                                    .p(px(2.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(self.render_runner_segment(
                                        "Configure",
                                        view_mode == RunnerViewMode::Configure,
                                        true,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(rt) = this
                                                .runner_tabs
                                                .iter_mut()
                                                .find(|r| r.id == runner_id)
                                            {
                                                rt.view_mode = RunnerViewMode::Configure;
                                                cx.notify();
                                            }
                                        }),
                                    ))
                                    .child(self.render_runner_segment(
                                        "Results",
                                        view_mode == RunnerViewMode::Results,
                                        has_results,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(rt) = this
                                                .runner_tabs
                                                .iter_mut()
                                                .find(|r| r.id == runner_id)
                                                && rt.snapshot.is_some()
                                            {
                                                rt.view_mode = RunnerViewMode::Results;
                                                cx.notify();
                                            }
                                        }),
                                    )),
                            )
                            // Export Report dropdown (when results exist)
                            .when(has_results, |this| {
                                let e1 = export_entity.clone();
                                let e2 = export_entity.clone();
                                this.child(
                                    Button::new("runner-export-btn")
                                        .outline()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_size(px(12.0))
                                                .child("Export")
                                                .child(IconName::ChevronDown),
                                        )
                                        .dropdown_menu_with_anchor(
                                            Anchor::TopRight,
                                            move |menu, _, _| {
                                                let ej = e1.clone();
                                                let ec = e2.clone();
                                                menu.item(
                                                    PopupMenuItem::new("Export JSON").on_click(
                                                        move |_, _, cx| {
                                                            ej.update(cx, |this, cx| {
                                                                this.export_runner_report(
                                                                    runner_id, false, cx,
                                                                );
                                                            });
                                                        },
                                                    ),
                                                )
                                                .item(PopupMenuItem::new("Export CSV").on_click(
                                                    move |_, _, cx| {
                                                        ec.update(cx, |this, cx| {
                                                            this.export_runner_report(
                                                                runner_id, true, cx,
                                                            );
                                                        });
                                                    },
                                                ))
                                            },
                                        ),
                                )
                            })
                            // Primary Run / Stop button
                            .child(if in_flight {
                                div()
                                    .id("runner-stop-btn")
                                    .h(px(32.0))
                                    .px_3p5()
                                    .rounded(px(7.0))
                                    .bg(t.status_danger)
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.stop_runner(runner_id, cx);
                                    }))
                                    .child("Stop Run")
                            } else {
                                div()
                                    .id("runner-start-btn")
                                    .h(px(32.0))
                                    .px_4()
                                    .rounded(px(7.0))
                                    .bg(if enabled_count > 0 {
                                        t.accent_indigo
                                    } else {
                                        t.bg_elevated
                                    })
                                    .border_1()
                                    .border_color(if enabled_count > 0 {
                                        t.accent_cyan
                                    } else {
                                        t.border_hairline
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if enabled_count > 0 {
                                        t.text_primary
                                    } else {
                                        t.text_muted
                                    })
                                    .hover(|s| s.opacity(0.92))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_runner(runner_id, cx);
                                    }))
                                    .child(IconName::Play)
                                    .child(if tab.is_performance {
                                        "Run Load Test"
                                    } else {
                                        "Run Collection"
                                    })
                            }),
                    ),
            )
            // Optional error banner
            .when_some(tab.error.clone(), |this, err| {
                this.child(
                    div()
                        .mx_5()
                        .mt_3()
                        .px_3()
                        .py_2()
                        .rounded(px(7.0))
                        .bg(ObsidianTheme::tint(t.status_danger, 0.14))
                        .border_1()
                        .border_color(ObsidianTheme::tint(t.status_danger, 0.4))
                        .text_size(px(12.0))
                        .text_color(t.status_danger)
                        .child(err),
                )
            })
            // Body: Configure or Results
            .child(div().flex_1().min_h_0().child(match view_mode {
                RunnerViewMode::Configure => {
                    self.render_runner_configure(tab, cx).into_any_element()
                }
                RunnerViewMode::Results => self.render_runner_results(tab, cx).into_any_element(),
            }))
            .into_any_element()
    }

    fn render_runner_segment(
        &self,
        label: &'static str,
        active: bool,
        enabled: bool,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(SharedString::from(format!("runner-seg-{label}")))
            .h(px(26.0))
            .px_2p5()
            .rounded(px(5.0))
            .flex()
            .items_center()
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .bg(if active {
                t.bg_elevated
            } else {
                gpui_kit::transparent_black()
            })
            .text_color(if active {
                t.accent_cyan
            } else if enabled {
                t.text_secondary
            } else {
                t.text_muted
            })
            .when(enabled, |this| {
                this.cursor_pointer()
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(on_click)
            })
            .child(label)
    }

    fn render_runner_configure(&self, tab: &RunnerTab, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;
        let total = tab.requests.len();
        let selected = tab.enabled_count();
        let all_selected = total > 0 && selected == total;

        div()
            .size_full()
            .p_5()
            .flex()
            .gap_5()
            // Left Column: Run order
            .child(
                div()
                    .w(relative(0.46))
                    .h_full()
                    .min_w(px(320.0))
                    .bg(t.bg_surface)
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Switch::new("runner-select-all")
                                            .checked(all_selected)
                                            .on_click(cx.listener(move |this, checked, _, cx| {
                                                if let Some(rt) = this
                                                    .runner_tabs
                                                    .iter_mut()
                                                    .find(|r| r.id == runner_id)
                                                {
                                                    for req in &mut rt.requests {
                                                        req.enabled = *checked;
                                                    }
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Run order"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(t.text_muted)
                                            .child(format!("{selected} of {total} selected")),
                                    )
                                    .child(
                                        div()
                                            .id("runner-reset-order")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(px(11.0))
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(rt) = this
                                                    .runner_tabs
                                                    .iter_mut()
                                                    .find(|r| r.id == runner_id)
                                                {
                                                    rt.requests = rt.original_requests.clone();
                                                    cx.notify();
                                                }
                                            }))
                                            .child("Reset"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("runner-order-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(tab.requests.is_empty(), |this| {
                                this.child(
                                    div()
                                        .p_4()
                                        .text_size(px(12.5))
                                        .text_color(t.text_muted)
                                        .child("This collection has no requests yet."),
                                )
                            })
                            .children(tab.requests.iter().enumerate().map(|(idx, item)| {
                                let method_color = t.method_color(item.spec.method);
                                let enabled = item.enabled;
                                let can_up = idx > 0;
                                let can_down = idx + 1 < total;

                                div()
                                    .id(SharedString::from(format!("run-item-{idx}")))
                                    .px_2p5()
                                    .py_2()
                                    .rounded(px(7.0))
                                    .bg(if enabled {
                                        t.bg_elevated
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .child(
                                        Switch::new(SharedString::from(format!(
                                            "run-item-sw-{idx}"
                                        )))
                                        .checked(enabled)
                                        .on_click(
                                            cx.listener(move |this, checked, _, cx| {
                                                if let Some(rt) = this
                                                    .runner_tabs
                                                    .iter_mut()
                                                    .find(|r| r.id == runner_id)
                                                    && let Some(req) = rt.requests.get_mut(idx)
                                                {
                                                    req.enabled = *checked;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .w(px(20.0))
                                            .text_size(px(11.0))
                                            .text_color(t.text_muted)
                                            .child(format!("{}", idx + 1)),
                                    )
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(method_color)
                                            .child(item.spec.method.as_str()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .text_color(if enabled {
                                                t.text_primary
                                            } else {
                                                t.text_muted
                                            })
                                            .child(item.name.clone()),
                                    )
                                    .child({
                                        let role = item.role;
                                        let (bg, fg) = match role {
                                            RequestRole::Setup => (
                                                ObsidianTheme::tint(t.accent_indigo, 0.22),
                                                t.status_info,
                                            ),
                                            RequestRole::Main => (t.bg_surface, t.text_muted),
                                            RequestRole::Teardown => (
                                                ObsidianTheme::tint(t.status_warning, 0.18),
                                                t.status_warning,
                                            ),
                                        };
                                        div()
                                            .id(SharedString::from(format!("run-role-{idx}")))
                                            .px_1p5()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(bg)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .cursor_pointer()
                                            .hover(|s| s.border_color(t.border_focus))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(rt) = this
                                                    .runner_tabs
                                                    .iter_mut()
                                                    .find(|r| r.id == runner_id)
                                                    && let Some(req) = rt.requests.get_mut(idx)
                                                {
                                                    req.role = req.role.next();
                                                    cx.notify();
                                                }
                                            }))
                                            .child(role.label())
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("run-up-{idx}")))
                                                    .size(px(22.0))
                                                    .rounded(px(4.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(11.0))
                                                    .text_color(if can_up {
                                                        t.text_secondary
                                                    } else {
                                                        t.text_muted
                                                    })
                                                    .when(can_up, |this| {
                                                        this.cursor_pointer()
                                                            .hover(|s| s.bg(t.bg_surface))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if let Some(rt) = this
                                                                        .runner_tabs
                                                                        .iter_mut()
                                                                        .find(|r| r.id == runner_id)
                                                                        && idx > 0
                                                                        && idx < rt.requests.len()
                                                                    {
                                                                        rt.requests
                                                                            .swap(idx, idx - 1);
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                    })
                                                    .child("↑"),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "run-down-{idx}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(4.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(11.0))
                                                    .text_color(if can_down {
                                                        t.text_secondary
                                                    } else {
                                                        t.text_muted
                                                    })
                                                    .when(can_down, |this| {
                                                        this.cursor_pointer()
                                                            .hover(|s| s.bg(t.bg_surface))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if let Some(rt) = this
                                                                        .runner_tabs
                                                                        .iter_mut()
                                                                        .find(|r| r.id == runner_id)
                                                                        && idx + 1
                                                                            < rt.requests.len()
                                                                    {
                                                                        rt.requests
                                                                            .swap(idx, idx + 1);
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                    })
                                                    .child("↓"),
                                            ),
                                    )
                            })),
                    ),
            )
            // Right Column: Run type & settings
            .child(
                div()
                    .id("runner-config-right")
                    .flex_1()
                    .min_w(px(360.0))
                    .h_full()
                    .overflow_y_scroll()
                    .bg(t.bg_surface)
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(t.border_hairline)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("Run type"),
                    )
                    // Radio cards: Functional vs Performance
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.render_run_type_card(
                                "functional",
                                "Functional",
                                "Validate request correctness, iterations, and test results",
                                !tab.is_performance,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(rt) =
                                        this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                    {
                                        rt.is_performance = false;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(self.render_run_type_card(
                                "performance",
                                "Performance",
                                "Measure response times, throughput (RPS), and load behavior",
                                tab.is_performance,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(rt) =
                                        this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                    {
                                        rt.is_performance = true;
                                        cx.notify();
                                    }
                                }),
                            )),
                    )
                    .child(div().h(px(1.0)).w_full().bg(t.border_hairline))
                    .child(if tab.is_performance {
                        self.render_performance_config(tab, cx).into_any_element()
                    } else {
                        self.render_functional_config(tab, cx).into_any_element()
                    })
                    .child(div().h(px(1.0)).w_full().bg(t.border_hairline))
                    .child(self.render_iteration_data_section(tab, cx)),
            )
    }

    fn render_run_type_card(
        &self,
        id: &'static str,
        title: &'static str,
        desc: &'static str,
        selected: bool,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(SharedString::from(format!("run-type-{id}")))
            .px_3p5()
            .py_2p5()
            .rounded(px(8.0))
            .bg(if selected {
                ObsidianTheme::tint(t.accent_cyan, 0.08)
            } else {
                t.bg_elevated
            })
            .border_1()
            .border_color(if selected {
                t.border_focus
            } else {
                t.border_hairline
            })
            .flex()
            .items_start()
            .gap_2p5()
            .cursor_pointer()
            .hover(|s| s.bg(t.bg_hover))
            .on_click(on_click)
            .child(
                div()
                    .mt(px(3.0))
                    .size(px(14.0))
                    .rounded_full()
                    .border_1()
                    .border_color(if selected {
                        t.accent_cyan
                    } else {
                        t.text_muted
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(selected, |this| {
                        this.child(div().size(px(7.0)).rounded_full().bg(t.accent_cyan))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .child(desc),
                    ),
            )
    }

    fn render_functional_config(
        &self,
        tab: &RunnerTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;
        let stop_on_error = tab.functional_cfg.stop_on_error;
        let persist_env = tab.functional_cfg.persist_env_updates;

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child("Functional run settings"),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.text_secondary)
                                    .child("Iterations"),
                            )
                            .child(Input::new(&self.runner_inputs.iterations)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.text_secondary)
                                    .child("Delay between requests (ms)"),
                            )
                            .child(Input::new(&self.runner_inputs.delay_ms)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2p5()
                    .rounded(px(7.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text_primary)
                                    .child("Stop run on first error"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(t.text_muted)
                                    .child("Abort remaining requests if any assertion or HTTP call fails"),
                            ),
                    )
                    .child(
                        Switch::new("runner-stop-on-error")
                            .checked(stop_on_error)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(rt) =
                                    this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                {
                                    rt.functional_cfg.stop_on_error = *checked;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2p5()
                    .rounded(px(7.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text_primary)
                                    .child("Persist environment variable updates"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(t.text_muted)
                                    .child("Save pm.environment.set(...) changes back to the active environment"),
                            ),
                    )
                    .child(
                        Switch::new("runner-persist-env")
                            .checked(persist_env)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(rt) =
                                    this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                {
                                    rt.functional_cfg.persist_env_updates = *checked;
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }

    fn render_iteration_data_section(
        &self,
        tab: &RunnerTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child("Iteration data"),
                            )
                            .child(div().text_size(px(11.0)).text_color(t.text_muted).child(
                                "Optional .csv or .json dataset for {{variable}} substitution",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(tab.iteration_data.is_some(), |this| {
                                this.child(
                                    div()
                                        .id("runner-data-clear")
                                        .px_2p5()
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(t.bg_elevated)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.bg_hover).text_color(t.status_danger))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(rt) = this
                                                .runner_tabs
                                                .iter_mut()
                                                .find(|r| r.id == runner_id)
                                            {
                                                rt.iteration_data = None;
                                                cx.notify();
                                            }
                                        }))
                                        .child("Clear"),
                                )
                            })
                            .child(
                                div()
                                    .id("runner-data-select")
                                    .px_2p5()
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .text_size(px(11.5))
                                    .text_color(t.accent_cyan)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pick_iteration_data(runner_id, cx);
                                    }))
                                    .child(if tab.iteration_data.is_some() {
                                        "Replace File"
                                    } else {
                                        "Select File"
                                    }),
                            ),
                    ),
            )
            .when_some(tab.iteration_data.as_ref(), |this, data| {
                let cols_preview = if data.columns.len() > 6 {
                    format!(
                        "{} (+{} more)",
                        data.columns[..6].join(", "),
                        data.columns.len() - 6
                    )
                } else {
                    data.columns.join(", ")
                };
                this.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(7.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child(data.file_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(t.accent_cyan)
                                        .child(format!("{} rows", data.row_count())),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.text_muted)
                                .child(format!("Columns: {cols_preview}")),
                        ),
                )
            })
    }

    fn render_performance_config(
        &self,
        tab: &RunnerTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;
        let profile = tab.performance_cfg.profile;
        let is_ramp = matches!(profile, LoadProfile::RampUp { .. });
        let is_spike = matches!(profile, LoadProfile::Spike { .. });
        let is_peak = matches!(profile, LoadProfile::Peak { .. });
        let vus = tab.performance_cfg.virtual_users.max(1);
        let dur_secs = tab.performance_cfg.duration_secs.max(1);
        let dur_in_min = tab.duration_in_minutes;
        let run_scripts = tab.performance_cfg.run_scripts;
        let thresholds_expanded = tab.thresholds_expanded;
        let threshold_count = tab.performance_cfg.thresholds.len();
        let draft_metric = tab.draft_threshold_metric;
        let draft_op = tab.draft_threshold_op;
        let entity = cx.entity();

        let preview_pts = profile.preview_points(vus, dur_secs, 28);
        let duration_label = format_duration_short(dur_secs);
        let summary_text = match profile {
            LoadProfile::Fixed => format!(
                "{vus} virtual users run for {duration_label}, each executing all selected requests sequentially."
            ),
            LoadProfile::RampUp {
                initial_vus,
                ramp_up_secs,
            } => format!(
                "Ramp from {initial_vus} to {vus} VUs over {}, holding for {duration_label} total.",
                format_duration_short(ramp_up_secs.min(dur_secs))
            ),
            LoadProfile::Spike {
                base_vus,
                spike_start_secs,
                spike_duration_secs,
            } => format!(
                "Hold {base_vus} VUs, spike to {vus} VUs at {spike_start_secs}s for {spike_duration_secs}s, then return to {base_vus}."
            ),
            LoadProfile::Peak {
                ramp_up_secs,
                hold_secs,
                ramp_down_secs,
            } => format!(
                "Ramp up {ramp_up_secs}s to {vus} VUs, hold {hold_secs}s, ramp down {ramp_down_secs}s."
            ),
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child("Set up your performance test"),
            )
            // Row 1: Load profile | Virtual users | Test duration
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .w(px(148.0))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.text_secondary)
                                    .child("Load profile"),
                            )
                            .child(
                                Button::new("runner-load-profile-btn")
                                    .outline()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(12.0))
                                            .child(profile.label())
                                            .child(IconName::ChevronDown),
                                    )
                                    .dropdown_menu_with_anchor(
                                        Anchor::TopLeft,
                                        move |menu, _, _| {
                                            let e1 = entity.clone();
                                            let e2 = entity.clone();
                                            let e3 = entity.clone();
                                            let e4 = entity.clone();
                                            menu.item(
                                                PopupMenuItem::new("Fixed")
                                                    .checked(matches!(profile, LoadProfile::Fixed))
                                                    .on_click(move |_, window, cx| {
                                                        e1.update(cx, |this, cx| {
                                                            if let Some(rt) = this
                                                                .runner_tabs
                                                                .iter_mut()
                                                                .find(|r| r.id == runner_id)
                                                            {
                                                                rt.performance_cfg.profile =
                                                                    LoadProfile::Fixed;
                                                                this.sync_runner_inputs(
                                                                    runner_id, window, cx,
                                                                );
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Ramp up")
                                                    .checked(is_ramp)
                                                    .on_click(move |_, window, cx| {
                                                        e2.update(cx, |this, cx| {
                                                            if let Some(rt) = this
                                                                .runner_tabs
                                                                .iter_mut()
                                                                .find(|r| r.id == runner_id)
                                                            {
                                                                let half_dur = (rt
                                                                    .performance_cfg
                                                                    .duration_secs
                                                                    / 2)
                                                                .max(1);
                                                                rt.performance_cfg.profile =
                                                                    LoadProfile::RampUp {
                                                                        initial_vus: 1,
                                                                        ramp_up_secs: half_dur,
                                                                    };
                                                                this.sync_runner_inputs(
                                                                    runner_id, window, cx,
                                                                );
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Spike")
                                                    .checked(is_spike)
                                                    .on_click(move |_, window, cx| {
                                                        e3.update(cx, |this, cx| {
                                                            if let Some(rt) = this
                                                                .runner_tabs
                                                                .iter_mut()
                                                                .find(|r| r.id == runner_id)
                                                            {
                                                                let dur = rt
                                                                    .performance_cfg
                                                                    .duration_secs
                                                                    .max(3);
                                                                let base = (rt
                                                                    .performance_cfg
                                                                    .virtual_users
                                                                    / 5)
                                                                .max(1);
                                                                rt.performance_cfg.profile =
                                                                    LoadProfile::Spike {
                                                                        base_vus: base,
                                                                        spike_start_secs: dur / 3,
                                                                        spike_duration_secs: (dur
                                                                            / 4)
                                                                        .max(1),
                                                                    };
                                                                this.sync_runner_inputs(
                                                                    runner_id, window, cx,
                                                                );
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Peak")
                                                    .checked(is_peak)
                                                    .on_click(move |_, window, cx| {
                                                        e4.update(cx, |this, cx| {
                                                            if let Some(rt) = this
                                                                .runner_tabs
                                                                .iter_mut()
                                                                .find(|r| r.id == runner_id)
                                                            {
                                                                let third = (rt
                                                                    .performance_cfg
                                                                    .duration_secs
                                                                    / 3)
                                                                .max(1);
                                                                rt.performance_cfg.profile =
                                                                    LoadProfile::Peak {
                                                                        ramp_up_secs: third,
                                                                        hold_secs: third,
                                                                        ramp_down_secs: third,
                                                                    };
                                                                this.sync_runner_inputs(
                                                                    runner_id, window, cx,
                                                                );
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            )
                                        },
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.text_secondary)
                                    .child("Virtual users"),
                            )
                            .child(Input::new(&self.runner_inputs.virtual_users)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.text_secondary)
                                    .child("Test duration"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.runner_inputs.duration)),
                                    )
                                    .child(
                                        div()
                                            .id("runner-dur-unit-btn")
                                            .h(px(30.0))
                                            .px_2p5()
                                            .rounded(px(6.0))
                                            .bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(t.accent_cyan)
                                            .hover(|s| s.bg(t.bg_hover))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(rt) = this
                                                    .runner_tabs
                                                    .iter_mut()
                                                    .find(|r| r.id == runner_id)
                                                {
                                                    rt.duration_in_minutes =
                                                        !rt.duration_in_minutes;
                                                    if rt.duration_in_minutes
                                                        && rt.performance_cfg.duration_secs < 60
                                                    {
                                                        rt.performance_cfg.duration_secs = 60;
                                                    }
                                                    this.sync_runner_inputs(runner_id, window, cx);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(if dur_in_min { "min" } else { "sec" }),
                                    ),
                            ),
                    ),
            )
            // Optional Ramp-up parameters
            .when(is_ramp, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Initial virtual users"),
                                )
                                .child(Input::new(&self.runner_inputs.initial_vus)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Ramp-up duration (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.ramp_up_secs)),
                        ),
                )
            })
            // Optional Spike parameters
            .when(is_spike, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Base VUs"),
                                )
                                .child(Input::new(&self.runner_inputs.base_vus)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Spike start (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.spike_start_secs)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Spike duration (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.spike_duration_secs)),
                        ),
                )
            })
            // Optional Peak parameters
            .when(is_peak, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Ramp up (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.ramp_up_secs)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Hold (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.hold_secs)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .child("Ramp down (sec)"),
                                )
                                .child(Input::new(&self.runner_inputs.ramp_down_secs)),
                        ),
                )
            })
            // Load Profile Preview Chart
            .child(
                div()
                    .p_3p5()
                    .rounded(px(8.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .child(format!("{vus} VUs")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(t.text_muted)
                                    .child(format!("Profile: {}", profile.label())),
                            ),
                    )
                    .child(
                        div()
                            .h(px(110.0))
                            .w_full()
                            .pt_2()
                            .px_1()
                            .border_b_1()
                            .border_l_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_end()
                            .gap(px(2.0))
                            .children(preview_pts.into_iter().map(|(_, vu)| {
                                let ratio = (vu as f32 / vus as f32).clamp(0.05, 1.0);
                                let bar_h = (ratio * 96.0).max(4.0);
                                div()
                                    .flex_1()
                                    .h(px(bar_h))
                                    .bg(ObsidianTheme::tint(t.accent_cyan, 0.22))
                                    .border_t_2()
                                    .border_color(t.accent_cyan)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child("0s")
                            .child(duration_label),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.text_secondary)
                            .child(summary_text),
                    ),
            )
            // Run scripts toggle (default OFF for max throughput)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2p5()
                    .rounded(px(7.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text_primary)
                                    .child("Run scripts during load test"),
                            )
                            .child(div().text_size(px(11.0)).text_color(t.text_muted).child(
                                "Off by default for maximum throughput (skips QuickJS per request)",
                            )),
                    )
                    .child(
                        Switch::new("runner-perf-scripts")
                            .checked(run_scripts)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(rt) =
                                    this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                {
                                    rt.performance_cfg.run_scripts = *checked;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            // Collapsible Pass test if (SLA Thresholds) section
            .child({
                let e_metric = cx.entity();
                let e_op = cx.entity();
                div()
                    .rounded(px(8.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("runner-sla-toggle")
                            .px_3()
                            .py_2p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(rt) =
                                    this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                                {
                                    rt.thresholds_expanded = !rt.thresholds_expanded;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Pass test if (SLA Thresholds)"),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(t.bg_surface)
                                            .text_size(px(10.5))
                                            .text_color(t.accent_cyan)
                                            .child(format!("{threshold_count} rules")),
                                    ),
                            )
                            .child(if thresholds_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            }),
                    )
                    .when(thresholds_expanded, |this| {
                        this.child(
                            div()
                                .px_3()
                                .pb_3()
                                .pt_1()
                                .border_t_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_col()
                                .gap_2()
                                .children(tab.performance_cfg.thresholds.iter().enumerate().map(
                                    |(idx, rule)| {
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(6.0))
                                            .bg(t.bg_surface)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .text_color(t.text_primary)
                                                    .child(format!(
                                                        "{} {} {} {}",
                                                        rule.metric.label(),
                                                        rule.op.symbol(),
                                                        rule.value,
                                                        rule.metric.unit(),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "runner-sla-rm-{idx}"
                                                    )))
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .text_size(px(10.5))
                                                    .text_color(t.status_danger)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(rt) = this
                                                            .runner_tabs
                                                            .iter_mut()
                                                            .find(|r| r.id == runner_id)
                                                            && idx
                                                                < rt.performance_cfg
                                                                    .thresholds
                                                                    .len()
                                                        {
                                                            rt.performance_cfg
                                                                .thresholds
                                                                .remove(idx);
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child("Remove"),
                                            )
                                    },
                                ))
                                // Add rule row
                                .child(
                                    div()
                                        .pt_1()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Button::new("runner-sla-metric-btn")
                                                .outline()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_size(px(11.5))
                                                        .child(draft_metric.label())
                                                        .child(IconName::ChevronDown),
                                                )
                                                .dropdown_menu_with_anchor(
                                                    Anchor::TopLeft,
                                                    move |mut menu, _, _| {
                                                        for m in ThresholdMetric::ALL {
                                                            let em = e_metric.clone();
                                                            menu = menu.item(
                                                                PopupMenuItem::new(m.label())
                                                                    .checked(m == draft_metric)
                                                                    .on_click(move |_, _, cx| {
                                                                        em.update(cx, |this, cx| {
                                                                            if let Some(rt) = this
                                                                                .runner_tabs
                                                                                .iter_mut()
                                                                                .find(|r| {
                                                                                    r.id == runner_id
                                                                                })
                                                                            {
                                                                                rt.draft_threshold_metric = m;
                                                                                cx.notify();
                                                                            }
                                                                        });
                                                                    }),
                                                            );
                                                        }
                                                        menu
                                                    },
                                                ),
                                        )
                                        .child(
                                            Button::new("runner-sla-op-btn")
                                                .outline()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_size(px(11.5))
                                                        .child(draft_op.symbol())
                                                        .child(IconName::ChevronDown),
                                                )
                                                .dropdown_menu_with_anchor(
                                                    Anchor::TopLeft,
                                                    move |mut menu, _, _| {
                                                        for op in ThresholdOp::ALL {
                                                            let eo = e_op.clone();
                                                            menu = menu.item(
                                                                PopupMenuItem::new(op.symbol())
                                                                    .checked(op == draft_op)
                                                                    .on_click(move |_, _, cx| {
                                                                        eo.update(cx, |this, cx| {
                                                                            if let Some(rt) = this
                                                                                .runner_tabs
                                                                                .iter_mut()
                                                                                .find(|r| {
                                                                                    r.id == runner_id
                                                                                })
                                                                            {
                                                                                rt.draft_threshold_op = op;
                                                                                cx.notify();
                                                                            }
                                                                        });
                                                                    }),
                                                            );
                                                        }
                                                        menu
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .child(Input::new(
                                                    &self.runner_inputs.threshold_value,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("runner-sla-add")
                                                .h(px(30.0))
                                                .px_3()
                                                .rounded(px(6.0))
                                                .bg(ObsidianTheme::tint(t.accent_cyan, 0.14))
                                                .border_1()
                                                .border_color(t.border_focus)
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.accent_cyan)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(rt) = this
                                                        .runner_tabs
                                                        .iter_mut()
                                                        .find(|r| r.id == runner_id)
                                                    {
                                                        rt.performance_cfg.thresholds.push(
                                                            PerformanceThreshold {
                                                                metric: rt.draft_threshold_metric,
                                                                op: rt.draft_threshold_op,
                                                                value: rt.draft_threshold_value,
                                                            },
                                                        );
                                                        cx.notify();
                                                    }
                                                }))
                                                .child("+ Add"),
                                        ),
                                ),
                        )
                    })
            })
    }

    fn render_runner_results(&self, tab: &RunnerTab, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let Some(snap) = tab.snapshot.as_ref() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .child("No results yet. Click Run to start.")
                .into_any_element();
        };

        if let Some(func) = snap.functional.as_ref() {
            self.render_functional_results(tab, snap, func, cx)
                .into_any_element()
        } else if let Some(perf) = snap.performance.as_ref() {
            self.render_performance_results(tab, snap, perf, cx)
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(t.text_secondary)
                .child(if snap.is_running {
                    "Starting runner..."
                } else {
                    "Run completed with no samples."
                })
                .into_any_element()
        }
    }

    fn render_functional_results(
        &self,
        tab: &RunnerTab,
        snap: &RunnerProgressSnapshot,
        report: &FunctionalReport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;
        let filter = tab.functional_filter;

        let filtered_items: Vec<_> = report
            .items
            .iter()
            .filter(|item| match filter {
                FunctionalResultFilter::All => true,
                FunctionalResultFilter::Passed => item.passed,
                FunctionalResultFilter::Failed => !item.passed,
            })
            .collect();

        div()
            .size_full()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            // KPI Row
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(self.render_kpi_card(
                        "Status",
                        if snap.is_running {
                            "Running...".to_owned()
                        } else if snap.cancelled {
                            "Stopped".to_owned()
                        } else if report.failed_requests == 0 {
                            "All Passed".to_owned()
                        } else {
                            format!("{} Failed", report.failed_requests)
                        },
                        if snap.is_running {
                            t.status_warning
                        } else if report.failed_requests == 0 {
                            t.status_success
                        } else {
                            t.status_danger
                        },
                    ))
                    .child(self.render_kpi_card(
                        "Iterations",
                        format!(
                            "{}/{}",
                            report.completed_iterations, report.total_iterations
                        ),
                        t.text_primary,
                    ))
                    .child(self.render_kpi_card(
                        "Requests",
                        format!(
                            "{} passed / {}",
                            report.passed_requests, report.total_requests
                        ),
                        t.accent_cyan,
                    ))
                    .child(self.render_kpi_card(
                        "Assertions",
                        format!("{} passed / {}", report.passed_tests, report.total_tests),
                        if report.failed_tests == 0 {
                            t.status_success
                        } else {
                            t.status_danger
                        },
                    ))
                    .child(self.render_kpi_card(
                        "Duration",
                        format_duration_ms(report.duration_ms),
                        t.text_primary,
                    )),
            )
            // Filter bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.render_filter_pill(
                        "All",
                        report.items.len(),
                        filter == FunctionalResultFilter::All,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(rt) =
                                this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                            {
                                rt.functional_filter = FunctionalResultFilter::All;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(self.render_filter_pill(
                        "Passed",
                        report.passed_requests as usize,
                        filter == FunctionalResultFilter::Passed,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(rt) =
                                this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                            {
                                rt.functional_filter = FunctionalResultFilter::Passed;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(self.render_filter_pill(
                        "Failed",
                        report.failed_requests as usize,
                        filter == FunctionalResultFilter::Failed,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(rt) =
                                this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                            {
                                rt.functional_filter = FunctionalResultFilter::Failed;
                                cx.notify();
                            }
                        }),
                    )),
            )
            // Scrollable results list
            .child(
                div()
                    .id("runner-func-results-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(filtered_items.into_iter().enumerate().map(|(idx, item)| {
                        let method_color = t.method_color(item.method);
                        let status_badge = match item.status {
                            Some(code) => format!("{code} {}", item.status_text),
                            None => "ERROR".to_owned(),
                        };
                        let status_color = match item.status {
                            Some(code) => t.status_color(code),
                            None => t.status_danger,
                        };

                        div()
                            .id(SharedString::from(format!("func-res-{idx}")))
                            .p_3()
                            .rounded(px(8.0))
                            .bg(t.bg_surface)
                            .border_1()
                            .border_color(if item.passed {
                                t.border_hairline
                            } else {
                                ObsidianTheme::tint(t.status_danger, 0.35)
                            })
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .px_1p5()
                                                    .py(px(2.0))
                                                    .rounded(px(4.0))
                                                    .bg(if item.passed {
                                                        ObsidianTheme::tint(t.status_success, 0.16)
                                                    } else {
                                                        ObsidianTheme::tint(t.status_danger, 0.16)
                                                    })
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if item.passed {
                                                        t.status_success
                                                    } else {
                                                        t.status_danger
                                                    })
                                                    .child(if item.passed {
                                                        "PASS"
                                                    } else {
                                                        "FAIL"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(if item.role == RequestRole::Main {
                                                        format!("#{}", item.iteration)
                                                    } else {
                                                        item.role.label().to_owned()
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(method_color)
                                                    .child(item.method.as_str()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_primary)
                                                    .child(item.name.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(status_color)
                                                    .child(status_badge),
                                            )
                                            .child(
                                                div()
                                                    .text_color(t.text_secondary)
                                                    .child(format!("{} ms", item.duration_ms)),
                                            )
                                            .child(
                                                div()
                                                    .text_color(t.text_muted)
                                                    .child(format_bytes(item.size_bytes)),
                                            ),
                                    ),
                            )
                            .when_some(item.error.clone(), |this, err| {
                                this.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.status_danger)
                                        .child(err),
                                )
                            })
                            .when(!item.tests.is_empty(), |this| {
                                this.child(div().pt_1().flex().flex_col().gap(px(3.0)).children(
                                    item.tests.iter().map(|tc| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if tc.passed {
                                                        t.status_success
                                                    } else {
                                                        t.status_danger
                                                    })
                                                    .child(if tc.passed {
                                                        "[PASS]"
                                                    } else {
                                                        "[FAIL]"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_color(t.text_secondary)
                                                    .child(tc.name.clone()),
                                            )
                                            .when_some(tc.error.clone(), |row, err| {
                                                row.child(
                                                    div()
                                                        .text_color(t.status_danger)
                                                        .child(format!("— {err}")),
                                                )
                                            })
                                    }),
                                ))
                            })
                    })),
            )
    }

    fn render_performance_results(
        &self,
        tab: &RunnerTab,
        snap: &RunnerProgressSnapshot,
        report: &PerformanceReport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let runner_id = tab.id;
        let sub_tab = tab.perf_result_tab;

        let breakdown_rows: Vec<TableRow> = report
            .per_request
            .iter()
            .map(|req| {
                let method_color = t.method_color(req.method);
                let err_color = if req.errors > 0 {
                    t.status_danger
                } else {
                    t.status_success
                };
                TableRow::new(vec![
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(method_color)
                                .child(req.method.as_str()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(t.text_primary)
                                .child(truncate_chars(&req.name, 36)),
                        )
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.text_primary)
                        .child(req.total.to_string())
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.accent_cyan)
                        .child(format!("{:.1}", req.rps))
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.text_secondary)
                        .child(format!("{} ms", req.avg_ms))
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.text_secondary)
                        .child(format!("{} ms", req.p90_ms))
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.status_warning)
                        .child(format!("{} ms", req.p95_ms))
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(t.text_secondary)
                        .child(format!("{} ms", req.p99_ms))
                        .into_any_element(),
                    div()
                        .text_size(px(12.0))
                        .text_color(err_color)
                        .child(format!("{} ({:.1}%)", req.errors, req.error_rate_pct))
                        .into_any_element(),
                ])
            })
            .collect();

        let max_rps = report
            .time_series
            .iter()
            .map(|b| b.requests)
            .max()
            .unwrap_or(1)
            .max(1);
        let max_latency = report
            .time_series
            .iter()
            .map(|b| b.p95_ms.max(b.avg_ms))
            .max()
            .unwrap_or(1)
            .max(1);

        div()
            .id("runner-perf-results-scroll")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            // KPI Row (API load metrics only — NO RAM/CPU telemetry)
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(self.render_kpi_card(
                        if snap.is_running {
                            "Active VUs"
                        } else {
                            "Peak VUs"
                        },
                        if snap.is_running {
                            format!(
                                "{} VUs · {}",
                                snap.active_vus,
                                format_duration_ms(snap.elapsed_ms)
                            )
                        } else {
                            format!(
                                "{} VUs · {}",
                                report.peak_vus,
                                format_duration_ms(report.duration_ms)
                            )
                        },
                        t.accent_cyan,
                    ))
                    .child(self.render_kpi_card(
                        "Total Requests",
                        report.total_requests.to_string(),
                        t.text_primary,
                    ))
                    .child(self.render_kpi_card(
                        "Throughput",
                        format!("{:.1} req/s", report.throughput_rps),
                        t.status_success,
                    ))
                    .child(self.render_kpi_card(
                        "Avg / p95 / p99",
                        format!(
                            "{} / {} / {} ms",
                            report.avg_ms, report.p95_ms, report.p99_ms
                        ),
                        t.status_warning,
                    ))
                    .child(self.render_kpi_card(
                        "Error Rate",
                        format!("{:.2}% ({})", report.error_rate_pct, report.error_count),
                        if report.error_count == 0 {
                            t.status_success
                        } else {
                            t.status_danger
                        },
                    )),
            )
            // Sub-tabs: Summary & Charts | Errors
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.render_filter_pill(
                        "Summary & Charts",
                        report.per_request.len(),
                        sub_tab == PerfResultTab::Summary,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(rt) =
                                this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                            {
                                rt.perf_result_tab = PerfResultTab::Summary;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(self.render_filter_pill(
                        "Errors",
                        report.errors.len(),
                        sub_tab == PerfResultTab::Errors,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(rt) =
                                this.runner_tabs.iter_mut().find(|r| r.id == runner_id)
                            {
                                rt.perf_result_tab = PerfResultTab::Errors;
                                cx.notify();
                            }
                        }),
                    ))
                    .when(!report.threshold_results.is_empty(), |this| {
                        let all_passed = report.threshold_results.iter().all(|r| r.passed);
                        this.child(
                            div()
                                .ml_auto()
                                .px_2p5()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(if all_passed {
                                    ObsidianTheme::tint(t.status_success, 0.16)
                                } else {
                                    ObsidianTheme::tint(t.status_danger, 0.16)
                                })
                                .border_1()
                                .border_color(if all_passed {
                                    t.status_success
                                } else {
                                    t.status_danger
                                })
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if all_passed {
                                    t.status_success
                                } else {
                                    t.status_danger
                                })
                                .child(if all_passed { "SLA PASS" } else { "SLA FAIL" }),
                        )
                    }),
            )
            // SLA Threshold Evaluation Card (when rules configured)
            .when(!report.threshold_results.is_empty(), |this| {
                this.child(
                    div()
                        .p_3()
                        .rounded(px(9.0))
                        .bg(t.bg_surface)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(report.threshold_results.iter().map(|ev| {
                            let color = if ev.passed {
                                t.status_success
                            } else {
                                t.status_danger
                            };
                            div()
                                .px_2p5()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(ObsidianTheme::tint(color, 0.45))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color)
                                        .child(if ev.passed { "[PASS]" } else { "[FAIL]" }),
                                )
                                .child(div().text_color(t.text_primary).child(format!(
                                    "{} {} {} {} (actual: {:.2})",
                                    ev.threshold.metric.label(),
                                    ev.threshold.op.symbol(),
                                    ev.threshold.value,
                                    ev.threshold.metric.unit(),
                                    ev.actual_value
                                )))
                        })),
                )
            })
            .child(match sub_tab {
                PerfResultTab::Summary => div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Side-by-side live charts
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            // Chart 1: Throughput (req/s)
                            .child(
                                div()
                                    .flex_1()
                                    .p_4()
                                    .rounded(px(10.0))
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child("Throughput (req/s)"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(t.accent_cyan)
                                                    .child(format!("Peak: {max_rps} req/s")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(120.0))
                                            .w_full()
                                            .pt_2()
                                            .border_b_1()
                                            .border_l_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_end()
                                            .gap(px(2.0))
                                            .children(report.time_series.iter().map(|b| {
                                                let ratio = (b.requests as f32 / max_rps as f32)
                                                    .clamp(0.03, 1.0);
                                                let h = (ratio * 106.0).max(3.0);
                                                let color = if b.errors > 0 {
                                                    t.status_warning
                                                } else {
                                                    t.accent_cyan
                                                };
                                                div()
                                                    .flex_1()
                                                    .h(px(h))
                                                    .bg(ObsidianTheme::tint(color, 0.35))
                                                    .border_t_2()
                                                    .border_color(color)
                                            })),
                                    ),
                            )
                            // Chart 2: Response Time (p95 ms)
                            .child(
                                div()
                                    .flex_1()
                                    .p_4()
                                    .rounded(px(10.0))
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child("Response Time (p95 ms)"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(t.status_warning)
                                                    .child(format!("Max: {max_latency} ms")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(120.0))
                                            .w_full()
                                            .pt_2()
                                            .border_b_1()
                                            .border_l_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_end()
                                            .gap(px(2.0))
                                            .children(report.time_series.iter().map(|b| {
                                                let val = b.p95_ms.max(b.avg_ms);
                                                let ratio = (val as f32 / max_latency as f32)
                                                    .clamp(0.03, 1.0);
                                                let h = (ratio * 106.0).max(3.0);
                                                div()
                                                    .flex_1()
                                                    .h(px(h))
                                                    .bg(ObsidianTheme::tint(t.accent_indigo, 0.35))
                                                    .border_t_2()
                                                    .border_color(t.accent_indigo)
                                            })),
                                    ),
                            ),
                    )
                    // Per-Request Breakdown DataTable
                    .child(
                        div()
                            .rounded(px(10.0))
                            .bg(t.bg_surface)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .px_4()
                                    .py_2p5()
                                    .border_b_1()
                                    .border_color(t.border_hairline)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child("Per-Request Breakdown"),
                            )
                            .child(
                                div().h(px(260.0)).child(
                                    self.render_data_table(
                                        DataTableConfig::new(
                                            TableId::RunnerBreakdown,
                                            "runner-breakdown-scroll",
                                            breakdown_rows,
                                        )
                                        .header_elevated(true)
                                        .row_padding_y(4.0)
                                        .empty_state(
                                            div()
                                                .p_4()
                                                .text_size(px(12.0))
                                                .text_color(t.text_muted)
                                                .child("No request samples yet.")
                                                .into_any_element(),
                                        ),
                                        cx,
                                    ),
                                ),
                            ),
                    )
                    .into_any_element(),
                PerfResultTab::Errors => div()
                    .p_4()
                    .rounded(px(10.0))
                    .bg(t.bg_surface)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(report.errors.is_empty(), |this| {
                        this.child(
                            div()
                                .py_4()
                                .text_size(px(12.5))
                                .text_color(t.status_success)
                                .child("No errors observed during this run."),
                        )
                    })
                    .children(report.errors.iter().map(|err| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(ObsidianTheme::tint(t.status_danger, 0.3))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.status_danger)
                                            .child(err.key.clone()),
                                    )
                                    .child(
                                        div().text_size(px(11.0)).text_color(t.text_muted).child(
                                            format!("Sample request: {}", err.sample_request),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(ObsidianTheme::tint(t.status_danger, 0.18))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.status_danger)
                                    .child(format!("× {}", err.count)),
                            )
                    }))
                    .into_any_element(),
            })
    }

    fn render_kpi_card(
        &self,
        label: &str,
        value: String,
        value_color: gpui_kit::Hsla,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex_1()
            .px_3p5()
            .py_3()
            .rounded(px(9.0))
            .bg(t.bg_surface)
            .border_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(value_color)
                    .child(value),
            )
    }

    fn render_filter_pill(
        &self,
        label: &'static str,
        count: usize,
        active: bool,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(SharedString::from(format!("runner-pill-{label}")))
            .px_3()
            .py_1p5()
            .rounded(px(7.0))
            .bg(if active {
                ObsidianTheme::tint(t.accent_cyan, 0.14)
            } else {
                t.bg_surface
            })
            .border_1()
            .border_color(if active {
                t.border_focus
            } else {
                t.border_hairline
            })
            .cursor_pointer()
            .text_size(px(12.0))
            .text_color(if active {
                t.accent_cyan
            } else {
                t.text_secondary
            })
            .hover(|s| s.bg(t.bg_hover))
            .on_click(on_click)
            .child(format!("{label} ({count})"))
    }
}

fn find_folder_ref(items: &[CollectionItem], folder_id: Uuid) -> Option<&CollectionFolder> {
    for item in items {
        if let CollectionItem::Folder(folder) = item {
            if folder.id == folder_id {
                return Some(folder);
            }
            if let Some(found) = find_folder_ref(&folder.items, folder_id) {
                return Some(found);
            }
        }
    }
    None
}

fn format_duration_short(secs: u64) -> String {
    if secs >= 60 && secs.is_multiple_of(60) {
        let m = secs / 60;
        if m == 1 {
            "1 minute".to_owned()
        } else {
            format!("{m} minutes")
        }
    } else if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}
