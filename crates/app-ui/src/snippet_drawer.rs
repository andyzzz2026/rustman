//! Right-side Code Snippet Drawer powered by `core-codegen`.

use std::time::Duration;

use core_codegen::{SnippetLanguage, generate_snippet};
use core_storage::{VariableContext, resolve_variables};
use gpui_kit::{
    Anchor, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
    assets::IconName,
    component::{
        button::Button,
        menu::{DropdownMenu, PopupMenuItem},
    },
    div, px,
};

use crate::shell::RustmanShell;
use crate::theme::ObsidianTheme;

impl RustmanShell {
    /// Generates the live snippet for the active tab using resolved environment variables.
    fn current_snippet(&self) -> String {
        let Some(tab) = self.active_tab() else {
            return String::new();
        };
        let var_ctx = VariableContext {
            global_env: None,
            active_env: self.active_env(),
            runtime_vars: None,
        };
        let resolved = resolve_variables(&tab.spec, &var_ctx);
        generate_snippet(&resolved.spec, self.snippet_language)
    }

    fn copy_snippet(&mut self, cx: &mut Context<Self>) {
        let text = self.current_snippet();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.snippet_copied = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.snippet_copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_right_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let snippet = self.current_snippet();
        let active_lang = self.snippet_language;
        let copied = self.snippet_copied;
        let weak = cx.entity().downgrade();

        div()
            .size_full()
            .bg(t.bg_surface)
            .rounded(px(10.0))
            .border_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .h(px(38.0))
                    .px_3()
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
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .child(div().text_color(t.accent_cyan).child(IconName::Code))
                            .child("Code Snippet"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            // Language dropdown
                            .child(
                                Button::new("snippet-lang-dropdown")
                                    .outline()
                                    .compact()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(11.5))
                                            .text_color(t.text_primary)
                                            .child(active_lang.short_label())
                                            .child(IconName::ChevronDown),
                                    )
                                    .dropdown_menu_with_anchor(
                                        Anchor::TopRight,
                                        move |menu, _, _| {
                                            let mut menu = menu;
                                            for lang in SnippetLanguage::ALL {
                                                let weak = weak.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(lang.label())
                                                        .checked(lang == active_lang)
                                                        .on_click(move |_, _, cx| {
                                                            let _ = weak.update(cx, |shell, cx| {
                                                                shell.snippet_language = lang;
                                                                cx.notify();
                                                            });
                                                        }),
                                                );
                                            }
                                            menu
                                        },
                                    ),
                            )
                            // Copy button
                            .child(
                                div()
                                    .id("snippet-copy-btn")
                                    .px_2()
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(if copied {
                                        ObsidianTheme::tint(t.status_success, 0.45)
                                    } else {
                                        t.border_hairline
                                    })
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(if copied {
                                        t.status_success
                                    } else {
                                        t.text_secondary
                                    })
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_snippet(cx);
                                    }))
                                    .child(if copied { "Copied!" } else { "Copy" }),
                            )
                            // Collapse drawer button
                            .child(
                                div()
                                    .id("close-drawer-btn")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.drawer_open = false;
                                        cx.notify();
                                    }))
                                    .child(IconName::PanelRightClose),
                            ),
                    ),
            )
            // Body: live syntax-colored snippet
            .child(
                div()
                    .id("snippet-drawer-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(
                        div()
                            .p_3()
                            .rounded(px(8.0))
                            .bg(t.bg_canvas)
                            .border_1()
                            .border_color(t.border_hairline)
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(12.0))
                            .line_height(px(19.0))
                            .flex()
                            .flex_col()
                            .children(snippet.lines().map(|line| {
                                let trimmed = line.trim_start();
                                let color = if trimmed.starts_with("//") || trimmed.starts_with('#')
                                {
                                    t.syntax_comment
                                } else if trimmed.starts_with("-H ")
                                    || trimmed.starts_with("-d ")
                                    || trimmed.starts_with("-F ")
                                    || trimmed.starts_with("--")
                                {
                                    t.syntax_key
                                } else if trimmed.starts_with("curl ") {
                                    t.accent_cyan
                                } else {
                                    t.syntax_string
                                };
                                div()
                                    .text_color(color)
                                    .whitespace_nowrap()
                                    .child(line.to_owned())
                            })),
                    ),
            )
    }
}
