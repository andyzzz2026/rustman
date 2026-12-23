#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Rustman desktop application entry point.

mod command_palette;
mod editor_panel;
mod env_manager;
mod request_editor;
mod response_model;
mod response_panel;
mod runtime;
mod session;
mod shell;
mod snippet_drawer;
mod state;
mod theme;

use std::borrow::Cow;

use gpui_kit::{
    App, AppContext, AssetSource, Bounds, SharedString, TaskExt, TitlebarOptions, WindowBounds,
    WindowOptions,
    assets::{Assets, icon_assets},
    component::theme::{Theme, ThemeMode},
    px, size,
};

icon_assets!(ExtraIcons, [Layers, Clock, Zap, Save, Trash]);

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
