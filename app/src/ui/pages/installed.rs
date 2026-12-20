use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::data::library::SkillRow;
use crate::ui::store::{Page, Store};
use crate::ui::theme::{pal, GAP, PAD};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Changed,
    Managed,
    Local,
    Hidden,
}

const FILTERS: [(Filter, &str); 5] = [
    (Filter::All, "All"),
    (Filter::Changed, "Changed"),
    (Filter::Managed, "From skills.sh"),
    (Filter::Local, "Local"),
    (Filter::Hidden, "Not visible to agents"),
];

fn test(filter: Filter, s: &SkillRow) -> bool {
    match filter {
        Filter::All => true,
        Filter::Changed => !s.update.is_empty(),
        Filter::Managed => s.managed,
        Filter::Local => !s.managed,
        Filter::Hidden => !s.visible,
    }
}

pub struct InstalledPage {
    store: Entity<Store>,
    query: Entity<InputState>,
    filter: Filter,
    /// The rows that pass the filter, and the library revision they came from.
    shown: Rc<Vec<SkillRow>>,
    revision: usize,
    list: ListState,
    _subs: Vec<Subscription>,
}

impl InstalledPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = search_input("Filter installed skills", window, cx);
        let subs = vec![
            observe(&store, cx),
            on_input_change(&query, cx, |this, cx| this.update_rows(cx)),
            cx.observe(&store, |this: &mut Self, store, cx| {
                if store.read(cx).revision != this.revision {
                    this.update_rows(cx);
                }
            }),
        ];
        let mut this = Self {
            store,
            query,
            filter: Filter::All,
            shown: Rc::new(Vec::new()),
            revision: usize::MAX,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            _subs: subs,
        };
        this.update_rows(cx);
        this
    }

    /// The filter in use: a chip disappears when its count drops to zero, and
    /// the page falls back to All.
    fn active(&self, skills: &[SkillRow]) -> Filter {
        if self.filter == Filter::All || skills.iter().any(|s| test(self.filter, s)) {
            self.filter
        } else {
            Filter::All
        }
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        self.revision = store.revision;
        let skills = store
            .library
            .as_ref()
            .map(|l| l.skills.as_slice())
            .unwrap_or_default();
        let filter = self.active(skills);
        let needle = input_text(&self.query, cx).trim().to_lowercase();
        let shown: Vec<SkillRow> = skills
            .iter()
            .filter(|s| {
                test(filter, s)
                    && (needle.is_empty()
                        || [&s.name, &s.description, &s.source, &s.agents]
                            .iter()
                            .any(|f| f.to_lowercase().contains(&needle)))
            })
            .cloned()
            .collect();
        self.list.reset(shown.len());
        self.shown = Rc::new(shown);
        cx.notify();
    }

    fn row(row: &SkillRow, store: &Entity<Store>, cx: &App) -> AnyElement {
        let p = pal(cx);
        let key = row.key.clone();
        let store = store.clone();
        div()
            .id(SharedString::from(format!("skill-{}", row.key)))
            .w_full()
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(p.separator)
            .cursor_pointer()
            .hover(move |s| s.bg(p.subtle))
            .on_click(move |_, _, cx| {
                let key = key.clone();
                store.update(cx, |s, cx| s.open_skill(key, cx))
            })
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
                            .items_center()
                            .gap_2()
                            .child(strong(row.name.clone()).ellipsis())
                            .when(!row.update.is_empty(), |el| {
                                el.child(pill(row.update.clone(), Tone::Accent, cx))
                            })
                            .when(!row.visible, |el| {
                                el.child(pill("Not visible", Tone::Warn, cx))
                            }),
                    )
                    .child(
                        body(row.description.clone(), cx)
                            .line_clamp(2)
                            .text_ellipsis(),
                    )
                    .child(
                        small(
                            if row.visible {
                                row.agents.clone()
                            } else {
                                "No detected agent can see this skill".to_owned()
                            },
                            cx,
                        )
                        .ellipsis(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_end()
                    .w(px(200.))
                    .gap_0p5()
                    .child(small(row.source.clone(), cx).ellipsis().max_w_full())
                    .child(small(row.meta.clone(), cx))
                    .when(!row.usage.is_empty(), |el| {
                        el.child(small(row.usage.clone(), cx).ellipsis().max_w_full())
                    }),
            )
            .child(muted("›", cx).flex_none().text_size(px(18.)))
            .into_any_element()
    }
}

impl Render for InstalledPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let store = self.store.clone();
        let header = page_header(
            "Installed",
            s.library
                .as_ref()
                .map(|l| l.status.clone())
                .unwrap_or_default(),
            s.loading,
            None,
            vec![button("refresh", "Refresh")
                .disabled(s.loading)
                .on_click(on_store(&store, |s, cx| s.refresh(cx)))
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
        let Some(lib) = s.library.clone() else {
            return page.child(skeleton(5, cx));
        };

        let skills = &lib.skills;
        let active = self.active(skills);
        let chips_opts: Vec<_> = FILTERS
            .iter()
            .map(|(f, label)| {
                (
                    *f,
                    SharedString::from(*label),
                    Some(skills.iter().filter(|s| test(*f, s)).count()),
                )
            })
            .filter(|(f, _, c)| *f == Filter::All || c.unwrap_or(0) > 0)
            .collect();
        let this = cx.entity().downgrade();
        let on_change = Rc::new(move |f: Filter, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.filter = f;
                this.update_rows(cx);
            })
            .ok();
        });
        let mut tools = vec![search_field(&self.query, cx)];
        if chips_opts.len() > 1 {
            tools.push(
                chips("installed-filter", active, chips_opts, on_change, cx).into_any_element(),
            );
        }
        let page = page.child(toolbar(tools));

        if self.shown.is_empty() {
            let this = cx.entity().downgrade();
            return page.child(if skills.is_empty() {
                empty_state(
                    "No skills installed yet",
                    "Find skills on the Discover, Official and Topics pages, or install them with the skills CLI.",
                    vec![button("discover", "Discover skills")
                        .primary()
                        .on_click(on_store(&store, |s, cx| s.go(Page::Discover, cx)))
                        .into_any_element()],
                    cx,
                )
            } else {
                empty_state(
                    "No matches",
                    "Try a different filter.",
                    vec![button("clear", "Clear filters")
                        .on_click(handler(move |window, cx| {
                            this.update(cx, |this, cx| {
                                this.filter = Filter::All;
                                this.query
                                    .update(cx, |q, cx| q.set_value("", window, cx));
                                this.update_rows(cx);
                            })
                            .ok();
                        }))
                        .into_any_element()],
                    cx,
                )
            });
        }

        let rows = self.shown.clone();
        let store = self.store.clone();
        page.child(
            card(cx).flex_1().min_h_0().overflow_hidden().child(
                list(self.list.clone(), move |ix, _, cx| {
                    rows.get(ix)
                        .map(|row| Self::row(row, &store, cx))
                        .unwrap_or_else(|| div().into_any_element())
                })
                .size_full(),
            ),
        )
    }
}
