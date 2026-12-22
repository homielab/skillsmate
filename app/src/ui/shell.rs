//! The window: sidebar, the open page, and the overlays above them.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::icons::Ic;
use super::overlays::{self, AccessScreen, CommandPalette};
use super::pages;
use super::store::{page_label, pages, Page, PreviewOf, Store, NAV};
use super::theme::{self, pal};
use super::widgets::*;
use super::{
    Back as BackAction, Page1, Page2, Page3, Page4, Page5, Page6, Page7, Page8, Page9, Rescan,
    TogglePalette,
};
use crate::data::state::AppState;
use crate::i18n::{tr, Lang};

/// The sidebar's icon for a page.
fn page_icon(page: Page) -> Ic {
    match page {
        Page::Overview => Ic::LayoutDashboard,
        Page::Installed => Ic::Package,
        Page::Projects => Ic::Folders,
        Page::Plugins => Ic::Puzzle,
        Page::Visibility => Ic::Eye,
        Page::Health => Ic::HeartPulse,
        Page::Audits => Ic::ShieldCheck,
        Page::Discover => Ic::Compass,
        Page::Official => Ic::BadgeCheck,
        Page::Topics => Ic::Tags,
        Page::Agents => Ic::Bot,
        Page::Groups => Ic::Layers,
        Page::Backups => Ic::Archive,
        Page::About => Ic::Info,
    }
}

pub struct Shell {
    store: Entity<Store>,
    focus: FocusHandle,
    /// Pages stay alive once visited, so filters, searches and scroll
    /// positions survive moving around.
    views: HashMap<Page, AnyView>,
    /// The language those pages were made in.
    lang: Lang,
    /// The detail view and the skill it shows.
    detail: Option<(String, AnyView)>,
    preview: Option<(PreviewOf, AnyView)>,
    palette: Option<Entity<CommandPalette>>,
    access: Option<Entity<AccessScreen>>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|_| Store::new(state));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| theme::apply(window, cx)),
        ];
        let mut shell = Self {
            store,
            focus,
            views: HashMap::new(),
            lang: crate::i18n::lang(),
            detail: None,
            preview: None,
            palette: None,
            access: None,
            _subscriptions: subscriptions,
        };
        if shell.store.read(cx).boot.needs_access {
            let home = shell.store.read(cx).boot.access_home.clone();
            let state = shell.store.read(cx).state.clone();
            let this = cx.entity().downgrade();
            shell.access = Some(cx.new(|_| {
                AccessScreen::new(
                    home,
                    state,
                    handler(move |window, cx| {
                        this.update(cx, |this, cx| this.start(window, cx)).ok();
                    }),
                )
            }));
        } else {
            shell.start(window, cx);
        }
        shell
    }

    /// Home folder access is settled: scan and check for a new version.
    fn start(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.access = None;
        self.store.update(cx, |s, cx| {
            s.boot = crate::data::app::bootstrap(&s.state);
            s.refresh(cx);
            s.watch(cx);
            s.start_auto_check(cx);
            s.start_about(cx);
            // Debug builds: `SKILLSMATE_OPEN=<page>` or `skill:<name>` opens
            // it at start, for checking a page without clicking to it.
            #[cfg(debug_assertions)]
            if let Ok(open) = std::env::var("SKILLSMATE_OPEN") {
                // `preview:<owner>/<repo>/<slug>` reads one from skills.sh.
                if let Some((source, slug)) = open
                    .strip_prefix("preview:")
                    .and_then(|p| p.rsplit_once('/'))
                {
                    s.open_preview(
                        PreviewOf {
                            source: source.to_owned(),
                            slug: slug.to_owned(),
                            url: String::new(),
                            official: false,
                        },
                        cx,
                    );
                    return;
                }
                match open.strip_prefix("skill:") {
                    Some(key) => s.open_skill(key, cx),
                    None => {
                        if let Some((page, _)) =
                            pages().find(|(_, l)| l.eq_ignore_ascii_case(&open))
                        {
                            s.go(page, cx);
                        }
                    }
                }
            }
        });
    }

    fn view(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(v) = self.views.get(&page) {
            return v.clone();
        }
        let v = pages::make(page, &self.store, window, cx);
        self.views.insert(page, v.clone());
        v
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.focus.focus(window, cx);
        } else if self.access.is_none() {
            let this = cx.entity().downgrade();
            self.palette = Some(cx.new(|cx| {
                CommandPalette::new(
                    self.store.clone(),
                    handler(move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.palette = None;
                            this.focus.focus(window, cx);
                            cx.notify();
                        })
                        .ok();
                    }),
                    window,
                    cx,
                )
            }));
        }
        cx.notify();
    }

    fn go_index(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some((page, _)) = pages().nth(i) {
            self.store.update(cx, |s, cx| s.go(page, cx));
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.toggle_palette(window, cx);
            return;
        }
        self.store.update(cx, |s, cx| {
            if s.dialog.is_some() {
                s.dismiss_dialog(cx);
            } else if s.skill.is_some() && !s.editing {
                s.close_skill(cx);
            } else if s.skill.is_none() && s.preview.is_some() {
                s.close_preview(cx);
            }
        });
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let s = self.store.read(cx);
        let current = (s.skill.is_none() && s.preview.is_none()).then_some(s.page);
        let selected = s.page;
        let boot = &s.boot;
        let mac = boot.mac;
        let palette_open = cx.listener(|this, _, window, cx| this.toggle_palette(window, cx));

        let nav = div()
            .id("nav")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .gap_3()
            .children(NAV.iter().map(|(group, items)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_px()
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.muted)
                            .child(tr(group)),
                    )
                    .children(items.iter().map(|(page, label)| {
                        let page = *page;
                        let on = page == selected;
                        let badge = s.badge(page);
                        let store = self.store.clone();
                        div()
                            .id(SharedString::from(format!("nav-{label}")))
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(28.))
                            .px_2()
                            .rounded(px(7.))
                            .cursor_pointer()
                            .when(on, |el| el.bg(p.selected))
                            .when(!on, |el| el.hover(move |s| s.bg(p.hover)))
                            .when(current == Some(page), |el| {
                                el.font_weight(FontWeight::MEDIUM)
                            })
                            .child(sized_icon(page_icon(page), 15.).text_color(if on {
                                p.text
                            } else {
                                p.muted
                            }))
                            .child(div().flex_1().ellipsis().child(tr(label)))
                            .when(!badge.is_empty(), |el| {
                                el.child(
                                    div()
                                        .px(px(6.))
                                        .rounded_full()
                                        .bg(p.subtle)
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(badge),
                                )
                            })
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.go(page, cx)))
                    }))
            }));

        let mut foot = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .border_t_1()
            .border_color(p.separator)
            .text_size(px(12.))
            .text_color(p.muted)
            .child(t!("SkillsMate {}", boot.version));
        if !s.app_update.status.is_empty() {
            foot = foot.child(s.app_update.status.clone());
        }
        if !boot.online {
            foot = foot.child(t!("Online features are unavailable."));
        }
        if boot.can_check_app_update {
            let b = if !s.app_update.url.is_empty() {
                let url = s.app_update.url.clone();
                button("app-download", t!("Download"))
                    .icon(Ic::Download)
                    .primary()
                    .small()
                    .on_click(on_store(&self.store, move |s, cx| s.open_url(&url, cx)))
            } else {
                button(
                    "app-check",
                    if s.checking_app {
                        t!("Checking…")
                    } else {
                        t!("Check for updates")
                    },
                )
                .small()
                .icon(Ic::RefreshCw)
                .busy(s.checking_app)
                .on_click(on_store(&self.store, |s, cx| s.check_app(true, cx)))
            };
            foot = foot.child(div().flex().mt_1().child(b));
        }

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(220.))
            .h_full()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.separator)
            .child(drag_strip("drag-sidebar"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pt_2()
                    .pb_3()
                    .child(logo(28., cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(strong("SkillsMate"))
                            .child(small(t!("for skills.sh"), cx)),
                    ),
            )
            .child(
                div().px_3().pb_3().child(
                    div()
                        .id("palette-open")
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(28.))
                        .px_2()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.card)
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(p.muted))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(hint_icon(Ic::Search, cx))
                                .child(t!("Go to…")),
                        )
                        .child(div().text_size(px(11.)).child(if mac {
                            "⌘K"
                        } else {
                            t!("Ctrl K")
                        }))
                        .on_click(palette_open),
                ),
            )
            .child(nav)
            .child(foot)
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let font = gpui_kit::component::Theme::global(cx).font_family.clone();
        let root = div()
            .size_full()
            .relative()
            .flex()
            .bg(p.window)
            .text_color(p.text)
            .text_size(px(theme::TEXT))
            .font_family(font)
            .line_height(relative(1.45));

        if let Some(access) = &self.access {
            return root.child(access.clone());
        }

        let (page, skill, preview) = {
            let s = self.store.read(cx);
            (s.page, s.skill.clone(), s.preview.clone())
        };
        if preview.is_none() {
            self.preview = None;
        }
        // Pages keep texts they made (placeholders, loaded lists): after a
        // change of language they are made again.
        if self.lang != crate::i18n::lang() {
            self.lang = crate::i18n::lang();
            self.views.clear();
            self.detail = None;
            self.preview = None;
        }
        let content: AnyView = match skill {
            Some(key) => {
                let reuse = matches!(&self.detail, Some((k, _)) if *k == key);
                if !reuse {
                    let back = if preview.is_some() {
                        t!("Preview")
                    } else {
                        page_label(page)
                    };
                    let v = pages::detail(key.clone(), back, &self.store, window, cx);
                    self.detail = Some((key, v));
                }
                self.detail
                    .as_ref()
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| self.view(page, window, cx))
            }
            None => {
                self.detail = None;
                match (preview, &self.preview) {
                    (Some(of), Some((shown, v))) if of == *shown => v.clone(),
                    (Some(of), _) => {
                        let v = pages::preview(of.clone(), page_label(page), &self.store, cx);
                        self.preview = Some((of, v.clone()));
                        v
                    }
                    (None, _) => self.view(page, window, cx),
                }
            }
        };

        let s = self.store.read(cx);
        let toast = s.toast.clone();
        let dialog = s.dialog.clone();
        let skill_menu = s.skill_menu.clone();

        root.key_context("Shell")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &TogglePalette, window, cx| this.toggle_palette(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Rescan, _, cx| this.store.update(cx, |s, cx| s.refresh(cx))),
            )
            .on_action(cx.listener(|this, _: &BackAction, window, cx| this.back(window, cx)))
            .on_action(cx.listener(|this, _: &Page1, _, cx| this.go_index(0, cx)))
            .on_action(cx.listener(|this, _: &Page2, _, cx| this.go_index(1, cx)))
            .on_action(cx.listener(|this, _: &Page3, _, cx| this.go_index(2, cx)))
            .on_action(cx.listener(|this, _: &Page4, _, cx| this.go_index(3, cx)))
            .on_action(cx.listener(|this, _: &Page5, _, cx| this.go_index(4, cx)))
            .on_action(cx.listener(|this, _: &Page6, _, cx| this.go_index(5, cx)))
            .on_action(cx.listener(|this, _: &Page7, _, cx| this.go_index(6, cx)))
            .on_action(cx.listener(|this, _: &Page8, _, cx| this.go_index(7, cx)))
            .on_action(cx.listener(|this, _: &Page9, _, cx| this.go_index(8, cx)))
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(drag_strip("drag-main"))
                    .child(div().flex_1().min_h_0().child(content))
                    .when_some(toast, |el, t| el.child(overlays::toast(t, &self.store, cx))),
            )
            .when_some(skill_menu, |el, links| {
                el.child(overlays::skill_menu(links, &self.store, cx))
            })
            .when_some(dialog, |el, d| {
                el.child(overlays::confirm_dialog(d, &self.store, cx))
            })
            .when_some(self.palette.clone(), |el, palette| {
                el.child(overlays::scrim_top(palette, cx))
            })
    }
}
