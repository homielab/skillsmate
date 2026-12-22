//! A skill on skills.sh, read before installing it.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::detail::markdown;
use super::{load, observe};
use crate::data::audits::AuditRow;
use crate::data::preview::{self, Preview};
use crate::ui::icons::Ic;
use crate::ui::store::{PreviewOf, Store};
use crate::ui::theme::{pal, GAP};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Instructions,
    Files,
}

pub struct PreviewPage {
    of: PreviewOf,
    back: &'static str,
    store: Entity<Store>,
    preview: Option<Rc<Preview>>,
    error: String,
    audit: Option<Result<AuditRow, String>>,
    tab: Tab,
    /// The file whose contents are shown.
    file: usize,
    scroll: ScrollHandle,
    /// Of the list of files.
    files_scroll: ScrollHandle,
    task: Option<Task<()>>,
    audit_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl PreviewPage {
    pub fn new(
        of: PreviewOf,
        back: &'static str,
        store: Entity<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            _subs: vec![observe(&store, cx)],
            of,
            back,
            store,
            preview: None,
            error: String::new(),
            audit: None,
            tab: Tab::Instructions,
            file: 0,
            scroll: ScrollHandle::new(),
            files_scroll: ScrollHandle::new(),
            task: None,
            audit_task: None,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error.clear();
        let (source, slug) = (self.of.source.clone(), self.of.slug.clone());
        self.task = Some(load(
            &self.store,
            cx,
            move |st| async move { preview::preview(&st, source, slug).await },
            |this, result, _| match result {
                Ok(p) => this.preview = Some(Rc::new(p)),
                Err(e) => this.error = e,
            },
        ));
        // On its own, so a slow or missing audit never holds up the content.
        let (source, slug) = (self.of.source.clone(), self.of.slug.clone());
        self.audit_task = Some(load(
            &self.store,
            cx,
            move |st| async move { preview::audit(&st, source, slug).await },
            |this, result, _| this.audit = Some(result),
        ));
    }

    fn safety(&self, d: &Preview, cx: &App) -> Div {
        let row = |kind: u8, title: String, detail: String| {
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(status_mark(kind, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(strong(title))
                        .when(!detail.is_empty(), |el| el.child(body(detail, cx))),
                )
        };
        let mut rows: Vec<Div> = d
            .risks
            .iter()
            .map(|r| row(r.kind, r.title.clone(), r.detail.clone()))
            .collect();
        if rows.is_empty() {
            rows.push(row(
                0,
                t!("The local scan found nothing").into(),
                t!("It looks for known patterns, so read the instructions and scripts too.").into(),
            ));
        }
        rows.push(match &self.audit {
            None => row(3, t!("Asking skills.sh's auditors…").into(), String::new()),
            Some(Err(e)) => row(3, t!("Audits: couldn't check").into(), e.clone()),
            Some(Ok(a)) => row(a.kind, t!("Audits: {}", a.label), a.detail.clone()),
        });
        section(
            t!("Before you install"),
            t!("Malicious skills have passed audits, so a pass is not a guarantee"),
            vec![],
            cx,
        )
        .mb(px(GAP))
        .children(rows)
    }

    fn files(&self, d: &Preview, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let mono = mono(cx);
        let index = self.file.min(d.files.len().saturating_sub(1));
        let names = d.files.iter().enumerate().map(|(i, f)| {
            div()
                .id(("preview-file", i))
                .flex()
                .gap_3()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .when(i == index, |el| el.bg(p.selected))
                .when(i != index, |el| el.hover(move |s| s.bg(p.hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.file = i;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .ellipsis()
                        .child(f.path.clone()),
                )
                .child(small(f.size.clone(), cx).flex_none())
        });
        let list = scrolled_list(
            div()
                .id("preview-files")
                .flex()
                .flex_col()
                .max_h(px(220.))
                .overflow_y_scroll()
                .children(names),
            &self.files_scroll,
        );
        let Some(file) = d.files.get(index) else {
            return list.into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(list)
            .child(strong(file.path.clone()))
            .when(!file.note.is_empty(), |el| {
                el.child(small(file.note.clone(), cx))
            })
            .when(!file.lines.is_empty(), |el| {
                el.child(
                    div()
                        .p_3()
                        .rounded(px(8.))
                        .bg(p.subtle)
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .overflow_hidden()
                        .children(file.lines.iter().map(|l| {
                            // An empty line still takes its height.
                            div().child(if l.is_empty() { " ".into() } else { l.clone() })
                        })),
                )
            })
            .into_any_element()
    }
}

impl Render for PreviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(window, cx), &scroll)
    }
}

impl PreviewPage {
    fn page(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let store = self.store.clone();
        let back = Back {
            label: self.back.into(),
            on_click: on_store(&store, |s, cx| s.close_preview(cx)),
        };
        let of = self.of.clone();
        let s = self.store.read(cx);
        let installing = s.installing.is_some();
        let key = self.preview.as_ref().map(|d| d.key.clone());
        let installed = s.library.as_ref().is_some_and(|l| {
            l.skills
                .iter()
                .any(|r| Some(&r.key) == key.as_ref() && r.source == of.source)
        });

        let mut actions = vec![];
        let url = of.url.clone();
        actions.push(
            button("preview-site", t!("View on skills.sh"))
                .icon(Ic::ExternalLink)
                .ghost()
                .on_click(on_store(&store, move |s, cx| s.open_url(&url, cx)))
                .into_any_element(),
        );
        if let (Some(key), true) = (&key, installed) {
            let key = key.clone();
            actions.push(
                button("preview-open", t!("Open installed skill"))
                    .icon(Ic::Package)
                    .on_click(on_store(&store, move |s, cx| s.open_skill(key.clone(), cx)))
                    .into_any_element(),
            );
        } else if key.is_some() {
            let (source, slug) = (of.source.clone(), of.slug.clone());
            actions.push(
                button("preview-install", t!("Install…"))
                    .primary()
                    .busy(installing)
                    .on_click(on_store(&store, move |s, cx| {
                        s.install(source.clone(), slug.clone(), cx)
                    }))
                    .into_any_element(),
            );
        }

        let loading = self.preview.is_none() && self.error.is_empty();
        let title = self
            .preview
            .as_ref()
            .map_or_else(|| of.slug.clone(), |d| d.name.clone());
        let page = page_scroll("preview")
            .track_scroll(&self.scroll)
            .child(page_header(title, "", loading, Some(back), actions, cx));
        if !self.error.is_empty() {
            return page.child(empty_state(
                Ic::TriangleAlert,
                t!("Can't preview this skill"),
                self.error.clone(),
                vec![button("preview-retry", t!("Try again"))
                    .icon(Ic::RotateCw)
                    .on_click(listen(cx, |this, _, cx| this.load(cx)))
                    .into_any_element()],
                cx,
            ));
        }
        let Some(d) = self.preview.clone() else {
            return page.child(skeleton(4, cx));
        };

        let lead = div()
            .flex()
            .flex_col()
            .gap_2()
            .mb(px(16.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(pill(of.source.clone(), Tone::Plain, cx))
                    .when(of.official, |el| {
                        el.child(pill(t!("Official"), Tone::Plain, cx))
                    })
                    .when(installed, |el| {
                        el.child(pill(t!("Installed"), Tone::Plain, cx))
                    }),
            )
            .child(body(d.description.clone(), cx));
        let tile = |id: &'static str, icon: Ic, label: &'static str, value: &str, note: &str| {
            stat_tile(id, icon, label, value.to_owned(), note.to_owned(), None, cx)
                .into_any_element()
        };
        let tiles = tiles(vec![
            tile("p-size", Ic::Folder, t!("Size"), &d.size, &d.files_count),
            tile(
                "p-active",
                Ic::FileText,
                t!("When active"),
                &d.active_tokens,
                t!("Tokens, loaded on use"),
            ),
            tile(
                "p-session",
                Ic::Zap,
                t!("Every session"),
                &d.startup_tokens,
                t!("Tokens, name and description"),
            ),
            tile(
                "p-scripts",
                Ic::SquareTerminal,
                t!("Code your agent can run"),
                &d.scripts,
                if d.allowed_tools.is_empty() {
                    ""
                } else {
                    &d.allowed_tools
                },
            ),
        ]);
        let safety = self.safety(&d, cx);
        let content = match self.tab {
            Tab::Instructions => markdown(&d.body, cx),
            Tab::Files => self.files(&d, cx),
        };
        let this = cx.entity().downgrade();
        let on_tab = Rc::new(move |t: Tab, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.tab = t;
                cx.notify();
            })
            .ok();
        });
        let tabs = vec![
            (Tab::Instructions, SharedString::from("SKILL.md"), None),
            (Tab::Files, t!("Files").into(), Some(d.files.len())),
        ];
        page.child(lead).child(tiles).child(safety).child(
            section(
                "",
                "",
                vec![chips("preview-tabs", self.tab, tabs, on_tab, cx).into_any_element()],
                cx,
            )
            .child(content),
        )
    }
}
