//! The app shell: a page with its title and status at the top, its body, and
//! the controller and button hints at the bottom; dialogs and toasts over it;
//! and a page stack for drilling in and backing out.
//!
//! Hints are not written by hand: the runtime reads them from the focused
//! element's handlers and those of its ancestors, so they always match what
//! the buttons do.

use crate::element::{Align, Element, Justify, Size, Widget};
use crate::geom::Insets;
use crate::icons::Icon;
use crate::theme::{Role, Type};
use crate::widgets::{button, column, list_row, row, spacer, stack, tabs, text};
use std::hash::Hash;
use std::rc::Rc;

/// A button named in a hint, by what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Activate,
    Back,
    Secondary,
    Tertiary,
    Page,
    Adjust,
    Menu,
    Select,
}

impl Glyph {
    /// The physical button's label: with A/B swapped, Activate is the B button.
    pub fn text(self, swap_ab: bool) -> &'static str {
        match (self, swap_ab) {
            (Glyph::Activate, false) | (Glyph::Back, true) => "A",
            (Glyph::Back, false) | (Glyph::Activate, true) => "B",
            (Glyph::Secondary, _) => "X",
            (Glyph::Tertiary, _) => "Y",
            (Glyph::Page, _) => "L R",
            (Glyph::Adjust, _) => "←→",
            (Glyph::Menu, _) => "START",
            (Glyph::Select, _) => "SELECT",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub glyph: Glyph,
    pub label: String,
}

/// The shell's own words, in the language Gizlet OS names in `GIZLET_LANG`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strings {
    pub select: &'static str,
    pub back: &'static str,
    pub change: &'static str,
    pub switch_tab: &'static str,
    pub cancel: &'static str,
    pub ok: &'static str,
    pub space: &'static str,
    pub done: &'static str,
    pub delete: &'static str,
    /// Left and right on a carousel.
    pub browse: &'static str,
}

impl Strings {
    pub const EN: Strings = Strings {
        select: "Select",
        back: "Back",
        change: "Change",
        switch_tab: "Switch",
        cancel: "Cancel",
        ok: "OK",
        space: "Space",
        done: "Done",
        delete: "Delete",
        browse: "Browse",
    };

    pub const ZH: Strings = Strings {
        select: "选择",
        back: "返回",
        change: "调整",
        switch_tab: "切换",
        cancel: "取消",
        ok: "确定",
        space: "空格",
        done: "完成",
        delete: "删除",
        browse: "浏览",
    };

    /// For a language tag such as `zh-CN` or `en`.
    pub fn for_lang(lang: &str) -> Strings {
        if lang.to_ascii_lowercase().starts_with("zh") {
            Strings::ZH
        } else {
            Strings::EN
        }
    }

    /// From `GIZLET_LANG`, then `LANG`.
    pub fn from_env() -> Strings {
        let lang = std::env::var("GIZLET_LANG").or_else(|_| std::env::var("LANG")).unwrap_or_default();
        Strings::for_lang(&lang)
    }

    /// [`Strings::from_env`], read once.
    pub fn current() -> Strings {
        static CURRENT: std::sync::OnceLock<Strings> = std::sync::OnceLock::new();
        *CURRENT.get_or_init(Strings::from_env)
    }

    fn is_zh(&self) -> bool {
        self.select == Strings::ZH.select
    }

    pub fn ime_switch(&self) -> &'static str {
        if self.is_zh() {
            "输入法"
        } else {
            "Input"
        }
    }

    pub fn ime_commit(&self) -> &'static str {
        if self.is_zh() {
            "上屏"
        } else {
            "Insert"
        }
    }

    pub fn ime_choose(&self) -> &'static str {
        if self.is_zh() {
            "选词"
        } else {
            "Choose"
        }
    }

    pub fn ime_pages(&self) -> &'static str {
        if self.is_zh() {
            "翻页"
        } else {
            "Page"
        }
    }

    pub fn ime_too_long(&self) -> &'static str {
        if self.is_zh() {
            "超出长度"
        } else {
            "Too long"
        }
    }

    pub fn ime_pinyin_hint(&self) -> &'static str {
        if self.is_zh() {
            "输入拼音或简拼，ü 用 v"
        } else {
            "Type pinyin or initials (v for ü)"
        }
    }

    pub fn ime_romaji_hint(&self) -> &'static str {
        if self.is_zh() {
            "输入罗马字，长音用 -"
        } else {
            "Type romaji (- for ー)"
        }
    }
}

/// A page: build it, then turn it into an element with `.into()`.
pub struct Page<M> {
    title: String,
    brand: bool,
    body: Option<Element<M>>,
    tabs: Option<Element<M>>,
    on_page: Option<Rc<dyn Fn(i8) -> M>>,
    overlays: Vec<Element<M>>,
    on_back: Option<(M, Option<String>)>,
    key: Option<u64>,
    status: bool,
    hints: bool,
    margin: Option<f32>,
}

/// A page titled `title`.
pub fn page<M>(title: impl Into<String>) -> Page<M> {
    Page {
        title: title.into(),
        brand: false,
        body: None,
        tabs: None,
        on_page: None,
        overlays: Vec::new(),
        on_back: None,
        key: None,
        status: true,
        hints: true,
        margin: None,
    }
}

impl<M: Clone + 'static> Page<M> {
    /// Shows the Gizlet mark before the title, as on a home page.
    pub fn brand(mut self) -> Self {
        self.brand = true;
        self
    }

    /// The page's content, between the title and the hints. It fills the
    /// space; make it scroll with [`Element::scroll`] when it may not fit.
    pub fn body(mut self, body: Element<M>) -> Self {
        self.body = Some(body);
        self
    }

    /// Tabs under the title; L and R switch them anywhere on the page.
    pub fn tabs(mut self, labels: Vec<String>, selected: usize, on_select: impl Fn(usize) -> M + 'static) -> Self {
        let n = labels.len().max(1);
        let f = Rc::new(on_select);
        let g = f.clone();
        self.tabs = Some(tabs(labels, selected, move |i| f(i)));
        self.on_page = Some(Rc::new(move |d: i8| g((selected as i64 + d as i64).rem_euclid(n as i64) as usize)));
        self
    }

    /// B on this page, unless something nearer the focus takes it.
    pub fn on_back(mut self, msg: M) -> Self {
        self.on_back = Some((msg, None));
        self
    }

    /// Like [`Page::on_back`], with the B button's hint reading `hint`.
    pub fn on_back_hint(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on_back = Some((msg, Some(hint.into())));
        self
    }

    /// [`Page::on_back_hint`] when `on` holds; otherwise no B handler.
    pub fn on_back_hint_if(self, on: bool, msg: M, hint: impl Into<String>) -> Self {
        if on {
            self.on_back_hint(msg, hint)
        } else {
            self
        }
    }

    /// A dialog, keyboard or toast over the page.
    pub fn overlay(mut self, el: Option<Element<M>>) -> Self {
        self.overlays.extend(el);
        self
    }

    /// The page's identity: pages with different keys keep their own focus and scroll.
    pub fn key(mut self, key: impl Hash) -> Self {
        self.key = Some(crate::element::hash_key(key));
        self
    }

    /// Leaves out the clock and battery.
    pub fn no_status(mut self) -> Self {
        self.status = false;
        self
    }

    /// Leaves out the bottom bar with the hints.
    pub fn no_hints(mut self) -> Self {
        self.hints = false;
        self
    }

    /// The left and right margin of the body; the theme's by default.
    pub fn margin(mut self, m: f32) -> Self {
        self.margin = Some(m);
        self
    }
}

impl<M: Clone + 'static> From<Page<M>> for Element<M> {
    fn from(p: Page<M>) -> Element<M> {
        // Bar heights and margins are the theme's density's: the runtime sets
        // them on the parts marked with `ShellPart` before each layout.
        let mut top = row::<M>([]).align(Align::Center).fill_width().gap(14.0).shell(ShellPart::TopBar);
        if p.brand {
            top = top.child(
                crate::widgets::icon(Icon::Logo, 40.0)
                    .width(Size::Fixed(40.0))
                    .height(Size::Fixed(40.0))
                    .role(Role::Primary),
            );
        }
        top = top.child(text(p.title).style(Type::Headline)).child(spacer().fill_width());
        if p.status {
            top = top.child(Element::new(Widget::StatusBar).width(Size::Fixed(240.0)).fill_height());
        }
        let mut col = column([top]).fill();
        if let Some(t) = p.tabs {
            col = col.child(row([t]).fill_width().shell(ShellPart::Tabs));
        }
        let body = column([p.body.unwrap_or_else(spacer).fill()]).fill();
        col = col.child(match p.margin {
            Some(m) => body.padding(Insets { top: 4.0, right: m, bottom: 10.0, left: m }),
            None => body.shell(ShellPart::Body),
        });
        if p.hints {
            col = col.child(Element::new(Widget::HintBar).fill_width().shell(ShellPart::BottomBar));
        }
        let mut root = stack([col]).fill().focus_scope().appear();
        root.widget = Widget::Background;
        root.key = p.key;
        root.children.extend(p.overlays);
        if let Some(b) = p.on_back {
            root.on.back = Some(b);
        }
        root.on.page = p.on_page.map(|f| (f, None));
        root
    }
}

/// A part of the page whose size comes from the theme's density.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellPart {
    TopBar,
    Tabs,
    Body,
    BottomBar,
    /// A toast's distance from the bottom.
    ToastArea,
    /// An on-screen keyboard's keys and field: as tall as the density's
    /// controls, or less when the screen is too short for the sheet.
    KeyboardControl,
    /// Same as [`ShellPart::KeyboardControl`], reserving space for the IME
    /// candidate strip and compact hint line.
    KeyboardControlIme,
    /// Where a menu's or picker's sheet may go: above the hint bar, below the
    /// top bar, inside the margins.
    SheetArea,
    /// A sheet's title: as far in as its rows' text.
    SheetTitle,
}

impl ShellPart {
    /// Sets `el`'s size and padding from the theme's density.
    pub(crate) fn apply<M>(self, el: &mut Element<M>, theme: &crate::theme::Theme) {
        let d = &theme.density;
        match self {
            ShellPart::TopBar => {
                el.height = Size::Fixed(d.top_bar);
                el.padding = Insets::xy(d.margin, 0.0);
            }
            ShellPart::Tabs => el.padding = Insets { top: 0.0, right: d.margin, bottom: 14.0, left: d.margin },
            ShellPart::Body => el.padding = Insets { top: 4.0, right: d.margin, bottom: 10.0, left: d.margin },
            ShellPart::BottomBar => el.height = Size::Fixed(d.bottom_bar),
            ShellPart::ToastArea => {
                el.padding = Insets { top: 0.0, right: d.margin, bottom: d.bottom_bar + 18.0, left: d.margin }
            }
            ShellPart::SheetArea => {
                el.padding = Insets {
                    top: d.top_bar + d.margin * 2.0 - 12.0,
                    right: d.margin,
                    bottom: d.bottom_bar + 12.0,
                    left: d.margin,
                }
            }
            ShellPart::SheetTitle => el.padding = Insets { top: 0.0, right: d.padding, bottom: 6.0, left: d.padding },
            ShellPart::KeyboardControl => {
                el.height = Size::Fixed(crate::keyboard::control_height(theme, crate::app::viewport().1))
            }
            ShellPart::KeyboardControlIme => {
                el.height = Size::Fixed(crate::keyboard::control_height_ime(theme, crate::app::viewport().1))
            }
        }
    }
}

/// A dialog: build it, then turn it into an element with `.into()` and pass
/// it to [`Page::overlay`].
pub struct Dialog<M> {
    title: String,
    body: String,
    content: Option<Element<M>>,
    actions: Vec<Element<M>>,
    on_back: Option<M>,
}

pub fn dialog<M>(title: impl Into<String>, body: impl Into<String>) -> Dialog<M> {
    Dialog { title: title.into(), body: body.into(), content: None, actions: Vec::new(), on_back: None }
}

impl<M: Clone + 'static> Dialog<M> {
    /// A button along the bottom; the first one added takes the focus.
    pub fn action(mut self, label: impl Into<String>, msg: M) -> Self {
        let style = if self.actions.is_empty() {
            crate::element::ButtonStyle::Filled
        } else {
            crate::element::ButtonStyle::Tonal
        };
        let mut b = button(label).button_style(style).on_press(msg);
        if self.actions.is_empty() {
            b = b.autofocus();
        }
        self.actions.push(b);
        self
    }

    /// A destructive action, in the error color.
    pub fn danger(mut self, label: impl Into<String>, msg: M) -> Self {
        let mut b = button(label).button_style(crate::element::ButtonStyle::Danger).on_press(msg);
        if self.actions.is_empty() {
            b = b.autofocus();
        }
        self.actions.push(b);
        self
    }

    /// More content between the body and the buttons.
    pub fn content(mut self, el: Element<M>) -> Self {
        self.content = Some(el);
        self
    }

    /// B, or a click outside: closes the dialog.
    pub fn on_back(mut self, msg: M) -> Self {
        self.on_back = Some(msg);
        self
    }
}

impl<M: Clone + 'static> From<Dialog<M>> for Element<M> {
    fn from(d: Dialog<M>) -> Element<M> {
        // The body scrolls when the sheet would be taller than the screen, so the
        // title and the buttons stay in view.
        let mut children: Vec<Element<M>> = vec![text(d.title).style(Type::Title).fill_width()];
        if !d.body.is_empty() || d.content.is_some() {
            let mut body = column::<M>([]).gap(16.0).fill_width();
            if !d.body.is_empty() {
                body = body.child(text(d.body).wrap().role(Role::OnSurfaceVariant).fill_width());
            }
            if let Some(c) = d.content {
                body = body.child(c);
            }
            children.push(body.scroll().fill_height());
        }
        if !d.actions.is_empty() {
            let mut actions: Vec<Element<M>> = d.actions;
            actions.reverse();
            children.push(spacer().height(Size::Fixed(8.0)));
            children.push(row(actions).gap(14.0).justify(Justify::End).fill_width());
        }
        let inner = column(children).gap(16.0).fill_width().fill_height();
        let mut sheet = crate::widgets::card(inner).fill_width().max_width(680.0).elevation(3).pad(30.0);
        sheet.widget = Widget::Surface { color: None, role: Role::Surface, radius: 28.0, elevation: 3, border: false };
        let mut scrim = Element::new(Widget::Scrim).fill();
        // A click outside the sheet goes back, as B does.
        scrim.on.tap = d.on_back.clone();
        // The scrim covers the whole screen; the sheet keeps a margin from its edges.
        let sheet = stack([sheet]).fill().center().padding(Insets::all(40.0));
        let mut root = stack([scrim, sheet]).fill().modal().appear();
        if let Some(b) = d.on_back {
            root = root.on_back(b);
        }
        root
    }
}

/// A sheet rising above the hint bar with a title and rows that scroll in
/// it: what menus and pickers are made of.
fn sheet<M: Clone + 'static>(kind: &str, title: String, rows: Vec<Element<M>>, on_back: Option<M>) -> Element<M> {
    let key = (kind.to_string(), title.clone());
    let mut inner = column::<M>([]).fill_width();
    if !title.is_empty() {
        // The title lines up with the rows' text, which starts a row's padding in.
        inner =
            inner.child(row([text(title).style(Type::Title).fill_width()]).fill_width().shell(ShellPart::SheetTitle));
    }
    inner = inner.child(column(rows).fill_width().scroll().fill_height());
    let mut sheet = column([inner.fill()]).fill_width().max_width(640.0).padding(Insets::xy(12.0, 18.0));
    sheet.widget = Widget::Surface { color: None, role: Role::Surface, radius: 28.0, elevation: 3, border: false };
    let mut scrim = Element::new(Widget::Scrim).fill();
    scrim.on.tap = on_back.clone();
    let area = stack([sheet]).fill().align(Align::Center).justify(Justify::End).shell(ShellPart::SheetArea);
    let mut root = stack([scrim, area]).fill().modal().appear().key(key);
    // A sheet opens on its autofocus row, the menu's first action or the
    // picker's option, never where an earlier sheet left the focus.
    root.focus_scope = false;
    if let Some(b) = on_back {
        root = root.on_back(b);
    }
    root
}

/// A menu: actions for something, in a sheet above the hint bar. Build it,
/// then pass it to [`Page::overlay`] with `.into()`; close it in `update`.
pub struct Menu<M> {
    title: String,
    items: Vec<Element<M>>,
    on_back: Option<M>,
}

/// A menu titled `title`, such as the name of what it acts on.
pub fn menu<M>(title: impl Into<String>) -> Menu<M> {
    Menu { title: title.into(), items: Vec::new(), on_back: None }
}

impl<M: Clone + 'static> Menu<M> {
    /// An action; the first takes the focus.
    pub fn item(self, icon: impl Into<Option<Icon>>, label: impl Into<String>, msg: M) -> Self {
        self.push(icon.into(), label.into(), msg, false)
    }

    /// A destructive action, in the error color.
    pub fn danger(self, icon: impl Into<Option<Icon>>, label: impl Into<String>, msg: M) -> Self {
        self.push(icon.into(), label.into(), msg, true)
    }

    fn push(mut self, icon: Option<Icon>, label: String, msg: M, danger: bool) -> Self {
        let mut row = list_row(label).on_press(msg);
        if let Some(i) = icon {
            row = row.icon(i);
        }
        if danger {
            row = row.role(Role::Error);
        }
        if self.items.is_empty() {
            row = row.autofocus();
        }
        self.items.push(row);
        self
    }

    /// B, or a click outside: closes the menu.
    pub fn on_back(mut self, msg: M) -> Self {
        self.on_back = Some(msg);
        self
    }
}

impl<M: Clone + 'static> From<Menu<M>> for Element<M> {
    fn from(m: Menu<M>) -> Element<M> {
        sheet("menu", m.title, m.items, m.on_back)
    }
}

/// A picker: one of many options, each a row with a radio circle, in the
/// menu's sheet. Build it, then pass it to [`Page::overlay`] with `.into()`.
pub struct Picker<M> {
    title: String,
    rows: Vec<Element<M>>,
    on_back: Option<M>,
}

/// A picker titled `title` over `options`, `selected` checked and focused;
/// A or a click sends `on_pick` with an option's index.
pub fn picker<M: Clone + 'static>(
    title: impl Into<String>,
    options: Vec<String>,
    selected: usize,
    on_pick: impl Fn(usize) -> M + 'static,
) -> Picker<M> {
    let rows = options
        .into_iter()
        .enumerate()
        .map(|(i, o)| {
            let row = list_row(o).radio(i == selected).on_press(on_pick(i));
            if i == selected {
                row.autofocus()
            } else {
                row
            }
        })
        .collect();
    Picker { title: title.into(), rows, on_back: None }
}

impl<M: Clone + 'static> Picker<M> {
    /// B, or a click outside: closes the picker and keeps the value.
    pub fn on_back(mut self, msg: M) -> Self {
        self.on_back = Some(msg);
        self
    }
}

impl<M: Clone + 'static> From<Picker<M>> for Element<M> {
    fn from(p: Picker<M>) -> Element<M> {
        sheet("picker", p.title, p.rows, p.on_back)
    }
}

/// A short message near the bottom of the page that fades out after a few
/// seconds. A new `id` shows it again.
pub fn toast<M>(message: impl Into<String>, id: impl Hash) -> Element<M> {
    let t = Element::new(Widget::Toast(message.into()));
    column([t])
        .fill()
        .align(Align::Center)
        .justify(Justify::End)
        .shell(ShellPart::ToastArea)
        .key(id)
        .toast_layer()
        .appear()
}

/// Seconds a toast stays before it fades.
pub const TOAST_SECONDS: f64 = 2.6;

/// A stack of pages: the app's navigation state.
#[derive(Clone, Debug, PartialEq)]
pub struct Nav<R> {
    stack: Vec<R>,
}

impl<R> Nav<R> {
    pub fn new(root: R) -> Nav<R> {
        Nav { stack: vec![root] }
    }

    pub fn push(&mut self, page: R) {
        self.stack.push(page);
    }

    /// Goes back a page; false on the first page, which stays.
    pub fn pop(&mut self) -> bool {
        if self.stack.len() > 1 {
            self.stack.pop();
            true
        } else {
            false
        }
    }

    pub fn top(&self) -> &R {
        self.stack.last().expect("a Nav always has a page")
    }

    pub fn top_mut(&mut self) -> &mut R {
        self.stack.last_mut().expect("a Nav always has a page")
    }

    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// Replaces the current page.
    pub fn replace(&mut self, page: R) {
        *self.top_mut() = page;
    }

    pub fn pages(&self) -> &[R] {
        &self.stack
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_name_the_physical_button() {
        assert_eq!(Glyph::Activate.text(false), "A");
        assert_eq!(Glyph::Activate.text(true), "B");
        assert_eq!(Glyph::Back.text(true), "A");
    }

    #[test]
    fn the_first_page_stays() {
        let mut nav = Nav::new(1);
        nav.push(2);
        assert_eq!((nav.depth(), *nav.top()), (2, 2));
        assert!(nav.pop());
        assert!(!nav.pop());
        assert_eq!(*nav.top(), 1);
    }

    #[test]
    fn languages() {
        assert_eq!(Strings::for_lang("zh-CN").back, "返回");
        assert_eq!(Strings::for_lang("en_US.UTF-8").back, "Back");
    }

    #[test]
    fn dialog_omits_empty_body_and_actions_and_toast_area_keeps_margin() {
        let bare: Element<()> = dialog("Only title", "").into();
        // root -> [scrim, stack([sheet([inner])])]; inner should hold only title.
        let inner = &bare.children[1].children[0].children[0];
        assert_eq!(inner.children.len(), 1);

        let with_action: Element<()> = dialog("Confirm", "").action("OK", ()).into();
        let inner = &with_action.children[1].children[0].children[0];
        // [title, spacer(8), row(actions)] — no empty body slot.
        assert_eq!(inner.children.len(), 3);

        let theme = crate::theme::Theme::default();
        let mut area: Element<()> = stack([]).shell(ShellPart::ToastArea);
        ShellPart::ToastArea.apply(&mut area, &theme);
        assert_eq!(area.padding.left, theme.density.margin);
        assert_eq!(area.padding.right, theme.density.margin);
    }

    #[test]
    fn page_brand_logo_keeps_fixed_size() {
        let el: Element<()> = page("A very long title").brand().into();
        let top = &el.children[0].children[0];
        let logo = &top.children[0];
        assert_eq!(logo.width, Size::Fixed(40.0));
        assert_eq!(logo.height, Size::Fixed(40.0));
    }
}
