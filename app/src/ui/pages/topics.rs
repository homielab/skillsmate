use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{grid_columns, load, observe};
use crate::data::explore::{self, TopicRow, TopicView};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP, PAD};
use crate::ui::widgets::*;

pub struct TopicsPage {
    store: Entity<Store>,
    topics: Option<Vec<TopicRow>>,
    loading: bool,
    error: String,
    task: Option<Task<()>>,
    /// The open topic, its contents once loaded, and why they didn't load.
    open: Option<String>,
    topic: Option<TopicView>,
    topic_error: String,
    topic_task: Option<Task<()>>,
    revision: usize,
    scroll: ScrollHandle,
    topic_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl TopicsPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            observe(&store, cx),
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.load_topic(cx);
                }
            }),
        ];
        let revision = store.read(cx).revision;
        let mut this = Self {
            store,
            topics: None,
            loading: true,
            error: String::new(),
            task: None,
            open: None,
            topic: None,
            topic_error: String::new(),
            topic_task: None,
            revision,
            scroll: ScrollHandle::new(),
            topic_scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.load(false, cx);
        this
    }

    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        self.task = Some(load(
            &self.store,
            cx,
            move |st| async move { explore::topics(&st, force).await },
            move |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(rows) => {
                        this.topics = Some(rows);
                        this.error.clear();
                        // Reload fetches the open topic again too.
                        if force {
                            this.load_topic(cx);
                        }
                    }
                    Err(e) => this.error = e,
                }
            },
        ));
    }

    fn load_topic(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.open.clone() else {
            return;
        };
        self.topic_task = Some(load(
            &self.store,
            cx,
            move |st| async move { explore::topic(&st, slug).await },
            |this, result, _| match result {
                Ok(view) => {
                    this.topic = Some(view);
                    this.topic_error.clear();
                }
                Err(e) => this.topic_error = e,
            },
        ));
    }

    fn open(&mut self, slug: Option<String>, cx: &mut Context<Self>) {
        self.open = slug;
        self.topic = None;
        self.topic_error.clear();
        self.topic_task = None;
        self.topic_scroll = ScrollHandle::new();
        self.load_topic(cx);
        cx.notify();
    }

    fn render_topic(&mut self, slug: String, cx: &mut Context<Self>) -> Div {
        let title = self
            .topic
            .as_ref()
            .map(|t| t.title.clone())
            .or_else(|| {
                self.topics
                    .as_ref()
                    .and_then(|ts| ts.iter().find(|t| t.slug == slug))
                    .map(|t| t.title.clone())
            })
            .unwrap_or_else(|| slug.clone());
        let subtitle = if !self.topic_error.is_empty() {
            self.topic_error.clone()
        } else {
            self.topic
                .as_ref()
                .map_or_else(|| t!("Loading…").to_owned(), |t| t.status.clone())
        };
        let url = format!("https://www.skills.sh/topic/{slug}");
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(page_header(
                title,
                subtitle,
                self.topic.is_none() && self.topic_error.is_empty(),
                Some(Back {
                    label: t!("Topics").into(),
                    on_click: listen(cx, |this, _, cx| this.open(None, cx)),
                }),
                vec![button("open-site", t!("Open on skills.sh"))
                    .icon(Ic::ExternalLink)
                    .ghost()
                    .on_click(on_store(&self.store, move |s, cx| s.open_url(&url, cx)))
                    .into_any_element()],
                cx,
            ));
        if !self.topic_error.is_empty() {
            return page.child(empty_state(
                Ic::TriangleAlert,
                t!("Couldn't load this topic"),
                self.topic_error.clone(),
                vec![],
                cx,
            ));
        }
        let Some(topic) = &self.topic else {
            return page.child(skeleton(5, cx));
        };
        let rows = topic
            .rows
            .iter()
            .map(|c| skill_card_row(c, &self.store, cx))
            .collect();
        page.when(!topic.description.is_empty(), |el| {
            el.child(muted(topic.description.clone(), cx).mb(px(GAP)))
        })
        .child(scrolled_part(
            div()
                .id("topic-cards")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.topic_scroll)
                .child(list_card(rows, cx)),
            &self.topic_scroll,
        ))
    }
}

impl Render for TopicsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(slug) = self.open.clone() {
            return self.render_topic(slug, cx);
        }
        let p = pal(cx);
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(page_header(
                t!("Topics"),
                if self.error.is_empty() {
                    t!("Curated collections of skills by domain").to_owned()
                } else {
                    self.error.clone()
                },
                self.loading,
                None,
                vec![button("reload", t!("Reload"))
                    .icon(Ic::RotateCw)
                    .disabled(self.loading)
                    .on_click(listen(cx, |this, _, cx| this.load(true, cx)))
                    .into_any_element()],
                cx,
            ));
        let Some(topics) = &self.topics else {
            if self.error.is_empty() {
                return page.child(skeleton(5, cx));
            }
            return page.child(empty_state(
                Ic::TriangleAlert,
                t!("Couldn't load topics"),
                self.error.clone(),
                vec![button("retry", t!("Try again"))
                    .icon(Ic::RotateCw)
                    .on_click(listen(cx, |this, _, cx| this.load(true, cx)))
                    .into_any_element()],
                cx,
            ));
        };
        if topics.is_empty() {
            return page.child(empty_state(
                Ic::Tags,
                t!("Topics"),
                t!("Curated collections of skills by domain."),
                vec![],
                cx,
            ));
        }
        let tiles = topics.iter().enumerate().map(|(i, t)| {
            let slug = t.slug.clone();
            let open = listen(cx, move |this, _, cx| this.open(Some(slug.clone()), cx));
            card(cx)
                .id(("topic", i))
                .flex()
                .flex_col()
                .gap_1()
                .p(px(16.))
                .min_w_0()
                .cursor_pointer()
                .hover(move |s| s.border_color(p.muted))
                .on_click(move |_, window, cx| open(window, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .ellipsis()
                                .child(t.title.clone()),
                        )
                        .child(small(t.count.clone(), cx).flex_none()),
                )
                .child(
                    muted(t.description.clone(), cx)
                        .line_clamp(3)
                        .text_ellipsis(),
                )
        });
        page.child(scrolled_part(
            div()
                .id("topics-grid")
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
