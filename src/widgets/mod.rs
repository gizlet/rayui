//! Components: the builders apps call in `view`, the size each wants, and
//! how each is drawn in its states.

mod draw;

pub(crate) use draw::{draw, key_bg, key_face, DrawCx, SLIDER_TRACK_INSET};

use crate::element::{Axis, Badge, ButtonStyle, Container, Element, KeyFace, Trailing, Widget};
use crate::geom::Insets;
use crate::icons::Icon;
use crate::paint::{wrap, Measure};
use crate::platform::fonts::Weight;
use crate::theme::{Role, Theme, Type};
use raylib_sys::Color;
use std::rc::Rc;

/// Children side by side.
pub fn row<M>(children: impl IntoIterator<Item = Element<M>>) -> Element<M> {
    Element::container(Container::Flex(Axis::Row), children.into_iter().collect())
}

/// Children one below the other.
pub fn column<M>(children: impl IntoIterator<Item = Element<M>>) -> Element<M> {
    Element::container(Container::Flex(Axis::Column), children.into_iter().collect())
}

/// Rows of `columns` equal-width cells. Each row is as tall as its tallest child.
/// Shorter children are centered vertically. Use [`Element::fill_height`] to stretch them.
pub fn grid<M>(columns: usize, children: Vec<Element<M>>) -> Element<M> {
    Element::container(Container::Grid { columns }, children)
}

/// Children over each other, later ones on top.
pub fn stack<M>(children: impl IntoIterator<Item = Element<M>>) -> Element<M> {
    Element::container(Container::Stack, children.into_iter().collect())
}

/// Empty space; give it a size, or `fill_width()` to push siblings apart.
pub fn spacer<M>() -> Element<M> {
    Element::new(Widget::None)
}

/// Text in the body style; see [`Element::style`], [`Element::role`] and [`Element::wrap`].
pub fn text<M>(s: impl Into<String>) -> Element<M> {
    Element::new(Widget::Text {
        text: s.into(),
        style: Type::Body,
        size: None,
        role: Role::OnSurface,
        color: None,
        wrap: false,
        align: crate::element::Align::Start,
    })
}

pub fn icon<M>(i: Icon, size: f32) -> Element<M> {
    Element::new(Widget::Icon { icon: i, size, role: Role::OnSurface, color: None, badge: None })
}

/// A button; filled by default. Give it [`Element::on_press`].
pub fn button<M>(label: impl Into<String>) -> Element<M> {
    Element::new(Widget::Button { label: label.into(), icon: None, style: ButtonStyle::Filled, badge: None })
}

/// A round button showing only `icon`, in the Text style by default; change
/// it with [`Element::button_style`]. It has no label, so give it
/// [`Element::on_press_hint`] to name what it does in the hint bar.
pub fn icon_button<M>(icon: Icon) -> Element<M> {
    Element::new(Widget::Button { label: String::new(), icon: Some(icon), style: ButtonStyle::Text, badge: None })
}

/// A filter chip, checked when `selected`. Give it [`Element::on_press`] to
/// toggle it and [`Element::icon`] for a leading icon; a row of chips goes in
/// a `row(…).scroll()`.
pub fn chip<M>(label: impl Into<String>, selected: bool) -> Element<M> {
    Element::new(Widget::Chip { label: label.into(), selected, icon: None })
}

/// Two to five mutually exclusive choices. Every segment takes the focus;
/// A or a click sends `on_select` with its index.
pub fn segmented<M>(labels: Vec<String>, selected: usize, on_select: impl Fn(usize) -> M + 'static) -> Element<M> {
    let labels = Rc::new(labels);
    let children = (0..labels.len())
        .map(|index| {
            Element::new(Widget::Segment { labels: labels.clone(), index, selected: index == selected })
                .on_press(on_select(index))
        })
        .collect();
    let mut el = Element::container(Container::Flex(Axis::Row), children);
    el.widget = Widget::SegmentBar;
    el.padding(Insets::all(4.0)).align(crate::element::Align::Center)
}

/// A full-width settings row: a label, an optional detail line and a trailing control.
pub fn list_row<M>(label: impl Into<String>) -> Element<M> {
    Element::new(Widget::ListRow {
        label: label.into(),
        detail: None,
        icon: None,
        trailing: Trailing::None,
        accent: None,
        badge: None,
    })
    .fill_width()
}

/// A heading above a group of rows.
pub fn section<M>(label: impl Into<String>) -> Element<M> {
    Element::new(Widget::Section(label.into())).fill_width()
}

/// An on/off switch. Give it [`Element::on_press`] to toggle.
pub fn switch<M>(on: bool) -> Element<M> {
    Element::new(Widget::Switch(on))
}

/// A 0–1 slider. Give it [`Element::on_change`].
pub fn slider<M>(value: f32) -> Element<M> {
    Element::new(Widget::Slider { value: value.clamp(0.0, 1.0) })
}

pub fn progress<M>(value: f32) -> Element<M> {
    Element::new(Widget::Progress { value: value.clamp(0.0, 1.0), role: Role::Primary }).fill_width()
}

pub fn spinner<M>() -> Element<M> {
    Element::new(Widget::Spinner)
}

/// A card with a colored art block, a title and an optional subtitle, as on the launcher's shelf.
pub fn tile<M>(title: impl Into<String>, color: Color) -> Element<M> {
    Element::new(Widget::Tile { title: title.into(), subtitle: None, color, icon: None, badge: None, image: None })
        .fill_width()
}

/// Tabs; L and R or a click choose one. The page usually binds L and R with
/// [`Element::on_page`].
pub fn tabs<M>(labels: Vec<String>, selected: usize, on_select: impl Fn(usize) -> M + 'static) -> Element<M> {
    let f: Rc<dyn Fn(usize) -> M> = Rc::new(on_select);
    let children = labels
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            let mut t = Element::new(Widget::Tab { label, index, selected: index == selected });
            t.on.select = Some(f.clone());
            t
        })
        .collect();
    let mut el = Element::container(Container::Flex(Axis::Row), children);
    el.widget = Widget::TabBar;
    el.padding(Insets::all(4.0))
}

/// A picture, as wide as its parent gives it and as tall as its aspect
/// (16/9 by default) makes that; see [`Element::fit`], [`Element::aspect`]
/// and [`Element::radius`]. Its size never depends on the file, so nothing
/// moves when it loads; until then, or if it cannot be read, a placeholder
/// shows.
pub fn image<M>(src: impl Into<crate::images::ImageSource>) -> Element<M> {
    Element::new(Widget::Image { src: src.into(), fit: crate::images::Fit::Cover, aspect: 16.0 / 9.0, radius: None })
        .fill_width()
}

/// A carousel is this many times as tall as its cards: room for the focus
/// ring and the shadow.
pub const CAROUSEL_ROOM: f32 = 1.25;

/// Where a carousel's cards go: for the cards 0, 1, 2 and 3 places from the
/// front, their offset (in card widths), scale, turn (degrees) and opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Places(pub [[f32; 4]; 4]);

impl Places {
    /// My Pocket Library's shelf.
    pub const fn shelf() -> Places {
        Places([[0.0, 1.0, 0.0, 1.0], [0.98, 0.74, 24.0, 0.62], [1.59, 0.56, 34.0, 0.26], [2.0, 0.5, 40.0, 0.0]])
    }

    /// The place `d` cards from the front (fractional while turning), between
    /// the rows; beyond 3 it is the last row. Cards to the right are offset
    /// right and turned toward the middle, cards to the left mirror them.
    pub fn place(&self, d: f32) -> [f32; 4] {
        let a = d.abs().min(3.0);
        let i = (a.floor() as usize).min(2);
        let f = a - i as f32;
        let (p, q) = (self.0[i], self.0[i + 1]);
        let lerp = |k: usize| p[k] + (q[k] - p[k]) * f;
        let side = if d < 0.0 { -1.0 } else { 1.0 };
        [lerp(0) * side, lerp(1), -lerp(2) * side, lerp(3)]
    }
}

impl Default for Places {
    fn default() -> Self {
        Places::shelf()
    }
}

/// A row of `cards` turning in 3D, `selected` at the front facing the
/// screen, the others turned and smaller at the sides, as on My Pocket
/// Library's shelf. Left and right turn it and send `on_select` with the new
/// front card, which the app keeps, as with [`tabs`]. The cards are ordinary
/// elements: A, X, Y and Start act on the front card's handlers, and the hint
/// bar shows them.
pub fn carousel<M>(selected: usize, cards: Vec<Element<M>>, on_select: impl Fn(usize) -> M + 'static) -> Element<M> {
    let card = (240.0, 320.0);
    let mut el = Element::container(Container::Stack, cards);
    el.widget = Widget::Carousel { selected, card, wraps: None, places: Places::shelf() };
    el.on.select = Some(Rc::new(on_select));
    el.fill_width().fill_height().max_height(card.1 * CAROUSEL_ROOM)
}

/// A color sample with its name and value.
pub fn swatch<M>(color: Color, label: impl Into<String>, detail: impl Into<String>) -> Element<M> {
    Element::new(Widget::Swatch { color, label: label.into(), detail: detail.into() }).fill_width()
}

pub fn divider<M>() -> Element<M> {
    Element::new(Widget::Divider).fill_width()
}

/// A surface holding `child`: a card.
pub fn card<M>(child: Element<M>) -> Element<M> {
    let mut el = Element::container(Container::Flex(Axis::Column), vec![child]);
    el.widget = Widget::Surface { color: None, role: Role::Surface, radius: 20.0, elevation: 1, border: false };
    el.padding(Insets::all(24.0))
}

/// A surface around children laid out by the returned element's container.
pub fn surface<M>(children: impl IntoIterator<Item = Element<M>>) -> Element<M> {
    let mut el = column(children);
    el.widget = Widget::Surface { color: None, role: Role::Surface, radius: 20.0, elevation: 0, border: false };
    el
}

/// A text box showing `text`, for forms that open the on-screen keyboard.
pub fn field<M>(text: impl Into<String>, placeholder: impl Into<String>) -> Element<M> {
    Element::new(Widget::Field { text: text.into(), placeholder: placeholder.into(), masked: false, cursor: false })
        .fill_width()
}

pub(crate) fn key<M>(face: KeyFace, accent: bool, active: bool) -> Element<M> {
    Element::new(Widget::Key { face, accent, active })
}

/// Draws with `f` in the element's rectangle; give it a size.
pub fn custom<M>(
    f: impl Fn(&mut crate::paint::Painter, crate::geom::Rect, &crate::theme::States) + 'static,
) -> Element<M> {
    Element::new(Widget::Custom(Rc::new(f)))
}

/// A text badge's height and a dot badge's diameter.
pub(crate) const BADGE_H: f32 = 26.0;
pub(crate) const DOT: f32 = 12.0;
/// A badge's text size, bold.
pub(crate) const BADGE_TEXT: f32 = 18.0;
/// Room for the check before a selected chip's or segment's label.
pub(crate) const CHECK_ROOM: f32 = 28.0;
/// A chip's left and right padding.
const CHIP_PAD: f32 = 18.0;

/// A badge's width.
pub(crate) fn badge_width(m: &mut dyn Measure, b: &Badge) -> f32 {
    match b {
        Badge::Dot => DOT,
        Badge::Text(t) => (m.text_width(t, BADGE_TEXT, Weight::Bold) + 16.0).max(BADGE_H),
    }
}

/// A chip's height.
pub(crate) fn chip_height(theme: &Theme) -> f32 {
    (theme.density.control_height * 0.72).round()
}

/// The height of a tile's title, subtitle and their padding.
pub(crate) fn tile_text_height(theme: &Theme, subtitle: bool) -> f32 {
    line_height(theme, Type::BodyStrong) + if subtitle { line_height(theme, Type::Caption) } else { 0.0 } + 24.0
}

/// The height of a tile's art when the tile is `h` tall: what the text leaves,
/// so a tile given more height than it asked for gets a taller cover.
pub(crate) fn tile_art_height(theme: &Theme, h: f32, subtitle: bool) -> f32 {
    (h - tile_text_height(theme, subtitle)).max(0.0)
}

pub(crate) fn line_height(theme: &Theme, t: Type) -> f32 {
    let s = theme.text(t);
    s.size * s.line
}

/// The size a leaf widget wants when it may be at most `max_w` wide.
pub(crate) fn intrinsic(w: &Widget, theme: &Theme, m: &mut dyn Measure, max_w: f32) -> (f32, f32) {
    let d = theme.density;
    match w {
        Widget::Text { text, style, size, wrap: wraps, .. } => {
            let s = size.unwrap_or(theme.text(*style));
            let lh = s.size * s.line;
            if *wraps {
                let lines = wrap(m, text, max_w, s.size, s.weight);
                let width = lines.iter().map(|l| m.text_width(l, s.size, s.weight)).fold(0.0, f32::max);
                (width.min(max_w), lh * lines.len() as f32)
            } else {
                let mut width = 0.0f32;
                let mut count = 0usize;
                for line in text.split('\n') {
                    width = width.max(m.text_width(line, s.size, s.weight));
                    count += 1;
                }
                (width.min(max_w), lh * count.max(1) as f32)
            }
        }
        Widget::Icon { size, .. } => (*size, *size),
        Widget::Button { label, .. } if label.is_empty() => (d.control_height.min(max_w), d.control_height),
        Widget::Button { label, icon, badge, .. } => {
            let s = theme.text(Type::Label);
            let mut w = m.text_width(label, s.size, s.weight) + d.padding * 2.0;
            if icon.is_some() {
                w += s.size + 10.0;
            }
            if let Some(b) = badge {
                w += badge_width(m, b) + 8.0;
            }
            (w.max(d.control_height * 1.6).min(max_w), d.control_height)
        }
        Widget::Chip { label, selected, icon } => {
            let s = theme.text(Type::Label);
            let lead = if *selected || icon.is_some() { CHECK_ROOM } else { 0.0 };
            ((m.text_width(label, s.size, s.weight) + CHIP_PAD * 2.0 + lead).min(max_w), chip_height(theme))
        }
        Widget::Segment { labels, .. } => {
            let s = theme.text(Type::Label);
            let widest = labels.iter().map(|l| m.text_width(l, s.size, s.weight)).fold(0.0, f32::max);
            ((widest + CHECK_ROOM + d.padding * 2.0).min(max_w), d.control_height - 8.0)
        }
        Widget::ListRow { detail, .. } => {
            let extra = if detail.is_some() { theme.text(Type::Caption).size * 1.2 } else { 0.0 };
            (max_w, d.row_height + extra)
        }
        Widget::Section(_) => (max_w, d.row_height * 0.82),
        Widget::Switch(_) => (64.0, d.min_target.max(40.0)),
        Widget::Slider { .. } => (max_w.min(360.0), d.min_target.max(40.0)),
        Widget::Progress { .. } => (max_w, 14.0),
        Widget::Spinner => (32.0, 32.0),
        Widget::Tile { subtitle, .. } => {
            // Drawing derives the art's height from the width the tile gets, so measure with it too.
            let w = max_w;
            (w, w * 0.56 + tile_text_height(theme, subtitle.is_some()))
        }
        Widget::Tab { label, .. } => {
            let s = theme.text(Type::Label);
            ((m.text_width(label, s.size, s.weight) + d.padding * 1.6).min(max_w), d.control_height - 8.0)
        }
        Widget::Swatch { .. } => (max_w.min(240.0), 74.0 + line_height(theme, Type::BodyStrong) * 2.0),
        Widget::Divider => (max_w, 2.0),
        Widget::Image { aspect, .. } => (max_w, max_w / aspect),
        Widget::Key { .. } => (d.control_height, d.control_height),
        Widget::Field { .. } => (max_w, d.control_height),
        Widget::Toast(t) => {
            let s = theme.text(Type::Body);
            ((m.text_width(t, s.size, s.weight) + d.padding * 2.0 + 24.0).min(max_w), d.control_height)
        }
        Widget::None
        | Widget::Background
        | Widget::Surface { .. }
        | Widget::Scrim
        | Widget::TabBar
        | Widget::SegmentBar
        | Widget::Carousel { .. }
        | Widget::StatusBar
        | Widget::HintBar
        | Widget::Custom(_) => (0.0, 0.0),
    }
}

/// Builders for list-row trailing controls.
impl<M> Element<M> {
    pub fn chevron(self) -> Self {
        self.trailing(Trailing::Chevron)
    }

    pub fn value(self, v: impl Into<String>) -> Self {
        self.trailing(Trailing::Value(v.into()))
    }

    pub fn with_switch(self, on: bool) -> Self {
        self.trailing(Trailing::Switch(on))
    }

    pub fn with_slider(self, v: f32, label: Option<String>) -> Self {
        self.trailing(Trailing::Slider(v.clamp(0.0, 1.0), label))
    }

    pub fn choice(self, v: impl Into<String>) -> Self {
        self.trailing(Trailing::Choice(v.into()))
    }

    pub fn checked(self, on: bool) -> Self {
        self.trailing(Trailing::Check(on))
    }

    /// A radio circle at the row's end: one of a group of exclusive choices.
    pub fn radio(self, on: bool) -> Self {
        self.trailing(Trailing::Radio(on))
    }

    pub fn busy(self) -> Self {
        self.trailing(Trailing::Spinner)
    }

    /// Hides a field's text behind dots.
    pub fn masked(mut self, masked: bool) -> Self {
        if let Widget::Field { masked: m, .. } = &mut self.widget {
            *m = masked;
        }
        self
    }

    /// Shows a field's blinking cursor.
    pub fn cursor(mut self, on: bool) -> Self {
        if let Widget::Field { cursor, .. } = &mut self.widget {
            *cursor = on;
        }
        self
    }
}
