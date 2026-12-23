#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Rustman desktop application entry point.

mod command_palette;
mod data_table;
mod editor_panel;
mod env_manager;
mod request_editor;
mod response_model;
mod response_panel;
mod runner_panel;
mod runtime;
mod session;
mod shell;
mod snippet_drawer;
mod state;
mod theme;

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::{
    App, AppContext, AssetSource, Bounds, SharedString, TaskExt, TitlebarOptions, WindowBounds,
    WindowOptions,
    assets::{Assets, icon_assets},
    component::{
        highlighter::HighlightTheme,
        theme::{Theme, ThemeMode},
    },
    px, size,
};

icon_assets!(
    ExtraIcons,
    [
        Layers, Clock, Zap, Save, Trash, FolderPlus, Upload, Code, Play
    ]
);

#[derive(Clone, Copy, Debug, Default)]
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(asset) = ExtraIcons.load(path)? {
            return Ok(Some(asset));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut items = Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        Ok(items)
    }
}
use shell::{APP_VERSION, RustmanShell, register_keybindings};
use theme::ObsidianTheme;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const APP_TITLE: &str = "Rustman";
const INITIAL_WIDTH: f32 = 1400.0;
const INITIAL_HEIGHT: f32 = 860.0;
const MIN_WIDTH: f32 = 1024.0;
const MIN_HEIGHT: f32 = 640.0;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn apply_obsidian_component_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let t = ObsidianTheme::dark();
    let comp = Theme::global_mut(cx);
    comp.background = t.bg_canvas;
    comp.foreground = t.text_primary;
    comp.border = t.border_hairline;
    comp.popover = t.bg_elevated;
    comp.popover_foreground = t.text_primary;
    comp.secondary = t.bg_elevated;
    comp.secondary_hover = t.bg_hover;
    comp.secondary_foreground = t.text_primary;
    comp.muted_foreground = t.text_muted;
    comp.accent = t.bg_hover;
    comp.accent_foreground = t.text_primary;
    comp.primary = t.accent_cyan;
    comp.primary_foreground = t.bg_canvas;
    comp.selection = ObsidianTheme::tint(t.accent_cyan, 0.24);

    if let Ok(highlight_theme) = serde_json::from_str::<HighlightTheme>(
        r##"{
            "name": "Obsidian Glass",
            "appearance": "dark",
            "style": {
                "editor.foreground": "#F1F5F9",
                "editor.background": "#11141C",
                "editor.gutter.background": "#11141C",
                "editor.active_line.background": "#1D223059",
                "editor.line_number": "#64748B",
                "editor.active_line_number": "#94A3B8",
                "editor.invisible": "#64748B66",
                "syntax": {
                    "attribute": { "color": "#7DD3FC" },
                    "boolean": { "color": "#FDBA74" },
                    "comment": { "color": "#64748B", "font_style": "italic" },
                    "comment.doc": { "color": "#64748B", "font_style": "italic" },
                    "constant": { "color": "#FDBA74" },
                    "constructor": { "color": "#818CF8" },
                    "embedded": { "color": "#F1F5F9" },
                    "emphasis": { "font_style": "italic" },
                    "emphasis.strong": { "font_weight": 700 },
                    "enum": { "color": "#818CF8" },
                    "function": { "color": "#22D3EE" },
                    "hint": { "color": "#818CF8" },
                    "keyword": { "color": "#818CF8" },
                    "label": { "color": "#7DD3FC" },
                    "link_text": { "color": "#22D3EE" },
                    "link_uri": { "color": "#22D3EE" },
                    "number": { "color": "#FDBA74" },
                    "operator": { "color": "#94A3B8" },
                    "predictive": { "color": "#64748B" },
                    "preproc": { "color": "#818CF8" },
                    "primary": { "color": "#F1F5F9" },
                    "property": { "color": "#7DD3FC" },
                    "punctuation": { "color": "#94A3B8" },
                    "punctuation.bracket": { "color": "#94A3B8" },
                    "punctuation.delimiter": { "color": "#94A3B8" },
                    "punctuation.list_marker": { "color": "#94A3B8" },
                    "punctuation.special": { "color": "#94A3B8" },
                    "string": { "color": "#86EFAC" },
                    "string.escape": { "color": "#FDBA74" },
                    "string.regex": { "color": "#FDBA74" },
                    "string.special": { "color": "#86EFAC" },
                    "string.special.symbol": { "color": "#86EFAC" },
                    "tag": { "color": "#7DD3FC" },
                    "tag.doctype": { "color": "#818CF8" },
                    "text.code.span": { "color": "#86EFAC" },
                    "text.literal": { "color": "#86EFAC" },
                    "title": { "color": "#7DD3FC" },
                    "type": { "color": "#818CF8" },
                    "variable": { "color": "#F1F5F9" },
                    "variable.special": { "color": "#22D3EE" },
                    "variant": { "color": "#818CF8" }
                }
            }
        }"##,
    ) {
        comp.highlight_theme = Arc::new(highlight_theme);
    } else {
        tracing::warn!("Failed to deserialize Obsidian Glass highlight theme");
    }
}

fn main() {
    init_tracing();
    tracing::info!("Starting {APP_TITLE} {APP_VERSION}");

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            apply_obsidian_component_theme(cx);
            register_keybindings(cx);

            let bounds = Bounds::centered(None, size(px(INITIAL_WIDTH), px(INITIAL_HEIGHT)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_TITLE.into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| RustmanShell::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
