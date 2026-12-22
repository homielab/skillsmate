use std::time::Duration;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{load, observe};
use crate::data::explore::{self, CardList};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::PAD;
use crate::ui::widgets::*;

/// Delay after the last keystroke before searching.
const DEBOUNCE: Duration = Duration::from_millis(250);

pub struct DiscoverPage {
    store: Entity<Store>,
    query: Entity<InputState>,
    /// The query the results are for.
    searched: String,
    results: Option<CardList>,
    searching: bool,
    error: String,
    search_task: Option<Task<()>>,
    recs: Option<CardList>,
    recs_fetched: bool,
    recs_task: Option<Task<()>>,
    revision: usize,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl DiscoverPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = search_input(t!("Search skills, e.g. \"react\" or \"pdf\""), window, cx);
        query.update(cx, |q, cx| q.focus(window, cx));
        let subs = vec![
            observe(&store, cx),
            on_input_change(&query, cx, |this, cx| this.schedule(cx)),
            // Runs again when the library changes, so "Installed" marks stay
            // right.
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.load_recs(cx);
                    if !this.searched.is_empty() {
                        let q = this.searched.clone();
                        this.search(q, cx);
                    }
                }
            }),
        ];
        let revision = store.read(cx).revision;
        let mut this = Self {
            store,
            query,
            searched: String::new(),
            results: None,
            searching: false,
            error: String::new(),
            search_task: None,
            recs: None,
            recs_fetched: false,
            recs_task: None,
            revision,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.load_recs(cx);
        this
    }

    fn typed(&self, cx: &App) -> String {
        input_text(&self.query, cx).trim().to_owned()
    }

    /// Searches once typing has paused.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        if query.chars().count() < 2 {
            self.search_task = None;
            self.searched.clear();
            self.results = None;
            self.searching = false;
            self.error.clear();
            return;
        }
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.search(query, cx)).ok();
        }));
    }

    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.searching = true;
        self.searched = query.clone();
        cx.notify();
        self.search_task = Some(load(
            &self.store,
            cx,
            move |st| async move { explore::search(&st, query).await },
            |this, result, _| {
                this.searching = false;
                match result {
                    Ok(list) => {
                        this.results = Some(list);
                        this.error.clear();
                    }
                    Err(e) => {
                        this.results = None;
                        this.error = e;
                    }
                }
            },
        ));
    }

    /// Recommendations: downloaded once, then recomputed from what's cached
    /// whenever the library changes. A newer call replaces a running one, so
    /// the download counts as done only once it finishes.
    fn load_recs(&mut self, cx: &mut Context<Self>) {
        let fetch = !self.recs_fetched;
        self.recs_task = Some(load(
            &self.store,
            cx,
            move |st| async move { explore::recommendations(&st, fetch).await },
            move |this, result, _| {
                if fetch {
                    this.recs_fetched = true;
                }
                this.recs = Some(result.unwrap_or_else(|_| CardList {
                    rows: vec![],
                    status: t!("Couldn't reach skills.sh").into(),
                }))
            },
        ));
    }

    fn cards(&self, title: &str, list: &CardList, cx: &App) -> Vec<AnyElement> {
        let rows = list
            .rows
            .iter()
            .map(|c| skill_card_row(c, &self.store, cx))
            .collect();
        vec![
            list_title(title, list.status.clone(), cx).into_any_element(),
            scrolled_part(
                div()
                    .id("cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(list_card(rows, cx)),
                &self.scroll,
            )
            .into_any_element(),
        ]
    }
}

impl Render for DiscoverPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typing = self.typed(cx).chars().count() >= 2;
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pb(px(PAD))
            .child(page_header(
                t!("Discover"),
                t!("Search the skills.sh directory"),
                self.searching || (!typing && self.recs.is_none()),
                None,
                vec![],
                cx,
            ))
            .child(toolbar(vec![search_field(&self.query, cx)]));

        if typing {
            if !self.error.is_empty() {
                return page.child(empty_state(
                    Ic::TriangleAlert,
                    t!("Search failed"),
                    self.error.clone(),
                    vec![],
                    cx,
                ));
            }
            return match &self.results {
                None => page.child(skeleton(5, cx)),
                Some(r) if r.rows.is_empty() => page.child(empty_state(
                    Ic::Search,
                    t!("No matches"),
                    r.status.clone(),
                    vec![],
                    cx,
                )),
                Some(r) => page.children(self.cards(t!("Results"), r, cx)),
            };
        }
        match &self.recs {
            None => page
                .child(list_title(
                    t!("Recommended for you"),
                    t!("Looking at what you have…"),
                    cx,
                ))
                .child(skeleton(5, cx)),
            Some(r) if r.rows.is_empty() => page.child(empty_state(
                Ic::Compass,
                t!("No recommendations yet"),
                r.status.clone(),
                vec![],
                cx,
            )),
            Some(r) => page.children(self.cards(t!("Recommended for you"), r, cx)),
        }
    }
}
