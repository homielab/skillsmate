use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::observe;
use crate::data::actions::{self, NewSkillCheck};
use crate::data::library::{unused_note, Filter, SkillRow};
use crate::data::source::SourceList;
use crate::ui::icons::Ic;
use crate::ui::store::{Page, Store};
use crate::ui::theme::{pal, GAP, PAD};
use crate::ui::widgets::*;

/// The New skill form.
struct NewSkill {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    body: Entity<TextareaState>,
    check: NewSkillCheck,
    /// `Store::created` when the form opened.
    created: usize,
    _subs: Vec<Subscription>,
}

/// The Install from form: a GitHub repo or a folder, then its skills.
struct AddForm {
    input: Entity<InputState>,
    /// The list the picks belong to (`Store::source` when last seen).
    list: Option<Rc<SourceList>>,
    picked: HashSet<String>,
    /// `Store::created` when the form opened.
    created: usize,
    _subs: Vec<Subscription>,
}

pub struct InstalledPage {
    store: Entity<Store>,
    query: Entity<InputState>,
    filter: Filter,
    /// The rows that pass the filter, and the library revision they came from.
    shown: Rc<Vec<SkillRow>>,
    revision: usize,
    list: ListState,
    /// Of the New skill and Install from forms.
    form_scroll: ScrollHandle,
    /// Keys of the selected rows, and the row a shift-click extends from.
    selected: HashSet<String>,
    anchor: Option<usize>,
    form: Option<NewSkill>,
    add: Option<AddForm>,
    _subs: Vec<Subscription>,
}

impl InstalledPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = search_input(t!("Filter installed skills"), window, cx);
        let subs = vec![
            observe(&store, cx),
            on_input_change(&query, cx, |this, cx| this.update_rows(cx)),
            cx.observe_in(&store, window, |this: &mut Self, store, window, cx| {
                if store.read(cx).revision != this.revision {
                    this.update_rows(cx);
                }
                if store.read(cx).new_skill {
                    store.update(cx, |s, _| s.new_skill = false);
                    this.open_form(window, cx);
                }
                if store.read(cx).install_from {
                    store.update(cx, |s, _| s.install_from = false);
                    this.open_add(window, cx);
                }
                let created = store.read(cx).created;
                if this.form.as_ref().is_some_and(|f| f.created != created) {
                    this.form = None;
                    cx.notify();
                }
                if this.add.as_ref().is_some_and(|f| f.created != created) {
                    this.add = None;
                    cx.notify();
                }
                this.sync_found(cx);
            }),
        ];
        let mut this = Self {
            store,
            query,
            filter: Filter::All,
            shown: Rc::new(Vec::new()),
            revision: usize::MAX,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            form_scroll: ScrollHandle::new(),
            selected: HashSet::new(),
            anchor: None,
            form: None,
            add: None,
            _subs: subs,
        };
        this.update_rows(cx);
        if this.store.read(cx).install_from {
            this.store.update(cx, |s, _| s.install_from = false);
            this.open_add(window, cx);
        }
        if this.store.read(cx).new_skill {
            this.store.update(cx, |s, _| s.new_skill = false);
            this.open_form(window, cx);
        }
        this
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        if self.add.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("owner/repo, a github.com link, or a folder"))
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        let subs = vec![cx.subscribe(&input, |this: &mut Self, _, ev, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.look(cx);
            }
        })];
        self.add = Some(AddForm {
            input,
            list: None,
            picked: HashSet::new(),
            created: self.store.read(cx).created,
            _subs: subs,
        });
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.add else { return };
        let input = f.input.read(cx).value().to_string();
        self.store.update(cx, |s, cx| s.look_source(input, cx));
    }

    /// Takes over a new list of found skills: a single skill is picked
    /// already, several are left for the user to pick.
    fn sync_found(&mut self, cx: &mut Context<Self>) {
        let found = self.store.read(cx).source.clone();
        let Some(f) = &mut self.add else { return };
        let same = match (&f.list, &found) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        f.picked = match found.as_deref().map(|l| l.skills.as_slice()) {
            Some([one]) if !one.blocked => HashSet::from([one.key.clone()]),
            _ => HashSet::new(),
        };
        f.list = found;
        cx.notify();
    }

    fn add_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.add else {
            return div().into_any_element();
        };
        let p = pal(cx);
        let s = self.store.read(cx);
        let (looking, busy) = (s.looking, s.dialog.is_some());
        let store = self.store.clone();
        let mut view = section(
            t!("Install from GitHub or a folder"),
            t!("For skills that aren't on skills.sh. Nothing is installed until you confirm"),
            vec![],
            cx,
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&f.input)))
                .child(
                    button("find-skills", t!("Find skills")).icon(Ic::Compass)
                        .busy(looking)
                        .disabled(looking)
                        .on_click(listen(cx, |this, _, cx| this.look(cx))),
                )
                .child(
                    button("choose-folder", t!("Choose folder…")).icon(Ic::FolderOpen)
                        .disabled(looking)
                        .on_click(on_store(&store, |s, cx| s.look_folder(cx))),
                ),
        )
        .child(small(
            t!("A public repo (vercel-labs/agent-skills), a link to a repo, branch or folder on github.com, or the full path of a folder on this computer"),
            cx,
        ));
        if let Some(list) = &f.list {
            let rows = list.skills.iter().enumerate().map(|(ix, skill)| {
                let checked = f.picked.contains(&skill.key);
                let key = skill.key.clone();
                let blocked = skill.blocked;
                div()
                    .id(("found-skill", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .px(px(16.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(p.separator)
                    .when(!blocked, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(p.subtle))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(f) = &mut this.add {
                                    if !f.picked.remove(&key) {
                                        f.picked.insert(key.clone());
                                    }
                                }
                                cx.notify();
                            }))
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if checked { p.text } else { p.border })
                            .when(checked, |el| {
                                el.bg(p.text)
                                    .text_color(p.card)
                                    .child(sized_icon(Ic::Check, 11.))
                            }),
                    )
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
                                    .child(strong(skill.name.clone()).ellipsis())
                                    .when(!skill.status.is_empty(), |el| {
                                        el.child(pill(skill.status.clone(), Tone::Plain, cx))
                                    }),
                            )
                            .child(
                                body(skill.description.clone(), cx)
                                    .line_clamp(2)
                                    .text_ellipsis(),
                            )
                            .child(small(skill.path.clone(), cx)),
                    )
                    .into_any_element()
            });
            view = view
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(strong(list.from.clone()))
                        .child(small(list.note.clone(), cx))
                        .when(list.skills.len() > 1, |el| {
                            el.child(div().flex_1()).children(select_buttons(
                                "select-found",
                                f.picked.len(),
                                list.skills.iter().filter(|s| !s.blocked).count(),
                                listen(cx, |this, _, cx| {
                                    if let Some(f) = &mut this.add {
                                        if let Some(list) = &f.list {
                                            f.picked = list
                                                .skills
                                                .iter()
                                                .filter(|s| !s.blocked)
                                                .map(|s| s.key.clone())
                                                .collect();
                                        }
                                    }
                                    cx.notify();
                                }),
                                listen(cx, |this, _, cx| {
                                    if let Some(f) = &mut this.add {
                                        f.picked.clear();
                                    }
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .child(list_card(rows.collect(), cx));
        }
        let n = f.picked.len();
        view.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(button("cancel-install-from", t!("Cancel")).on_click(listen(
                    cx,
                    |this, _, cx| {
                        this.add = None;
                        cx.notify();
                    },
                )))
                .child(
                    button(
                        "install-found",
                        if n > 1 {
                            t!("Install {}…", n)
                        } else {
                            t!("Install…").to_owned()
                        },
                    )
                    .icon(Ic::Download)
                    .primary()
                    .disabled(n == 0 || busy || looking)
                    .on_click(listen(cx, move |this, _, cx| {
                        let Some(f) = &this.add else { return };
                        // In the order of the list.
                        let keys: Vec<String> = f
                            .list
                            .iter()
                            .flat_map(|l| l.skills.iter())
                            .filter(|s| f.picked.contains(&s.key))
                            .map(|s| s.key.clone())
                            .collect();
                        this.store.update(cx, |s, cx| s.install_found(keys, cx));
                    })),
                ),
        )
        .into_any_element()
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add = None;
        if self.form.is_some() {
            return;
        }
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("my-skill"));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(t!("What it does. Use when …"))
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).rows(12).placeholder(t!(
                "Leave empty to start from a template: When to use, Steps, Examples."
            ))
        });
        name.update(cx, |s, cx| s.focus(window, cx));
        let changed = |this: &mut Self, ev: &InputEvent, cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::Change) {
                this.recheck(cx);
            }
        };
        let subs = vec![
            cx.subscribe(&name, move |this, _, ev, cx| changed(this, ev, cx)),
            cx.subscribe(&description, move |this, _, ev, cx| changed(this, ev, cx)),
        ];
        let check = actions::check_new_skill(&self.store.read(cx).state, "", "");
        self.form = Some(NewSkill {
            name,
            description,
            body,
            check,
            created: self.store.read(cx).created,
            _subs: subs,
        });
        cx.notify();
    }

    fn recheck(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let name = f.name.read(cx).value().to_string();
        let description = f.description.read(cx).value().to_string();
        let check = actions::check_new_skill(&self.store.read(cx).state, &name, &description);
        if let Some(f) = &mut self.form {
            f.check = check;
        }
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        if !f.check.ok {
            return;
        }
        let name = f.name.read(cx).value().to_string();
        let description = f.description.read(cx).value().to_string();
        let body = f.body.read(cx).value().to_string();
        self.store
            .update(cx, |s, cx| s.create_skill(name, description, body, cx));
    }

    fn form_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.form else {
            return div().into_any_element();
        };
        let p = pal(cx);
        let busy = self.store.read(cx).dialog.is_some();
        // Nothing typed yet is a hint, not a mistake.
        let problem = |text: &Option<String>, empty: bool| {
            text.clone().map(|t| {
                if empty {
                    small(t, cx).into_any_element()
                } else {
                    div().text_color(p.danger).child(t).into_any_element()
                }
            })
        };
        let no_name = f.name.read(cx).value().is_empty();
        let no_description = f.description.read(cx).value().is_empty();
        let field = |label: &str| strong(label.to_owned());
        section(
            t!("New skill"),
            t!("Saved as SKILL.md in ~/.agents/skills or a project you choose, then linked for your agents"),
            vec![],
            cx,
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(field(t!("Name")))
                .child(small(t!("Lowercase letters, numbers and hyphens"), cx))
                .child(Input::new(&f.name))
                .children(problem(&f.check.name_problem, no_name)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(field(t!("Description")))
                .child(small(t!("Agents read this to decide when to use the skill"), cx))
                .child(Textarea::new(&f.description).h(px(72.)))
                .children(problem(&f.check.description_problem, no_description))
                .children(f.check.tips.iter().map(|t| small(t.clone(), cx))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(field(t!("Instructions")))
                .child(
                    div()
                        .font_family(mono(cx))
                        .child(Textarea::new(&f.body).h(px(240.))),
                ),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("cancel-new-skill", t!("Cancel")).on_click(listen(cx, |this, _, cx| {
                        this.form = None;
                        cx.notify();
                    })),
                )
                .child(
                    button("create-skill", t!("Create…")).icon(Ic::Plus)
                        .primary()
                        .disabled(!f.check.ok || busy)
                        .on_click(listen(cx, |this, _, cx| this.create(cx))),
                ),
        )
        .into_any_element()
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        self.revision = store.revision;
        let skills = store
            .library
            .as_ref()
            .map(|l| l.skills.as_slice())
            .unwrap_or_default();
        let needle = input_text(&self.query, cx).trim().to_lowercase();
        let shown = self.filter.active(skills).rows(skills, &needle);
        // Only what is on screen stays selected.
        self.selected.retain(|k| shown.iter().any(|s| &s.key == k));
        self.anchor = None;
        self.list.reset(shown.len());
        self.shown = Rc::new(shown);
        cx.notify();
    }

    /// Checks or unchecks row `ix`; with shift, checks every row from the
    /// last one clicked.
    fn toggle(&mut self, ix: usize, shift: bool, cx: &mut Context<Self>) {
        let Some(key) = self.shown.get(ix).map(|r| r.key.clone()) else {
            return;
        };
        match self.anchor.filter(|_| shift) {
            Some(from) => {
                let (lo, hi) = (from.min(ix), from.max(ix));
                for row in self.shown.iter().take(hi + 1).skip(lo) {
                    self.selected.insert(row.key.clone());
                }
            }
            None => {
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
            }
        }
        self.anchor = Some(ix);
        cx.notify();
    }

    /// The selected keys in list order, and then clears the selection.
    fn take_selected(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let keys = self
            .shown
            .iter()
            .filter(|r| self.selected.contains(&r.key))
            .map(|r| r.key.clone())
            .collect();
        self.selected.clear();
        self.anchor = None;
        cx.notify();
        keys
    }

    fn row(
        ix: usize,
        row: &SkillRow,
        checked: bool,
        this: &WeakEntity<Self>,
        store: &Entity<Store>,
        cx: &App,
    ) -> AnyElement {
        let p = pal(cx);
        let key = row.key.clone();
        let store = store.clone();
        let this = this.clone();
        let check = div()
            .id(SharedString::from(format!("select-{}", row.key)))
            .flex_none()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(if checked {
                p.text
            } else {
                p.muted.opacity(0.6)
            })
            .when(checked, |el| el.bg(p.text).text_color(p.card))
            .when(!checked, |el| el.hover(move |s| s.border_color(p.text)))
            .cursor_pointer()
            .on_click(move |ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let shift = ev.modifiers().shift;
                this.update(cx, |this, cx| this.toggle(ix, shift, cx)).ok();
            })
            .when(checked, |el| el.child(sized_icon(Ic::Check, 11.)));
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
            .on_click({
                let (key, store) = (key.clone(), store.clone());
                move |_, _, cx| {
                    let key = key.clone();
                    store.update(cx, |s, cx| s.open_skill(key, cx))
                }
            })
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                store.update(cx, |s, cx| s.open_skill_menu(&key, cx))
            })
            .child(check)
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
                                el.child(pill(t!("Not visible"), Tone::Warn, cx))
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
                                t!("No detected agent can see this skill").to_owned()
                            },
                            cx,
                        )
                        .ellipsis(),
                    )
                    .child(path_line(row.path.clone(), cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_end()
                    .w(px(200.))
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .max_w_full()
                            .child(hint_icon(
                                if row.managed { Ic::Github } else { Ic::Folder },
                                cx,
                            ))
                            .child(small(row.source.clone(), cx).ellipsis().min_w_0()),
                    )
                    .child(small(row.meta.clone(), cx))
                    .when(!row.usage_short.is_empty(), |el| {
                        el.child(small(row.usage_short.clone(), cx).ellipsis().max_w_full())
                    }),
            )
            .child(chevron(false, cx))
            .into_any_element()
    }
}

impl InstalledPage {
    /// With a selection: act on it. Otherwise Update all and Refresh.
    fn header_actions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = self.store.read(cx);
        let store = self.store.clone();
        let mut out = vec![];
        if !self.selected.is_empty() {
            let n = self.selected.len();
            let updatable = self
                .shown
                .iter()
                .filter(|r| self.selected.contains(&r.key) && !r.update.is_empty())
                .count();
            if updatable > 0 {
                let store = store.clone();
                out.push(
                    button("update-selected", t!("Update {}", updatable))
                        .icon(Ic::CircleArrowUp)
                        .primary()
                        .on_click(listen(cx, move |this, _, cx| {
                            let keys = this.take_selected(cx);
                            store.update(cx, |s, cx| s.update_many(keys, cx));
                        }))
                        .into_any_element(),
                );
            }
            if self
                .shown
                .iter()
                .any(|r| self.selected.contains(&r.key) && r.claude)
            {
                for (id, label, off) in [
                    ("name-only-selected", t!("Name only"), false),
                    ("off-selected", t!("Turn off"), true),
                ] {
                    let store = store.clone();
                    out.push(
                        button(id, label)
                            .on_click(listen(cx, move |this, _, cx| {
                                let keys = this.take_selected(cx);
                                store.update(cx, |s, cx| s.turn_down(keys, off, cx));
                            }))
                            .into_any_element(),
                    );
                }
            }
            out.push(
                button("remove-selected", t!("Remove {}…", n))
                    .icon(Ic::Trash)
                    .danger()
                    .on_click(listen(cx, move |this, _, cx| {
                        let keys = this.take_selected(cx);
                        store.update(cx, |s, cx| s.remove_many(keys, cx));
                    }))
                    .into_any_element(),
            );
            return out;
        }
        let update_all = s
            .library
            .as_ref()
            .map(|l| l.update_all.clone())
            .unwrap_or_default();
        let has_updates = !update_all.is_empty();
        // The rare ones stay quiet, so adding a skill is what stands out.
        out.push(
            button("import-set", t!("Import…"))
                .icon(Ic::Import)
                .ghost()
                .disabled(s.loading)
                .on_click(on_store(&store, |s, cx| s.import_set(cx)))
                .into_any_element(),
        );
        out.push(
            button("export-set", t!("Export…"))
                .icon(Ic::Share)
                .ghost()
                .disabled(s.loading)
                .on_click(on_store(&store, |s, cx| s.export_set(cx)))
                .into_any_element(),
        );
        out.push(
            button("refresh", t!("Refresh"))
                .icon(Ic::RefreshCw)
                .ghost()
                .disabled(s.loading)
                .on_click(on_store(&store, |s, cx| s.refresh(cx)))
                .into_any_element(),
        );
        if has_updates {
            out.push(
                button("update-all", update_all)
                    .icon(Ic::CircleArrowUp)
                    .primary()
                    .disabled(s.loading)
                    .on_click(on_store(&store, |s, cx| s.update_all(cx)))
                    .into_any_element(),
            );
        }
        out.push(
            button("new-skill", t!("New skill"))
                .icon(Ic::Plus)
                .disabled(self.form.is_some())
                .on_click(on_store(&store, |s, cx| s.new_skill(cx)))
                .into_any_element(),
        );
        out.push(
            button("install-from", t!("Install from…"))
                .icon(Ic::Download)
                .variant(if has_updates {
                    Variant::Default
                } else {
                    Variant::Primary
                })
                .disabled(self.add.is_some())
                .on_click(on_store(&store, |s, cx| s.install_from(cx)))
                .into_any_element(),
        );
        out
    }
}

impl Render for InstalledPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.header_actions(cx);
        let s = self.store.read(cx);
        let store = self.store.clone();
        let header = page_header(
            t!("Installed"),
            s.library
                .as_ref()
                .map(|l| l.status.clone())
                .unwrap_or_default(),
            s.loading,
            None,
            actions,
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
        let active = self.filter.active(skills);
        let chips_opts: Vec<_> = Filter::chips(skills)
            .into_iter()
            .map(|(f, label, n)| (f, SharedString::from(label), Some(n)))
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
        if self.form.is_some() {
            return page.child(scrolled_part(
                div()
                    .id("new-skill-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.form_scroll)
                    .child(self.form_view(cx)),
                &self.form_scroll,
            ));
        }
        if self.add.is_some() {
            return page.child(scrolled_part(
                div()
                    .id("install-from-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.form_scroll)
                    .child(self.add_view(cx)),
                &self.form_scroll,
            ));
        }
        if !self.shown.is_empty() {
            // Beside the filters: what they show is what Select all takes.
            tools.push(div().flex_1().into_any_element());
            if !self.selected.is_empty() {
                tools.push(small(t!("{} selected", self.selected.len()), cx).into_any_element());
            }
            tools.extend(select_buttons(
                "select-shown",
                self.selected.len(),
                self.shown.len(),
                listen(cx, |this, _, cx| {
                    this.selected = this.shown.iter().map(|r| r.key.clone()).collect();
                    cx.notify();
                }),
                listen(cx, |this, _, cx| {
                    this.take_selected(cx);
                }),
            ));
        }
        let page = page.child(toolbar(tools));
        let page = if active == Filter::Unused && !self.shown.is_empty() {
            page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .mb(px(GAP))
                    .child(small(unused_note(&self.shown), cx).flex_1().min_w_0()),
            )
        } else {
            page
        };

        if self.shown.is_empty() {
            let this = cx.entity().downgrade();
            return page.child(if skills.is_empty() {
                empty_state(Ic::Package,
                    t!("No skills installed yet"),
                    t!("Find skills on the Discover, Official and Topics pages, or install them with the skills CLI."),
                    vec![button("discover", t!("Discover skills")).icon(Ic::Compass)
                        .primary()
                        .on_click(on_store(&store, |s, cx| s.go(Page::Discover, cx)))
                        .into_any_element()],
                    cx,
                )
            } else {
                empty_state(Ic::Search,
                    t!("No matches"),
                    t!("Try a different filter."),
                    vec![button("clear", t!("Clear filters"))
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
        let selected = Rc::new(self.selected.clone());
        let this = cx.entity().downgrade();
        page.child(
            card(cx)
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .vertical_scrollbar(&self.list)
                .child(
                    list(self.list.clone(), move |ix, _, cx| {
                        rows.get(ix)
                            .map(|row| {
                                Self::row(ix, row, selected.contains(&row.key), &this, &store, cx)
                            })
                            .unwrap_or_else(|| div().into_any_element())
                    })
                    .size_full(),
                ),
        )
    }
}
