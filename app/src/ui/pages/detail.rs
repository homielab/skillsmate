use std::rc::Rc;

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::health::finding_item;
use super::{load, observe};
use crate::data::actions;
use crate::data::detail::{self, Detail, MdBlock};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, Palette, GAP};
use crate::ui::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Instructions,
    Changes,
    Files,
}

struct Editor {
    state: Entity<TextareaState>,
    loaded: bool,
    saving: bool,
    error: String,
}

pub struct DetailPage {
    key: String,
    back: &'static str,
    store: Entity<Store>,
    detail: Option<Rc<Detail>>,
    tab: Tab,
    editor: Option<Editor>,
    revision: usize,
    task: Option<Task<()>>,
    editor_task: Option<Task<()>>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl DetailPage {
    pub fn new(
        key: String,
        back: &'static str,
        store: Entity<Store>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![
            observe(&store, cx),
            // Rebuilt after every scan or update check.
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.load(cx);
                }
            }),
        ];
        let revision = store.read(cx).revision;
        let mut this = Self {
            key,
            back,
            store,
            detail: None,
            tab: Tab::Instructions,
            editor: None,
            revision,
            task: None,
            editor_task: None,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        // Before the first scan there's nothing to show; the scan's revision
        // change loads it.
        if self.store.read(cx).library.is_none() {
            return;
        }
        let key = self.key.clone();
        self.task = Some(load(
            &self.store,
            cx,
            move |st| async move { detail::detail(&st, key).await },
            |this, result, cx| match result {
                Ok(Some(d)) => this.detail = Some(Rc::new(d)),
                // The skill is gone: go back.
                Ok(None) => this.store.update(cx, |s, cx| s.close_skill(cx)),
                Err(e) => this.store.update(cx, |s, cx| s.error(e, cx)),
            },
        ));
    }

    fn set_editing(&self, editing: bool, cx: &mut Context<Self>) {
        self.store.update(cx, |s, _| s.editing = editing);
    }

    fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| TextareaState::new(window, cx).rows(22));
        state.update(cx, |s, cx| s.focus(window, cx));
        self.editor = Some(Editor {
            state,
            loaded: false,
            saving: false,
            error: String::new(),
        });
        self.set_editing(true, cx);
        let key = self.key.clone();
        let this = cx.entity().downgrade();
        let task = crate::runtime::run({
            let st = self.store.read(cx).state.clone();
            async move { actions::read_skill_md(&st, key).await }
        });
        self.editor_task = Some(cx.spawn_in(window, async move |_, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(ed) = &mut this.editor {
                    match result {
                        Ok(text) => {
                            ed.loaded = true;
                            ed.state.update(cx, |s, cx| s.set_value(text, window, cx));
                        }
                        Err(e) => ed.error = e,
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.editor_task = None;
        self.set_editing(false, cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.editor else { return };
        if !ed.loaded || ed.saving {
            return;
        }
        ed.saving = true;
        let text = ed.state.read(cx).value().to_string();
        let key = self.key.clone();
        self.editor_task = Some(load(
            &self.store,
            cx,
            move |st| async move { actions::save_skill_md(&st, key, text).await },
            |this, result, cx| match result {
                Ok(saved) => {
                    this.stop_editing(cx);
                    this.store.update(cx, |s, cx| s.changed(saved, cx));
                }
                Err(e) => {
                    if let Some(ed) = &mut this.editor {
                        ed.saving = false;
                        ed.error = e;
                    }
                }
            },
        ));
        cx.notify();
    }

    fn editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(ed) = &self.editor else {
            return div().into_any_element();
        };
        let p = pal(cx);
        section(
            t!("Edit SKILL.md"),
            t!("Your current version is backed up when you save"),
            vec![],
            cx,
        )
        .child(if ed.loaded || !ed.error.is_empty() {
            div()
                .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    let k = &ev.keystroke;
                    if k.key == "s" && (k.modifiers.platform || k.modifiers.control) {
                        cx.stop_propagation();
                        this.save(cx);
                    }
                }))
                .font_family(mono(cx))
                .child(Textarea::new(&ed.state).h(px(440.)))
                .into_any_element()
        } else {
            skeleton(3, cx).into_any_element()
        })
        .when(!ed.error.is_empty(), |el| {
            el.child(div().text_color(p.danger).child(ed.error.clone()))
        })
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    // A running save can't be stopped, so Cancel waits for it.
                    button("cancel-edit", t!("Cancel"))
                        .disabled(ed.saving)
                        .on_click(listen(cx, |this, _, cx| {
                            if !this.editor.as_ref().is_some_and(|ed| ed.saving) {
                                this.stop_editing(cx);
                            }
                        })),
                )
                .child(
                    button("save", t!("Save"))
                        .icon(Ic::Check)
                        .primary()
                        .busy(ed.saving)
                        .disabled(!ed.loaded)
                        .on_click(listen(cx, |this, _, cx| this.save(cx))),
                ),
        )
        .into_any_element()
    }
}

pub(super) fn markdown(blocks: &[MdBlock], cx: &App) -> AnyElement {
    if blocks.is_empty() {
        return muted(t!("No instructions."), cx).into_any_element();
    }
    let p = pal(cx);
    let mono = mono(cx);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(blocks.iter().map(|b| {
            match b.kind {
                0 => div()
                    .mt_2()
                    .text_size(px(18.))
                    .font_weight(FontWeight::BOLD)
                    .child(b.text.clone()),
                1 => div()
                    .mt_2()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(b.text.clone()),
                2 => div()
                    .mt_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(b.text.clone()),
                4 => div()
                    .flex()
                    .gap_2()
                    .ml(px(b.depth as f32 * 16.))
                    .text_color(p.body)
                    .child(div().flex_none().child("•"))
                    .child(div().flex_1().min_w_0().child(b.text.clone())),
                5 => div()
                    .p_3()
                    .rounded(px(8.))
                    .bg(p.subtle)
                    .font_family(mono.clone())
                    .text_size(px(12.))
                    .overflow_hidden()
                    .child(b.text.clone()),
                6 => div()
                    .pl_3()
                    .border_l_2()
                    .border_color(p.border)
                    .text_color(p.muted)
                    .child(b.text.clone()),
                7 => table(&b.rows, &b.note, b.depth, &p),
                _ => div().text_color(p.body).child(b.text.clone()),
            }
        }))
        .into_any_element()
}

/// The most columns whose cells wrap; a table with more keeps each cell on
/// one line, cut with an ellipsis, so it stays a table instead of columns of
/// single letters.
const WRAPPING_COLUMNS: usize = 8;

/// A table as rows of equal columns. Cells wrap, so a wide table grows
/// down instead of widening the page. `note` says what it leaves out.
fn table(rows: &[Vec<String>], note: &str, depth: usize, p: &Palette) -> Div {
    let wide = rows.first().map_or(0, Vec::len) > WRAPPING_COLUMNS;
    let grid = div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(p.border)
        .overflow_hidden()
        .text_size(px(13.))
        .children(rows.iter().enumerate().map(|(i, row)| {
            div()
                .flex()
                .when(i > 0, |d| d.border_t_1().border_color(p.border))
                .when(i == 0, |d| d.bg(p.subtle).font_weight(FontWeight::SEMIBOLD))
                .text_color(p.body)
                .children(row.iter().map(|cell| {
                    div()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .overflow_hidden()
                        .py_2()
                        .map(|d| if wide { d.px_1().ellipsis() } else { d.px_3() })
                        .child(cell.clone())
                }))
        }));
    div()
        .ml(px(depth as f32 * 16.))
        .flex()
        .flex_col()
        .gap_1()
        .child(grid)
        .when(!note.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(note.to_owned()),
            )
        })
}

impl Render for DetailPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(window, cx), &scroll)
    }
}

impl DetailPage {
    fn page(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = pal(cx);
        let store = self.store.clone();
        let back = || Back {
            label: self.back.into(),
            on_click: on_store(&store, |s, cx| s.close_skill(cx)),
        };
        let page = page_scroll("detail").track_scroll(&self.scroll);
        let Some(d) = self.detail.clone() else {
            return page
                .child(page_header("", "", true, Some(back()), vec![], cx))
                .child(skeleton(4, cx));
        };
        let s = self.store.read(cx);
        let checking = s.checking_updates;

        let mut actions_row = vec![];
        if d.can_update {
            let key = d.key.clone();
            let updating = s.updating.contains(&d.key);
            actions_row.push(
                button(
                    "update",
                    if updating {
                        t!("Checking…")
                    } else {
                        t!("Update")
                    },
                )
                .icon(Ic::CircleArrowUp)
                .primary()
                .busy(updating)
                .on_click(on_store(&store, move |s, cx| {
                    s.update_skill(key.clone(), cx)
                }))
                .into_any_element(),
            );
        }
        if d.managed {
            actions_row.push(
                button(
                    "check",
                    if checking {
                        t!("Checking…")
                    } else {
                        t!("Check for updates")
                    },
                )
                .icon(Ic::RefreshCw)
                .busy(checking)
                .on_click(on_store(&store, |s, cx| s.check_updates(cx)))
                .into_any_element(),
            );
        }
        if d.can_add_to_project {
            let key = d.key.clone();
            actions_row.push(
                button("add-to-project", t!("Add to project…"))
                    .icon(Ic::FolderPlus)
                    .on_click(on_store(&store, move |s, cx| {
                        s.add_to_project(key.clone(), cx)
                    }))
                    .into_any_element(),
            );
        }
        {
            let links = Rc::new(d.links.clone());
            actions_row.push(
                button("open-folder", t!("Open folder"))
                    .icon(Ic::FolderOpen)
                    .on_click(on_store(&store, move |s, cx| s.reveal_skill(&links, cx)))
                    .into_any_element(),
            );
        }
        if self.editor.is_none() {
            actions_row.push(
                button("edit", t!("Edit SKILL.md"))
                    .icon(Ic::Pencil)
                    .on_click(listen(cx, |this, window, cx| {
                        this.start_editing(window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if !d.url.is_empty() {
            let url = d.url.clone();
            actions_row.push(
                button("site", t!("View on skills.sh"))
                    .icon(Ic::ExternalLink)
                    .ghost()
                    .on_click(on_store(&store, move |s, cx| s.open_url(&url, cx)))
                    .into_any_element(),
            );
        }
        let key = d.key.clone();
        actions_row.push(
            button("remove", t!("Remove…"))
                .icon(Ic::Trash)
                .danger()
                .on_click(on_store(&store, move |s, cx| {
                    let key = key.clone();
                    s.act(cx, move |st| async move {
                        actions::prepare_remove(&st, key).await.map(Some)
                    })
                }))
                .into_any_element(),
        );

        let header = page_header(d.name.clone(), "", false, Some(back()), actions_row, cx);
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
                    .when(!d.version.is_empty(), |el| {
                        el.child(pill(format!("v{}", d.version), Tone::Plain, cx))
                    })
                    .child(pill(d.source.clone(), Tone::Plain, cx))
                    .when(d.update_available, |el| {
                        el.child(pill(d.update_label.clone(), Tone::Accent, cx))
                    }),
            )
            .child(body(d.description.clone(), cx));

        let tiles = tiles(vec![
            stat_tile(
                "t-size",
                Ic::Folder,
                t!("Size"),
                d.size.clone(),
                d.files_count.clone(),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-active",
                Ic::FileText,
                t!("When active"),
                d.active_tokens.clone(),
                t!("Tokens, loaded on use"),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-session",
                Ic::Zap,
                t!("Every session"),
                d.startup_tokens.clone(),
                t!("Tokens, name and description"),
                None,
                cx,
            )
            .into_any_element(),
            stat_tile(
                "t-version",
                Ic::GitBranch,
                t!("Version"),
                d.update_label.clone(),
                d.update_summary.clone(),
                None,
                cx,
            )
            .into_any_element(),
        ]);

        let findings = (!d.findings.is_empty()).then(|| {
            icon_section(Ic::HeartPulse, t!("Health"), "", vec![], cx)
                .mb(px(GAP))
                .child(
                    div().flex().flex_col().children(
                        d.findings
                            .iter()
                            .map(|f| finding_item(f, false, None, &self.store, cx)),
                    ),
                )
        });

        let main: AnyElement = if self.editor.is_some() {
            self.editor(cx)
        } else {
            let has_changes = !d.diff.is_empty();
            let tab = if self.tab == Tab::Changes && !has_changes {
                Tab::Instructions
            } else {
                self.tab
            };
            let mut tabs = vec![(Tab::Instructions, SharedString::from("SKILL.md"), None)];
            if has_changes {
                tabs.push((Tab::Changes, t!("What changed").into(), None));
            }
            tabs.push((Tab::Files, t!("Files").into(), Some(d.files.len())));
            let this = cx.entity().downgrade();
            let on_tab = Rc::new(move |t: Tab, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.tab = t;
                    cx.notify();
                })
                .ok();
            });
            let content = match tab {
                Tab::Instructions => markdown(&d.body, cx),
                Tab::Changes => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small(t!("On skills.sh: {}", d.update_summary), cx))
                    .child(diff_view(&d.diff, cx))
                    .into_any_element(),
                Tab::Files => div()
                    .flex()
                    .flex_col()
                    .children(d.files.iter().enumerate().map(|(i, f)| {
                        div()
                            .flex()
                            .gap_3()
                            .py_1()
                            .when(i > 0, |el| el.border_t_1().border_color(p.separator))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono(cx))
                                    .text_size(px(12.))
                                    .ellipsis()
                                    .child(f.path.clone()),
                            )
                            .child(small(f.size.clone(), cx).flex_none())
                    }))
                    .into_any_element(),
            };
            section(
                "",
                "",
                vec![chips("tabs", tab, tabs, on_tab, cx).into_any_element()],
                cx,
            )
            .child(content)
            .into_any_element()
        };

        let used_by =
            icon_section(Ic::Bot, t!("Used by"), d.usage.clone(), vec![], cx)
                .child(if d.agents.is_empty() {
                    muted(t!("No detected agent can see this skill."), cx).into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(d.agents.iter().enumerate().map(|(n, a)| {
                            let (key, id) = (d.key.clone(), a.id.clone());
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().ellipsis().child(a.name.clone()))
                                        .child(small(a.how.clone(), cx).ellipsis()),
                                )
                                .when(a.removable, |el| {
                                    el.child(
                                        button(("agent-remove", n), t!("Remove"))
                                            .small()
                                            .ghost()
                                            .on_click(on_store(&self.store, move |s, cx| {
                                                s.set_agent(key.clone(), id.clone(), false, cx)
                                            })),
                                    )
                                })
                        }))
                        .into_any_element()
                })
                .when(!d.more_agents.is_empty(), |el| {
                    el.child(div().flex().flex_col().gap_1().pt_2().children(
                        d.more_agents.iter().enumerate().map(|(n, (id, name))| {
                            let (key, id) = (d.key.clone(), id.clone());
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(muted(name.clone(), cx))
                                .child(button(("agent-add", n), t!("Add")).small().on_click(
                                    on_store(&self.store, move |s, cx| {
                                        s.set_agent(key.clone(), id.clone(), true, cx)
                                    }),
                                ))
                        }),
                    ))
                });
        let fact = |label: &str, value: &str, mono_font: bool| {
            div()
                .flex()
                .flex_col()
                .child(small(label.to_owned(), cx))
                .child(
                    div()
                        .when(mono_font, |el| el.font_family(mono(cx)).text_size(px(12.)))
                        .child(value.to_owned()),
                )
        };
        let facts = icon_section(Ic::FileText, t!("Details"), "", vec![], cx)
            .child(fact(t!("Location"), &d.location, true))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(skill_file_buttons(
                        &Rc::new(d.links.clone()),
                        &store,
                        |_, _| {},
                    )),
            )
            .when(!d.license.is_empty(), |el| {
                el.child(fact(t!("License"), &d.license, false))
            })
            .when(!d.compatibility.is_empty(), |el| {
                el.child(fact(t!("Requires"), &d.compatibility, false))
            })
            .when(!d.allowed_tools.is_empty(), |el| {
                el.child(fact(t!("Pre-approved tools"), &d.allowed_tools, false))
            });

        page.child(header)
            .child(lead)
            .child(tiles)
            .children(findings)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(GAP))
                    .child(div().flex_1().min_w_0().child(main))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(280.))
                            .gap(px(GAP))
                            .child(used_by)
                            .child(facts),
                    ),
            )
    }
}
