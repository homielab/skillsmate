use std::time::Duration;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{grid_columns, load, observe};
use crate::data::explore::{self, OfficialView};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP, PAD};
use crate::ui::widgets::*;

const DEBOUNCE: Duration = Duration::from_millis(120);

pub struct OfficialPage {
    store: Entity<Store>,
    filter: Entity<InputState>,
    view: Option<OfficialView>,
    loading: bool,
    error: String,
    task: Option<Task<()>>,
    revision: usize,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl OfficialPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = search_input(t!("Filter by company or skill"), window, cx);
        let subs = vec![
            observe(&store, cx),
            on_input_change(&filter, cx, |this, cx| {
                this.task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    this.update(cx, |this, cx| this.load(false, cx)).ok();
                }));
            }),
            // The "installed" counts depend on the library.
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.load(false, cx);
                }
            }),
        ];
        let revision = store.read(cx).revision;
        let mut this = Self {
            store,
            filter,
            view: None,
            loading: true,
            error: String::new(),
            task: None,
            revision,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.load(false, cx);
        this
    }

    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let filter = input_text(&self.filter, cx);
        self.task = Some(load(
            &self.store,
            cx,
            move |st| async move { explore::official(&st, force, filter).await },
            |this, result, _| {
                this.loading = false;
                match result {
                    Ok(v) => {
                        this.view = Some(v);
                        this.error.clear();
                    }
                    Err(e) => this.error = e,
                }
            },
        ));
    }
}

impl Render for OfficialPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let subtitle = if !self.error.is_empty() {
            self.error.clone()
        } else {
            self.view.as_ref().map_or_else(
                || t!("Loading from skills.sh…").to_owned(),
                |v| v.status.clone(),
            )
        };
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(page_header(
                t!("Official"),
                subtitle,
                self.loading,
                None,
                vec![button("reload", t!("Reload"))
                    .icon(Ic::RotateCw)
                    .disabled(self.loading)
                    .on_click(listen(cx, |this, _, cx| this.load(true, cx)))
                    .into_any_element()],
                cx,
            ))
            .child(toolbar(vec![search_field(&self.filter, cx)]));

        let Some(view) = &self.view else {
            if self.error.is_empty() {
                return page.child(skeleton(5, cx));
            }
            return page.child(empty_state(
                Ic::TriangleAlert,
                t!("Couldn't load official skills"),
                self.error.clone(),
                vec![button("retry", t!("Try again"))
                    .icon(Ic::RotateCw)
                    .on_click(listen(cx, |this, _, cx| this.load(true, cx)))
                    .into_any_element()],
                cx,
            ));
        };
        if view.rows.is_empty() {
            let filtered = !input_text(&self.filter, cx).is_empty();
            return page.child(empty_state(
                Ic::Search,
                if filtered {
                    t!("No matches")
                } else {
                    t!("Official skills")
                },
                if filtered {
                    t!("Try a different filter.")
                } else {
                    t!("Skills published by the companies that build the technology.")
                },
                vec![],
                cx,
            ));
        }

        let tiles = view.rows.iter().enumerate().map(|(i, row)| {
            let url = row.url.clone();
            card(cx)
                .id(("official", i))
                .flex()
                .flex_col()
                .gap_1()
                .p(px(16.))
                .min_w_0()
                .cursor_pointer()
                .hover(move |s| s.border_color(p.muted))
                .on_click({
                    let store = self.store.clone();
                    move |_, _, cx| store.update(cx, |s, cx| s.open_url(&url, cx))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .ellipsis()
                                .child(row.owner.clone()),
                        )
                        .when(!row.installed.is_empty(), |el| {
                            el.child(pill(row.installed.clone(), Tone::Plain, cx))
                        })
                        .child(div().flex_1())
                        .child(muted("↗", cx)),
                )
                .child(small(row.stats.clone(), cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .mt_1()
                        .children(row.top.iter().map(|name| {
                            div()
                                .px(px(6.))
                                .rounded(px(5.))
                                .bg(p.subtle)
                                .text_size(px(11.))
                                .text_color(p.body)
                                .child(name.clone())
                        })),
                )
        });
        page.child(scrolled_part(
            div()
                .id("official-grid")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .grid()
                        .grid_cols(grid_columns(window))
                        .gap(px(GAP))
                        .children(tiles),
                ),
            &self.scroll,
        ))
    }
}
