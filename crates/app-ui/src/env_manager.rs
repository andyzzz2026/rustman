//! Environment Variables Manager rendered inside the right drawer.

use core_model::EnvVariable;
use gpui_kit::{
    Anchor, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    assets::IconName,
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder,
    px,
};
use uuid::Uuid;

use crate::shell::RustmanShell;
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
    pub revealed: bool,
    _subs: Vec<Subscription>,
}

/// State owned by `RustmanShell` for the Environment Variables Manager.
#[derive(Default)]
pub struct EnvManagerState {
    pub rows: Vec<EnvRowInputs>,
    pub syncing: bool,
}

impl RustmanShell {
    /// Rebuilds the Env Manager row inputs to match the currently active environment.
    pub(crate) fn sync_env_manager_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = self.active_env().cloned() else {
            self.env_manager.rows.clear();
            return;
        };

        self.env_manager.syncing = true;
        let mut next_rows = Vec::with_capacity(env.variables.len());
        for var in &env.variables {
            let var_id = var.id;
            let key_val = var.key.clone();
            let val = var.value.clone();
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

            next_rows.push(EnvRowInputs {
                id: var_id,
                key: key_input,
                value: value_input,
                revealed: false,
                _subs: vec![key_sub, val_sub],
            });
        }
        self.env_manager.rows = next_rows;
        self.env_manager.syncing = false;
    }

    pub(crate) fn persist_active_env(&mut self) {
        if let Some(env) = self.active_env().cloned()
            && let Err(err) = self.workspace.save_environment(&env)
        {
            self.status_notice = Some(format!("Failed to save env: {err}"));
        }
    }

    fn update_env_var_key(&mut self, var_id: Uuid, key: String, cx: &mut Context<Self>) {
        let Some(env_id) = self.active_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.key = key;
            self.persist_active_env();
            cx.notify();
        }
    }

    fn update_env_var_value(&mut self, var_id: Uuid, value: String, cx: &mut Context<Self>) {
        let Some(env_id) = self.active_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id)
            && let Some(var) = env.variables.iter_mut().find(|v| v.id == var_id)
        {
            var.value = value;
            self.persist_active_env();
            cx.notify();
        }
    }

    fn add_env_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env_id) = self.active_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
            env.variables.push(EnvVariable::new("", ""));
            self.persist_active_env();
            self.sync_env_manager_inputs(window, cx);
            cx.notify();
        }
    }

    fn delete_env_variable(&mut self, var_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env_id) = self.active_env_id else {
            return;
        };
        if let Some(env) = self.environments.iter_mut().find(|e| e.id == env_id) {
            env.variables.retain(|v| v.id != var_id);
            self.persist_active_env();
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
        let Some(env_id) = self.active_env_id else {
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
            self.persist_active_env();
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
            .active_env()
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

    pub(crate) fn render_env_manager_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let Some(env) = self.active_env() else {
            return div()
                .flex_1()
                .p_4()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child("Select or create an environment to manage variables.")
                .into_any_element();
        };

        let env_name = env.name.clone();
        let vars = env.variables.clone();
        let weak = cx.entity().downgrade();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Environment sub-header with + Add Variable
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(div().size(px(6.0)).rounded_full().bg(t.status_success))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child(env_name),
                            ),
                    )
                    .child(
                        div()
                            .id("env-add-var-btn")
                            .flex_shrink_0()
                            .px_2()
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_hairline)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(11.0))
                            .text_color(t.text_primary)
                            .hover(|s| s.bg(t.bg_hover).border_color(t.border_focus))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_env_variable(window, cx);
                            }))
                            .child(IconName::Plus)
                            .child("Add Variable"),
                    ),
            )
            // Table header
            .child(
                div()
                    .h(px(28.0))
                    .px_2p5()
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child(div().w(px(96.0)).flex_shrink_0().child("Key"))
                    .child(div().flex_1().child("Value"))
                    .child(div().w(px(68.0)).flex_shrink_0().child("Type"))
                    .child(div().w(px(40.0)).flex_shrink_0()),
            )
            // Scrollable rows
            .child(
                div()
                    .id("env-manager-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(vars.is_empty(), |this| {
                        this.child(
                            div()
                                .p_4()
                                .text_size(px(12.0))
                                .text_color(t.text_muted)
                                .child("No variables yet. Click + Add Variable."),
                        )
                    })
                    .children(
                        vars.iter()
                            .zip(self.env_manager.rows.iter())
                            .map(|(var, row)| {
                                let var_id = var.id;
                                let is_secret = var.is_secret;
                                let var_type = infer_env_var_type(var);
                                let weak_type = weak.clone();

                                div()
                                    .px_2p5()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(ObsidianTheme::tint(t.border_hairline, 0.7))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .hover(|s| s.bg(ObsidianTheme::tint(t.bg_hover, 0.35)))
                                    // Key
                                    .child(
                                        div()
                                            .w(px(96.0))
                                            .flex_shrink_0()
                                            .font_family(ObsidianTheme::FONT_MONO)
                                            .text_size(px(11.5))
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
                                            .text_size(px(11.5))
                                            .child(
                                                Input::new(&row.value)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    )
                                    // Type selector
                                    .child(
                                        div().w(px(68.0)).flex_shrink_0().child(
                                            Button::new(SharedString::from(format!(
                                                "env-type-{var_id}"
                                            )))
                                            .ghost()
                                            .compact()
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(if is_secret {
                                                        t.status_warning
                                                    } else {
                                                        t.text_secondary
                                                    })
                                                    .child(var_type.label()),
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
                                    // Lock toggle + delete
                                    .child(
                                        div()
                                            .w(px(40.0))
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
                                                        .size(px(18.0))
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
                                                    .size(px(18.0))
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
