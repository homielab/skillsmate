//! Colours and sizes. Monochrome like the logo: colour is kept for status
//! (warning, problem), the accent on primary actions, and focus.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

/// Base text size, in pixels.
pub const TEXT: f32 = 13.;
pub const RADIUS: f32 = 10.;
/// Page padding.
pub const PAD: f32 = 28.;
pub const GAP: f32 = 12.;
/// Height of the strip under the transparent macOS title bar that keeps the
/// traffic lights clear and drags the window.
pub const TITLEBAR: f32 = if cfg!(target_os = "macos") { 28. } else { 0. };

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub window: Hsla,
    pub sidebar: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    pub separator: Hsla,
    pub text: Hsla,
    pub body: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub subtle: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub bar: Hsla,
    pub warn: Hsla,
    pub danger: Hsla,
    pub add: Hsla,
    pub del: Hsla,
    pub scrim: Hsla,
}

impl Global for Palette {}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            window: rgb(0xf5f5f7).into(),
            sidebar: rgb(0xececee).into(),
            card: rgb(0xffffff).into(),
            border: rgba(0x0000001c).into(),
            separator: rgba(0x00000012).into(),
            text: rgb(0x1d1d1f).into(),
            body: rgb(0x3a3a3c).into(),
            muted: rgb(0x6e6e73).into(),
            accent: rgb(0x0071e3).into(),
            accent_text: rgb(0xffffff).into(),
            accent_soft: rgba(0x0071e31f).into(),
            subtle: rgba(0x0000000a).into(),
            hover: rgba(0x00000011).into(),
            selected: rgba(0x0000001a).into(),
            bar: rgba(0x1d1d1fb8).into(),
            warn: rgb(0xfab219).into(),
            danger: rgb(0xd03b3b).into(),
            add: rgba(0x0ca30c26).into(),
            del: rgba(0xd03b3b26).into(),
            scrim: rgba(0x00000033).into(),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            window: rgb(0x1e1e1f).into(),
            sidebar: rgb(0x272728).into(),
            card: rgb(0x2a2a2c).into(),
            border: rgba(0xffffff1a).into(),
            separator: rgba(0xffffff12).into(),
            text: rgb(0xf5f5f7).into(),
            body: rgb(0xd8d8dc).into(),
            muted: rgb(0xa1a1a6).into(),
            accent: rgb(0x0a84ff).into(),
            accent_text: rgb(0xffffff).into(),
            accent_soft: rgba(0x0a84ff33).into(),
            subtle: rgba(0xffffff0d).into(),
            hover: rgba(0xffffff14).into(),
            selected: rgba(0xffffff1f).into(),
            bar: rgba(0xf5f5f7b8).into(),
            warn: rgb(0xfab219).into(),
            danger: rgb(0xff453a).into(),
            add: rgba(0x30d1582e).into(),
            del: rgba(0xff453a33).into(),
            scrim: rgba(0x00000066).into(),
        }
    }
}

/// The palette in use.
pub fn pal(cx: &App) -> Palette {
    *cx.global::<Palette>()
}

/// Windows draws the title bar and GPUI colours it after the system, so with
/// `SKILLSMATE_THEME` set it would stay in the system's colour.
#[cfg(windows)]
#[allow(unsafe_code)]
fn title_bar(window: &Window, dark: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let on = i32::from(dark);
    // SAFETY: the handle is this live window's, and `on` is the 4-byte BOOL
    // the attribute takes, alive for the whole call.
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get() as _,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            std::ptr::from_ref(&on).cast(),
            4,
        );
    }
}

/// Sets light or dark: `SKILLSMATE_THEME` when set, else the window's
/// (the system's) appearance. Also themes the text fields, which come from
/// gpui-component.
pub fn apply(window: &mut Window, cx: &mut App) {
    let dark = match crate::data::app::theme_override().as_deref() {
        Some("dark") => true,
        Some(_) => false,
        None => matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    #[cfg(windows)]
    if crate::data::app::theme_override().is_some() {
        title_bar(window, dark);
        // When the system's appearance changes, GPUI colours the bar after
        // this runs: do it again once it is done.
        window.on_next_frame(move |window, _| title_bar(window, dark));
    }
    let palette = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.set_global(palette);
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        Some(window),
        cx,
    );
    let theme = Theme::global_mut(cx);
    theme.font_size = px(TEXT);
    theme.radius = px(7.);
    // Always there, so a long page shows that it goes on.
    theme.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
    theme.background = palette.card;
    theme.primary = palette.accent;
    theme.ring = palette.accent;
    window.refresh();
}
