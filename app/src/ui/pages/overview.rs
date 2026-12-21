use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::ui::store::{Page, Store};
use crate::ui::theme::pal;
use crate::ui::widgets::*;

pub struct OverviewPage {
    store: Entity<Store>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl OverviewPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        Self {
            _sub: observe(&store, cx),
            store,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for OverviewPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let store = &self.store;
        let header = page_header(
            "Overview",
            "Global skills on this computer",
            s.loading,
            None,
            {
                let mut actions_row = vec![];
                let update_all = s
                    .library
                    .as_ref()
                    .map(|l| l.update_all.clone())
                    .unwrap_or_default();
                if !update_all.is_empty() {
                    actions_row.push(
                        button("update-all", update_all)
                            .primary()
                            .disabled(s.loading)
                            .on_click(on_store(store, |s, cx| s.update_all(cx)))
                            .into_any_element(),
                    );
                }
                actions_row.push(
                    button("refresh", "Refresh")
                        .disabled(s.loading)
                        .on_click(on_store(store, |s, cx| s.refresh(cx)))
                        .into_any_element(),
                );
                actions_row
            },
            cx,
        );
        let page = page_scroll("overview")
            .track_scroll(&self.scroll)
            .child(header);
        let Some(lib) = s.library.clone() else {
            return page.child(skeleton(4, cx));
        };
        let o = &lib.overview;
        let p = pal(cx);

        let tiles = tiles(vec![
            stat_tile(
                "t-skills",
                "Skills installed",
                o.skills.clone(),
                o.skills_note.clone(),
                Some(on_store(store, |s, cx| s.go(Page::Installed, cx))),
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-agents",
                "Agents using skills",
                o.agents.clone(),
                o.agents_note.clone(),
                Some(on_store(store, |s, cx| s.go(Page::Agents, cx))),
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-disk",
                "Disk used",
                o.disk.clone(),
                o.disk_note.clone(),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-updated",
                "Last updated",
                o.updated.clone(),
                o.updated_note.clone(),
                None,
                cx,
            )
            .into_any_element(),
        ]);

        let has_audits = s.audits.is_some();
        let attention = section(
            "Needs attention",
            "",
            vec![button("check-audits", "Check security audits")
                .busy(s.checking_audits)
                .on_click(on_store(store, move |s, cx| {
                    s.go(Page::Audits, cx);
                    if !has_audits {
                        s.check_audits(cx);
                    }
                }))
                .into_any_element()],
            cx,
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(o.attention.iter().map(|row| {
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(status_mark(row.kind, cx))
                        .child(div().flex_1().min_w_0().child(row.text.clone()))
                })),
        )
        .when(lib.health.badge > 0, |el| {
            el.child(
                div().flex().child(
                    button("open-health", "Open Health")
                        .on_click(on_store(store, |s, cx| s.go(Page::Health, cx))),
                ),
            )
        });

        let recent = section(
            "Recently updated",
            "",
            vec![button("view-installed", "View all installed")
                .on_click(on_store(store, |s, cx| s.go(Page::Installed, cx)))
                .into_any_element()],
            cx,
        )
        .child(if o.recent.is_empty() {
            muted(
                "Skills installed with the skills CLI show their update history here.",
                cx,
            )
            .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .children(o.recent.iter().enumerate().map(|(i, row)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_1p5()
                        .when(i > 0, |el| el.border_t_1().border_color(p.separator))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(strong(row.name.clone()).ellipsis())
                                .child(small(row.source.clone(), cx).ellipsis()),
                        )
                        .child(small(row.when.clone(), cx).flex_none())
                }))
                .into_any_element()
        });

        let per_agent =
            section("Skills per agent", o.per_agent_note.clone(), vec![], cx).child(bar_list(
                &o.per_agent,
                "No detected agent can see your skills yet.",
                cx,
            ));
        let per_source = section("Top sources", o.per_source_note.clone(), vec![], cx).child(
            bar_list(&o.per_source, "No skills tracked by skills.sh yet.", cx),
        );

        page.child(tiles)
            .child(columns(vec![
                attention.into_any_element(),
                recent.into_any_element(),
            ]))
            .child(columns(vec![
                per_agent.into_any_element(),
                per_source.into_any_element(),
            ]))
    }
}
