//! Small building blocks shared by every page.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement, ScrollbarHandle};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, Size as CSize};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::icons::Ic;
use super::store::{PreviewOf, Store};
use super::theme::{pal, GAP, PAD, RADIUS, TITLEBAR};
use crate::data::detail::DiffRow;
use crate::data::explore::SkillCard;
use crate::data::library::{Bar, SkillLinks};

pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
/// Called with the value a control changed to.
pub type OnChange<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// Wraps a closure as a click handler.
pub fn handler(f: impl Fn(&mut Window, &mut App) + 'static) -> Handler {
    Rc::new(f)
}

/// A click handler that updates the store.
pub fn on_store(
    store: &Entity<Store>,
    f: impl Fn(&mut Store, &mut Context<Store>) + 'static,
) -> Handler {
    let store = store.clone();
    Rc::new(move |_, cx| store.update(cx, |s, cx| f(s, cx)))
}

// ----------------------------------------------------------------- logo

pub const LOGO: &str = "skillsmate/logo.svg";

pub fn logo(size: f32, cx: &App) -> Svg {
    svg()
        .path(LOGO)
        .size(px(size))
        .flex_none()
        .text_color(pal(cx).text)
}

pub fn spinner(cx: &App) -> Spinner {
    Spinner::new().with_size(CSize::Small).color(pal(cx).muted)
}

// --------------------------------------------------------------- button

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Default,
    Primary,
    Danger,
    Ghost,
    /// Ghost in muted text, for an action that shouldn't draw the eye in a
    /// long list.
    Quiet,
}

#[derive(gpui_kit::IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: Variant,
    busy: bool,
    disabled: bool,
    small: bool,
    icon: Option<Ic>,
    on_click: Option<Handler>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        variant: Variant::Default,
        busy: false,
        disabled: false,
        small: false,
        icon: None,
        on_click: None,
    }
}

impl Button {
    pub fn primary(mut self) -> Self {
        self.variant = Variant::Primary;
        self
    }
    pub fn danger(mut self) -> Self {
        self.variant = Variant::Danger;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.variant = Variant::Ghost;
        self
    }
    pub fn quiet(mut self) -> Self {
        self.variant = Variant::Quiet;
        self
    }
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    /// An icon before the label.
    pub fn icon(mut self, icon: Ic) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal(cx);
        let off = self.disabled || self.busy;
        let (bg, fg, border, hover) = match self.variant {
            Variant::Primary => (p.accent, p.accent_text, p.accent, p.accent.opacity(0.88)),
            Variant::Danger => (p.card, p.danger, p.border, p.hover),
            Variant::Ghost => (transparent_black(), p.text, transparent_black(), p.hover),
            Variant::Quiet => (transparent_black(), p.muted, transparent_black(), p.hover),
            Variant::Default => (p.card, p.text, p.border, p.hover),
        };
        let mut el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(if self.small { 24. } else { 28. }))
            .px(px(if self.small { 9. } else { 12. }))
            .rounded(px(7.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer();
        if self.variant == Variant::Default || self.variant == Variant::Danger {
            el = el.shadow_xs();
        }
        if off {
            el = el.opacity(0.55).cursor_default();
        } else {
            el = el.hover(move |s| s.bg(hover));
            if let Some(f) = self.on_click {
                el = el.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    f(window, cx)
                });
            }
        }
        el.when(self.busy, |el| {
            el.child(Spinner::new().with_size(CSize::XSmall).color(fg))
        })
        .when_some(self.icon.filter(|_| !self.busy), |el, icon| {
            el.child(sized_icon(icon, if self.small { 13. } else { 14. }).text_color(fg))
        })
        .child(self.label)
    }
}

/// An icon `size` pixels wide, in the text colour around it unless given
/// another.
pub fn sized_icon(icon: Ic, size: f32) -> Icon {
    Icon::new(icon).with_size(CSize::Size(px(size)))
}

/// A small muted icon, for a label or a line of details.
pub fn hint_icon(icon: Ic, cx: &App) -> Icon {
    sized_icon(icon, 13.).text_color(pal(cx).muted)
}

/// "Select all" and "Deselect all" for a list of check boxes, `picked` of
/// `total` ticked. Each is off when it would change nothing.
pub fn select_buttons(
    id: &'static str,
    picked: usize,
    total: usize,
    all: Handler,
    none: Handler,
) -> Vec<AnyElement> {
    vec![
        button((id, 0usize), t!("Select all"))
            .icon(Ic::ListChecks)
            .small()
            .disabled(picked >= total)
            .on_click(all)
            .into_any_element(),
        button((id, 1usize), t!("Deselect all"))
            .icon(Ic::ListX)
            .small()
            .disabled(picked == 0)
            .on_click(none)
            .into_any_element(),
    ]
}

/// Clickable text with a hover background, used for "‹ Back" and links.
pub fn link_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: Handler,
    cx: &App,
) -> Stateful<Div> {
    let p = pal(cx);
    div()
        .id(id)
        .px_1p5()
        .py_0p5()
        .rounded(px(6.))
        .text_color(p.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(p.hover).text_color(p.text))
        .child(label.into())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx)
        })
}

/// The arrow of something that opens: right when closed, down when open.
pub fn chevron(open: bool, cx: &App) -> Icon {
    Icon::new(if open {
        Ic::ChevronDown
    } else {
        Ic::ChevronRight
    })
    .with_size(CSize::Small)
    .text_color(pal(cx).muted)
}

// ----------------------------------------------------------- status mark

/// A check box with its label. The caller makes it clickable.
pub fn tick(on: bool, label: impl Into<SharedString>, cx: &App) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(14.))
                .rounded(px(3.))
                .border_1()
                .border_color(if on { p.text } else { p.border })
                .when(on, |el| el.child(sized_icon(Ic::Check, 10.))),
        )
        .child(small(label, cx))
}

/// The file actions of an installed skill: open SKILL.md, show the folder,
/// copy the path and, for a skill from skills.sh, copy its install command.
/// `after` runs after each one (the menu closes itself with it).
pub fn skill_file_buttons(
    links: &Rc<SkillLinks>,
    store: &Entity<Store>,
    after: fn(&mut Store, &mut Context<Store>),
) -> Vec<AnyElement> {
    let reveal = if cfg!(target_os = "macos") {
        t!("Show in Finder")
    } else if cfg!(target_os = "windows") {
        t!("Show in Explorer")
    } else {
        t!("Show in file manager")
    };
    type Run = fn(&mut Store, &SkillLinks, &mut Context<Store>);
    let mut items: Vec<(&'static str, &'static str, Ic, Run)> = vec![
        (
            "file-open",
            t!("Open SKILL.md"),
            Ic::FileText,
            Store::open_skill_md,
        ),
        ("file-reveal", reveal, Ic::FolderOpen, Store::reveal_skill),
        (
            "file-copy-path",
            t!("Copy path"),
            Ic::Copy,
            Store::copy_skill_path,
        ),
    ];
    if !links.command.is_empty() {
        items.push((
            "file-copy-command",
            t!("Copy install command"),
            Ic::SquareTerminal,
            Store::copy_install_command,
        ));
    }
    items
        .into_iter()
        .map(|(id, label, icon, run)| {
            let links = links.clone();
            button(id, label)
                .small()
                .icon(icon)
                .on_click(on_store(store, move |s, cx| {
                    run(s, &links, cx);
                    after(s, cx);
                }))
                .into_any_element()
        })
        .collect()
}

/// Round status marker: 0 fine, 1 warning, 2 problem, 3 neutral, 4 tip. Only
/// problems get colour; the text beside it always carries the meaning.
pub fn status_mark(kind: u8, cx: &App) -> Div {
    let p = pal(cx);
    let (glyph, bg, fg, border) = match kind {
        0 => ("✓", transparent_black(), p.muted, p.muted),
        1 => ("!", p.warn, black(), p.warn),
        2 => ("✕", p.danger, white(), p.danger),
        4 => ("i", transparent_black(), p.muted, p.muted),
        _ => ("–", transparent_black(), p.muted, p.muted),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .line_height(px(11.))
        .child(glyph)
}

// ------------------------------------------------------------------ pill

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Accent,
    Warn,
}

pub fn pill(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let p = pal(cx);
    let (bg, fg) = match tone {
        Tone::Plain => (p.subtle, p.body),
        Tone::Accent => (p.accent_soft, p.accent),
        Tone::Warn => (p.warn.opacity(0.2), p.text),
    };
    div()
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded_full()
        .border_1()
        .border_color(if tone == Tone::Plain {
            p.border
        } else {
            transparent_black()
        })
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(text.into())
}

// ----------------------------------------------------------------- text

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(pal(cx).muted).child(text.into())
}

pub fn small(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_color(pal(cx).muted)
        .text_size(px(12.))
        .child(text.into())
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn body(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(pal(cx).body).child(text.into())
}

/// The folder of a skill in a list row.
pub fn path_line(path: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(hint_icon(Ic::Folder, cx).flex_none())
        .child(small(path, cx).font_family(mono(cx)).ellipsis().min_w_0())
}

/// One line, cut with "…".
pub trait Ellipsis: Styled + Sized {
    fn ellipsis(self) -> Self {
        self.overflow_hidden().whitespace_nowrap().text_ellipsis()
    }
}
impl<T: Styled> Ellipsis for T {}

// ----------------------------------------------------------- page parts

pub struct Back {
    pub label: SharedString,
    pub on_click: Handler,
}

pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    busy: bool,
    back: Option<Back>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let p = pal(cx);
    let subtitle = subtitle.into();
    div()
        .flex()
        .flex_none()
        .items_end()
        .gap(px(GAP))
        .pb(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .when_some(back, |el, back| {
                    el.child(
                        div().flex().child(
                            link_button("back", back.label, back.on_click, cx)
                                .flex()
                                .items_center()
                                .gap_0p5()
                                .ml(px(-6.))
                                .child(sized_icon(Ic::ChevronLeft, 14.))
                                .flex_row_reverse(),
                        ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(22.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text)
                        .child(div().ellipsis().child(title.into()))
                        .when(busy, |el| el.child(spinner(cx))),
                )
                .when(!subtitle.is_empty(), |el| {
                    el.child(div().text_color(p.muted).ellipsis().child(subtitle))
                }),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .justify_end()
                .gap_2()
                .children(actions),
        )
}

pub fn card(cx: &App) -> Div {
    let p = pal(cx);
    div()
        .bg(p.card)
        .border_1()
        .border_color(p.border)
        .rounded(px(RADIUS))
}

pub fn section(
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    section_with(None, title, note, actions, cx)
}

/// A section with an icon before its title.
pub fn icon_section(
    icon: Ic,
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    section_with(Some(icon), title, note, actions, cx)
}

fn section_with(
    icon: Option<Ic>,
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let title = title.into();
    let note = note.into();
    let head = !title.is_empty() || !note.is_empty() || !actions.is_empty();
    card(cx)
        .flex()
        .flex_col()
        .gap(px(GAP))
        .p(px(16.))
        .min_w_0()
        .when(head, |el| {
            el.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .when_some(icon, |el, icon| {
                        el.child(sized_icon(icon, 15.).text_color(pal(cx).muted))
                    })
                    .when(!title.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                    })
                    .when(!note.is_empty(), |el| el.child(small(note, cx)))
                    .child(div().flex_1())
                    .children(actions),
            )
        })
}

pub fn stat_tile(
    id: impl Into<ElementId>,
    icon: Ic,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    note: impl Into<SharedString>,
    on_click: Option<Handler>,
    cx: &App,
) -> Stateful<Div> {
    let p = pal(cx);
    let note: SharedString = note.into();
    let el = card(cx)
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(150.))
        .gap_0p5()
        .px(px(16.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(hint_icon(icon, cx))
                .child(small(label, cx).ellipsis().flex_1().min_w_0())
                .when(on_click.is_some(), |el| el.child(chevron(false, cx))),
        )
        .child(
            div()
                .text_size(px(22.))
                .font_weight(FontWeight::SEMIBOLD)
                .ellipsis()
                .child(value.into()),
        )
        .child(small(if note.is_empty() { " ".into() } else { note }, cx).ellipsis());
    match on_click {
        Some(f) => el
            .cursor_pointer()
            .hover(move |s| s.border_color(p.muted))
            .on_click(move |_, window, cx| f(window, cx)),
        None => el,
    }
}

pub fn tiles(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(GAP))
        .mb(px(GAP))
        .children(children)
}

/// Two columns that wrap to one on narrow windows.
/// The cards of a row are as tall as the tallest.
pub fn columns(children: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(GAP))
        .mb(px(GAP))
        .children(children.into_iter().map(|c| c.flex_1().min_w(px(320.))))
}

/// Ranked horizontal bars: one hue, largest first, values beside the label.
pub fn bar_list(rows: &[Bar], empty: &str, cx: &App) -> AnyElement {
    if rows.is_empty() {
        return muted(empty.to_owned(), cx).into_any_element();
    }
    let p = pal(cx);
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .children(rows.iter().map(|row| {
            let fraction = (row.fraction.clamp(0., 1.)).max(0.02);
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_between()
                        .child(div().ellipsis().child(row.label.clone()))
                        .child(muted(row.value.clone(), cx).flex_none()),
                )
                .child(
                    div().h(px(6.)).w_full().rounded_full().bg(p.subtle).child(
                        div()
                            .h_full()
                            .w(relative(fraction))
                            .rounded_full()
                            .bg(p.bar),
                    ),
                )
        }))
        .into_any_element()
}

pub fn empty_state(
    icon: Ic,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .py(px(56.))
        .px(px(PAD))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .mb_1()
                .rounded_full()
                .bg(pal(cx).subtle)
                .child(sized_icon(icon, 20.).text_color(pal(cx).muted)),
        )
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(muted(message, cx).max_w(px(460.)).text_center())
        .child(div().flex().gap_2().mt_2().children(actions))
}

/// Grey placeholder rows shown while a list loads.
pub fn skeleton(rows: usize, cx: &App) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .children((0..rows).map(move |_| div().h(px(46.)).rounded(px(RADIUS)).bg(p.subtle)))
}

/// A list inside a card, rows split by hairlines.
pub fn list_card(rows: Vec<AnyElement>, cx: &App) -> Div {
    let p = pal(cx);
    let n = rows.len();
    card(cx)
        .flex()
        .flex_col()
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(move |(i, row)| {
            div()
                .when(i + 1 < n, |el| el.border_b_1().border_color(p.separator))
                .child(row)
        }))
}

/// A list title with its status beside it.
pub fn list_title(title: &str, status: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap_2()
        .mb_2()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(small(status, cx))
}

// ---------------------------------------------------------------- chips

/// Filter chips: one choice at a time, each with its count.
pub fn chips<T: Copy + PartialEq + 'static>(
    id: &str,
    value: T,
    options: Vec<(T, SharedString, Option<usize>)>,
    on_change: OnChange<T>,
    cx: &App,
) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .flex_wrap()
        .gap_1p5()
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(i, (v, label, count))| {
                    let on = v == value;
                    let f = on_change.clone();
                    div()
                        .id(SharedString::from(format!("{id}-{i}")))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .h(px(26.))
                        .px(px(10.))
                        .rounded_full()
                        .border_1()
                        .border_color(if on { p.text } else { p.border })
                        .bg(if on { p.text } else { p.card })
                        .text_color(if on { p.window } else { p.text })
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .when(!on, |el| el.hover(move |s| s.bg(p.hover)))
                        .child(label)
                        .when_some(count, |el, c| {
                            el.child(div().text_size(px(11.)).opacity(0.7).child(c.to_string()))
                        })
                        .on_click(move |_, window, cx| f(v, window, cx))
                }),
        )
}

// ---------------------------------------------------------------- search

/// A one-line search box. Escape clears it.
pub fn search_input(placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .clean_on_escape()
    })
}

pub fn search_field(state: &Entity<InputState>, cx: &App) -> AnyElement {
    let p = pal(cx);
    div()
        .flex_1()
        .min_w(px(200.))
        .max_w(px(420.))
        .child(
            Input::new(state)
                .prefix(
                    Icon::new(Ic::Search)
                        .with_size(CSize::Small)
                        .text_color(p.muted),
                )
                .cleanable(true),
        )
        .into_any_element()
}

/// Calls `f` whenever the text of `state` changes.
pub fn on_input_change<V: 'static>(
    state: &Entity<InputState>,
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.subscribe(state, move |this, _, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change) {
            f(this, cx);
            cx.notify();
        }
    })
}

pub fn input_text(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().to_string()
}

pub fn toolbar(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(GAP))
        .mb(px(GAP))
        .children(children)
}

// ------------------------------------------------------------------ diff

/// The lines of a diff. An added line the security scan flags gets a mark.
pub fn diff_view(rows: &[DiffRow], cx: &App) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(p.separator)
        .font_family(mono(cx))
        .text_size(px(12.))
        .children(rows.iter().map(|row| {
            let (prefix, bg, weight) = match row.kind {
                _ if row.risky => ("+ ", p.warn.opacity(0.35), FontWeight::SEMIBOLD),
                0 => ("", p.subtle, FontWeight::SEMIBOLD),
                1 => ("+ ", p.add, FontWeight::NORMAL),
                2 => ("− ", p.del, FontWeight::NORMAL),
                4 => ("", transparent_black(), FontWeight::NORMAL),
                _ => ("  ", transparent_black(), FontWeight::NORMAL),
            };
            let mark = if row.risky { t!("  ‹ read this") } else { "" };
            div()
                .px_2()
                .bg(bg)
                .font_weight(weight)
                .when(row.kind == 4, |el| el.text_color(p.muted))
                .child(format!("{prefix}{}{mark}", row.text))
        }))
}

// ------------------------------------------------------------ skill card

/// A skill on skills.sh, with Preview and Install. One that can't be
/// downloaded has View, its page on skills.sh.
pub fn skill_card_row(card: &SkillCard, store: &Entity<Store>, cx: &App) -> AnyElement {
    let s = store.read(cx);
    let id = format!("{}/{}", card.source, card.slug);
    let installing = s.installing.clone();
    let mut meta = card.source.clone();
    if !card.installs.is_empty() {
        meta.push_str(" · ");
        meta.push_str(&card.installs);
    }
    let url = card.url.clone();
    let of = PreviewOf {
        source: card.source.clone(),
        slug: card.slug.clone(),
        url: card.url.clone(),
        official: card.official,
    };
    let (source, slug) = (card.source.clone(), card.slug.clone());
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
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(strong(card.name.clone()).ellipsis())
                        .when(card.official, |el| {
                            el.child(pill(t!("Official"), Tone::Plain, cx))
                        })
                        .when(card.installed, |el| {
                            el.child(pill(t!("Installed"), Tone::Plain, cx))
                        }),
                )
                .when(!card.description.is_empty(), |el| {
                    el.child(
                        body(card.description.clone(), cx)
                            .line_clamp(2)
                            .text_ellipsis(),
                    )
                })
                .child(small(meta, cx).ellipsis()),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .gap_2()
                .child(if card.installable {
                    button(SharedString::from(format!("preview-{id}")), t!("Preview"))
                        .ghost()
                        .on_click(on_store(store, move |s, cx| s.open_preview(of.clone(), cx)))
                } else {
                    button(SharedString::from(format!("view-{id}")), t!("View"))
                        .ghost()
                        .on_click(on_store(store, move |s, cx| s.open_url(&url, cx)))
                })
                .when(!card.installed && card.installable, |el| {
                    el.child(
                        button(SharedString::from(format!("install-{id}")), t!("Install"))
                            .primary()
                            .busy(installing.as_deref() == Some(id.as_str()))
                            .disabled(installing.is_some())
                            .on_click(on_store(store, move |s, cx| {
                                s.install(source.clone(), slug.clone(), cx)
                            })),
                    )
                }),
        )
        .into_any_element()
}

/// A whole page that scrolls with `handle` (see `page_scroll`), under a
/// scrollbar: without one nothing says that a long page goes on.
pub fn scrolled<H: ScrollbarHandle + Clone>(page: impl IntoElement, handle: &H) -> Div {
    div()
        .relative()
        .size_full()
        .child(page)
        .vertical_scrollbar(handle)
}

/// The scrolling part of a page that keeps its header in place, under a
/// scrollbar. It reaches into the page's right padding, so the bar sits at the
/// window's edge and not over the cards.
pub fn scrolled_part<H: ScrollbarHandle + Clone>(area: Stateful<Div>, handle: &H) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .mr(px(-PAD))
        .child(area.pr(px(PAD)))
        .vertical_scrollbar(handle)
}

/// A list of limited height inside a card (`area` scrolls with `handle`),
/// under a scrollbar.
pub fn scrolled_list(area: Stateful<Div>, handle: &ScrollHandle) -> Div {
    div()
        .relative()
        .child(area.track_scroll(handle))
        .vertical_scrollbar(handle)
}

/// Scrolling page body with page padding.
pub fn page_scroll(id: &str) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.to_owned()))
        .size_full()
        .overflow_y_scroll()
        .px(px(PAD))
        .pb(px(PAD))
}

/// The monospace font for paths, code and diffs.
pub fn mono(cx: &App) -> SharedString {
    gpui_kit::component::Theme::global(cx)
        .mono_font_family
        .clone()
}

/// A click handler that updates view `V`.
pub fn listen<V: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Handler {
    let this = cx.entity().downgrade();
    Rc::new(move |window, cx| {
        this.update(cx, |v, cx| f(v, window, cx)).ok();
    })
}

/// The strip under the transparent macOS titlebar: dragging it moves the
/// window and double-clicking it zooms, like a native titlebar.
pub fn drag_strip(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(TITLEBAR))
        .flex_none()
        .window_control_area(WindowControlArea::Drag)
        // Moving with the button down, not the press itself, starts the move,
        // so a double-click still zooms.
        .on_mouse_move(|ev: &MouseMoveEvent, window, _| {
            if ev.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Left, |ev, window, _| {
            if ev.click_count == 2 {
                window.titlebar_double_click();
            }
        })
}
