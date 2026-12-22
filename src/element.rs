//! The element tree an app's `view` returns each frame.
//!
//! An [`Element`] is a container (flex row or column, grid or stack), a
//! widget it draws, its size and spacing, and the messages it sends. The tree
//! is rebuilt every frame and never diffed: what persists between frames
//! (focus, scroll positions, animations) is kept by the runtime under each
//! element's [`Id`], derived from its position in the tree or its
//! [`Element::key`].

use crate::geom::Insets;
use crate::icons::Icon;
use crate::platform::input::TextInput;
use crate::theme::{Role, TextStyle, Type};
use raylib_sys::Color;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// An element's identity across frames.
pub type Id = u64;

pub(crate) fn child_id(parent: Id, key: Option<u64>, index: usize) -> Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parent.hash(&mut h);
    match key {
        Some(k) => (1u8, k).hash(&mut h),
        None => (0u8, index).hash(&mut h),
    }
    h.finish()
}

pub(crate) fn hash_key(key: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// How big an element is along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    /// As big as its content.
    Fit,
    /// Exactly this many logical units.
    Fixed(f32),
    /// A share, by weight, of the space its siblings leave; the whole cross axis.
    Fill(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

/// Where children go along the main axis when they leave space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Flex(Axis),
    /// Rows of `columns` equal cells.
    Grid {
        columns: usize,
    },
    /// Children on top of each other, later ones above.
    Stack,
}

/// Which layer an element starts: modal layers take the focus and pointer
/// until they close; toasts take neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Normal,
    Modal,
    Toast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    /// The primary color: the main action.
    Filled,
    /// A raised neutral surface.
    Tonal,
    Outlined,
    /// Text only.
    Text,
    /// Filled with the error color: destructive actions.
    Danger,
}

/// What a list row shows at its right end.
#[derive(Clone, Debug, PartialEq)]
pub enum Trailing {
    None,
    Chevron,
    Value(String),
    Switch(bool),
    /// 0–1, with the value's text when given.
    Slider(f32, Option<String>),
    /// A value cycled with left and right.
    Choice(String),
    Check(bool),
    /// A radio circle: one of a group of exclusive choices.
    Radio(bool),
    Spinner,
}

/// A mark on an icon, button, list row or tile: a count or short word, or a
/// dot for something new.
#[derive(Clone, Debug, PartialEq)]
pub enum Badge {
    Dot,
    Text(String),
}

/// The face of an on-screen keyboard key.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyFace {
    Text(String),
    Icon(Icon),
}

/// Draws a custom element in its rectangle and states.
pub type PaintFn = Rc<dyn Fn(&mut crate::paint::Painter, crate::geom::Rect, &crate::theme::States)>;

/// What an element draws; its container lays out its children.
#[derive(Clone)]
pub enum Widget {
    None,
    /// The page background: a gradient with a soft glow.
    Background,
    /// A card or sheet.
    Surface {
        color: Option<Color>,
        role: Role,
        radius: f32,
        elevation: u8,
        border: bool,
    },
    /// Dims what is below a modal layer.
    Scrim,
    Text {
        text: String,
        style: Type,
        size: Option<TextStyle>,
        role: Role,
        color: Option<Color>,
        wrap: bool,
        align: Align,
    },
    Icon {
        icon: Icon,
        size: f32,
        role: Role,
        color: Option<Color>,
        badge: Option<Badge>,
    },
    /// A button; with an empty label, a round icon button.
    Button {
        label: String,
        icon: Option<Icon>,
        style: ButtonStyle,
        badge: Option<Badge>,
    },
    ListRow {
        label: String,
        detail: Option<String>,
        icon: Option<Icon>,
        trailing: Trailing,
        accent: Option<Role>,
        badge: Option<Badge>,
    },
    /// A filter chip.
    Chip {
        label: String,
        selected: bool,
        icon: Option<Icon>,
    },
    /// The outlined track behind a segmented button's segments.
    SegmentBar,
    /// One segment; `labels` are all of the bar's, so every segment is as
    /// wide as the widest.
    Segment {
        labels: Rc<Vec<String>>,
        index: usize,
        selected: bool,
    },
    /// A section heading above list rows.
    Section(String),
    Switch(bool),
    Slider {
        value: f32,
    },
    Progress {
        value: f32,
        role: Role,
    },
    Spinner,
    Tile {
        title: String,
        subtitle: Option<String>,
        color: Color,
        icon: Option<Icon>,
        badge: Option<Badge>,
        /// A cover in place of the color and icon, once it is loaded.
        image: Option<crate::images::ImageSource>,
    },
    /// A row of cards turning in 3D; the cards are its children, laid out
    /// at `card` size and drawn by the runtime.
    Carousel {
        selected: usize,
        card: (f32, f32),
        /// Whether it turns past either end; by default with four cards or more.
        wraps: Option<bool>,
        places: crate::widgets::Places,
    },
    /// A picture as wide as it is given and `aspect` times less tall.
    Image {
        src: crate::images::ImageSource,
        fit: crate::images::Fit,
        aspect: f32,
        radius: Option<f32>,
    },
    /// The track behind a row of tabs.
    TabBar,
    Tab {
        label: String,
        index: usize,
        selected: bool,
    },
    Swatch {
        color: Color,
        label: String,
        detail: String,
    },
    Divider,
    Key {
        face: KeyFace,
        accent: bool,
        active: bool,
    },
    /// A text field's box.
    Field {
        text: String,
        placeholder: String,
        masked: bool,
        cursor: bool,
    },
    Toast(String),
    /// The page's status: clock, battery.
    StatusBar,
    /// The page's controller count and button hints.
    HintBar,
    Custom(PaintFn),
}

type ValueFn<M> = Rc<dyn Fn(f32) -> M>;
type IndexFn<M> = Rc<dyn Fn(usize) -> M>;
type StepFn<M> = Rc<dyn Fn(i8) -> M>;
type TextFn<M> = Rc<dyn Fn(TextInput) -> M>;

/// Messages an element sends, and the hint shown for each.
pub struct Handlers<M> {
    pub(crate) press: Option<(M, Option<String>)>,
    /// A slider's new value, 0–1.
    pub(crate) change: Option<(ValueFn<M>, f32)>,
    /// A choice moved by -1 or 1.
    pub(crate) adjust: Option<StepFn<M>>,
    /// A tab chosen.
    pub(crate) select: Option<IndexFn<M>>,
    pub(crate) secondary: Option<(M, String)>,
    pub(crate) tertiary: Option<(M, String)>,
    pub(crate) menu: Option<(M, String)>,
    pub(crate) select_btn: Option<(M, String)>,
    pub(crate) back: Option<(M, Option<String>)>,
    pub(crate) page: Option<(StepFn<M>, Option<String>)>,
    pub(crate) trigger: Option<(StepFn<M>, Option<String>)>,
    pub(crate) text: Option<TextFn<M>>,
    /// A pointer click only; never focusable (a dialog's scrim).
    pub(crate) tap: Option<M>,
}

impl<M> Default for Handlers<M> {
    fn default() -> Handlers<M> {
        Handlers {
            press: None,
            change: None,
            adjust: None,
            select: None,
            secondary: None,
            tertiary: None,
            menu: None,
            select_btn: None,
            back: None,
            page: None,
            trigger: None,
            text: None,
            tap: None,
        }
    }
}

pub struct Element<M> {
    pub(crate) key: Option<u64>,
    pub(crate) container: Container,
    pub(crate) width: Size,
    pub(crate) height: Size,
    pub(crate) max_width: Option<f32>,
    pub(crate) max_height: Option<f32>,
    pub(crate) padding: Insets,
    pub(crate) gap: f32,
    pub(crate) align: Align,
    pub(crate) justify: Justify,
    pub(crate) scroll: bool,
    pub(crate) children: Vec<Element<M>>,
    pub(crate) widget: Widget,
    pub(crate) on: Handlers<M>,
    pub(crate) focusable: bool,
    pub(crate) disabled: bool,
    pub(crate) autofocus: bool,
    pub(crate) layer: Layer,
    pub(crate) focus_scope: bool,
    pub(crate) appear: bool,
    pub(crate) shell: Option<crate::shell::ShellPart>,
}

impl<M> Element<M> {
    pub fn new(widget: Widget) -> Element<M> {
        Element {
            key: None,
            container: Container::Flex(Axis::Column),
            width: Size::Fit,
            height: Size::Fit,
            max_width: None,
            max_height: None,
            padding: Insets::ZERO,
            gap: 0.0,
            align: Align::Start,
            justify: Justify::Start,
            scroll: false,
            children: Vec::new(),
            widget,
            on: Handlers::default(),
            focusable: false,
            disabled: false,
            autofocus: false,
            layer: Layer::Normal,
            focus_scope: false,
            appear: false,
            shell: None,
        }
    }

    pub fn container(container: Container, children: Vec<Element<M>>) -> Element<M> {
        Element { container, children, ..Element::new(Widget::None) }
    }

    /// Keeps this element's identity, and so its focus, scroll and animation
    /// state, when its position among its siblings changes.
    pub fn key(mut self, key: impl Hash) -> Self {
        self.key = Some(hash_key(key));
        self
    }

    pub fn width(mut self, w: Size) -> Self {
        self.width = w;
        self
    }

    pub fn height(mut self, h: Size) -> Self {
        self.height = h;
        self
    }

    pub fn size(self, w: Size, h: Size) -> Self {
        self.width(w).height(h)
    }

    /// Fills the parent's width (in a column) or takes the free width (in a row).
    pub fn fill_width(self) -> Self {
        self.width(Size::Fill(1.0))
    }

    pub fn fill_height(self) -> Self {
        self.height(Size::Fill(1.0))
    }

    pub fn fill(self) -> Self {
        self.fill_width().fill_height()
    }

    pub fn max_width(mut self, w: f32) -> Self {
        self.max_width = Some(w);
        self
    }

    /// At most this tall, also when it fills its parent's height.
    pub fn max_height(mut self, h: f32) -> Self {
        self.max_height = Some(h);
        self
    }

    pub fn padding(mut self, p: Insets) -> Self {
        self.padding = p;
        self
    }

    pub fn pad(self, all: f32) -> Self {
        self.padding(Insets::all(all))
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Children's position across the main axis (or both axes in a stack).
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }

    pub fn justify(mut self, j: Justify) -> Self {
        self.justify = j;
        self
    }

    pub fn center(self) -> Self {
        self.align(Align::Center).justify(Justify::Center)
    }

    /// Scrolls along the main axis when the children do not fit; the focus
    /// and the mouse wheel move it.
    pub fn scroll(mut self) -> Self {
        self.scroll = true;
        self
    }

    pub fn child(mut self, c: impl Into<Element<M>>) -> Self {
        self.children.push(c.into());
        self
    }

    pub fn children(mut self, cs: impl IntoIterator<Item = Element<M>>) -> Self {
        self.children.extend(cs);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Takes the focus when nothing else on the layer has it.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// Can take the focus even without a press handler.
    pub fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }

    /// Starts a modal layer: the focus and pointer stay inside it.
    pub fn modal(mut self) -> Self {
        self.layer = Layer::Modal;
        self.focus_scope = true;
        self
    }

    pub(crate) fn shell(mut self, part: crate::shell::ShellPart) -> Self {
        self.shell = Some(part);
        self
    }

    pub(crate) fn toast_layer(mut self) -> Self {
        self.layer = Layer::Toast;
        self
    }

    /// Remembers the element focused inside, and focuses it again when this
    /// element comes back (a page returned to).
    pub fn focus_scope(mut self) -> Self {
        self.focus_scope = true;
        self
    }

    /// Fades and slides in when it first appears.
    pub fn appear(mut self) -> Self {
        self.appear = true;
        self
    }

    pub fn on_press(mut self, msg: M) -> Self {
        self.on.press = Some((msg, None));
        self
    }

    /// Like [`Element::on_press`], with the A button's hint reading `hint`.
    pub fn on_press_hint(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.press = Some((msg, Some(hint.into())));
        self
    }

    /// A slider's new value (0–1), moved by `step` with left and right.
    pub fn on_change(mut self, f: impl Fn(f32) -> M + 'static, step: f32) -> Self {
        self.on.change = Some((Rc::new(f), step));
        self
    }

    /// A choice moved by -1 (left) or 1 (right).
    pub fn on_adjust(mut self, f: impl Fn(i8) -> M + 'static) -> Self {
        self.on.adjust = Some(Rc::new(f));
        self
    }

    /// The X button on the focused element, or anywhere inside this element.
    pub fn on_secondary(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.secondary = Some((msg, hint.into()));
        self
    }

    /// The Y button anywhere inside this element.
    pub fn on_tertiary(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.tertiary = Some((msg, hint.into()));
        self
    }

    /// Start anywhere inside this element.
    pub fn on_menu(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.menu = Some((msg, hint.into()));
        self
    }

    /// Select anywhere inside this element.
    pub fn on_select(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.select_btn = Some((msg, hint.into()));
        self
    }

    /// B anywhere inside this element, unless something nearer the focus takes it.
    pub fn on_back(mut self, msg: M) -> Self {
        self.on.back = Some((msg, None));
        self
    }

    pub fn on_back_hint(mut self, msg: M, hint: impl Into<String>) -> Self {
        self.on.back = Some((msg, Some(hint.into())));
        self
    }

    /// L (-1) and R (1) anywhere inside this element.
    pub fn on_page(mut self, f: impl Fn(i8) -> M + 'static) -> Self {
        self.on.page = Some((Rc::new(f), None));
        self
    }

    /// Like [`Element::on_page`], with the L/R hint reading `hint`.
    pub fn on_page_hint(mut self, f: impl Fn(i8) -> M + 'static, hint: impl Into<String>) -> Self {
        self.on.page = Some((Rc::new(f), Some(hint.into())));
        self
    }

    /// L2 (-1) and R2 (1) anywhere inside this element.
    pub fn on_trigger(mut self, f: impl Fn(i8) -> M + 'static) -> Self {
        self.on.trigger = Some((Rc::new(f), None));
        self
    }

    /// Pointer-only click handler; never takes D-pad focus.
    pub(crate) fn on_tap(mut self, msg: M) -> Self {
        self.on.tap = Some(msg);
        self
    }

    /// Typing on a physical keyboard while this element is on screen.
    pub fn on_text(mut self, f: impl Fn(TextInput) -> M + 'static) -> Self {
        self.on.text = Some(Rc::new(f));
        self
    }

    pub(crate) fn takes_focus(&self) -> bool {
        !self.disabled
            && (self.focusable
                || self.on.press.is_some()
                || self.on.change.is_some()
                || self.on.adjust.is_some()
                || (self.on.secondary.is_some()
                    && self.children.is_empty()
                    && self.layer == Layer::Normal
                    && !self.focus_scope)
                || matches!(self.widget, Widget::Carousel { .. }))
    }
}

/// Text and widget builders set the text style and color through these.
impl<M> Element<M> {
    /// The text's step of the type scale.
    pub fn style(mut self, t: Type) -> Self {
        if let Widget::Text { style, .. } = &mut self.widget {
            *style = t;
        }
        self
    }

    /// An exact text size and weight.
    pub fn text_style(mut self, s: TextStyle) -> Self {
        if let Widget::Text { size, .. } = &mut self.widget {
            *size = Some(s);
        }
        self
    }

    /// The color role of text, an icon or a progress bar.
    pub fn role(mut self, r: Role) -> Self {
        match &mut self.widget {
            Widget::Text { role, .. } | Widget::Icon { role, .. } | Widget::Progress { role, .. } => *role = r,
            Widget::Surface { role, .. } => *role = r,
            Widget::ListRow { accent, .. } => *accent = Some(r),
            _ => {}
        }
        self
    }

    pub fn color(mut self, c: Color) -> Self {
        match &mut self.widget {
            Widget::Text { color, .. } | Widget::Icon { color, .. } | Widget::Surface { color, .. } => *color = Some(c),
            Widget::Tile { color, .. } => *color = c,
            _ => {}
        }
        self
    }

    /// Wraps text onto as many lines as its width needs.
    pub fn wrap(mut self) -> Self {
        if let Widget::Text { wrap, .. } = &mut self.widget {
            *wrap = true;
        }
        self
    }

    /// Horizontal alignment of text within its box.
    pub fn text_align(mut self, a: Align) -> Self {
        if let Widget::Text { align, .. } = &mut self.widget {
            *align = a;
        }
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        match &mut self.widget {
            Widget::Button { icon, .. }
            | Widget::ListRow { icon, .. }
            | Widget::Tile { icon, .. }
            | Widget::Chip { icon, .. } => *icon = Some(i),
            _ => {}
        }
        self
    }

    pub fn button_style(mut self, s: ButtonStyle) -> Self {
        if let Widget::Button { style, .. } = &mut self.widget {
            *style = s;
        }
        self
    }

    /// A list row's or tile's second line.
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        match &mut self.widget {
            Widget::ListRow { detail, .. } => *detail = Some(d.into()),
            Widget::Tile { subtitle, .. } => *subtitle = Some(d.into()),
            _ => {}
        }
        self
    }

    pub fn trailing(mut self, t: Trailing) -> Self {
        if let Widget::ListRow { trailing, .. } = &mut self.widget {
            *trailing = t;
        }
        self
    }

    /// A text badge, a count or short word, on an icon, button, icon button,
    /// list row or tile.
    pub fn badge(self, b: impl Into<String>) -> Self {
        self.set_badge(Badge::Text(b.into()))
    }

    /// A dot badge: something is new, without a count.
    pub fn dot(self) -> Self {
        self.set_badge(Badge::Dot)
    }

    fn set_badge(mut self, b: Badge) -> Self {
        match &mut self.widget {
            Widget::Icon { badge, .. }
            | Widget::Button { badge, .. }
            | Widget::ListRow { badge, .. }
            | Widget::Tile { badge, .. } => *badge = Some(b),
            _ => {}
        }
        self
    }

    pub fn elevation(mut self, level: u8) -> Self {
        if let Widget::Surface { elevation, .. } = &mut self.widget {
            *elevation = level;
        }
        self
    }

    /// A surface's or an image's corner radius.
    pub fn radius(mut self, r: f32) -> Self {
        match &mut self.widget {
            Widget::Surface { radius, .. } => *radius = r,
            Widget::Image { radius, .. } => *radius = Some(r),
            _ => {}
        }
        self
    }

    /// A carousel's card size in logical units, 240 × 320 by default. It
    /// shrinks, cards and all, when its parent is too short.
    pub fn card_size(mut self, w: f32, h: f32) -> Self {
        if let Widget::Carousel { card, .. } = &mut self.widget {
            *card = (w.max(1.0), h.max(1.0));
            self.max_height = Some(h.max(1.0) * crate::widgets::CAROUSEL_ROOM);
        }
        self
    }

    /// Whether a carousel turns past either end to the other.
    pub fn wraps(mut self, on: bool) -> Self {
        if let Widget::Carousel { wraps, .. } = &mut self.widget {
            *wraps = Some(on);
        }
        self
    }

    /// A carousel's card places; [`Places::shelf`](crate::widgets::Places::shelf) by default.
    pub fn places(mut self, p: crate::widgets::Places) -> Self {
        if let Widget::Carousel { places, .. } = &mut self.widget {
            *places = p;
        }
        self
    }

    /// How an image fills its box; [`Fit::Cover`](crate::images::Fit) by default.
    pub fn fit(mut self, f: crate::images::Fit) -> Self {
        if let Widget::Image { fit, .. } = &mut self.widget {
            *fit = f;
        }
        self
    }

    /// An image's width over its height; 16/9 by default.
    pub fn aspect(mut self, w_over_h: f32) -> Self {
        if let Widget::Image { aspect, .. } = &mut self.widget {
            *aspect = w_over_h.max(0.05);
        }
        self
    }

    /// A tile's cover picture, shown in place of its color and icon once loaded.
    pub fn image(mut self, src: impl Into<crate::images::ImageSource>) -> Self {
        if let Widget::Tile { image, .. } = &mut self.widget {
            *image = Some(src.into());
        }
        self
    }

    pub fn border(mut self) -> Self {
        if let Widget::Surface { border, .. } = &mut self.widget {
            *border = true;
        }
        self
    }
}
