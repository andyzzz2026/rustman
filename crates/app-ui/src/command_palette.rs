//! Fuzzy-searchable Command Palette modal (`Ctrl+K`).

use core_model::{CollectionItem, HttpMethod, RequestSpec};
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, assets::IconName,
    component::input::Input, div, prelude::FluentBuilder, px,
};
use uuid::Uuid;

use crate::shell::RustmanShell;
use crate::state::{PromptAction, RequestEditorTab};
use crate::theme::ObsidianTheme;

/// Action executed when the user confirms a Command Palette item.
#[derive(Debug, Clone)]
pub enum PaletteCommand {
    OpenRequest {
        collection_id: Uuid,
        request: Box<RequestSpec>,
    },
    SwitchEnvironment {
        env_id: Uuid,
    },
    NewRequest,
    NewEnvironment,
    ImportPostman,
    ToggleCodeSnippet,
    OpenEnvManager,
    OpenCollectionRunner,
    OpenSettings,
}

/// A single row displayed in the Command Palette results list.
#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub title: String,
    pub subtitle: String,
    pub badge: Option<HttpMethod>,
    pub icon: IconName,
    pub shortcut: Option<&'static str>,
    pub command: PaletteCommand,
    pub score: i32,
}

/// Lightweight case-insensitive fuzzy scorer.
///
/// Returns `Some(score)` if every character of `query` appears in order within `text`,
/// rewarding exact prefix matches and word-boundary hits.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let hay = text.to_ascii_lowercase();
    if hay == q {
        return Some(1000);
    }
    if let Some(pos) = hay.find(&q) {
        let bonus = if pos == 0 { 200 } else { 80 };
        return Some(500 + bonus - (pos as i32));
    }

    let mut score = 0i32;
    let mut prev_match_idx: Option<usize> = None;
    let mut hay_chars = hay.char_indices();

    for qc in q.chars() {
        let mut found = None;
        for (idx, hc) in hay_chars.by_ref() {
            if hc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        score += 10;
        if let Some(prev) = prev_match_idx
            && idx == prev + 1
        {
            score += 15;
        }
        if idx == 0
            || hay
                .as_bytes()
                .get(idx - 1)
                .is_some_and(|b| matches!(*b, b'/' | b'_' | b'-' | b' ' | b':'))
        {
            score += 12;
        }
        prev_match_idx = Some(idx);
    }

    Some(score - (hay.len() as i32 / 8))
}

impl RustmanShell {
    /// Collects and fuzzy-filters all Command Palette items for the current query.
    pub(crate) fn palette_items(&self, query: &str) -> Vec<PaletteItem> {
        let mut items = Vec::new();

        // Saved requests across all collections and nested folders
        for col in &self.collections {
            collect_request_palette_items(col.id, &col.name, &col.items, query, &mut items);
        }

        // Environments
        for env in &self.environments {
            let title = format!("Switch Environment: {}", env.name);
            let subtitle = format!("Environment · {} vars", env.variables.len());
            if let Some(score) =
                fuzzy_score(query, &format!("{} {} env environment", env.name, title))
            {
                items.push(PaletteItem {
                    title,
                    subtitle,
                    badge: None,
                    icon: IconName::Layers,
                    shortcut: Some("Ctrl+E"),
                    command: PaletteCommand::SwitchEnvironment { env_id: env.id },
                    score: score.saturating_sub(5),
                });
            }
        }

        // Built-in actions
        let actions: [(&str, &str, IconName, Option<&'static str>, PaletteCommand); 7] = [
            (
                "New Request",
                "Tab · Open a blank request tab",
                IconName::Plus,
                Some("Ctrl+T"),
                PaletteCommand::NewRequest,
            ),
            (
                "New Environment",
                "Workspace · Create a new environment and open its editor",
                IconName::Layers,
                None,
                PaletteCommand::NewEnvironment,
            ),
            (
                "Import Postman Collection",
                "Workspace · Import v2.1 collection or environment JSON",
                IconName::Upload,
                Some("Ctrl+I"),
                PaletteCommand::ImportPostman,
            ),
            (
                "Toggle Code Snippet",
                "Drawer · Show or hide live code snippet drawer",
                IconName::Code,
                None,
                PaletteCommand::ToggleCodeSnippet,
            ),
            (
                "Open Environment Editor",
                "Tab · Edit environment variables in the center workspace",
                IconName::Layers,
                None,
                PaletteCommand::OpenEnvManager,
            ),
            (
                "Open Collection Runner",
                "Runner · Functional & Performance (Load) test a collection",
                IconName::Play,
                None,
                PaletteCommand::OpenCollectionRunner,
            ),
            (
                "Open Settings",
                "Request · Configure timeout and redirects",
                IconName::Settings,
                None,
                PaletteCommand::OpenSettings,
            ),
        ];

        for (title, subtitle, icon, shortcut, command) in actions {
            if let Some(score) = fuzzy_score(query, &format!("{title} {subtitle}")) {
                items.push(PaletteItem {
                    title: title.to_owned(),
                    subtitle: subtitle.to_owned(),
                    badge: None,
                    icon,
                    shortcut,
                    command,
                    score: score.saturating_sub(10),
                });
            }
        }

        if !query.trim().is_empty() {
            items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        }
        items.truncate(30);
        items
    }

    pub(crate) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette_selected_index = 0;
        self.palette_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        if self.palette_open {
            self.palette_open = false;
            self.palette_selected_index = 0;
            cx.notify();
        }
    }

    pub(crate) fn move_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).value().to_string();
        let len = self.palette_items(&query).len();
        if len == 0 {
            self.palette_selected_index = 0;
            return;
        }
        let next = (self.palette_selected_index as isize + delta).rem_euclid(len as isize) as usize;
        self.palette_selected_index = next;
        cx.notify();
    }

    pub(crate) fn confirm_palette_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.palette_input.read(cx).value().to_string();
        let items = self.palette_items(&query);
        let Some(item) = items.get(self.palette_selected_index).cloned() else {
            return;
        };
        self.execute_palette_command(item.command, window, cx);
    }

    fn execute_palette_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        self.palette_selected_index = 0;
        match command {
            PaletteCommand::OpenRequest {
                collection_id,
                request,
            } => {
                self.open_collection_request(collection_id, &request, window, cx);
            }
            PaletteCommand::SwitchEnvironment { env_id } => {
                self.set_active_environment(Some(env_id), cx);
            }
            PaletteCommand::NewRequest => {
                self.open_new_tab(window, cx);
            }
            PaletteCommand::NewEnvironment => {
                self.open_prompt(PromptAction::NewEnvironment, "", window, cx);
            }
            PaletteCommand::ImportPostman => {
                self.import_postman_json(cx);
            }
            PaletteCommand::ToggleCodeSnippet => {
                self.drawer_open = !self.drawer_open;
            }
            PaletteCommand::OpenEnvManager => {
                if let Some(env_id) = self
                    .active_env_id
                    .or_else(|| self.environments.first().map(|e| e.id))
                {
                    self.open_environment_tab(env_id, window, cx);
                } else {
                    self.open_prompt(PromptAction::NewEnvironment, "", window, cx);
                }
            }
            PaletteCommand::OpenCollectionRunner => {
                if let Some(col_id) = self.collections.first().map(|c| c.id) {
                    self.open_collection_runner(col_id, window, cx);
                } else {
                    self.status_notice = Some("Create a collection first to use the Runner".into());
                }
            }
            PaletteCommand::OpenSettings => {
                self.active_request_tab = RequestEditorTab::Settings;
            }
        }
        cx.notify();
    }

    pub(crate) fn render_command_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.palette_open {
            return None;
        }
        let t = self.theme;
        let query = self.palette_input.read(cx).value().to_string();
        let items = self.palette_items(&query);
        let selected_idx = if items.is_empty() {
            0
        } else {
            self.palette_selected_index.min(items.len() - 1)
        };

        Some(
            div()
                .id("command-palette-backdrop")
                .absolute()
                .inset_0()
                .bg(t.backdrop)
                .flex()
                .items_start()
                .justify_center()
                .pt(px(96.0))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => {
                            cx.stop_propagation();
                            this.close_command_palette(cx);
                        }
                        "down" => {
                            cx.stop_propagation();
                            this.move_palette_selection(1, cx);
                        }
                        "up" => {
                            cx.stop_propagation();
                            this.move_palette_selection(-1, cx);
                        }
                        "enter" => {
                            cx.stop_propagation();
                            this.confirm_palette_selection(window, cx);
                        }
                        _ => {}
                    }
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_command_palette(cx);
                }))
                .child(
                    div()
                        .id("command-palette-modal")
                        .w(px(580.0))
                        .max_h(px(460.0))
                        .rounded(px(12.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_focus)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .on_click(|_, _, cx| {
                            cx.stop_propagation();
                        })
                        // Search header
                        .child(
                            div()
                                .h(px(48.0))
                                .px_3p5()
                                .border_b_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(div().text_color(t.accent_cyan).child(IconName::Search))
                                .child(
                                    div().flex_1().min_w_0().text_size(px(13.5)).child(
                                        Input::new(&self.palette_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false),
                                    ),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(t.bg_surface)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .text_size(px(10.5))
                                        .text_color(t.text_muted)
                                        .child("ESC"),
                                ),
                        )
                        // Filtered results list
                        .child(
                            div()
                                .id("command-palette-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .when(items.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .px_3()
                                            .py_6()
                                            .text_center()
                                            .text_size(px(12.5))
                                            .text_color(t.text_muted)
                                            .child(
                                                "No matching requests, environments, or commands.",
                                            ),
                                    )
                                })
                                .children(items.into_iter().enumerate().map(|(idx, item)| {
                                    let is_selected = idx == selected_idx;
                                    let command = item.command.clone();
                                    div()
                                        .id(SharedString::from(format!("palette-item-{idx}")))
                                        .px_2p5()
                                        .py_2()
                                        .rounded(px(7.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .bg(if is_selected {
                                            ObsidianTheme::tint(t.accent_cyan, 0.14)
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .border_1()
                                        .border_color(if is_selected {
                                            t.border_focus
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .hover(|s| s.bg(t.bg_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.execute_palette_command(
                                                command.clone(),
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_2p5()
                                                .child(if let Some(method) = item.badge {
                                                    div()
                                                        .w(px(44.0))
                                                        .flex_shrink_0()
                                                        .px_1()
                                                        .py(px(1.5))
                                                        .rounded(px(4.0))
                                                        .bg(ObsidianTheme::tint(
                                                            t.method_color(method),
                                                            0.15,
                                                        ))
                                                        .text_center()
                                                        .font_family(ObsidianTheme::FONT_MONO)
                                                        .text_size(px(10.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t.method_color(method))
                                                        .child(method.as_str())
                                                        .into_any_element()
                                                } else {
                                                    div()
                                                        .w(px(22.0))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_color(t.text_secondary)
                                                        .child(item.icon)
                                                        .into_any_element()
                                                })
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(1.0))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(12.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.text_primary)
                                                                .child(item.title),
                                                        )
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(11.0))
                                                                .text_color(t.text_muted)
                                                                .child(item.subtitle),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(t.bg_surface)
                                                .border_1()
                                                .border_color(t.border_hairline)
                                                .text_size(px(10.5))
                                                .text_color(if is_selected {
                                                    t.accent_cyan
                                                } else {
                                                    t.text_muted
                                                })
                                                .child(if is_selected {
                                                    "Enter"
                                                } else {
                                                    item.shortcut.unwrap_or("")
                                                }),
                                        )
                                })),
                        )
                        // Footer hints
                        .child(
                            div()
                                .h(px(32.0))
                                .px_3p5()
                                .border_t_1()
                                .border_color(t.border_hairline)
                                .bg(t.bg_surface)
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(11.0))
                                .text_color(t.text_muted)
                                .child("↑↓ Navigate  ·  Enter Select  ·  Esc Close")
                                .child("Ctrl+K"),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn collect_request_palette_items(
    collection_id: Uuid,
    prefix: &str,
    items: &[CollectionItem],
    query: &str,
    out: &mut Vec<PaletteItem>,
) {
    for item in items {
        match item {
            CollectionItem::Folder(folder) => {
                let next_prefix = format!("{prefix} / {}", folder.name);
                collect_request_palette_items(
                    collection_id,
                    &next_prefix,
                    &folder.items,
                    query,
                    out,
                );
            }
            CollectionItem::Request(req) => {
                let hay = format!(
                    "{} {} {} {}",
                    req.method.as_str(),
                    req.name,
                    req.url,
                    prefix
                );
                if let Some(score) = fuzzy_score(query, &hay) {
                    out.push(PaletteItem {
                        title: req.name.clone(),
                        subtitle: format!("Request · {prefix}"),
                        badge: Some(req.method),
                        icon: IconName::Globe,
                        shortcut: None,
                        command: PaletteCommand::OpenRequest {
                            collection_id,
                            request: req.clone(),
                        },
                        score: score + 20,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_matches_subsequence_and_prefers_prefix() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
        assert!(fuzzy_score("notif", "/v2/notifications").is_some());
        assert!(fuzzy_score("ntf", "/v2/notifications").is_some());
        assert!(fuzzy_score("zzz", "/v2/notifications").is_none());

        let exact = fuzzy_score("post", "post").expect("exact match");
        let subseq = fuzzy_score("post", "p_o_s_t_endpoint").expect("subseq match");
        assert!(exact > subseq);
    }
}
