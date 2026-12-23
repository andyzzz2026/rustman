//! Full-width Center Environment Editor rendered in the main workspace tab area.

use core_model::EnvVariable;
use gpui_kit::{
    Anchor, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    assets::IconName,
    component::{
        Sizable, Size,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use uuid::Uuid;

use crate::shell::RustmanShell;
use crate::state::ActiveWorkspaceView;
use crate::theme::ObsidianTheme;

/// Display type for an environment variable row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvVarType {
    String,
    Secret,
    Number,
    Boolean,
}

impl EnvVarType {
    pub const ALL: [Self; 4] = [Self::String, Self::Secret, Self::Number, Self::Boolean];

    pub const fn label(self) -> &'static str {
        match self {
            Self::String => "String",
            Self::Secret => "Secret",
            Self::Number => "Number",
            Self::Boolean => "Boolean",
        }
    }
}

/// Infers the display type for an [`EnvVariable`].
pub fn infer_env_var_type(var: &EnvVariable) -> EnvVarType {
    if var.is_secret {
        return EnvVarType::Secret;
    }
    let trimmed = var.value.trim();
    if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false") {
        EnvVarType::Boolean
    } else if !trimmed.is_empty() && trimmed.parse::<f64>().is_ok() {
        EnvVarType::Number
    } else {
        EnvVarType::String
    }
}

/// Input entities backing one row in the Environment Variables table.
pub struct EnvRowInputs {
    pub id: Uuid,
    pub key: Entity<InputState>,
    pub value: Entity<InputState>,
    pub description: Entity<InputState>,
    pub revealed: bool,
    _subs: Vec<Subscription>,
}

/// State owned by `RustmanShell` for the Center Environment Editor.
pub struct EnvManagerState {
    pub editing_env_id: Option<Uuid>,
    pub name_input: Entity<InputState>,
    pub filter_input: Entity<InputState>,
    pub rows: Vec<EnvRowInputs>,
    pub syncing: bool,
    _subs: Vec<Subscription>,
}

impl EnvManagerState {
    pub fn new(window: &mut Window, cx: &mut Context<RustmanShell>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Environment name"));
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter variables by key, value, or description...")
        });

        let name_sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if this.env_manager.syncing {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_inline_env_rename(cx);
            }
        });

        let filter_sub = cx.subscribe(&filter_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        Self {
            editing_env_id: None,
            name_input,
            filter_input,
            rows: Vec::new(),
            syncing: false,
            _subs: vec![name_sub, filter_sub],
        }
    }
}

impl RustmanShell {
    /// Returns the environment ID currently open in the center workspace, if any.
    pub(crate) fn editing_env_id(&self) -> Option<Uuid> {
        match self.active_view {
            ActiveWorkspaceView::Environment(id) => Some(id),
            ActiveWorkspaceView::Request(_) => None,
        }
    }

    /// Rebuilds the Environment Editor inputs to match the currently open environment tab.
    pub(crate) fn sync_env_manager_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_id = self.editing_env_id();
        self.env_manager.editing_env_id = target_id;

        let Some(env) = target_id
            .and_then(|id| self.environments.iter().find(|e| e.id == id))
            .cloned()
        else {
            self.env_manager.rows.clear();
            return;
        };

        self.env_manager.syncing = true;
        let env_name = env.name.clone();
        self.env_manager.name_input.update(cx, |state, cx| {
            state.set_value(env_name, window, cx);
        });

        let mut next_rows = Vec::with_capacity(env.variables.len());
        for var in &env.variables {
            let var_id = var.id;
            let key_val = var.key.clone();
            let val = var.value.clone();
            let desc_val = var.description.clone();
            let is_secret = var.is_secret;

            let key_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("VARIABLE_NAME")
                    .default_value(key_val)
            });
            let value_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("value")
                    .default_value(val)
                    .masked(is_secret)
            });
            let desc_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Description (optional)")
                    .default_value(desc_val)
            });

            let key_sub = cx.subscribe(&key_input, move |this, input, event: &InputEvent, cx| {
                if this.env_manager.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                this.update_env_var_key(var_id, text, cx);
            });
            let val_sub = cx.subscribe(&value_input, move |this, input, event: &InputEvent, cx| {
                if this.env_manager.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                this.update_env_var_value(var_id, text, cx);
            });
            let desc_sub = cx.subscribe(&desc_input, move |this, input, event: &InputEvent, cx| {
                if this.env_manager.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                this.update_env_var_description(var_id, text, cx);
            });

            next_rows.push(EnvRowInputs {
                id: var_id,
                key: key_input,
                value: value_input,
                description: desc_input,
                revealed: false,
                _subs: vec![key_sub, val_sub, desc_sub],
            });
        }
        self.env_manager.rows = next_rows;
        self.env_manager.syncing = false;
    }

    pub(crate) fn persist_env(&mut self, env_id: Uuid) {
        if let Some(env) = self.environments.iter().find(|e| e.id == env_id).cloned()
            && let Err(err) = self.workspace.save_environment(&env)
        {
            self.status_notice = Some(format!("Failed to save env: {err}"));
        }
    }

    pub(crate) fn commit_inline_env_rename(&mut self, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        let new_name = self
            .env_manager
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let Some(current_name) = self
            .environments
            .iter()
            .find(|e| e.id == env_id)
            .map(|e| e.name.clone())
        else {
            return;
        };
        if new_name.is_empty() {
            self.pending_env_sync = true;
            cx.notify();
            return;
        }
        if new_name == current_name {
            return;
        }
        self.rename_environment_by_id(env_id, new_name, cx);
    }

    pub(crate) fn rename_environment_by_id(
        &mut self,
        env_id: Uuid,
        new_name: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = new_name.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if self
            .environments
            .iter()
            .any(|e| e.id != env_id && e.name.eq_ignore_ascii_case(&trimmed))
        {
            self.status_notice = Some(format!("Environment '{trimmed}' already exists"));
            self.pending_env_sync = true;
            cx.notify();
            return;
        }
        let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) else {
            return;
        };
        let old_name = env.name.clone();
        if old_name == trimmed {
            return;
        }
        env.name = trimmed.clone();
        let updated = env.clone();
        match self.workspace.rename_environment(&old_name, &updated) {
            Ok(_) => {
                self.environments.sort_by_key(|e| e.name.to_lowercase());
                self.status_notice = Some(format!("Renamed environment to '{trimmed}'"));
                self.pending_env_sync = true;
            }
            Err(err) => {
                if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
                    env.name = old_name;
                }
                self.status_notice = Some(format!("Rename failed: {err}"));
                self.pending_env_sync = true;
            }
        }
        cx.notify();
    }

    fn update_env_var_key(&mut self, var_id: Uuid, key: String, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.key = key;
            self.persist_env(env_id);
            cx.notify();
        }
    }

    fn update_env_var_value(&mut self, var_id: Uuid, value: String, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.value = value;
            self.persist_env(env_id);
            cx.notify();
        }
    }

    fn update_env_var_description(
        &mut self,
        var_id: Uuid,
        description: String,
        cx: &mut Context<Self>,
    ) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.description = description;
            self.persist_env(env_id);
            cx.notify();
        }
    }

    fn toggle_env_var_enabled(&mut self, var_id: Uuid, enabled: bool, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.enabled = enabled;
            self.persist_env(env_id);
            cx.notify();
        }
    }

    fn add_env_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
            env.variables.push(EnvVariable::new("", ""));
            self.persist_env(env_id);
            self.sync_env_manager_inputs(window, cx);
            cx.notify();
        }
    }

    fn delete_env_variable(&mut self, var_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
            env.variables.retain(|v| v.id != var_id);
            self.persist_env(env_id);
            self.sync_env_manager_inputs(window, cx);
            cx.notify();
        }
    }

    fn set_env_var_type(
        &mut self,
        var_id: Uuid,
        var_type: EnvVarType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(env_id) = self.env_manager.editing_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            let make_secret = var_type == EnvVarType::Secret;
            var.is_secret = make_secret;
            if let Some(row) = self.env_manager.rows.iter_mut().find(|r| r.id == var_id) {
                row.revealed = false;
                row.value.update(cx, |state, cx| {
                    state.set_masked(make_secret, window, cx);
                });
            }
            self.persist_env(env_id);
            cx.notify();
        }
    }

    fn toggle_env_secret_visibility(
        &mut self,
        var_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_secret = self
            .env_manager
            .editing_env_id
            .and_then(|eid| self.environments.iter().find(|e| e.id == eid))
            .and_then(|e| e.variables.iter().find(|v| v.id == var_id))
            .is_some_and(|v| v.is_secret);
        if let Some(row) = self.env_manager.rows.iter_mut().find(|r| r.id == var_id) {
            row.revealed = !row.revealed;
            let masked = is_secret && !row.revealed;
            row.value.update(cx, |state, cx| {
                state.set_masked(masked, window, cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn render_center_env_editor(
        &self,
        env_id: Uuid,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let Some(env) = self.environments.iter().find(|e| e.id == env_id) else {
            return div()
                .size_full()
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(t.text_muted)
                .child("Environment not found.")
                .into_any_element();
        };

        let is_active = self.active_env_id == Some(env_id);
        let vars = env.variables.clone();
        let total_count = vars.len();
        let enabled_count = vars
            .iter()
            .filter(|v| v.enabled && !v.key.trim().is_empty())
            .count();
        let filter_query = self
            .env_manager
            .filter_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let weak = cx.entity().downgrade();

        let filtered_pairs: Vec<(&EnvVariable, &EnvRowInputs)> = vars
            .iter()
            .zip(self.env_manager.rows.iter())
            .filter(|(var, _)| {
                if filter_query.is_empty() {
                    return true;
                }
                var.key.to_ascii_lowercase().contains(&filter_query)
                    || (!var.is_secret && var.value.to_ascii_lowercase().contains(&filter_query))
                    || var.description.to_ascii_lowercase().contains(&filter_query)
            })
            .collect();

        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(t.bg_surface)
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Top header: inline editable name + Active toggle + Duplicate / Delete / + Add Variable
                    .child(
                        div()
                            .h(px(54.0))
                            .px_4()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            // Left: optional sidebar reopen + Layers badge + inline editable Environment Name
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .when(!self.sidebar_open, |this| {
                                        this.child(
                                            div()
                                                .id("env-sidebar-reopen-btn")
                                                .size(px(28.0))
                                                .rounded(px(6.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .text_color(t.text_secondary)
                                                .hover(|s| {
                                                    s.bg(t.bg_hover).text_color(t.text_primary)
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.sidebar_open = true;
                                                    cx.notify();
                                                }))
                                                .child(IconName::PanelLeftOpen),
                                        )
                                    })
                                    .child(
                                        div()
                                            .size(px(28.0))
                                            .flex_shrink_0()
                                            .rounded(px(7.0))
                                            .bg(ObsidianTheme::tint(
                                                if is_active {
                                                    t.status_success
                                                } else {
                                                    t.accent_cyan
                                                },
                                                0.14,
                                            ))
                                            .border_1()
                                            .border_color(if is_active {
                                                ObsidianTheme::tint(t.status_success, 0.45)
                                            } else {
                                                ObsidianTheme::tint(t.accent_cyan, 0.35)
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if is_active {
                                                t.status_success
                                            } else {
                                                t.accent_cyan
                                            })
                                            .child(IconName::Layers),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .max_w(px(360.0))
                                            .min_w(px(140.0))
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(6.0))
                                            .bg(t.bg_canvas)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(
                                                Input::new(&self.env_manager.name_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    ),
                            )
                            // Right: Set Active / Active badge + Duplicate + Delete + Add Variable
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(if is_active {
                                        div()
                                            .id("env-active-pill")
                                            .h(px(30.0))
                                            .px_2p5()
                                            .rounded(px(6.0))
                                            .bg(ObsidianTheme::tint(t.status_success, 0.14))
                                            .border_1()
                                            .border_color(ObsidianTheme::tint(
                                                t.status_success,
                                                0.45,
                                            ))
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.status_success)
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(t.status_success),
                                            )
                                            .child("Active Environment")
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id("env-set-active-btn")
                                            .h(px(30.0))
                                            .px_2p5()
                                            .rounded(px(6.0))
                                            .bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(px(11.5))
                                            .text_color(t.text_secondary)
                                            .hover(|s| {
                                                s.bg(t.bg_hover)
                                                    .border_color(t.border_focus)
                                                    .text_color(t.text_primary)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_active_environment(Some(env_id), cx);
                                            }))
                                            .child(IconName::Check)
                                            .child("Set as Active")
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .id("env-duplicate-btn")
                                            .h(px(30.0))
                                            .px_2p5()
                                            .rounded(px(6.0))
                                            .bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .text_color(t.text_secondary)
                                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.duplicate_environment(env_id, window, cx);
                                            }))
                                            .child("Duplicate"),
                                    )
                                    .child(
                                        div()
                                            .id("env-delete-btn")
                                            .size(px(30.0))
                                            .rounded(px(6.0))
                                            .bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(t.text_muted)
                                            .hover(|s| {
                                                s.bg(ObsidianTheme::tint(t.status_danger, 0.16))
                                                    .border_color(t.status_danger)
                                                    .text_color(t.status_danger)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_environment(env_id, window, cx);
                                            }))
                                            .child(IconName::Trash),
                                    )
                                    .child(
                                        div()
                                            .id("env-add-var-btn")
                                            .h(px(30.0))
                                            .px_3()
                                            .rounded(px(6.0))
                                            .bg(t.send_button_gradient())
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(gpui_kit::rgb(0x0B0D12))
                                            .hover(|s| s.opacity(0.92))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_env_variable(window, cx);
                                            }))
                                            .child(IconName::Plus)
                                            .child("Add Variable"),
                                    ),
                            ),
                    )
                    // Filter bar & variable summary
                    .child(
                        div()
                            .h(px(40.0))
                            .px_4()
                            .bg(t.bg_canvas)
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .max_w(px(420.0))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_color(t.text_muted).child(IconName::Search))
                                    .child(
                                        div().flex_1().min_w_0().text_size(px(12.0)).child(
                                            Input::new(&self.env_manager.filter_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .focus_bordered(false),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .text_size(px(11.5))
                                    .text_color(t.text_muted)
                                    .child(format!("{enabled_count} / {total_count} enabled"))
                                    .child("·")
                                    .child("Use {{variable}} in URLs, headers, auth & body"),
                            ),
                    )
                    // Table header
                    .child(
                        div()
                            .h(px(32.0))
                            .px_4()
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_secondary)
                            .child(div().w(px(40.0)).flex_shrink_0())
                            .child(div().flex_1().min_w_0().child("VARIABLE"))
                            .child(div().flex_1().min_w_0().child("VALUE"))
                            .child(div().w(px(88.0)).flex_shrink_0().child("TYPE"))
                            .child(div().flex_1().min_w_0().child("DESCRIPTION"))
                            .child(div().w(px(52.0)).flex_shrink_0()),
                    )
                    // Scrollable variable rows
                    .child(
                        div()
                            .id("env-manager-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .when(filtered_pairs.is_empty(), |this| {
                                this.child(
                                    div()
                                        .p_8()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap_2()
                                        .text_size(px(12.5))
                                        .text_color(t.text_muted)
                                        .child(if total_count == 0 {
                                            "No variables yet. Click + Add Variable to define your first environment variable."
                                        } else {
                                            "No variables match your filter."
                                        }),
                                )
                            })
                            .children(filtered_pairs.into_iter().map(|(var, row)| {
                                let var_id = var.id;
                                let enabled = var.enabled;
                                let is_secret = var.is_secret;
                                let var_type = infer_env_var_type(var);
                                let weak_type = weak.clone();
                                let weak_sw = weak.clone();

                                div()
                                    .px_4()
                                    .py_1p5()
                                    .border_b_1()
                                    .border_color(ObsidianTheme::tint(t.border_hairline, 0.7))
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .when(!enabled, |s| s.opacity(0.55))
                                    .hover(|s| s.bg(ObsidianTheme::tint(t.bg_hover, 0.4)))
                                    // Enabled switch
                                    .child(
                                        div().w(px(40.0)).flex_shrink_0().child(
                                            Switch::new(SharedString::from(format!(
                                                "env-sw-{var_id}"
                                            )))
                                            .checked(enabled)
                                            .with_size(Size::Small)
                                            .color(t.accent_cyan)
                                            .on_change(move |checked, _, cx| {
                                                let _ = weak_sw.update(cx, |shell, cx| {
                                                    shell.toggle_env_var_enabled(
                                                        var_id, *checked, cx,
                                                    );
                                                });
                                            }),
                                        ),
                                    )
                                    // Key
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(ObsidianTheme::FONT_MONO)
                                            .text_size(px(12.5))
                                            .child(
                                                Input::new(&row.key)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    )
                                    // Value
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(ObsidianTheme::FONT_MONO)
                                            .text_size(px(12.5))
                                            .child(
                                                Input::new(&row.value)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    )
                                    // Type selector
                                    .child(
                                        div().w(px(88.0)).flex_shrink_0().child(
                                            Button::new(SharedString::from(format!(
                                                "env-type-{var_id}"
                                            )))
                                            .ghost()
                                            .compact()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.5))
                                                    .text_color(if is_secret {
                                                        t.status_warning
                                                    } else {
                                                        t.text_secondary
                                                    })
                                                    .child(var_type.label())
                                                    .child(IconName::ChevronDown),
                                            )
                                            .dropdown_menu_with_anchor(
                                                Anchor::TopRight,
                                                move |mut menu, _, _| {
                                                    for candidate in EnvVarType::ALL {
                                                        let weak = weak_type.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new(candidate.label())
                                                                .checked(candidate == var_type)
                                                                .on_click(move |_, window, cx| {
                                                                    let _ = weak.update(
                                                                        cx,
                                                                        |shell, cx| {
                                                                            shell.set_env_var_type(
                                                                                var_id, candidate,
                                                                                window, cx,
                                                                            );
                                                                        },
                                                                    );
                                                                }),
                                                        );
                                                    }
                                                    menu
                                                },
                                            ),
                                        ),
                                    )
                                    // Description
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.0))
                                            .text_color(t.text_secondary)
                                            .child(
                                                Input::new(&row.description)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    )
                                    // Lock toggle + delete
                                    .child(
                                        div()
                                            .w(px(52.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap_1()
                                            .when(is_secret, |this| {
                                                this.child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "env-lock-{var_id}"
                                                        )))
                                                        .size(px(22.0))
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .text_color(if row.revealed {
                                                            t.accent_cyan
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .hover(|s| s.bg(t.bg_hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.toggle_env_secret_visibility(
                                                                    var_id, window, cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(if row.revealed {
                                                            IconName::EyeOff
                                                        } else {
                                                            IconName::Eye
                                                        }),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "env-del-{var_id}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(4.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .text_color(t.text_muted)
                                                    .hover(|s| {
                                                        s.bg(t.bg_hover).text_color(t.status_danger)
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.delete_env_variable(
                                                                var_id, window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(IconName::Trash),
                                            ),
                                    )
                            }),
                    ),
            )
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_env_var_type_detects_all_variants() {
        assert_eq!(
            infer_env_var_type(&EnvVariable::secret("token", "abc")),
            EnvVarType::Secret
        );
        assert_eq!(
            infer_env_var_type(&EnvVariable::new("debug", "false")),
            EnvVarType::Boolean
        );
        assert_eq!(
            infer_env_var_type(&EnvVariable::new("timeout", "5000")),
            EnvVarType::Number
        );
        assert_eq!(
            infer_env_var_type(&EnvVariable::new("base_url", "https://api.example.com")),
            EnvVarType::String
        );
    }
}
