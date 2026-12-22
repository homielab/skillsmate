use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{load, observe};
use crate::data::explore::{self, CardList};
use crate::ui::icons::Ic;
use crate::ui::store::{Page, Store};
use crate::ui::theme::{pal, GAP};
use crate::ui::widgets::*;

pub struct OverviewPage {
    store: Entity<Store>,
    scroll: ScrollHandle,
    /// The user asked for suggestions; nothing is loaded before that.
    suggest: bool,
    /// Popular official skills for the welcome.
    starters: Option<Result<CardList, String>>,
    starters_task: Option<Task<()>>,
    revision: usize,
    _subs: Vec<Subscription>,
}

impl OverviewPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            observe(&store, cx),
            cx.observe(&store, |this: &mut Self, store, cx| {
                // "Installed" marks follow the library.
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.starters = None;
                    this.starters_task = None;
                }
                this.load_starters(cx);
            }),
        ];
        let revision = store.read(cx).revision;
        Self {
            store,
            scroll: ScrollHandle::new(),
            suggest: false,
            starters: None,
            starters_task: None,
            revision,
            _subs: subs,
        }
    }

    fn load_starters(&mut self, cx: &mut Context<Self>) {
        let empty = self
            .store
            .read(cx)
            .library
            .as_ref()
            .is_some_and(|l| l.overview.welcome.is_some());
        if !self.suggest || !empty || self.starters.is_some() || self.starters_task.is_some() {
            return;
        }
        self.starters_task = Some(load(
            &self.store,
            cx,
            |st| async move { explore::starters(&st).await },
            |this, result, _| {
                this.starters_task = None;
                this.starters = Some(result);
            },
        ));
    }

    /// Loads the suggestions, or tries again after a failure.
    fn show_suggestions(&mut self, cx: &mut Context<Self>) {
        self.suggest = true;
        self.starters = None;
        self.load_starters(cx);
        cx.notify();
    }

    fn welcome(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let s = self.store.read(cx);
        let w = s.library.as_ref()?.overview.welcome.clone()?;
        let store = &self.store;
        let ask = |note: String, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(GAP))
                .child(muted(note, cx).flex_1().min_w_0())
                .child(
                    button("show-suggestions", label)
                        .icon(Ic::Sparkles)
                        .primary()
                        .on_click(listen(cx, |this, _, cx| this.show_suggestions(cx))),
                )
                .into_any_element()
        };
        let picks = match &self.starters {
            None if !self.suggest => ask(
                t!("See a few popular official skills to start with. This loads a list from skills.sh.")
                    .into(),
                t!("Show suggestions"),
            ),
            None => skeleton(3, cx).into_any_element(),
            Some(Err(e)) => ask(e.clone(), t!("Try again")),
            Some(Ok(list)) if list.rows.is_empty() => {
                muted(t!("No popular skills to suggest right now."), cx).into_any_element()
            }
            Some(Ok(list)) => list_card(
                list.rows
                    .iter()
                    .map(|c| skill_card_row(c, store, cx))
                    .collect(),
                cx,
            )
            .into_any_element(),
        };
        let mut actions = vec![button("open-discover", t!("Open Discover"))
            .icon(Ic::Compass)
            .on_click(on_store(store, |s, cx| s.go(Page::Discover, cx)))
            .into_any_element()];
        if w.no_agent.is_some() {
            actions.push(
                button("open-agents", t!("See all agents"))
                    .icon(Ic::Bot)
                    .on_click(on_store(store, |s, cx| s.go(Page::Agents, cx)))
                    .into_any_element(),
            );
        }
        Some(
            icon_section(Ic::Sparkles, t!("Welcome to SkillsMate"), "", actions, cx)
                .mb(px(GAP))
                .child(body(w.text, cx))
                .child(strong(w.agents))
                .when_some(w.no_agent, |el, note| el.child(muted(note, cx)))
                .when(self.suggest, |el| {
                    el.child(small(t!("Popular official skills"), cx))
                })
                .child(picks)
                .into_any_element(),
        )
    }
}

impl Render for OverviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(window, cx), &scroll)
    }
}

impl OverviewPage {
    fn page(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = self.store.read(cx);
        let store = &self.store;
        let header = page_header(
            t!("Overview"),
            t!("Global skills on this computer"),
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
                            .icon(Ic::CircleArrowUp)
                            .primary()
                            .disabled(s.loading)
                            .on_click(on_store(store, |s, cx| s.update_all(cx)))
                            .into_any_element(),
                    );
                }
                actions_row.push(
                    button("refresh", t!("Refresh"))
                        .icon(Ic::RefreshCw)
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
                Ic::Package,
                t!("Skills installed"),
                o.skills.clone(),
                o.skills_note.clone(),
                Some(on_store(store, |s, cx| s.go(Page::Installed, cx))),
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-agents",
                Ic::Bot,
                t!("Agents using skills"),
                o.agents.clone(),
                o.agents_note.clone(),
                Some(on_store(store, |s, cx| s.go(Page::Agents, cx))),
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-startup",
                Ic::Zap,
                t!("Loaded at session start"),
                o.startup.clone(),
                o.startup_note.clone(),
                Some(on_store(store, |s, cx| s.go(Page::Visibility, cx))),
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-updated",
                Ic::Clock,
                t!("Last updated"),
                o.updated.clone(),
                o.updated_note.clone(),
                None,
                cx,
            )
            .into_any_element(),
        ]);

        let has_audits = s.audits.is_some();
        let attention = icon_section(
            Ic::CircleAlert,
            t!("Needs attention"),
            "",
            vec![button("check-audits", t!("Check security audits"))
                .icon(Ic::ShieldCheck)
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
                    button("open-health", t!("Open Health"))
                        .icon(Ic::HeartPulse)
                        .on_click(on_store(store, |s, cx| s.go(Page::Health, cx))),
                ),
            )
        });

        let recent = icon_section(
            Ic::Clock,
            t!("Recently updated"),
            "",
            vec![button("view-installed", t!("View all installed"))
                .icon(Ic::Package)
                .on_click(on_store(store, |s, cx| s.go(Page::Installed, cx)))
                .into_any_element()],
            cx,
        )
        .child(if o.recent.is_empty() {
            muted(
                t!("Skills installed with the skills CLI show their update history here."),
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

        let per_agent = icon_section(
            Ic::Bot,
            t!("Skills per agent"),
            o.per_agent_note.clone(),
            vec![],
            cx,
        )
        .child(bar_list(
            &o.per_agent,
            t!("No detected agent can see your skills yet."),
            cx,
        ));
        let per_source = icon_section(
            Ic::GitBranch,
            t!("Sources"),
            o.per_source_note.clone(),
            vec![],
            cx,
        )
        .child(bar_list(&o.per_source, t!("No skills installed yet."), cx));

        if let Some(welcome) = self.welcome(cx) {
            // Nothing is installed, so the charts would be empty.
            return page.child(welcome).child(tiles).child(attention);
        }
        page.child(tiles)
            .child(columns(vec![attention, recent]))
            .child(columns(vec![per_agent, per_source]))
    }
}
