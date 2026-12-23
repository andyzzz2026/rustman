//! Virtualized Response Viewer panel with syntax highlighting, JSON folding,
//! in-response search (`Ctrl+F`), headers/cookies tables, and phase timing breakdown.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use core_model::{CookieEntry, HeaderEntry, ResponseData, TimingBreakdown};
use gpui_kit::{
    ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    ScrollStrategy, StatefulInteractiveElement, Styled, Window, assets::IconName,
    component::input::Input, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::response_model::{ParsedResponseBody, ResponseBodyMode, ResponseTab, TokenKind};
use crate::runtime;
use crate::shell::RustmanShell;
use crate::state::format_bytes;
use crate::theme::ObsidianTheme;

impl RustmanShell {
    /// Parses the active tab's response bytes off the UI thread into [`ParsedResponseBody`].
    pub(crate) fn spawn_response_parse(
        &mut self,
        tab_id: uuid::Uuid,
        resp: &ResponseData,
        cx: &mut Context<Self>,
    ) {
        let Ok(rt) = runtime::handle() else {
            return;
        };
        let bytes = resp.body_bytes.clone();
        let content_type = resp.content_type.clone();
        let is_truncated = resp.is_truncated_preview;

        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.parsed_body = None;
            tab.parsing_response = true;
            tab.response_search_matches.clear();
            tab.response_search_index = 0;
        }

        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            let parsed = tokio::task::spawn_blocking(move || {
                Arc::new(ParsedResponseBody::from_bytes(
                    &bytes,
                    content_type.as_deref(),
                    is_truncated,
                ))
            })
            .await
            .ok();
            let _ = tx.send(parsed);
        });

        cx.spawn(async move |this, cx| {
            let Ok(Some(parsed)) = rx.await else {
                let _ = this.update(cx, |shell, cx| {
                    if let Some(tab) = shell.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.parsing_response = false;
                    }
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let query = shell.response_search_input.read(cx).value().to_string();
                let mode = shell.response_body_mode;
                if let Some(tab) = shell.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.parsing_response = false;
                    if !query.trim().is_empty() {
                        tab.response_search_matches = parsed.find_matches(mode, &query);
                        tab.response_search_index = 0;
                    }
                    tab.parsed_body = Some(parsed);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_response_fold(&mut self, actual_idx: usize, cx: &mut Context<Self>) {
        let query = self.response_search_input.read(cx).value().to_string();
        let mode = self.response_body_mode;
        if let Some(tab) = self.active_tab_mut()
            && let Some(parsed_arc) = tab.parsed_body.as_mut()
        {
            let parsed = Arc::make_mut(parsed_arc);
            parsed.toggle_fold(actual_idx);
            if !query.trim().is_empty() {
                tab.response_search_matches = parsed.find_matches(mode, &query);
                if tab.response_search_index >= tab.response_search_matches.len() {
                    tab.response_search_index = 0;
                }
            }
            cx.notify();
        }
    }

    pub(crate) fn open_response_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_response_tab = ResponseTab::Body;
        self.response_search_open = true;
        self.response_search_input.update(cx, |state, cx| {
            state.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn close_response_search(&mut self, cx: &mut Context<Self>) {
        self.response_search_open = false;
        if let Some(tab) = self.active_tab_mut() {
            tab.response_search_matches.clear();
            tab.response_search_index = 0;
        }
        cx.notify();
    }

    pub(crate) fn refresh_response_search(&mut self, cx: &mut Context<Self>) {
        let query = self.response_search_input.read(cx).value().to_string();
        let mode = self.response_body_mode;
        let first_match = if let Some(tab) = self.active_tab_mut() {
            if let Some(parsed) = tab.parsed_body.as_ref() {
                tab.response_search_matches = parsed.find_matches(mode, &query);
            } else {
                tab.response_search_matches.clear();
            }
            tab.response_search_index = 0;
            tab.response_search_matches.first().copied()
        } else {
            None
        };
        if let Some(vis_idx) = first_match {
            self.response_scroll_handle
                .scroll_to_item(vis_idx, ScrollStrategy::Center);
        }
        cx.notify();
    }

    pub(crate) fn step_response_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        let target = if let Some(tab) = self.active_tab_mut() {
            let count = tab.response_search_matches.len();
            if count == 0 {
                return;
            }
            if forward {
                tab.response_search_index = (tab.response_search_index + 1) % count;
            } else {
                tab.response_search_index = (tab.response_search_index + count - 1) % count;
            }
            tab.response_search_matches[tab.response_search_index]
        } else {
            return;
        };
        self.response_scroll_handle
            .scroll_to_item(target, ScrollStrategy::Center);
        cx.notify();
    }

    fn copy_response_body(&mut self, cx: &mut Context<Self>) {
        let mode = self.response_body_mode;
        let text = self.active_tab().and_then(|tab| {
            if let Some(parsed) = tab.parsed_body.as_ref() {
                Some(parsed.copy_text(mode))
            } else {
                tab.response
                    .as_ref()
                    .map(|r| String::from_utf8_lossy(&r.body_bytes).into_owned())
            }
        });
        let Some(text) = text else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.response_copied = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.response_copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn save_response_to_file(&mut self, cx: &mut Context<Self>) {
        let Some(resp) = self.active_tab().and_then(|t| t.response.as_ref()) else {
            return;
        };
        let temp_path = resp.temp_file_path.clone();
        let fallback_bytes = if temp_path.is_none() {
            Some(resp.body_bytes.clone())
        } else {
            None
        };
        let suggested = if resp
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("json"))
        {
            "response.json"
        } else {
            "response.txt"
        };

        let start_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&start_dir, Some(suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest_path))) = rx.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(src) = temp_path {
                        std::fs::copy(&src, &dest_path).map(|_| ())
                    } else if let Some(bytes) = fallback_bytes {
                        std::fs::write(&dest_path, &bytes)
                    } else {
                        Ok(())
                    }
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok(()) => {
                        shell.status_notice = Some("Response saved to file".to_owned());
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Save failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_response_viewer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let tab = self.active_tab();
        let in_flight = tab.is_some_and(|tb| tb.in_flight);
        let error = tab.and_then(|tb| tb.error.as_ref());
        let unresolved = tab.map(|tb| tb.unresolved_vars.as_slice()).unwrap_or(&[]);
        let response = tab.and_then(|tb| tb.response.as_ref());

        let header_count = response.map_or(0, |r| r.headers.len());
        let cookie_count = response.map_or(0, |r| r.cookies.len());

        div()
            .size_full()
            .bg(t.bg_surface)
            .rounded(px(10.0))
            .border_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top summary header bar
            .child(self.render_response_header_bar(in_flight, unresolved, response))
            // Tabs + Body toolbar
            .when_some(response, |this, resp| {
                this.child(self.render_response_tab_strip(resp, header_count, cookie_count, cx))
            })
            // Inline search bar (Ctrl+F)
            .when(
                response.is_some()
                    && self.active_response_tab == ResponseTab::Body
                    && self.response_search_open,
                |this| this.child(self.render_response_search_bar(cx)),
            )
            // Content
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(if let Some(err) = error {
                        div()
                            .p_4()
                            .child(
                                div()
                                    .p_3()
                                    .rounded(px(8.0))
                                    .bg(ObsidianTheme::tint(t.status_danger, 0.12))
                                    .border_1()
                                    .border_color(ObsidianTheme::tint(t.status_danger, 0.4))
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                                    .text_color(t.status_danger)
                                    .child(err.clone()),
                            )
                            .into_any_element()
                    } else if let Some(resp) = response {
                        match self.active_response_tab {
                            ResponseTab::Body => self.render_response_body_tab(resp, cx),
                            ResponseTab::Headers => self.render_response_headers_tab(&resp.headers),
                            ResponseTab::Cookies => self.render_response_cookies_tab(&resp.cookies),
                            ResponseTab::TestResults => self.render_test_results_tab(),
                            ResponseTab::Timing => self.render_response_timing_tab(&resp.timing),
                        }
                    } else {
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .p_6()
                            .text_size(px(12.5))
                            .text_color(t.text_muted)
                            .child(if in_flight {
                                "Waiting for server response..."
                            } else {
                                "Click Send (Ctrl+Enter) to execute the active request."
                            })
                            .into_any_element()
                    }),
            )
    }

    fn render_response_header_bar(
        &self,
        in_flight: bool,
        unresolved: &[String],
        response: Option<&ResponseData>,
    ) -> impl IntoElement {
        let t = self.theme;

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
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .child("Response"),
                    )
                    .when(!unresolved.is_empty(), |this| {
                        this.child(
                            div()
                                .px_2()
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(ObsidianTheme::tint(t.status_warning, 0.14))
                                .border_1()
                                .border_color(ObsidianTheme::tint(t.status_warning, 0.4))
                                .text_size(px(11.0))
                                .text_color(t.status_warning)
                                .child(format!("Unresolved: {}", unresolved.join(", "))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when_some(response, |this, resp| {
                        let timing = &resp.timing;
                        this.when_some(timing.dns_ms, |this, ms| {
                            this.child(self.timing_chip("DNS", ms))
                        })
                        .when_some(timing.tcp_ms, |this, ms| {
                            this.child(self.timing_chip("TCP", ms))
                        })
                        .when_some(timing.tls_ms, |this, ms| {
                            this.child(self.timing_chip("TLS", ms))
                        })
                        .child(self.timing_chip("TTFB", timing.ttfb_ms))
                        .child({
                            let status_color = t.status_color(resp.status);
                            div()
                                .px_2p5()
                                .py(px(2.5))
                                .rounded(px(6.0))
                                .bg(ObsidianTheme::tint(status_color, 0.14))
                                .border_1()
                                .border_color(ObsidianTheme::tint(status_color, 0.4))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(status_color)
                                .child(format!(
                                    "{} {} · {} ms · {}",
                                    resp.status,
                                    resp.status_text,
                                    resp.timing.total_ms,
                                    format_bytes(resp.size_bytes)
                                ))
                        })
                    })
                    .when(response.is_none() && in_flight, |this| {
                        this.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t.accent_cyan)
                                .child("Sending request..."),
                        )
                    }),
            )
    }

    fn timing_chip(&self, label: &'static str, ms: u64) -> impl IntoElement {
        let t = self.theme;
        div()
            .px_2()
            .py(px(2.0))
            .rounded(px(5.0))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_hairline)
            .text_size(px(11.0))
            .text_color(t.text_secondary)
            .child(format!("{label} {ms}ms"))
    }

    fn render_response_tab_strip(
        &self,
        resp: &ResponseData,
        header_count: usize,
        cookie_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let is_json = self
            .active_tab()
            .and_then(|tb| tb.parsed_body.as_ref())
            .is_some_and(|p| p.is_json);

        let test_tab_label = self
            .active_tab()
            .and_then(|tb| tb.script_result.as_ref())
            .filter(|sr| !sr.tests.is_empty())
            .map_or_else(
                || "Test Results".to_owned(),
                |sr| {
                    let (passed, total) = sr.summary_counts();
                    format!("Test Results ({passed}/{total} Passed)")
                },
            );

        let tabs = [
            (ResponseTab::Body, "Body".to_owned()),
            (ResponseTab::Headers, format!("Headers ({header_count})")),
            (ResponseTab::Cookies, format!("Cookies ({cookie_count})")),
            (ResponseTab::TestResults, test_tab_label),
            (ResponseTab::Timing, "Timing".to_owned()),
        ];

        div()
            .h(px(34.0))
            .px_3()
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .h_full()
                    .children(tabs.into_iter().map(|(tab_id, label)| {
                        let active = self.active_response_tab == tab_id;
                        div()
                            .id(match tab_id {
                                ResponseTab::Body => "resp-tab-body",
                                ResponseTab::Headers => "resp-tab-headers",
                                ResponseTab::Cookies => "resp-tab-cookies",
                                ResponseTab::TestResults => "resp-tab-tests",
                                ResponseTab::Timing => "resp-tab-timing",
                            })
                            .h_full()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active {
                                t.text_primary
                            } else {
                                t.text_secondary
                            })
                            .border_b_2()
                            .border_color(if active {
                                t.accent_cyan
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .hover(|s| s.text_color(t.text_primary))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_response_tab = tab_id;
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
            .when(self.active_response_tab == ResponseTab::Body, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        // JSON / Raw toggle when valid JSON
                        .when(is_json, |this| {
                            let is_json_mode = self.response_body_mode == ResponseBodyMode::Json;
                            this.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id("resp-mode-json")
                                            .px_2()
                                            .py(px(2.0))
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .bg(if is_json_mode {
                                                ObsidianTheme::tint(t.accent_cyan, 0.16)
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if is_json_mode {
                                                t.accent_cyan
                                            } else {
                                                t.text_secondary
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.response_body_mode = ResponseBodyMode::Json;
                                                this.refresh_response_search(cx);
                                            }))
                                            .child("JSON"),
                                    )
                                    .child(
                                        div()
                                            .id("resp-mode-raw")
                                            .px_2()
                                            .py(px(2.0))
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .bg(if !is_json_mode {
                                                ObsidianTheme::tint(t.accent_cyan, 0.16)
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if !is_json_mode {
                                                t.accent_cyan
                                            } else {
                                                t.text_secondary
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.response_body_mode = ResponseBodyMode::Raw;
                                                this.refresh_response_search(cx);
                                            }))
                                            .child("Raw"),
                                    ),
                            )
                        })
                        // Copy button
                        .child(
                            div()
                                .id("resp-copy-btn")
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(if self.response_copied {
                                    ObsidianTheme::tint(t.status_success, 0.45)
                                } else {
                                    t.border_hairline
                                })
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(if self.response_copied {
                                    t.status_success
                                } else {
                                    t.text_secondary
                                })
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_response_body(cx);
                                }))
                                .child(if self.response_copied {
                                    "Copied!"
                                } else {
                                    "Copy"
                                }),
                        )
                        // Search button
                        .child(
                            div()
                                .id("resp-search-toggle")
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(if self.response_search_open {
                                    ObsidianTheme::tint(t.accent_cyan, 0.14)
                                } else {
                                    t.bg_elevated
                                })
                                .border_1()
                                .border_color(if self.response_search_open {
                                    t.border_focus
                                } else {
                                    t.border_hairline
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(11.0))
                                .text_color(if self.response_search_open {
                                    t.accent_cyan
                                } else {
                                    t.text_secondary
                                })
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.response_search_open {
                                        this.close_response_search(cx);
                                    } else {
                                        this.open_response_search(window, cx);
                                    }
                                }))
                                .child(IconName::Search)
                                .child("Search"),
                        )
                        // Save to File button for truncated responses
                        .when(
                            resp.is_truncated_preview || resp.temp_file_path.is_some(),
                            |this| {
                                this.child(
                                    div()
                                        .id("resp-save-file-btn")
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(ObsidianTheme::tint(t.status_warning, 0.14))
                                        .border_1()
                                        .border_color(ObsidianTheme::tint(t.status_warning, 0.4))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(t.status_warning)
                                        .hover(|s| {
                                            s.bg(ObsidianTheme::tint(t.status_warning, 0.24))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_response_to_file(cx);
                                        }))
                                        .child("Save to File"),
                                )
                            },
                        ),
                )
            })
    }

    fn render_response_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (match_count, current_idx) = self
            .active_tab()
            .map(|tb| (tb.response_search_matches.len(), tb.response_search_index))
            .unwrap_or((0, 0));
        let query_empty = self
            .response_search_input
            .read(cx)
            .value()
            .trim()
            .is_empty();
        let counter_text = if query_empty {
            String::new()
        } else if match_count == 0 {
            "0 matches".to_owned()
        } else {
            format!("{} / {}", current_idx + 1, match_count)
        };

        div()
            .h(px(36.0))
            .px_3()
            .bg(t.bg_elevated)
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .items_center()
            .gap_2()
            .child(div().text_color(t.text_muted).child(IconName::Search))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.response_search_input).cleanable(false)),
            )
            .when(!counter_text.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if match_count == 0 {
                            t.status_warning
                        } else {
                            t.text_secondary
                        })
                        .child(counter_text),
                )
            })
            .child(
                div()
                    .id("resp-search-prev")
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(t.text_secondary)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_response_search(false, cx);
                    }))
                    .child("Prev"),
            )
            .child(
                div()
                    .id("resp-search-next")
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(t.text_secondary)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_response_search(true, cx);
                    }))
                    .child("Next"),
            )
            .child(
                div()
                    .id("resp-search-close")
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(t.text_muted)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_response_search(cx);
                    }))
                    .child(IconName::Close),
            )
    }

    fn render_response_body_tab(
        &self,
        resp: &ResponseData,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let t = self.theme;
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };

        let is_parsing = tab.parsing_response;
        let Some(parsed) = tab.parsed_body.clone() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child(if is_parsing {
                    "Parsing response body..."
                } else {
                    "Empty response body."
                })
                .into_any_element();
        };

        let mode = self.response_body_mode;
        let visible_len = parsed.visible_len(mode);
        let is_json_mode = parsed.is_json && mode == ResponseBodyMode::Json;
        let scroll_handle = self.response_scroll_handle.clone();

        let matches = tab.response_search_matches.clone();
        let active_match_vis = matches.get(tab.response_search_index).copied();
        let match_set: std::collections::HashSet<usize> = matches.into_iter().collect();

        let list = uniform_list(
            "response-body-uniform-list",
            visible_len,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let mut rows = Vec::with_capacity(range.len());
                let theme = this.theme;
                for vis_idx in range {
                    let Some(line) = parsed.visible_line(mode, vis_idx) else {
                        continue;
                    };
                    let actual_json_idx = if is_json_mode {
                        parsed.actual_json_index(vis_idx)
                    } else {
                        None
                    };
                    let can_fold = line.fold_end.is_some() && actual_json_idx.is_some();
                    let is_folded = actual_json_idx.is_some_and(|idx| parsed.is_folded(idx));
                    let is_active_match = active_match_vis == Some(vis_idx);
                    let is_match = match_set.contains(&vis_idx);

                    let row_bg = if is_active_match {
                        ObsidianTheme::tint(theme.status_warning, 0.22)
                    } else if is_match {
                        ObsidianTheme::tint(theme.accent_cyan, 0.12)
                    } else {
                        gpui_kit::transparent_black()
                    };

                    let line_no_str = format!("{:>4}", line.line_no);
                    let fold_summary = line.fold_summary.clone();
                    let spans = line.spans.clone();

                    rows.push(
                        div()
                            .id(("resp-line", vis_idx))
                            .h(px(20.0))
                            .w_full()
                            .px_2()
                            .flex()
                            .items_center()
                            .bg(row_bg)
                            .hover(|s| s.bg(ObsidianTheme::tint(theme.bg_hover, 0.5)))
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                            // Line number gutter
                            .child(
                                div()
                                    .w(px(40.0))
                                    .flex_shrink_0()
                                    .pr_2()
                                    .text_color(theme.text_muted)
                                    .child(line_no_str),
                            )
                            // Fold chevron gutter
                            .child(
                                div()
                                    .id(("resp-fold", vis_idx))
                                    .w(px(18.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(can_fold, |this| {
                                        let target_idx = actual_json_idx.unwrap_or(0);
                                        this.cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .hover(|s| s.text_color(theme.accent_cyan))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_response_fold(target_idx, cx);
                                            }))
                                            .child(if is_folded {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            })
                                    }),
                            )
                            // Syntax-highlighted spans
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .whitespace_nowrap()
                                    .children(spans.into_iter().map(|span| {
                                        let color = match span.kind {
                                            TokenKind::Key => theme.syntax_key,
                                            TokenKind::String => theme.syntax_string,
                                            TokenKind::Number | TokenKind::Bool => {
                                                theme.syntax_number
                                            }
                                            TokenKind::Null | TokenKind::Punctuation => {
                                                theme.syntax_punctuation
                                            }
                                            TokenKind::Plain => theme.text_primary,
                                        };
                                        div().text_color(color).child(span.text)
                                    }))
                                    .when(is_folded, |this| {
                                        if let Some(summary) = fold_summary {
                                            this.child(
                                                div()
                                                    .ml_1()
                                                    .px_1p5()
                                                    .rounded(px(3.0))
                                                    .bg(theme.bg_elevated)
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_muted)
                                                    .child(summary),
                                            )
                                        } else {
                                            this
                                        }
                                    }),
                            ),
                    );
                }
                rows
            }),
        )
        .track_scroll(&scroll_handle)
        .size_full();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(resp.is_truncated_preview, |this| {
                this.child(
                    div()
                        .px_3()
                        .py_1p5()
                        .bg(ObsidianTheme::tint(t.status_warning, 0.12))
                        .border_b_1()
                        .border_color(ObsidianTheme::tint(t.status_warning, 0.3))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t.status_warning)
                                .child(format!(
                                    "Preview truncated (>2 MB, full size {}). Spilled to temporary file.",
                                    format_bytes(resp.size_bytes)
                                )),
                        )
                        .child(
                            div()
                                .id("banner-save-file")
                                .px_2()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .bg(ObsidianTheme::tint(t.status_warning, 0.2))
                                .text_size(px(11.0))
                                .text_color(t.status_warning)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_response_to_file(cx);
                                }))
                                .child("Save to File"),
                        ),
                )
            })
            .child(if visible_len == 0 {
                div()
                    .p_4()
                    .text_size(px(12.0))
                    .text_color(t.text_muted)
                    .child("Empty response body.")
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .child(list)
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_response_headers_tab(&self, headers: &[HeaderEntry]) -> gpui_kit::AnyElement {
        let t = self.theme;
        if headers.is_empty() {
            return div()
                .p_4()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child("No response headers.")
                .into_any_element();
        }

        div()
            .id("resp-headers-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(28.0))
                            .px_3()
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child(div().w(px(220.0)).flex_shrink_0().child("Header"))
                            .child(div().flex_1().child("Value")),
                    )
                    .children(headers.iter().map(|h| {
                        div()
                            .px_3()
                            .py_1p5()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_start()
                            .gap_2()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(12.0))
                            .hover(|s| s.bg(ObsidianTheme::tint(t.bg_hover, 0.45)))
                            .child(
                                div()
                                    .w(px(220.0))
                                    .flex_shrink_0()
                                    .text_color(t.syntax_key)
                                    .child(h.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(t.text_primary)
                                    .child(h.value.clone()),
                            )
                    })),
            )
            .into_any_element()
    }

    fn render_response_cookies_tab(&self, cookies: &[CookieEntry]) -> gpui_kit::AnyElement {
        let t = self.theme;
        if cookies.is_empty() {
            return div()
                .p_4()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child("No cookies returned in Set-Cookie headers.")
                .into_any_element();
        }

        div()
            .id("resp-cookies-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(28.0))
                            .px_3()
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child(div().w(px(160.0)).flex_shrink_0().child("Name"))
                            .child(div().flex_1().child("Value"))
                            .child(div().w(px(130.0)).flex_shrink_0().child("Domain / Path"))
                            .child(div().w(px(110.0)).flex_shrink_0().child("Flags")),
                    )
                    .children(cookies.iter().map(|c| {
                        let scope = format!(
                            "{} {}",
                            c.domain.as_deref().unwrap_or("-"),
                            c.path.as_deref().unwrap_or("/")
                        );
                        let mut flags = Vec::new();
                        if c.http_only {
                            flags.push("HttpOnly");
                        }
                        if c.secure {
                            flags.push("Secure");
                        }
                        let flags_text = if flags.is_empty() {
                            "-".to_owned()
                        } else {
                            flags.join(" · ")
                        };

                        div()
                            .px_3()
                            .py_1p5()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_start()
                            .gap_2()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(12.0))
                            .hover(|s| s.bg(ObsidianTheme::tint(t.bg_hover, 0.45)))
                            .child(
                                div()
                                    .w(px(160.0))
                                    .flex_shrink_0()
                                    .text_color(t.syntax_key)
                                    .child(c.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(t.text_primary)
                                    .child(c.value.clone()),
                            )
                            .child(
                                div()
                                    .w(px(130.0))
                                    .flex_shrink_0()
                                    .text_color(t.text_secondary)
                                    .child(scope),
                            )
                            .child(
                                div()
                                    .w(px(110.0))
                                    .flex_shrink_0()
                                    .text_color(t.text_muted)
                                    .child(flags_text),
                            )
                    })),
            )
            .into_any_element()
    }

    fn render_test_results_tab(&self) -> gpui_kit::AnyElement {
        let t = self.theme;
        let script_result = self.active_tab().and_then(|tb| tb.script_result.as_ref());
        let pre_error = self
            .active_tab()
            .and_then(|tb| tb.pre_script_result.as_ref())
            .and_then(|sr| sr.error.as_ref());

        let Some(res) = script_result else {
            return div()
                .flex_1()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .when_some(pre_error, |this, err| {
                    this.child(
                        div()
                            .p_2p5()
                            .rounded(px(6.0))
                            .bg(ObsidianTheme::tint(t.status_danger, 0.12))
                            .border_1()
                            .border_color(ObsidianTheme::tint(t.status_danger, 0.35))
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(t.status_danger)
                            .child(format!("Pre-request script error: {err}")),
                    )
                })
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .child("No test results yet"),
                )
                .child(div().text_size(px(12.0)).text_color(t.text_muted).child(
                    "Add rustman.test(...) or pm.test(...) in the Scripts tab and send the request.",
                ))
                .into_any_element();
        };

        let (passed, total) = res.summary_counts();
        let failed = total.saturating_sub(passed);
        let pre_logs = self
            .active_tab()
            .and_then(|tb| tb.pre_script_result.as_ref())
            .map(|sr| sr.logs.as_slice())
            .unwrap_or(&[]);

        div()
            .id("resp-tests-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(pre_error, |this, err| {
                this.child(
                    div()
                        .p_2p5()
                        .rounded(px(6.0))
                        .bg(ObsidianTheme::tint(t.status_danger, 0.12))
                        .border_1()
                        .border_color(ObsidianTheme::tint(t.status_danger, 0.35))
                        .font_family(ObsidianTheme::FONT_MONO)
                        .text_size(px(11.5))
                        .text_color(t.status_danger)
                        .child(format!("Pre-request script error: {err}")),
                )
            })
            .when_some(res.error.as_ref(), |this, err| {
                this.child(
                    div()
                        .p_2p5()
                        .rounded(px(6.0))
                        .bg(ObsidianTheme::tint(t.status_danger, 0.12))
                        .border_1()
                        .border_color(ObsidianTheme::tint(t.status_danger, 0.35))
                        .font_family(ObsidianTheme::FONT_MONO)
                        .text_size(px(11.5))
                        .text_color(t.status_danger)
                        .child(format!("Post-response script error: {err}")),
                )
            })
            .children(res.tests.iter().map(|tc| {
                let badge_color = if tc.passed {
                    t.status_success
                } else {
                    t.status_danger
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .py_1()
                    .border_b_1()
                    .border_color(ObsidianTheme::tint(t.border_hairline, 0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.5))
                            .child(div().flex_shrink_0().text_color(badge_color).child(
                                if tc.passed {
                                    IconName::Check
                                } else {
                                    IconName::Close
                                },
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(badge_color)
                                    .child(if tc.passed { "[PASS]" } else { "[FAIL]" }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_color(t.text_primary)
                                    .child(tc.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(11.0))
                                    .text_color(t.text_muted)
                                    .child(format!("({}ms)", tc.duration_ms)),
                            ),
                    )
                    .when_some(tc.error.as_ref(), |this, err| {
                        this.child(
                            div()
                                .pl_6()
                                .font_family(ObsidianTheme::FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(t.status_danger)
                                .child(err.clone()),
                        )
                    })
            }))
            .when(total > 0, |this| {
                this.child(
                    div()
                        .pt_2()
                        .text_size(px(11.5))
                        .text_color(t.text_secondary)
                        .child(format!(
                            "{passed} {} passed · {failed} failed · 0 skipped",
                            if passed == 1 { "test" } else { "tests" }
                        )),
                )
            })
            .when(!pre_logs.is_empty() || !res.logs.is_empty(), |this| {
                this.child(
                    div()
                        .mt_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child("CONSOLE OUTPUT"),
                        )
                        .children(pre_logs.iter().chain(res.logs.iter()).map(|entry| {
                            let color = match entry.level {
                                core_script::ScriptLogLevel::Error => t.status_danger,
                                core_script::ScriptLogLevel::Warn => t.status_warning,
                                core_script::ScriptLogLevel::Log => t.text_secondary,
                            };
                            div()
                                .font_family(ObsidianTheme::FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(color)
                                .child(entry.message.clone())
                        })),
                )
            })
            .into_any_element()
    }

    fn render_response_timing_tab(&self, timing: &TimingBreakdown) -> gpui_kit::AnyElement {
        let t = self.theme;
        let total = timing.total_ms.max(1) as f32;

        let rows: Vec<(&str, Option<u64>, gpui_kit::Hsla)> = vec![
            ("DNS Lookup", timing.dns_ms, t.accent_cyan),
            ("TCP Handshake", timing.tcp_ms, t.status_info),
            ("TLS Handshake", timing.tls_ms, t.accent_indigo),
            ("Waiting (TTFB)", Some(timing.ttfb_ms), t.status_warning),
            (
                "Content Download",
                Some(timing.transfer_ms),
                t.status_success,
            ),
        ];

        div()
            .flex_1()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .children(rows.into_iter().map(|(label, value_opt, color)| {
                let pct = value_opt.map_or(0.0, |ms| (ms as f32 / total).clamp(0.02, 1.0));
                let ms_text = value_opt.map_or_else(|| "n/a".to_owned(), |ms| format!("{ms} ms"));
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .text_color(t.text_secondary)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(10.0))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .overflow_hidden()
                            .when(value_opt.is_some(), |this| {
                                this.child(
                                    div()
                                        .h_full()
                                        .w(gpui_kit::relative(pct))
                                        .rounded(px(5.0))
                                        .bg(color),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(12.0))
                            .text_color(if value_opt.is_some() {
                                t.text_primary
                            } else {
                                t.text_muted
                            })
                            .child(ms_text),
                    )
            }))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().text_color(t.text_primary).child("Total"))
                    .child(
                        div()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_color(t.accent_cyan)
                            .child(format!("{} ms", timing.total_ms)),
                    ),
            )
            .into_any_element()
    }
}
