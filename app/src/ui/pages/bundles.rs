//! Groups: the user's own sets of skills, switched on or off per project.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{load, observe};
use crate::data::bundles::{self, BundleRow, BundlesView, ProjectRow};
use crate::ui::icons::Ic;
use crate::ui::store::Store;
use crate::ui::theme::{pal, GAP};
use crate::ui::widgets::*;

struct Form {
    /// The group being edited; `None` for a new one.
    old: Option<String>,
    name: Entity<InputState>,
    picked: HashSet<String>,
    saving: bool,
    error: String,
}

pub struct BundlesPage {
    store: Entity<Store>,
    view: Option<Rc<BundlesView>>,
    error: String,
    form: Option<Form>,
    revision: usize,
    scroll: ScrollHandle,
    /// Of the form's list of skills.
    skills_scroll: ScrollHandle,
    task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl BundlesPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            observe(&store, cx),
            // Switches and deletes end in a rescan.
            cx.observe(&store, |this: &mut Self, store, cx| {
                let revision = store.read(cx).revision;
                if revision != this.revision {
                    this.revision = revision;
                    this.load(cx);
                }
            }),
        ];
        let mut this = Self {
            revision: store.read(cx).revision,
            store,
            view: None,
            error: String::new(),
            form: None,
            scroll: ScrollHandle::new(),
            skills_scroll: ScrollHandle::new(),
            task: None,
            save_task: None,
            _subs: subs,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        // The first scan's revision change loads it.
        if self.store.read(cx).library.is_none() {
            return;
        }
        self.task = Some(load(
            &self.store,
            cx,
            |st| async move { bundles::view(&st).await },
            |this, result, _| match result {
                Ok(v) => {
                    this.view = Some(Rc::new(v));
                    this.error.clear();
                }
                Err(e) => this.error = e,
            },
        ));
    }

    fn open_form(
        &mut self,
        group: Option<&BundleRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("Web, Mobile, Writing…")));
        if let Some(g) = group {
            name.update(cx, |s, cx| s.set_value(g.name.clone(), window, cx));
        }
        name.update(cx, |s, cx| s.focus(window, cx));
        self.form = Some(Form {
            old: group.map(|g| g.name.clone()),
            name,
            picked: group
                .map(|g| g.skills.iter().cloned().collect())
                .unwrap_or_default(),
            saving: false,
            error: String::new(),
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        if form.saving {
            return;
        }
        form.saving = true;
        let name = form.name.read(cx).value().to_string();
        let old = form.old.clone();
        let mut skills: Vec<String> = form.picked.iter().cloned().collect();
        skills.sort_by_key(|s| s.to_lowercase());
        self.save_task = Some(load(
            &self.store,
            cx,
            move |st| async move { bundles::save(&st, old, name, skills).await },
            |this, result, cx| match result {
                Ok(()) => {
                    this.form = None;
                    this.load(cx);
                }
                Err(e) => {
                    if let Some(form) = &mut this.form {
                        form.saving = false;
                        form.error = e;
                    }
                }
            },
        ));
        cx.notify();
    }

    fn form(&self, form: &Form, skills: &[String], cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        section(
            if form.old.is_some() {
                t!("Edit group")
            } else {
                t!("New group")
            },
            t!("{} picked", form.picked.len()),
            select_buttons(
                "group-pick",
                // Only what the list shows: a picked skill that was removed
                // since isn't one Select all could add.
                skills.iter().filter(|s| form.picked.contains(*s)).count(),
                skills.len(),
                {
                    let all = skills.to_vec();
                    listen(cx, move |this, _, cx| {
                        if let Some(form) = &mut this.form {
                            form.picked = all.iter().cloned().collect();
                        }
                        cx.notify();
                    })
                },
                listen(cx, |this, _, cx| {
                    if let Some(form) = &mut this.form {
                        form.picked.clear();
                    }
                    cx.notify();
                }),
            ),
            cx,
        )
        .mb(px(GAP))
        .child(Input::new(&form.name))
        .child(scrolled_list(
            div()
                .id("group-skills")
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(320.))
                .overflow_y_scroll()
                .children(skills.iter().enumerate().map(|(i, skill)| {
                    let key = skill.clone();
                    tick(form.picked.contains(skill), skill.clone(), cx)
                        .id(("group-skill", i))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(form) = &mut this.form {
                                if !form.picked.remove(&key) {
                                    form.picked.insert(key.clone());
                                }
                            }
                            cx.notify();
                        }))
                })),
            &self.skills_scroll,
        ))
        .when(!form.error.is_empty(), |el| {
            el.child(div().text_color(p.danger).child(form.error.clone()))
        })
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("group-cancel", t!("Cancel"))
                        .disabled(form.saving)
                        .on_click(listen(cx, |this, _, cx| {
                            this.form = None;
                            cx.notify();
                        })),
                )
                .child(
                    button("group-save", t!("Save"))
                        .icon(Ic::Check)
                        .primary()
                        .busy(form.saving)
                        .disabled(form.picked.is_empty())
                        .on_click(listen(cx, |this, _, cx| this.save(cx))),
                ),
        )
        .into_any_element()
    }

    fn group(&self, i: usize, g: &BundleRow, cx: &mut Context<Self>) -> AnyElement {
        let name = g.name.clone();
        div()
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(16.))
            .py(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(strong(g.name.clone()).ellipsis())
                    .child(small(g.note.clone(), cx)),
            )
            .child(
                button(("group-edit", i), t!("Edit"))
                    .small()
                    .on_click(listen(cx, move |this, window, cx| {
                        let Some(view) = this.view.clone() else {
                            return;
                        };
                        this.open_form(view.groups.get(i), window, cx);
                    })),
            )
            .child(
                button(("group-delete", i), t!("Delete…"))
                    .small()
                    .danger()
                    .on_click(on_store(&self.store, move |s, cx| {
                        let name = name.clone();
                        s.act(cx, |st| async move {
                            bundles::prepare_delete(&st, name).await.map(Some)
                        })
                    })),
            )
            .into_any_element()
    }

    fn project(&self, i: usize, project: &ProjectRow, cx: &App) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(16.))
            .py(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(260.))
                    .flex_none()
                    .min_w_0()
                    .child(strong(project.title.clone()).ellipsis())
                    .child(small(project.place.clone(), cx).ellipsis()),
            )
            .child(div().flex().flex_1().flex_wrap().gap_4().children(
                project.groups.iter().enumerate().map(|(n, (name, on))| {
                    let (dir, group, to) = (project.dir.clone(), name.clone(), !on);
                    let store = self.store.clone();
                    tick(*on, name.clone(), cx)
                        .id(SharedString::from(format!("switch-{i}-{n}")))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            let (dir, group) = (dir.clone(), group.clone());
                            store.update(cx, |s, cx| {
                                s.act(cx, move |st| async move {
                                    bundles::prepare_switch(&st, dir, group, to).await.map(Some)
                                })
                            })
                        })
                }),
            ))
            .into_any_element()
    }
}

impl Render for BundlesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        scrolled(self.page(window, cx), &scroll)
    }
}

impl BundlesPage {
    fn page(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = self.view.clone();
        let can_add = self.form.is_none() && view.as_ref().is_some_and(|v| !v.skills.is_empty());
        let header = page_header(
            t!("Groups"),
            view.as_ref().map(|v| v.status.clone()).unwrap_or_default(),
            view.is_none() && self.error.is_empty(),
            None,
            vec![button("group-new", t!("New group"))
                .icon(Ic::Plus)
                .primary()
                .disabled(!can_add)
                .on_click(listen(cx, |this, window, cx| {
                    this.open_form(None, window, cx)
                }))
                .into_any_element()],
            cx,
        );
        let page = page_scroll("groups-page")
            .track_scroll(&self.scroll)
            .child(header);
        if !self.error.is_empty() {
            return page.child(empty_state(
                Ic::TriangleAlert,
                t!("Can't show your groups"),
                self.error.clone(),
                vec![],
                cx,
            ));
        }
        let Some(view) = view else {
            return page.child(skeleton(4, cx));
        };
        if let Some(form) = &self.form {
            return page.child(self.form(form, &view.skills, cx));
        }
        if view.groups.is_empty() {
            return page.child(empty_state(Ic::Layers,
                t!("No groups yet"),
                if view.skills.is_empty() {
                    t!("Groups are for the global skills Claude Code has, and it has none yet.")
                } else {
                    t!("Put skills you use together in a group, such as Web or Writing. Then turn whole groups off in the projects that don't need them, so Claude Code lists only what fits. Other agents aren't affected.")
                },
                vec![],
                cx,
            ));
        }
        let groups = view
            .groups
            .iter()
            .enumerate()
            .map(|(i, g)| self.group(i, g, cx))
            .collect();
        let projects: Vec<AnyElement> = view
            .projects
            .iter()
            .enumerate()
            .map(|(i, r)| self.project(i, r, cx))
            .collect();
        page.child(list_card(groups, cx).mb(px(20.)))
            .child(list_title(
                t!("Projects"),
                t!("Untick a group to hide its skills from Claude Code in that project"),
                cx,
            ))
            .child(if projects.is_empty() {
                muted(
                    t!("No projects found. SkillsMate looks at the projects you opened in Claude Code and Codex."),
                    cx,
                )
                .into_any_element()
            } else {
                list_card(projects, cx).into_any_element()
            })
    }
}
