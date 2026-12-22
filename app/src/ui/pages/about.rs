//! About: the version, what is new in it, and the links every HomieLab app
//! has (updates, rating, feedback, sharing, donating, more apps).

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use std::rc::Rc;

use crate::data::about::{self, Act};
use crate::i18n::{Choice, Lang};
use crate::ui::icons::Ic;
use crate::ui::store::{Store, UpdateStep};
use crate::ui::theme::{pal, GAP};
use crate::ui::widgets::*;

pub struct AboutPage {
    store: Entity<Store>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

fn icon(act: Act) -> Ic {
    match act {
        Act::CheckUpdate => Ic::RefreshCw,
        Act::Rate => Ic::Star,
        Act::Feedback => Ic::Mail,
        Act::Share => Ic::Share,
        Act::Donate => Ic::Heart,
        Act::MoreApps => Ic::LayoutGrid,
        Act::Homepage => Ic::Globe,
    }
}

impl AboutPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        Self {
            _subs: vec![observe(&store, cx)],
            store,
            scroll: ScrollHandle::new(),
        }
    }

    fn page(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = pal(cx);
        let s = self.store.read(cx);
        let store = &self.store;

        let app = card(cx)
            .id("about-app")
            .flex()
            .items_center()
            .gap(px(GAP))
            .p(px(16.))
            .mb(px(GAP))
            .child(logo(44., cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("SkillsMate"),
                    )
                    .child(muted(t!("Version {}", about::VERSION), cx)),
            )
            .child(
                button("copy-version", t!("Copy version"))
                    .icon(Ic::Copy)
                    .quiet()
                    .on_click(on_store(store, |s, cx| s.copy_version(cx))),
            );

        let news = icon_section(
            Ic::Sparkles,
            t!("What's New"),
            "",
            // A store build doesn't point at downloads outside its store.
            s.boot
                .can_check_app_update
                .then(|| {
                    button("changelog", t!("All releases"))
                        .icon(Ic::ExternalLink)
                        .small()
                        .on_click(on_store(store, |s, cx| s.open_changelog(cx)))
                        .into_any_element()
                })
                .into_iter()
                .collect(),
            cx,
        )
        .mb(px(GAP))
        .children(s.whats_new.releases.iter().map(|release| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(strong(t!("Version {}", release.version)))
                .children(release.notes.iter().map(|note| {
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(muted("•", cx).flex_none())
                        .child(body(note.clone(), cx).flex_1().min_w_0())
                }))
        }));

        // A newer version: what it brings, and the three answers.
        let update = (!s.app_update.version.is_empty()).then(|| {
            let url = s.app_update.url.clone();
            let get = if !s.can_install {
                button("update-download", t!("Download"))
                    .icon(Ic::Download)
                    .on_click(on_store(store, move |s, cx| s.open_url(&url, cx)))
            } else {
                let (label, busy) = match s.update_step {
                    UpdateStep::Idle => (t!("Install and restart"), false),
                    UpdateStep::Downloading => (t!("Downloading…"), true),
                    UpdateStep::Ready => (t!("Restart to update"), false),
                    UpdateStep::Installing => (t!("Installing…"), true),
                };
                button("update-install", label)
                    .icon(Ic::CircleArrowUp)
                    .busy(busy)
                    .on_click(on_store(store, |s, cx| s.install_app_update(cx)))
            };
            icon_section(
                Ic::CircleArrowUp,
                t!("SkillsMate {} is available", s.app_update.version),
                "",
                vec![
                    button("update-later", t!("Later"))
                        .quiet()
                        .small()
                        .on_click(on_store(store, |s, cx| s.later_app_update(cx)))
                        .into_any_element(),
                    button("update-skip", t!("Skip this version"))
                        .quiet()
                        .small()
                        .on_click(on_store(store, |s, cx| s.skip_app_update(cx)))
                        .into_any_element(),
                    get.primary().small().into_any_element(),
                ],
                cx,
            )
            .mb(px(GAP))
            .children(s.app_update.notes.iter().map(|note| {
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(muted("•", cx).flex_none())
                    .child(body(note.clone(), cx).flex_1().min_w_0())
            }))
        });

        let rows: Vec<AnyElement> = about::rows()
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let act = row.act;
                let checking = act == Act::CheckUpdate && s.checking_app;
                let status = (act == Act::CheckUpdate && !s.app_update.status.is_empty())
                    .then(|| s.app_update.status.clone());
                div()
                    .id(("about-row", i))
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .px(px(16.))
                    .py(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.subtle))
                    .on_click({
                        let store = store.clone();
                        move |_, _, cx| store.update(cx, |s, cx| s.about(act, cx))
                    })
                    .child(sized_icon(icon(act), 16.).text_color(p.muted))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(strong(row.title))
                            .child(small(status.unwrap_or_else(|| row.note.to_owned()), cx)),
                    )
                    .when(checking, |el| el.child(spinner(cx)))
                    .child(chevron(false, cx))
                    .into_any_element()
            })
            .collect();

        let auto = s.boot.can_check_app_update.then(|| {
            let on = s.app_check;
            let store = store.clone();
            tick(
                on,
                t!("Check for a new version when SkillsMate starts, at most once a day. It asks GitHub for the latest release and sends nothing about you or your skills."),
                cx,
            )
            .id("app-check")
            .mt(px(GAP))
            .cursor_pointer()
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_app_check(!on, cx)))
        });

        let auto_download = (s.boot.can_check_app_update && s.can_install).then(|| {
            let on = s.auto_download;
            let store = store.clone();
            tick(
                on,
                t!("Download a new version in the background. It is installed when you say so."),
                cx,
            )
            .id("app-auto-download")
            .mt(px(GAP))
            .cursor_pointer()
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_auto_download(!on, cx)))
        });

        let language = {
            let store = store.clone();
            let on_change = Rc::new(move |choice: Choice, _: &mut Window, cx: &mut App| {
                store.update(cx, |s, cx| s.set_language(choice, cx));
            });
            // Each language is named in itself, whatever the app speaks.
            let options = vec![
                (Choice::System, t!("Same as the system").into(), None),
                (Choice::Is(Lang::En), "English".into(), None),
                (Choice::Is(Lang::Vi), "Tiếng Việt".into(), None),
            ];
            card(cx)
                .id("about-language")
                .flex()
                .items_center()
                .gap(px(GAP))
                .px(px(16.))
                .py(px(10.))
                .mt(px(GAP))
                .child(sized_icon(Ic::Languages, 16.).text_color(p.muted))
                .child(div().flex_1().min_w_0().child(strong(t!("Language"))))
                .child(chips("about-language", s.language, options, on_change, cx))
        };

        page_scroll("about")
            .track_scroll(&self.scroll)
            .child(page_header(
                t!("About"),
                t!("SkillsMate is free and open source, made by HomieLab"),
                false,
                None,
                vec![],
                cx,
            ))
            .child(app)
            .children(update)
            .when(!s.whats_new.releases.is_empty(), |el| el.child(news))
            .child(list_card(rows, cx))
            .child(language)
            .children(auto)
            .children(auto_download)
    }
}

impl Render for AboutPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(cx), &scroll)
    }
}
