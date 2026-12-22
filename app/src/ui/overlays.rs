//! Things that sit above the pages: confirmation dialog, toast, command
//! palette and the first-launch access screen of the Mac App Store build.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::icons::Ic;
use super::store::{pages, Page, Store, Toast};
use super::theme::{pal, RADIUS};
use super::widgets::*;
use crate::data::actions::Confirm;
use crate::data::library::SkillLinks;
use crate::data::state::AppState;

fn scrim(cx: &App) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(pal(cx).scrim)
}

/// The agents a new skill is installed for, each one a check box. Agents
/// that read the folder the skill is saved in are ticked for good.
fn agent_picker(confirm: &Confirm, store: &Entity<Store>, cx: &App) -> Option<Stateful<Div>> {
    let p = pal(cx);
    let s = store.read(cx);
    let agents = confirm
        .agents
        .get(s.place)
        .or(confirm.agents.first())
        .filter(|a| !a.is_empty())?;
    Some(
        div()
            .id("dialog-agents")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(160.))
            .overflow_y_scroll()
            .child(small(t!("Agents that get it"), cx))
            .children(agents.iter().enumerate().map(|(n, agent)| {
                let on = agent.locked || !s.skipped.contains(&agent.id);
                let id = agent.id.clone();
                let store = store.clone();
                div()
                    .id(("agent", n))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(14.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(if on { p.text } else { p.border })
                            .text_size(px(10.))
                            .when(agent.locked, |el| el.opacity(0.5))
                            .when(on, |el| el.child("✓")),
                    )
                    .child(div().child(agent.name.clone()))
                    .when(agent.locked, |el| {
                        el.child(small(t!("reads the shared skills folder"), cx))
                    })
                    .when(!agent.locked, |el| {
                        el.cursor_pointer().on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| s.toggle_agent(&id, cx))
                        })
                    })
            })),
    )
}

/// The file actions of one installed skill, opened with a right click.
pub fn skill_menu(links: Rc<SkillLinks>, store: &Entity<Store>, cx: &App) -> AnyElement {
    let p = pal(cx);
    let dismiss = store.clone();
    deferred(
        scrim(cx)
            .id("skill-menu-scrim")
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| dismiss.update(cx, |s, cx| s.close_skill_menu(cx)))
            .child(
                div()
                    .id("skill-menu")
                    .w(px(440.))
                    .max_w(relative(0.9))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(14.))
                    .shadow_lg()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(links.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(px(12.))
                            .text_color(p.body)
                            .child(links.path.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(skill_file_buttons(&links, store, |s, cx| {
                                s.close_skill_menu(cx)
                            })),
                    )
                    .child(
                        div().flex().justify_end().child(
                            button("skill-menu-close", t!("Close"))
                                .on_click(on_store(store, |s, cx| s.close_skill_menu(cx))),
                        ),
                    ),
            ),
    )
    .with_priority(1)
    .into_any_element()
}

pub fn confirm_dialog(confirm: Rc<Confirm>, store: &Entity<Store>, cx: &App) -> AnyElement {
    let p = pal(cx);
    let dismiss = store.clone();
    let accept = button("dialog-accept", confirm.confirm.clone())
        .variant(if confirm.destructive {
            Variant::Danger
        } else {
            Variant::Primary
        })
        .on_click(on_store(store, |s, cx| s.accept_dialog(cx)));
    deferred(
        scrim(cx)
            .id("dialog-scrim")
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| dismiss.update(cx, |s, cx| s.dismiss_dialog(cx)))
            .child(
                div()
                    .id("dialog")
                    .w(px(if confirm.diff.is_empty() { 440. } else { 760. }))
                    .max_w(relative(0.9))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(14.))
                    .shadow_lg()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(confirm.title.clone()),
                    )
                    .child(
                        div()
                            .id("dialog-message")
                            .max_h(px(if confirm.diff.is_empty() { 380. } else { 200. }))
                            .overflow_y_scroll()
                            .text_color(p.body)
                            .child(confirm.message.clone()),
                    )
                    .when(!confirm.diff.is_empty(), |el| {
                        el.child(
                            div()
                                .id("dialog-diff")
                                .max_h(px(320.))
                                .overflow_y_scroll()
                                .child(diff_view(&confirm.diff, cx)),
                        )
                    })
                    .when(!confirm.places.is_empty(), |el| {
                        let chosen = store.read(cx).place;
                        el.child(
                            div()
                                .id("dialog-places")
                                .flex()
                                .flex_col()
                                .gap_1()
                                .max_h(px(220.))
                                .overflow_y_scroll()
                                .children(confirm.places.iter().enumerate().map(|(n, place)| {
                                    let on = n == chosen;
                                    div()
                                        .id(("place", n))
                                        .flex()
                                        .flex_col()
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(if on { p.text } else { p.border })
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.hover))
                                        .on_click({
                                            let store = store.clone();
                                            move |_, _, cx| {
                                                store.update(cx, |s, cx| s.choose_place(n, cx))
                                            }
                                        })
                                        .child(
                                            div()
                                                .font_weight(if on {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .ellipsis()
                                                .child(place.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(p.muted)
                                                .ellipsis()
                                                .child(place.note.clone()),
                                        )
                                })),
                        )
                    })
                    .children(agent_picker(&confirm, store, cx))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .mt_1()
                            .child(
                                button("dialog-cancel", t!("Cancel"))
                                    .on_click(on_store(store, |s, cx| s.dismiss_dialog(cx))),
                            )
                            .child(accept),
                    ),
            ),
    )
    .with_priority(1)
    .into_any_element()
}

pub fn toast(toast: Toast, store: &Entity<Store>, cx: &App) -> AnyElement {
    let p = pal(cx);
    div()
        .absolute()
        .bottom(px(20.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("toast")
                .occlude()
                .flex()
                .items_center()
                .gap_3()
                .max_w(px(620.))
                .px_4()
                .py_2p5()
                .rounded(px(RADIUS))
                .bg(if p.dark { p.card } else { p.text })
                .border_1()
                .border_color(p.border)
                .text_color(if p.dark { p.text } else { p.window })
                .shadow_lg()
                .when(toast.busy, |el| {
                    el.child(
                        gpui_kit::component::spinner::Spinner::new().color(if p.dark {
                            p.text
                        } else {
                            p.window
                        }),
                    )
                })
                .when(toast.error, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded_full()
                            .bg(p.danger)
                            .text_color(white())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(12.))
                            .child("!"),
                    )
                })
                .child(div().flex_1().min_w_0().child(toast.text.clone()))
                .when(toast.undo, |el| {
                    let store = store.clone();
                    el.child(
                        div()
                            .id("toast-undo")
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .px_1()
                            .child(t!("Undo"))
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.undo(cx))),
                    )
                })
                .when(!toast.busy, |el| {
                    let store = store.clone();
                    el.child(
                        div()
                            .id("toast-close")
                            .cursor_pointer()
                            .px_1()
                            .opacity(0.7)
                            .child("×")
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.show(None, cx))),
                    )
                }),
        )
        .into_any_element()
}

/// The command palette under a scrim, near the top of the window.
pub fn scrim_top(palette: Entity<CommandPalette>, cx: &App) -> AnyElement {
    let close = palette.clone();
    deferred(
        scrim(cx)
            .id("palette-scrim")
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(90.))
            .on_click(move |_, window, cx| {
                let f = close.read(cx).on_close.clone();
                f(window, cx);
            })
            .child(palette),
    )
    .with_priority(1)
    .into_any_element()
}

// ------------------------------------------------------- command palette

#[derive(Clone)]
struct Command {
    label: SharedString,
    hint: SharedString,
    run: Rc<dyn Fn(&mut App)>,
}

/// ⌘K: jump to a page, a skill or an action by typing part of its name.
pub struct CommandPalette {
    input: Entity<InputState>,
    commands: Vec<Command>,
    matches: Vec<usize>,
    index: usize,
    scroll: ScrollHandle,
    pub on_close: Handler,
    _sub: Subscription,
}

impl CommandPalette {
    pub fn new(
        store: Entity<Store>,
        on_close: Handler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("Go to a page, skill or action…"))
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.filter(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.run(window, cx),
                _ => {}
            },
        );
        let commands = commands(&store, cx);
        let mut this = Self {
            input,
            commands,
            matches: Vec::new(),
            index: 0,
            scroll: ScrollHandle::new(),
            on_close,
            _sub: sub,
        };
        this.filter(cx);
        this
    }

    fn filter(&mut self, cx: &App) {
        let query = input_text(&self.input, cx).to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.matches = self
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                let text = format!("{} {}", c.label, c.hint).to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .map(|(i, _)| i)
            .take(50)
            .collect();
        self.index = 0;
        self.scroll.scroll_to_item(0);
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self
            .matches
            .get(self.index)
            .and_then(|&i| self.commands.get(i))
            .cloned()
        else {
            return;
        };
        (self.on_close)(window, cx);
        (command.run)(cx);
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.index = index.min(self.matches.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.index);
        cx.notify();
    }
}

fn commands(store: &Entity<Store>, cx: &App) -> Vec<Command> {
    let mac = store.read(cx).boot.mac;
    let go = |page: Page| -> Rc<dyn Fn(&mut App)> {
        let store = store.clone();
        Rc::new(move |cx| store.update(cx, |s, cx| s.go(page, cx)))
    };
    let mut list: Vec<Command> = pages()
        .enumerate()
        .map(|(i, (page, label))| Command {
            label: crate::i18n::tr(label).into(),
            hint: if i < 9 {
                t!("Page · {}{}", if mac { "⌘" } else { "Ctrl " }, i + 1).into()
            } else {
                t!("Page").into()
            },
            run: go(page),
        })
        .collect();
    let st = store.clone();
    list.push(Command {
        label: t!("New skill").into(),
        hint: t!("Action").into(),
        run: Rc::new(move |cx| st.update(cx, |s, cx| s.new_skill(cx))),
    });
    let st = store.clone();
    list.push(Command {
        label: t!("Install from GitHub or a folder").into(),
        hint: t!("Action").into(),
        run: Rc::new(move |cx| st.update(cx, |s, cx| s.install_from(cx))),
    });
    let st = store.clone();
    list.push(Command {
        label: t!("Refresh").into(),
        hint: if mac {
            t!("Action · ⌘R").into()
        } else {
            t!("Action · Ctrl R").into()
        },
        run: Rc::new(move |cx| st.update(cx, |s, cx| s.refresh(cx))),
    });
    let st = store.clone();
    list.push(Command {
        label: t!("Check for skill updates").into(),
        hint: t!("Action").into(),
        run: Rc::new(move |cx| {
            st.update(cx, |s, cx| {
                s.go(Page::Health, cx);
                s.check_updates(cx);
            })
        }),
    });
    let st = store.clone();
    list.push(Command {
        label: t!("Check security audits").into(),
        hint: t!("Action").into(),
        run: Rc::new(move |cx| {
            st.update(cx, |s, cx| {
                s.go(Page::Audits, cx);
                s.check_audits(cx);
            })
        }),
    });
    if let Some(lib) = &store.read(cx).library {
        for skill in &lib.skills {
            let st = store.clone();
            let key = skill.key.clone();
            list.push(Command {
                label: skill.name.clone().into(),
                hint: t!("Skill · {}", skill.source).into(),
                run: Rc::new(move |cx| {
                    let key = key.clone();
                    st.update(cx, |s, cx| s.open_skill(key, cx))
                }),
            });
        }
    }
    list
}

impl Render for CommandPalette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let rows = self.matches.iter().enumerate().map(|(row, &i)| {
            let c = &self.commands[i];
            let on = row == self.index;
            div()
                .id(row)
                .flex()
                .items_center()
                .gap_3()
                .h(px(32.))
                .px_3()
                .rounded(px(7.))
                .cursor_pointer()
                .when(on, |el| el.bg(p.selected))
                .child(div().flex_1().ellipsis().child(c.label.clone()))
                .child(small(c.hint.clone(), cx).flex_none())
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.index != row {
                        this.index = row;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.index = row;
                    this.run(window, cx);
                }))
        });
        div()
            .id("palette")
            .w(px(560.))
            .max_w(relative(0.9))
            .h_auto()
            .max_h(px(440.))
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .rounded(px(14.))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "down" => this.select(this.index + 1, cx),
                    "up" => this.select(this.index.saturating_sub(1), cx),
                    "escape" => (this.on_close.clone())(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(Input::new(&self.input).cleanable(false))
            .child(
                div()
                    .id("palette-list")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(self.matches.is_empty(), |el| {
                        el.child(muted(t!("Nothing matches."), cx).p_3())
                    }),
            )
    }
}

// --------------------------------------------------------- access screen

/// Full-window first-launch screen of the sandboxed Mac App Store build: asks
/// for access to the home folder, where agents keep their skills.
pub struct AccessScreen {
    home: String,
    state: Arc<AppState>,
    error: String,
    on_granted: Handler,
}

impl AccessScreen {
    pub fn new(home: String, state: Arc<AppState>, on_granted: Handler) -> Self {
        Self {
            home,
            state,
            error: String::new(),
            on_granted,
        }
    }
}

impl Render for AccessScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let this = cx.entity().downgrade();
        let grant = handler(move |window, cx| {
            let Some(this) = this.upgrade() else { return };
            let state = this.read(cx).state.clone();
            // The folder picker is modal and runs on the main thread. A task
            // runs it outside this event handler, so GPUI's state isn't
            // borrowed while the picker's run loop draws the window.
            window
                .spawn(cx, async move |cx| {
                    let result = crate::data::app::grant_access(&state);
                    cx.update(|window, cx| match result {
                        Ok(()) => {
                            let f = this.read(cx).on_granted.clone();
                            f(window, cx);
                        }
                        // An empty message means the user closed the picker.
                        Err(e) => this.update(cx, |t, cx| {
                            t.error = e;
                            cx.notify();
                        }),
                    })
                    .ok();
                })
                .detach();
        });
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .max_w(px(460.))
                .text_center()
                .child(logo(56., cx))
                .child(
                    div()
                        .text_size(px(22.))
                        .font_weight(FontWeight::BOLD)
                        .child(t!("Allow access to your skills")),
                )
                .child(body(
                    t!(
                        "Coding agents keep their skills in folders inside your home folder, \
                         like ~/.claude/skills and ~/.agents/skills. macOS needs you to choose \
                         your home folder once so SkillsMate can read and update them."
                    ),
                    cx,
                ))
                .child(muted(
                    t!("SkillsMate only changes skill folders, and backs up before every change."),
                    cx,
                ))
                .child(
                    button("grant", t!("Choose Home Folder…"))
                        .icon(Ic::FolderOpen)
                        .primary()
                        .on_click(grant),
                )
                .when(!self.home.is_empty(), |el| {
                    el.child(small(t!("Your home folder is {}", self.home), cx))
                })
                .when(!self.error.is_empty(), |el| {
                    el.child(div().text_color(p.danger).child(self.error.clone()))
                }),
        )
    }
}
