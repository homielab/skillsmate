use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::data::actions;
use crate::data::groups::GLOBAL_SCOPE;
use crate::data::health::{CompareSide, FindingRow};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    All,
    Problems,
    Warnings,
    Tips,
}

impl Level {
    fn kind(self) -> Option<u8> {
        match self {
            Level::All => None,
            Level::Problems => Some(2),
            Level::Warnings => Some(1),
            Level::Tips => Some(4),
        }
    }
}

/// A health finding, with its fix when there is one. Shared with the detail
/// view.
pub fn finding_item(
    f: &FindingRow,
    show_skill: bool,
    extra: Option<AnyElement>,
    store: &Entity<Store>,
    cx: &App,
) -> AnyElement {
    let p = pal(cx);
    let index = f.index;
    let key = f.key.clone();
    div()
        .flex()
        .items_start()
        .gap(px(GAP))
        .py(px(10.))
        .child(status_mark(f.kind, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(strong(f.title.clone()))
                        .when(show_skill && !f.skill.is_empty(), |el| {
                            let store = store.clone();
                            el.child(
                                div()
                                    .id(("finding-skill", index))
                                    .px(px(7.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(p.border)
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.hover))
                                    .child(format!("{} ›", f.skill))
                                    .on_click(move |_, _, cx| {
                                        let key = key.clone();
                                        store.update(cx, |s, cx| s.open_skill(key, cx))
                                    }),
                            )
                        }),
                )
                .child(muted(f.detail.clone(), cx)),
        )
        .children(extra)
        .when(!f.fix_label.is_empty(), |el| {
            el.child(
                button(("fix", index), f.fix_label.clone()).on_click(on_store(
                    store,
                    move |s, cx| {
                        s.act(cx, move |st| async move {
                            actions::prepare_fix(&st, index).await.map(Some)
                        })
                    },
                )),
            )
        })
        .into_any_element()
}

/// One of two overlapping skills with what can be done about it.
fn compare_side(side: &CompareSide, id: usize, store: &Entity<Store>, cx: &App) -> Div {
    let p = pal(cx);
    let open = side.key.clone();
    let visibility = |label: &'static str, to: &'static str, n: usize| {
        let key = side.key.clone();
        button((label, id * 2 + n), label).on_click(on_store(store, move |s, cx| {
            let key = key.clone();
            s.act(cx, move |st| async move {
                actions::prepare_visibility(&st, GLOBAL_SCOPE.to_owned(), key, to.to_owned())
                    .await
                    .map(Some)
            })
        }))
    };
    let remove = side.key.clone();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(p.border)
        .child(
            div()
                .id(("compare-open", id))
                .cursor_pointer()
                .child(strong(format!("{} ›", side.name)))
                .on_click({
                    let store = store.clone();
                    move |_, _, cx| {
                        let key = open.clone();
                        store.update(cx, |s, cx| s.open_skill(key, cx))
                    }
                }),
        )
        .child(small(side.source.clone(), cx))
        .child(div().py_1().child(side.description.clone()))
        .child(muted(side.size.clone(), cx))
        .child(muted(side.tokens.clone(), cx))
        .child(muted(side.usage.clone(), cx))
        .child(muted(side.agents.clone(), cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .pt_2()
                .when(side.claude, |el| {
                    el.child(visibility(t!("Name only"), "name-only", 0))
                        .child(visibility(t!("Turn off"), "off", 1))
                })
                .child(
                    button(("compare-remove", id), t!("Remove…"))
                        .icon(Ic::Trash)
                        .on_click(on_store(store, move |s, cx| {
                            let key = remove.clone();
                            s.act(cx, move |st| async move {
                                actions::prepare_remove(&st, key).await.map(Some)
                            })
                        })),
                ),
        )
}

/// Rows split by hairlines, without a card.
fn divided(rows: Vec<AnyElement>, cx: &App) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .flex_col()
        .children(rows.into_iter().enumerate().map(move |(i, row)| {
            div()
                .when(i > 0, |el| el.border_t_1().border_color(p.separator))
                .child(row)
        }))
}

pub struct HealthPage {
    store: Entity<Store>,
    level: Level,
    /// The overlap being compared: both skills' names.
    compare: Option<(String, String)>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl HealthPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        Self {
            _sub: observe(&store, cx),
            store,
            level: Level::All,
            compare: None,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for HealthPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(window, cx), &scroll)
    }
}

impl HealthPage {
    fn page(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.store.read(cx);
        let store = &self.store;
        let page = page_scroll("health").track_scroll(&self.scroll);
        let Some(lib) = s.library.clone() else {
            return page
                .child(page_header(t!("Health"), "", true, None, vec![], cx))
                .child(skeleton(4, cx));
        };
        let h = &lib.health;
        let checking = s.checking_updates;

        let header = page_header(
            t!("Health"),
            h.summary.clone(),
            s.loading || checking,
            None,
            vec![button("refresh", t!("Refresh"))
                .icon(Ic::RefreshCw)
                .disabled(s.loading)
                .on_click(on_store(store, |s, cx| s.refresh(cx)))
                .into_any_element()],
            cx,
        );

        let tiles = tiles(vec![
            stat_tile(
                "t-problems",
                Ic::CircleAlert,
                t!("Problems"),
                h.problems.to_string(),
                t!("Broken or not loading"),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-warnings",
                Ic::TriangleAlert,
                t!("Warnings"),
                h.warnings.to_string(),
                t!("Working, but not as intended"),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-tips",
                Ic::Lightbulb,
                t!("Tips"),
                h.tips.to_string(),
                t!("Ways to improve"),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-startup",
                Ic::Zap,
                t!("Loaded every session"),
                h.startup.clone(),
                h.startup_note.clone(),
                None,
                cx,
            )
            .into_any_element(),
        ]);

        let checked = !h.updates_status.is_empty();
        let updates = section(
            t!("Updates"),
            if checking {
                t!("Checking…").to_owned()
            } else {
                h.updates_status.clone()
            },
            vec![button(
                "check-updates",
                if checked {
                    t!("Check again")
                } else {
                    t!("Check for updates")
                },
            ).icon(Ic::RefreshCw)
            .variant(if checked {
                Variant::Default
            } else {
                Variant::Primary
            })
            .busy(checking)
            .on_click(on_store(store, |s, cx| s.check_updates(cx)))
            .into_any_element()],
            cx,
        )
        .child(if h.updates.is_empty() {
            muted(h.updates_note.clone(), cx)
            .into_any_element()
        } else {
            divided(
                h.updates
                    .iter()
                    .enumerate()
                    .map(|(i, u)| {
                        let (k1, k2) = (u.key.clone(), u.key.clone());
                        let updating = s.updating.contains(&u.key);
                        let mut meta = u.source.clone();
                        if !u.summary.is_empty() {
                            meta.push_str(" · ");
                            meta.push_str(&u.summary);
                        }
                        div()
                            .flex()
                            .items_center()
                            .gap(px(GAP))
                            .py(px(10.))
                            .child(status_mark(u.kind, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(strong(u.name.clone()).ellipsis())
                                            .child(div().flex_none().child(u.label.clone())),
                                    )
                                    .child(small(meta, cx).ellipsis()),
                            )
                            .child(
                                button(("what-changed", i), t!("What changed"))
                                    .ghost()
                                    .on_click(on_store(store, move |s, cx| {
                                        s.open_skill(k1.clone(), cx)
                                    })),
                            )
                            .child(
                                button(("update", i), if updating { t!("Checking…") } else { t!("Update") })
                                    .icon(Ic::CircleArrowUp)
                                    .primary()
                                    .busy(updating)
                                    .on_click(on_store(store, move |s, cx| {
                                        s.update_skill(k2.clone(), cx)
                                    })),
                            )
                            .into_any_element()
                    })
                    .collect(),
                cx,
            )
            .into_any_element()
        })
        .child({
            let on = store.read(cx).auto_check;
            let store = store.clone();
            tick(
                on,
                t!("Check when SkillsMate starts, at most once a day. Sends the names of your skills.sh skills to skills.sh."),
                cx,
            )
            .id("auto-check")
            .cursor_pointer()
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_auto_check(!on, cx)))
        });

        let counts = [
            (Level::All, t!("All"), h.findings.len()),
            (Level::Problems, t!("Problems"), h.problems),
            (Level::Warnings, t!("Warnings"), h.warnings),
            (Level::Tips, t!("Tips"), h.tips),
        ];
        let levels: Vec<_> = counts
            .iter()
            .filter(|(l, _, n)| *l == Level::All || *n > 0)
            .map(|(l, label, n)| (*l, SharedString::from(*label), Some(*n)))
            .collect();
        let level = if levels.iter().any(|(l, _, _)| *l == self.level) {
            self.level
        } else {
            Level::All
        };
        let this = cx.entity().downgrade();
        let on_level = Rc::new(move |l: Level, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.level = l;
                cx.notify();
            })
            .ok();
        });
        let mut actions_row = vec![];
        if levels.len() > 1 {
            actions_row.push(chips("levels", level, levels, on_level, cx).into_any_element());
        }

        let p = pal(cx);
        let broken = h.broken_links;
        let findings: Vec<AnyElement> =
            h.findings
                .iter()
                .filter(|f| level.kind().is_none_or(|k| f.kind == k))
                .map(|f| {
                    let Some(sides) = &f.compare else {
                        return finding_item(f, true, None, store, cx);
                    };
                    let pair = (f.key.clone(), f.other.clone());
                    let open = self.compare.as_ref() == Some(&pair);
                    let this = cx.entity().downgrade();
                    let toggle = button(
                        ("compare", f.index),
                        if open { t!("Hide") } else { t!("Compare") },
                    )
                    .on_click(Rc::new(move |_: &mut Window, cx: &mut App| {
                        let pair = pair.clone();
                        this.update(cx, |this, cx| {
                            this.compare = (!open).then_some(pair);
                            cx.notify();
                        })
                        .ok();
                    }))
                    .into_any_element();
                    let row = finding_item(f, true, Some(toggle), store, cx);
                    if !open {
                        return row;
                    }
                    div()
                        .child(row)
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(GAP))
                                .pb(px(GAP))
                                .children(sides.iter().enumerate().map(|(n, side)| {
                                    compare_side(side, f.index * 2 + n, store, cx)
                                })),
                        )
                        .into_any_element()
                })
                .collect();
        let findings_section = icon_section(Ic::HeartPulse, t!("Findings"), "", actions_row, cx)
            .when(broken > 1, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .bg(p.subtle)
                        .child(
                            div()
                                .flex_1()
                                .child(t!("{} links point to skills that no longer exist.", broken)),
                        )
                        .child(
                            button("fix-all", t!("Remove all {}", broken)).on_click(on_store(
                                store,
                                |s, cx| {
                                    s.act(cx, |st| async move {
                                        actions::prepare_fix_all_links(&st).await.map(Some)
                                    })
                                },
                            )),
                        ),
                )
            })
            .child(if h.findings.is_empty() {
                muted(
                    t!("Nothing to report. Your skills follow the Agent Skills spec and every agent can see them."),
                    cx,
                )
                .into_any_element()
            } else {
                divided(findings, cx).into_any_element()
            });

        page.child(header)
            .child(tiles)
            .child(div().mb(px(GAP)).child(updates))
            .child(findings_section)
    }
}
