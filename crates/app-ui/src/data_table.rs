//! Shared reusable `DataTable` component with mouse-drag column resizing.
//!
//! Used across Params, Headers, FormUrlEncoded, Multipart, Environments,
//! Response Headers, and Response Cookies tables.

use gpui_kit::{
    AnyElement, AppContext, Context, DragMoveEvent, Empty, FontWeight, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::shell::RustmanShell;
use crate::theme::ObsidianTheme;

/// Identifies each table instance in the application so each maintains
/// independent column widths during the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableId {
    Params,
    Headers,
    FormUrlEncoded,
    Multipart,
    Environments,
    ResponseHeaders,
    ResponseCookies,
    RunnerBreakdown,
}

impl TableId {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Params => "params",
            Self::Headers => "headers",
            Self::FormUrlEncoded => "form-urlencoded",
            Self::Multipart => "multipart",
            Self::Environments => "environments",
            Self::ResponseHeaders => "response-headers",
            Self::ResponseCookies => "response-cookies",
            Self::RunnerBreakdown => "runner-breakdown",
        }
    }
}

/// Column definition and live width state for a [`TableState`].
#[derive(Debug, Clone)]
pub struct TableColumn {
    pub id: SharedString,
    pub label: SharedString,
    pub width: f32,
    pub default_width: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub resizable: bool,
    pub flex: bool,
}

impl TableColumn {
    /// Creates a fixed-width, non-resizable column (e.g. toggle switch or action buttons).
    pub fn fixed(id: impl Into<SharedString>, width: f32) -> Self {
        Self {
            id: id.into(),
            label: SharedString::default(),
            width,
            default_width: width,
            min_width: width,
            max_width: width,
            resizable: false,
            flex: false,
        }
    }

    /// Creates a mouse-resizable column with explicit width bounds.
    pub fn resizable(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        width: f32,
        min_width: f32,
        max_width: f32,
    ) -> Self {
        let clamped = width.clamp(min_width, max_width);
        Self {
            id: id.into(),
            label: label.into(),
            width: clamped,
            default_width: clamped,
            min_width,
            max_width,
            resizable: true,
            flex: false,
        }
    }

    /// Creates a flexible trailing column that fills remaining horizontal space.
    pub fn flex(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        min_width: f32,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            width: min_width,
            default_width: min_width,
            min_width,
            max_width: min_width,
            resizable: false,
            flex: true,
        }
    }
}

/// Holds the column definitions and current widths for a single table.
#[derive(Debug, Clone)]
pub struct TableState {
    pub columns: Vec<TableColumn>,
}

impl TableState {
    pub fn new(columns: Vec<TableColumn>) -> Self {
        Self { columns }
    }

    /// Resizes a resizable column, clamping to `[min_width, max_width]`.
    /// Returns `true` if the width changed.
    pub fn resize_column(&mut self, col_ix: usize, new_width: f32) -> bool {
        let Some(col) = self.columns.get_mut(col_ix) else {
            return false;
        };
        if !col.resizable {
            return false;
        }
        let clamped = new_width.clamp(col.min_width, col.max_width);
        if (col.width - clamped).abs() < 0.25 {
            return false;
        }
        col.width = clamped;
        true
    }

    /// Resets a resizable column back to its default width.
    /// Returns `true` if the width changed.
    pub fn reset_column(&mut self, col_ix: usize) -> bool {
        let Some(col) = self.columns.get_mut(col_ix) else {
            return false;
        };
        if !col.resizable || (col.width - col.default_width).abs() < 0.25 {
            return false;
        }
        col.width = col.default_width;
        true
    }

    pub fn column_width(&self, col_ix: usize) -> Option<f32> {
        self.columns.get(col_ix).map(|c| c.width)
    }
}

#[derive(Debug, Clone, Copy)]
struct ResizeOrigin {
    table_id: TableId,
    col_ix: usize,
    start_x: f32,
    start_width: f32,
}

/// Collection of [`TableState`] instances owned by [`RustmanShell`].
pub struct TableLayouts {
    params: TableState,
    headers: TableState,
    form_urlencoded: TableState,
    multipart: TableState,
    environments: TableState,
    response_headers: TableState,
    response_cookies: TableState,
    runner_breakdown: TableState,
    active_resize: Option<ResizeOrigin>,
}

impl Default for TableLayouts {
    fn default() -> Self {
        let kv_columns = || {
            vec![
                TableColumn::fixed("toggle", 44.0),
                TableColumn::resizable("key", "Key", 220.0, 90.0, 640.0),
                TableColumn::resizable("value", "Value", 280.0, 90.0, 800.0),
                TableColumn::flex("description", "Description", 120.0),
                TableColumn::fixed("actions", 30.0),
            ]
        };

        Self {
            params: TableState::new(kv_columns()),
            headers: TableState::new(kv_columns()),
            form_urlencoded: TableState::new(kv_columns()),
            multipart: TableState::new(vec![
                TableColumn::fixed("toggle", 44.0),
                TableColumn::resizable("key", "Key", 160.0, 80.0, 520.0),
                TableColumn::resizable("type", "Type", 74.0, 58.0, 160.0),
                TableColumn::resizable("value", "Value", 240.0, 100.0, 720.0),
                TableColumn::flex("description", "Description", 120.0),
                TableColumn::fixed("actions", 30.0),
            ]),
            environments: TableState::new(vec![
                TableColumn::fixed("toggle", 48.0),
                TableColumn::resizable("variable", "VARIABLE", 220.0, 100.0, 640.0),
                TableColumn::resizable("value", "VALUE", 320.0, 120.0, 900.0),
                TableColumn::resizable("type", "TYPE", 104.0, 76.0, 200.0),
                TableColumn::flex("description", "DESCRIPTION", 140.0),
                TableColumn::fixed("actions", 56.0),
            ]),
            response_headers: TableState::new(vec![
                TableColumn::resizable("header", "Header", 220.0, 100.0, 640.0),
                TableColumn::flex("value", "Value", 160.0),
            ]),
            response_cookies: TableState::new(vec![
                TableColumn::resizable("name", "Name", 160.0, 80.0, 480.0),
                TableColumn::resizable("value", "Value", 260.0, 100.0, 720.0),
                TableColumn::resizable("scope", "Domain / Path", 160.0, 90.0, 420.0),
                TableColumn::flex("flags", "Flags", 110.0),
            ]),
            runner_breakdown: TableState::new(vec![
                TableColumn::resizable("request", "Request", 220.0, 110.0, 560.0),
                TableColumn::resizable("count", "Requests", 82.0, 64.0, 140.0),
                TableColumn::resizable("rps", "Req/s", 78.0, 60.0, 140.0),
                TableColumn::resizable("avg", "Avg", 72.0, 56.0, 130.0),
                TableColumn::resizable("p90", "p90", 72.0, 56.0, 130.0),
                TableColumn::resizable("p95", "p95", 72.0, 56.0, 130.0),
                TableColumn::resizable("p99", "p99", 72.0, 56.0, 130.0),
                TableColumn::flex("errors", "Errors", 86.0),
            ]),
            active_resize: None,
        }
    }
}

impl TableLayouts {
    pub fn get(&self, id: TableId) -> &TableState {
        match id {
            TableId::Params => &self.params,
            TableId::Headers => &self.headers,
            TableId::FormUrlEncoded => &self.form_urlencoded,
            TableId::Multipart => &self.multipart,
            TableId::Environments => &self.environments,
            TableId::ResponseHeaders => &self.response_headers,
            TableId::ResponseCookies => &self.response_cookies,
            TableId::RunnerBreakdown => &self.runner_breakdown,
        }
    }

    pub fn get_mut(&mut self, id: TableId) -> &mut TableState {
        match id {
            TableId::Params => &mut self.params,
            TableId::Headers => &mut self.headers,
            TableId::FormUrlEncoded => &mut self.form_urlencoded,
            TableId::Multipart => &mut self.multipart,
            TableId::Environments => &mut self.environments,
            TableId::ResponseHeaders => &mut self.response_headers,
            TableId::ResponseCookies => &mut self.response_cookies,
            TableId::RunnerBreakdown => &mut self.runner_breakdown,
        }
    }

    fn begin_resize(&mut self, table_id: TableId, col_ix: usize, start_x: f32) {
        if let Some(start_width) = self.get(table_id).column_width(col_ix) {
            self.active_resize = Some(ResizeOrigin {
                table_id,
                col_ix,
                start_x,
                start_width,
            });
        }
    }

    fn apply_drag(&mut self, table_id: TableId, col_ix: usize, current_x: f32) -> bool {
        let Some(origin) = self.active_resize else {
            return false;
        };
        if origin.table_id != table_id || origin.col_ix != col_ix {
            return false;
        }
        let target_width = origin.start_width + (current_x - origin.start_x);
        self.get_mut(table_id).resize_column(col_ix, target_width)
    }

    fn reset_column(&mut self, table_id: TableId, col_ix: usize) -> bool {
        self.active_resize = None;
        self.get_mut(table_id).reset_column(col_ix)
    }
}

/// Drag payload used by GPUI while resizing a table column.
#[derive(Clone, Copy)]
struct ColumnResizeDrag {
    table_id: TableId,
    col_ix: usize,
}

impl Render for ColumnResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// A single rendered row passed into [`DataTableConfig`].
pub struct TableRow {
    pub cells: Vec<AnyElement>,
    pub opacity: f32,
    pub min_height: Option<f32>,
    pub align_start: bool,
}

impl TableRow {
    pub fn new(cells: Vec<AnyElement>) -> Self {
        Self {
            cells,
            opacity: 1.0,
            min_height: Some(36.0),
            align_start: false,
        }
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn auto_height(mut self) -> Self {
        self.min_height = None;
        self
    }

    pub fn align_start(mut self) -> Self {
        self.align_start = true;
        self
    }
}

/// Declarative configuration for rendering a shared [`RustmanShell::render_data_table`].
pub struct DataTableConfig {
    pub table_id: TableId,
    pub scroll_id: SharedString,
    pub header_height: f32,
    pub header_elevated: bool,
    pub header_semibold: bool,
    pub horizontal_padding: f32,
    pub row_padding_y: f32,
    pub rows: Vec<TableRow>,
    pub empty_state: Option<AnyElement>,
    pub footer: Option<AnyElement>,
}

impl DataTableConfig {
    pub fn new(table_id: TableId, scroll_id: impl Into<SharedString>, rows: Vec<TableRow>) -> Self {
        Self {
            table_id,
            scroll_id: scroll_id.into(),
            header_height: 28.0,
            header_elevated: false,
            header_semibold: false,
            horizontal_padding: 12.0,
            row_padding_y: 0.0,
            rows,
            empty_state: None,
            footer: None,
        }
    }

    pub fn header_height(mut self, height: f32) -> Self {
        self.header_height = height;
        self
    }

    pub fn header_elevated(mut self, elevated: bool) -> Self {
        self.header_elevated = elevated;
        self
    }

    pub fn header_semibold(mut self, semibold: bool) -> Self {
        self.header_semibold = semibold;
        self
    }

    pub fn horizontal_padding(mut self, padding: f32) -> Self {
        self.horizontal_padding = padding;
        self
    }

    pub fn row_padding_y(mut self, padding: f32) -> Self {
        self.row_padding_y = padding;
        self
    }

    pub fn empty_state(mut self, element: AnyElement) -> Self {
        self.empty_state = Some(element);
        self
    }

    pub fn footer(mut self, element: AnyElement) -> Self {
        self.footer = Some(element);
        self
    }
}

const RESIZE_HANDLE_HIT_WIDTH: f32 = 8.0;
const CELL_RIGHT_PADDING: f32 = 10.0;

impl RustmanShell {
    /// Renders a shared, column-resizable data table with sticky header and scrollable body.
    pub(crate) fn render_data_table(
        &self,
        config: DataTableConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let table_id = config.table_id;
        let columns = self.table_layouts.get(table_id).columns.clone();
        let pad_x = config.horizontal_padding;
        let row_pad_y = config.row_padding_y;
        let is_empty = config.rows.is_empty();

        // Header row with interactive resize handles on resizable columns.
        let header_row = div()
            .h(px(config.header_height))
            .flex_shrink_0()
            .px(px(pad_x))
            .when(config.header_elevated, |this| this.bg(t.bg_elevated))
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .items_center()
            .text_size(px(11.0))
            .font_weight(if config.header_semibold {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if config.header_elevated {
                t.text_secondary
            } else {
                t.text_muted
            })
            .children(columns.iter().enumerate().map(|(col_ix, col)| {
                let group_name = SharedString::from(format!(
                    "dt-col-resize-{}-{}-{col_ix}",
                    table_id.as_str(),
                    col.id
                ));
                let handle_id = SharedString::from(format!(
                    "dt-handle-{}-{}-{col_ix}",
                    table_id.as_str(),
                    col.id
                ));

                let mut cell = div()
                    .relative()
                    .h_full()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden();

                if col.flex {
                    cell = cell.flex_1().min_w(px(col.min_width));
                } else {
                    cell = cell.w(px(col.width)).flex_shrink_0();
                }

                cell.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr(px(CELL_RIGHT_PADDING))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(col.label.clone()),
                )
                .when(col.resizable, |this| {
                    this.child(
                        div()
                            .id(handle_id)
                            .group(group_name.clone())
                            .occlude()
                            .cursor_col_resize()
                            .absolute()
                            .top_0()
                            .right_0()
                            .h_full()
                            .w(px(RESIZE_HANDLE_HIT_WIDTH))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if event.click_count >= 2 {
                                        if shell.table_layouts.reset_column(table_id, col_ix) {
                                            cx.notify();
                                        }
                                    } else {
                                        shell.table_layouts.begin_resize(
                                            table_id,
                                            col_ix,
                                            f32::from(event.position.x),
                                        );
                                    }
                                }),
                            )
                            .on_drag(ColumnResizeDrag { table_id, col_ix }, |drag, _, _, cx| {
                                cx.stop_propagation();
                                cx.new(|_| *drag)
                            })
                            .child(
                                div()
                                    .w(px(1.0))
                                    .h(px(14.0))
                                    .rounded(px(1.0))
                                    .bg(t.border_hairline)
                                    .group_hover(group_name, |s| {
                                        s.w(px(2.0)).h_full().bg(t.accent_cyan)
                                    }),
                            ),
                    )
                })
            }));

        // Scrollable rows + optional empty state + optional footer.
        let body = div()
            .id(config.scroll_id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .when(is_empty, |this| {
                this.when_some(config.empty_state, |this, empty| this.child(empty))
            })
            .children(config.rows.into_iter().map(|row| {
                let row_div = div()
                    .flex_shrink_0()
                    .px(px(pad_x))
                    .when(row_pad_y > 0.0, |this| this.py(px(row_pad_y)))
                    .when_some(row.min_height, |this, h| this.min_h(px(h)))
                    .border_b_1()
                    .border_color(ObsidianTheme::tint(t.border_hairline, 0.75))
                    .flex()
                    .when(row.align_start, |this| this.items_start())
                    .when(!row.align_start, |this| this.items_center())
                    .when(row.opacity < 0.999, |this| this.opacity(row.opacity))
                    .hover(|s| s.bg(ObsidianTheme::tint(t.bg_hover, 0.55)));

                row_div.children(columns.iter().zip(row.cells).map(|(col, cell_el)| {
                    let mut cell = div().min_w_0().pr(px(CELL_RIGHT_PADDING));
                    if col.flex {
                        cell = cell.flex_1().min_w(px(col.min_width));
                    } else {
                        cell = cell.w(px(col.width)).flex_shrink_0();
                    }
                    cell.child(cell_el)
                }))
            }))
            .when_some(config.footer, |this, footer| this.child(footer));

        div()
            .id(SharedString::from(format!(
                "data-table-{}",
                table_id.as_str()
            )))
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |shell, e: &DragMoveEvent<ColumnResizeDrag>, _, cx| {
                    let drag = *e.drag(cx);
                    if drag.table_id != table_id {
                        return;
                    }
                    if shell.table_layouts.apply_drag(
                        drag.table_id,
                        drag.col_ix,
                        f32::from(e.event.position.x),
                    ) {
                        cx.notify();
                    }
                }),
            )
            .child(header_row)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_column_clamps_to_bounds() {
        let mut state = TableState::new(vec![
            TableColumn::fixed("toggle", 40.0),
            TableColumn::resizable("key", "Key", 200.0, 100.0, 500.0),
            TableColumn::flex("desc", "Description", 120.0),
        ]);

        // Fixed column cannot be resized.
        assert!(!state.resize_column(0, 120.0));
        assert_eq!(state.column_width(0), Some(40.0));

        // Flex column cannot be resized.
        assert!(!state.resize_column(2, 300.0));

        // Resizable column clamps to min and max.
        assert!(state.resize_column(1, 50.0));
        assert_eq!(state.column_width(1), Some(100.0));

        assert!(state.resize_column(1, 900.0));
        assert_eq!(state.column_width(1), Some(500.0));

        // Reset restores default width.
        assert!(state.reset_column(1));
        assert_eq!(state.column_width(1), Some(200.0));
        assert!(!state.reset_column(1));
    }

    #[test]
    fn drag_updates_only_matching_table_and_column() {
        let mut layouts = TableLayouts::default();
        let initial_headers_key = layouts.get(TableId::Headers).column_width(1).unwrap_or(0.0);
        let initial_params_key = layouts.get(TableId::Params).column_width(1).unwrap_or(0.0);

        layouts.begin_resize(TableId::Headers, 1, 300.0);
        assert!(layouts.apply_drag(TableId::Headers, 1, 380.0));
        assert_eq!(
            layouts.get(TableId::Headers).column_width(1),
            Some(initial_headers_key + 80.0)
        );
        // Params table remains untouched.
        assert_eq!(
            layouts.get(TableId::Params).column_width(1),
            Some(initial_params_key)
        );
        // Mismatched drag does nothing.
        assert!(!layouts.apply_drag(TableId::Params, 1, 450.0));
    }

    #[test]
    fn default_layouts_cover_all_seven_tables() {
        let layouts = TableLayouts::default();
        assert_eq!(layouts.get(TableId::Params).columns.len(), 5);
        assert_eq!(layouts.get(TableId::Headers).columns.len(), 5);
        assert_eq!(layouts.get(TableId::FormUrlEncoded).columns.len(), 5);
        assert_eq!(layouts.get(TableId::Multipart).columns.len(), 6);
        assert_eq!(layouts.get(TableId::Environments).columns.len(), 6);
        assert_eq!(layouts.get(TableId::ResponseHeaders).columns.len(), 2);
        assert_eq!(layouts.get(TableId::ResponseCookies).columns.len(), 4);
    }
}
