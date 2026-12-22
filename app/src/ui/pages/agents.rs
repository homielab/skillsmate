use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP, PAD};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    All,
    Detected,
}

pub struct AgentsPage {
    store: Entity<Store>,
    query: Entity<InputState>,
    show: Show,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl AgentsPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = search_input(t!("Filter agents"), window, cx);
        Self {
            _subs: vec![observe(&store, cx), on_input_change(&query, cx, |_, _| {})],
            store,
            query,
            show: Show::All,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for AgentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let s = self.store.read(cx);
        let lib = s.library.clone();
        let subtitle = lib
            .as_ref()
            .map(|l| {
                t!(
                    "{} of {} supported agents detected on this computer",
                    l.detected_agents,
                    l.agents.len()
                )
            })
            .unwrap_or_default();
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(page_header(
                t!("Agents"),
                subtitle,
                s.loading,
                None,
                vec![],
                cx,
            ));
        let Some(lib) = lib else {
            return page.child(skeleton(5, cx));
        };

        let this = cx.entity().downgrade();
        let on_change = Rc::new(move |v: Show, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.show = v;
                cx.notify();
            })
            .ok();
        });
        let page = page.child(toolbar(vec![
            search_field(&self.query, cx),
            chips(
                "agents-show",
                self.show,
                vec![
                    (Show::All, t!("All").into(), Some(lib.agents.len())),
                    (
                        Show::Detected,
                        t!("Detected").into(),
                        Some(lib.detected_agents),
                    ),
                ],
                on_change,
                cx,
            )
            .into_any_element(),
        ]));

        let needle = input_text(&self.query, cx).trim().to_lowercase();
        let shown: Vec<_> = lib
            .agents
            .iter()
            .filter(|a| {
                (self.show == Show::All || a.detected)
                    && (needle.is_empty()
                        || [&a.name, &a.id, &a.global_dir]
                            .iter()
                            .any(|f| f.to_lowercase().contains(&needle)))
            })
            .collect();
        if shown.is_empty() {
            return page.child(empty_state(
                Ic::Search,
                t!("No matches"),
                if self.show == Show::Detected && lib.detected_agents == 0 {
                    t!("No coding agents were detected on this computer.")
                } else {
                    t!("Try a different filter.")
                },
                vec![],
                cx,
            ));
        }

        let rows = shown
            .iter()
            .map(|a| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .px(px(16.))
                    .py(px(10.))
                    .when(!a.detected, |el| el.opacity(0.7))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .when(a.detected, |el| el.bg(p.text))
                            .when(!a.detected, |el| el.border_1().border_color(p.muted)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .when(a.detected, |el| {
                                                el.font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .child(a.name.clone()),
                                    )
                                    .when(a.universal, |el| {
                                        el.child(small(t!("reads .agents/skills"), cx))
                                    }),
                            )
                            .child(
                                small(a.global_dir.clone(), cx)
                                    .font_family(mono(cx))
                                    .ellipsis(),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(a.skills.clone()),
                    )
                    .child(small(a.id.clone(), cx).flex_none().w(px(130.)).ellipsis())
                    .into_any_element()
            })
            .collect();
        page.child(scrolled_part(
            div()
                .id("agents-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(list_card(rows, cx)),
            &self.scroll,
        ))
    }
}
