use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::data::state::plural;
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{GAP, PAD};
use crate::ui::widgets::*;

pub struct AuditsPage {
    store: Entity<Store>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl AuditsPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        Self {
            _sub: observe(&store, cx),
            store,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for AuditsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let store = &self.store;
        let audits = s.audits.clone();
        let count = s.library.as_ref().map_or(0, |l| l.skills.len());
        let subtitle = if s.checking_audits {
            t!("Checking {}…", plural(count, "skill", "skills"))
        } else {
            audits.as_ref().map_or_else(
                || t!("Checks your installed skills against skills.sh security audits").to_owned(),
                |a| a.status.clone(),
            )
        };
        let header = page_header(
            t!("Security audits"),
            subtitle,
            s.checking_audits,
            None,
            vec![
                button("all-audits", t!("All audits"))
                    .icon(Ic::ShieldCheck)
                    .ghost()
                    .on_click(on_store(store, |s, cx| {
                        s.open_url("https://www.skills.sh/audits", cx)
                    }))
                    .into_any_element(),
                button(
                    "check",
                    if audits.is_some() {
                        t!("Check again")
                    } else {
                        t!("Check my skills")
                    },
                )
                .icon(Ic::ShieldCheck)
                .variant(if audits.is_some() {
                    Variant::Default
                } else {
                    Variant::Primary
                })
                .disabled(s.checking_audits)
                .on_click(on_store(store, |s, cx| s.check_audits(cx)))
                .into_any_element(),
            ],
            cx,
        );
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(header);

        let Some(a) = audits.filter(|a| !a.rows.is_empty()) else {
            return page.child(empty_state(Ic::ShieldCheck,
                if s.audits.is_some() {
                    t!("No skills to audit")
                } else {
                    t!("Check your skills for security issues")
                },
                t!("skills.sh partners (Gen Agent Trust Hub, Socket, Snyk and others) audit published skills. Checking sends the names and sources of your installed skills to skills.sh."),
                vec![],
                cx,
            ));
        };

        let rows = a
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let url = row.url.clone();
                div()
                    .flex()
                    .items_start()
                    .gap(px(GAP))
                    .px(px(16.))
                    .py(px(12.))
                    .child(status_mark(row.kind, cx))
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
                                    .items_baseline()
                                    .gap_2()
                                    .child(strong(row.name.clone()).ellipsis())
                                    .child(small(row.source.clone(), cx).ellipsis()),
                            )
                            .when(!row.detail.is_empty(), |el| {
                                el.child(body(row.detail.clone(), cx))
                            }),
                    )
                    .child(strong(row.label.clone()).flex_none())
                    .when(!url.is_empty(), |el| {
                        el.child(
                            button(("details", i), t!("Details"))
                                .ghost()
                                .small()
                                .on_click(on_store(store, move |s, cx| s.open_url(&url, cx))),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        page.child(scrolled_part(
            div()
                .id("audits-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(list_card(rows, cx)),
            &self.scroll,
        ))
    }
}
