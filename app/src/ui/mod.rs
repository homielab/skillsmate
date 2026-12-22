//! The window. Renders what `data` builds and keeps only view state: the
//! open page, filters, the open dialog.

mod icons;
mod overlays;
mod pages;
mod shell;
mod store;
mod theme;
mod widgets;

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::data::state::AppState;

gpui_kit::actions!(
    skillsmate,
    [
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        CloseWindow,
        TogglePalette,
        Rescan,
        Back,
        Page1,
        Page2,
        Page3,
        Page4,
        Page5,
        Page6,
        Page7,
        Page8,
        Page9,
    ]
);

/// The app's own assets (the logo) on top of the component icons.
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == widgets::LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../../packaging/icons/skillsmate-glyph.svg"
            ))));
        }
        match icons::AppIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

/// `key` with ⌘ on macOS, Ctrl elsewhere.
macro_rules! cmd {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub fn run(state: AppState) {
    let state = Arc::new(state);
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(theme::Palette::light());

        cx.bind_keys([
            KeyBinding::new(cmd!("q"), Quit, None),
            KeyBinding::new(cmd!("k"), TogglePalette, None),
            KeyBinding::new(cmd!("r"), Rescan, None),
            KeyBinding::new("escape", Back, Some("Shell")),
            KeyBinding::new(cmd!("1"), Page1, None),
            KeyBinding::new(cmd!("2"), Page2, None),
            KeyBinding::new(cmd!("3"), Page3, None),
            KeyBinding::new(cmd!("4"), Page4, None),
            KeyBinding::new(cmd!("5"), Page5, None),
            KeyBinding::new(cmd!("6"), Page6, None),
            KeyBinding::new(cmd!("7"), Page7, None),
            KeyBinding::new(cmd!("8"), Page8, None),
            KeyBinding::new(cmd!("9"), Page9, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        app_menus(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let (width, height) = window_size();
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(820.), px(540.))),
            titlebar: Some(TitlebarOptions {
                title: Some("SkillsMate".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(14.), px(14.))),
            }),
            app_id: Some("com.homielab.SkillsMate".into()),
            ..Default::default()
        };
        let state = state.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            theme::apply(window, cx);
            cx.new(|cx| shell::Shell::new(state, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// The standard macOS menus: app (hide, quit), Edit for the text fields, and
/// Window. Other platforms have no menu bar.
fn app_menus(cx: &mut App) {
    use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

    fn on_window(cx: &mut App, f: impl Fn(&mut Window) + 'static) {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| f(window)).ok();
        }
    }
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| on_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| on_window(cx, |w| w.zoom_window()));
    cx.on_action(|_: &CloseWindow, cx| on_window(cx, |w| w.remove_window()));
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
        ]);
    }
    cx.set_menus([
        Menu {
            name: "SkillsMate".into(),
            items: vec![
                MenuItem::os_submenu(t!("Services"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(t!("Hide SkillsMate"), Hide),
                MenuItem::action(t!("Hide Others"), HideOthers),
                MenuItem::action(t!("Show All"), ShowAll),
                MenuItem::separator(),
                MenuItem::action(t!("Quit SkillsMate"), Quit),
            ],
            disabled: false,
        },
        Menu {
            name: t!("Edit").into(),
            items: vec![
                MenuItem::os_action(t!("Undo"), Undo, OsAction::Undo),
                MenuItem::os_action(t!("Redo"), Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action(t!("Cut"), Cut, OsAction::Cut),
                MenuItem::os_action(t!("Copy"), Copy, OsAction::Copy),
                MenuItem::os_action(t!("Paste"), Paste, OsAction::Paste),
                MenuItem::os_action(t!("Select All"), SelectAll, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            // Never translated: macOS adds its list of open windows only to
            // a menu with this exact name.
            name: "Window".into(),
            items: vec![
                MenuItem::action(t!("Minimize"), Minimize),
                MenuItem::action(t!("Zoom"), Zoom),
                MenuItem::separator(),
                MenuItem::action(t!("Close Window"), CloseWindow),
            ],
            disabled: false,
        },
    ]);
}

/// The window's starting size. Debug builds take `SKILLSMATE_WINDOW=<w>x<h>`,
/// for store screenshots at an exact size.
fn window_size() -> (f32, f32) {
    let default = (1180., 780.);
    if !cfg!(debug_assertions) {
        return default;
    }
    std::env::var("SKILLSMATE_WINDOW")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(default)
}
