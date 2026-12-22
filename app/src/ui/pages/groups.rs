//! Projects, Plugins and Visibility: skills outside the global folders,
//! grouped by the project or Claude Code plugin they belong to, and what
//! Claude Code lists of them in each place.

use std::collections::HashMap;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::data::actions;
use crate::data::groups::{GroupList, GroupSkill, SkillGroup};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP, PAD, RADIUS};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Projects,
    Plugins,
    Visibility,
}

struct Texts {
    title: &'static str,
    placeholder: &'static str,
    empty_title: &'static str,
    empty_message: &'static str,
    /// Groups show their skills only when asked, once there are more than
    /// a few of them.
    folded: bool,
}

impl Kind {
    fn texts(self) -> Texts {
        match self {
            Kind::Projects => Texts {
                title: t!("Projects"),
                placeholder: t!("Filter projects and skills"),
                empty_title: t!("No project skills"),
                empty_message: t!("Skills inside a project folder, such as .claude/skills or .agents/skills, show up here once you have opened that project in Claude Code or Codex."),
                folded: true,
            },
            Kind::Plugins => Texts {
                title: t!("Plugins"),
                placeholder: t!("Filter plugins and skills"),
                empty_title: t!("No plugin skills"),
                empty_message: t!("Claude Code plugins can bring their own skills, which load in every session while the plugin is enabled. None are installed."),
                folded: false,
            },
            Kind::Visibility => Texts {
                title: t!("Visibility"),
                placeholder: t!("Filter places and skills"),
                empty_title: t!("Nothing to list"),
                empty_message: t!("Claude Code tells the model each skill's name and description at the start of a session, within a fixed budget. Once Claude Code has skills, this page shows whether they all fit."),
                folded: true,
            },
        }
    }

    /// What a group of this page is: a project, a plugin, a place.
    fn icon(self) -> Ic {
        match self {
            Kind::Projects => Ic::Folder,
            Kind::Plugins => Ic::Puzzle,
            Kind::Visibility => Ic::Eye,
        }
    }

    fn list(self, store: &Store) -> Option<GroupList> {
        let lib = store.library.as_ref()?;
        Some(match self {
            Kind::Projects => lib.projects.clone(),
            Kind::Plugins => lib.plugins.clone(),
            Kind::Visibility => lib.listing.clone(),
        })
    }
}

/// How Claude Code can list a skill.
const STATES: [(&str, &str); 3] = [
    ("on", tk!("In full")),
    ("name-only", tk!("Name only")),
    ("off", tk!("Off")),
];

pub struct GroupsPage {
    kind: Kind,
    store: Entity<Store>,
    query: Entity<InputState>,
    /// Groups the user opened (true) or closed, by id; the others are as
    /// they start.
    chosen: HashMap<String, bool>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl GroupsPage {
    pub fn new(
        kind: Kind,
        store: Entity<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = search_input(kind.texts().placeholder, window, cx);
        Self {
            _subs: vec![observe(&store, cx), on_input_change(&query, cx, |_, _| {})],
            kind,
            store,
            query,
            chosen: HashMap::new(),
            scroll: ScrollHandle::new(),
        }
    }

    fn group(
        &self,
        index: usize,
        g: &SkillGroup,
        folded: bool,
        filtering: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = pal(cx);
        let store = &self.store;
        // Long lists start closed, except where something needs attention.
        let starts_open = !folded || g.warn;
        // A filter shows what it matched, whatever was closed before.
        let open = filtering || self.chosen.get(&g.id).copied().unwrap_or(starts_open);
        let id = g.id.clone();
        let toggle = listen(cx, move |this, _, cx| {
            this.chosen.insert(id.clone(), !open);
            cx.notify();
        });

        let mut actions_row = vec![];
        if !g.bulk.is_empty() {
            let scope = g.scope.clone();
            actions_row.push(
                button(("bulk", index), g.bulk.clone())
                    .primary()
                    .on_click(on_store(store, move |s, cx| {
                        let scope = scope.clone();
                        s.act(cx, move |st| async move {
                            actions::prepare_trim(&st, scope).await.map(Some)
                        })
                    }))
                    .into_any_element(),
            );
        }
        // The whole head opens and closes the group.
        let has_skills = !g.skills.is_empty();
        let can_fold = has_skills && !filtering;
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(sized_icon(self.kind.icon(), 15.).text_color(p.muted))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .ellipsis()
                            .child(g.title.clone()),
                    )
                    .when(!g.pill.is_empty(), |el| {
                        el.child(pill(
                            g.pill.clone(),
                            if g.warn { Tone::Warn } else { Tone::Plain },
                            cx,
                        ))
                    }),
            )
            .child(small(g.place.clone(), cx).font_family(mono(cx)).ellipsis())
            .child(div().text_size(px(12.)).child(g.summary.clone()))
            .when(!g.agents.is_empty(), |el| {
                el.child(small(g.agents.clone(), cx).ellipsis())
            })
            .children(g.problems.iter().map(|pr| {
                div()
                    .text_size(px(12.))
                    .text_color(p.text)
                    .child(format!("• {pr}"))
            }))
            .when(!actions_row.is_empty(), |el| {
                el.child(div().flex().gap_2().mt_2().children(actions_row))
            });
        let skills = open && has_skills;
        let head = div()
            .id(("group-head", index))
            .flex()
            .items_start()
            .gap_2()
            .p(px(16.))
            .rounded_t(px(RADIUS - 1.))
            .when(!skills, |el| el.rounded_b(px(RADIUS - 1.)))
            .when(can_fold, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(p.subtle))
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .child(div().flex_none().pt(px(5.)).child(chevron(open, cx)))
            })
            .child(text);

        card(cx)
            .flex()
            .flex_col()
            .mb(px(GAP))
            .when(g.off, |el| el.opacity(0.75))
            .child(head)
            .when(skills, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .border_t_1()
                        .border_color(p.separator)
                        .children(
                            g.skills
                                .iter()
                                .enumerate()
                                .map(|(i, s)| self.skill_row(index, i, &g.scope, s, cx)),
                        ),
                )
            })
            .into_any_element()
    }

    fn skill_row(
        &self,
        group: usize,
        i: usize,
        scope: &str,
        s: &GroupSkill,
        cx: &App,
    ) -> AnyElement {
        let p = pal(cx);
        div()
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(16.))
            .py(px(10.))
            .when(i > 0, |el| el.border_t_1().border_color(p.separator))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(strong(s.name.clone()).ellipsis())
                    .child(
                        body(s.description.clone(), cx)
                            .line_clamp(2)
                            .text_ellipsis(),
                    )
                    .when(!s.note.is_empty(), |el| {
                        el.child(small(s.note.clone(), cx).ellipsis())
                    })
                    .when(!s.path.is_empty(), |el| {
                        el.child(path_line(s.path.clone(), cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(small(s.tokens.clone(), cx))
                    .when_some(s.project.clone(), |el, ps| {
                        let (dir, key) = (ps.dir.clone(), ps.key.clone());
                        // Removing asks first, so it needn't shout from
                        // every row.
                        el.when(ps.updatable, |el| {
                            el.child(
                                button(
                                    SharedString::from(format!("pupd-{group}-{i}")),
                                    t!("Update"),
                                )
                                .small()
                                .on_click(on_store(
                                    &self.store,
                                    move |s, cx| {
                                        s.update_project_skill(dir.clone(), key.clone(), cx)
                                    },
                                )),
                            )
                        })
                        .child(
                            button(
                                SharedString::from(format!("prm-{group}-{i}")),
                                t!("Remove…"),
                            )
                            .small()
                            .quiet()
                            .on_click(on_store(
                                &self.store,
                                move |s, cx| {
                                    s.remove_project_skill(ps.dir.clone(), ps.key.clone(), cx)
                                },
                            )),
                        )
                    })
                    .when_some(s.control.as_ref(), |el, control| {
                        el.child(self.visibility_control(
                            group,
                            i,
                            scope,
                            &control.skill,
                            control.state,
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// A three-way switch: listed in full, name only, off.
    fn visibility_control(
        &self,
        group: usize,
        i: usize,
        scope: &str,
        skill: &str,
        state: &str,
        cx: &App,
    ) -> Div {
        let p = pal(cx);
        div()
            .flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(p.subtle)
            .border_1()
            .border_color(p.border)
            .children(STATES.iter().enumerate().map(|(n, (id, label))| {
                let on = *id == state;
                let (scope, skill, to) = (scope.to_owned(), skill.to_owned(), (*id).to_owned());
                let store = self.store.clone();
                div()
                    .id(SharedString::from(format!("vis-{group}-{i}-{n}")))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .when(on, |el| {
                        el.bg(p.card).font_weight(FontWeight::MEDIUM).shadow_xs()
                    })
                    .when(!on, |el| {
                        el.text_color(p.muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(p.text))
                            .on_click(move |_, _, cx| {
                                let (scope, skill, to) = (scope.clone(), skill.clone(), to.clone());
                                store.update(cx, |s, cx| {
                                    s.act(cx, move |st| async move {
                                        actions::prepare_visibility(&st, scope, skill, to)
                                            .await
                                            .map(Some)
                                    })
                                })
                            })
                    })
                    .child(crate::i18n::tr(label))
            }))
    }
}

impl Render for GroupsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let texts = self.kind.texts();
        let s = self.store.read(cx);
        let loading = s.loading;
        let list = self.kind.list(s);
        let header = page_header(
            texts.title,
            list.as_ref().map(|l| l.status.clone()).unwrap_or_default(),
            loading,
            None,
            vec![button("refresh", t!("Refresh"))
                .icon(Ic::RefreshCw)
                .disabled(loading)
                .on_click(on_store(&self.store, |s, cx| s.refresh(cx)))
                .into_any_element()],
            cx,
        );
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(header);
        let Some(list) = list else {
            return page.child(skeleton(5, cx));
        };
        if list.groups.is_empty() {
            return page.child(empty_state(
                self.kind.icon(),
                texts.empty_title,
                texts.empty_message,
                vec![],
                cx,
            ));
        }
        let page = page.child(toolbar(vec![search_field(&self.query, cx)]));

        let needle = input_text(&self.query, cx).trim().to_lowercase();
        let has = |f: &str| f.to_lowercase().contains(&needle);
        let shown: Vec<SkillGroup> = if needle.is_empty() {
            list.groups
        } else {
            list.groups
                .into_iter()
                .filter_map(|mut g| {
                    // A match on the group keeps all of it; otherwise only
                    // matching skills.
                    if has(&g.title) || has(&g.place) {
                        return Some(g);
                    }
                    g.skills.retain(|s| {
                        has(&s.name) || has(&s.description) || has(&s.note) || has(&s.path)
                    });
                    (!g.skills.is_empty()).then_some(g)
                })
                .collect()
        };
        if shown.is_empty() {
            let query = self.query.clone();
            return page.child(empty_state(
                Ic::Search,
                t!("No matches"),
                t!("Try a different filter."),
                vec![button("clear", t!("Clear filter"))
                    .on_click(handler(move |window, cx| {
                        query.update(cx, |q, cx| q.set_value("", window, cx))
                    }))
                    .into_any_element()],
                cx,
            ));
        }
        let filtering = !needle.is_empty();
        let folded = texts.folded && (self.kind != Kind::Projects || shown.len() > 3);
        let groups: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(i, g)| self.group(i, g, folded, filtering, cx))
            .collect();
        page.child(scrolled_part(
            div()
                .id("groups")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(groups),
            &self.scroll,
        ))
    }
}
