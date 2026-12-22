use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::load;
use crate::data::actions;
use crate::data::backups::{self, BackupsView};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{GAP, PAD};
use crate::ui::widgets::*;

/// Ages offered for "Delete older than…".
const AGES: [u64; 3] = [7, 30, 90];

pub struct BackupsPage {
    store: Entity<Store>,
    view: Option<Rc<BackupsView>>,
    error: String,
    days: u64,
    revision: usize,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl BackupsPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        // Every change backs up first, so a new library means new backups.
        let sub = cx.observe(&store, |this, store, cx| {
            let revision = store.read(cx).revision;
            if revision != this.revision {
                this.revision = revision;
                this.load(cx);
            }
            cx.notify();
        });
        let revision = store.read(cx).revision;
        let mut this = Self {
            store,
            view: None,
            error: String::new(),
            days: 30,
            revision,
            task: None,
            scroll: ScrollHandle::new(),
            _sub: sub,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.task = Some(load(
            &self.store,
            cx,
            |st| async move { backups::load(&st).await },
            |this, result, _| match result {
                Ok(view) => {
                    this.view = Some(Rc::new(view));
                    this.error.clear();
                }
                Err(e) => this.error = e,
            },
        ));
    }
}

impl Render for BackupsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = &self.store;
        let view = self.view.clone();
        let days = self.days;
        let has_rows = view.as_ref().is_some_and(|v| !v.rows.is_empty());
        let subtitle = if !self.error.is_empty() {
            self.error.clone()
        } else {
            view.as_ref()
                .map_or_else(|| t!("Loading…").to_owned(), |v| v.status.clone())
        };
        let header = page_header(
            t!("Backups"),
            subtitle,
            view.is_none() && self.error.is_empty(),
            None,
            vec![button("prune", t!("Delete older than {} days…", days))
                .disabled(!has_rows)
                .on_click(on_store(store, move |s, cx| {
                    s.act(cx, move |st| async move {
                        actions::prepare_prune_backups(&st, days).await.map(Some)
                    })
                }))
                .into_any_element()],
            cx,
        );
        let this = cx.entity().downgrade();
        let on_age = Rc::new(move |d: u64, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.days = d;
                cx.notify();
            })
            .ok();
        });
        let ages = AGES
            .iter()
            .map(|d| (*d, SharedString::from(format!("{d} days")), None))
            .collect();
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(header);

        let Some(v) = view.filter(|v| !v.rows.is_empty()) else {
            return page.child(if self.view.is_some() {
                empty_state(Ic::Archive,
                    t!("No backups yet"),
                    t!("SkillsMate backs up a skill before it installs over, updates, removes, edits or fixes it."),
                    vec![],
                    cx,
                )
            } else {
                skeleton(6, cx)
            });
        };

        let rows =
            v.rows
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    let (restore_id, delete_id) = (row.id.clone(), row.id.clone());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(GAP))
                        .px(px(16.))
                        .py(px(10.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(strong(row.skill.clone()).ellipsis())
                                .child(small(row.detail.clone(), cx).ellipsis()),
                        )
                        .child(small(row.size.clone(), cx).flex_none())
                        .when(row.restorable, |el| {
                            el.child(button(("restore", i), t!("Restore…")).small().on_click(
                                on_store(store, move |s, cx| {
                                    let id = restore_id.clone();
                                    s.act(cx, move |st| async move {
                                        actions::prepare_restore(&st, id).await.map(Some)
                                    })
                                }),
                            ))
                        })
                        .child(
                            button(("delete", i), t!("Delete…"))
                                .small()
                                .danger()
                                .on_click(on_store(store, move |s, cx| {
                                    let id = delete_id.clone();
                                    s.act(cx, move |st| async move {
                                        actions::prepare_delete_backup(&st, id).await.map(Some)
                                    })
                                })),
                        )
                        .into_any_element()
                })
                .collect();
        page.child(toolbar(vec![
            muted(t!("Delete older than"), cx).into_any_element(),
            chips("backup-age", days, ages, on_age, cx).into_any_element(),
        ]))
        .child(scrolled_part(
            div()
                .id("backups-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(list_card(rows, cx)),
            &self.scroll,
        ))
    }
}
