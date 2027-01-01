//! What persists between frames, and what the input does to the tree.
//!
//! Each frame the app's element tree is laid out, then [`Runtime::process`]
//! applies the input to it: it moves the focus, scrolls, tracks the hovered
//! and pressed elements and collects the messages the elements send. The
//! runtime keeps the focus, scroll positions and animated values by element
//! [`Id`], and draws the tree with each element's states.

use crate::element::{Element, Id, Layer, Trailing, Widget};
use crate::focus::navigate;
use crate::geom::{approach, Dir, Rect};
use crate::layout::Layout;
use crate::paint::Painter;
use crate::platform::input::{Action, Input, Pointer};
use crate::platform::sound::Sfx;
use crate::platform::status::Status;
use crate::shell::{Glyph, Hint, Strings, TOAST_SECONDS};
use crate::theme::{States, Theme};
use crate::widgets::{draw, DrawCx};
use std::collections::HashMap;

/// How the user drives the interface right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    /// Buttons and keys: the focus is shown.
    Pad,
    /// A mouse or a finger: the focus is hidden, hovered and pressed states show.
    Pointer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollState {
    pub offset: f32,
    pub target: f32,
    /// Logical units per second, for flinging once touch screens are read.
    pub velocity: f32,
    pub max: f32,
}

/// A value pulled toward its target by a damped spring.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
}

impl Spring {
    fn at(v: f32) -> Spring {
        Spring { value: v, velocity: 0.0, target: v }
    }

    fn step(&mut self, (k, c): (f32, f32), dt: f32) {
        let h = dt / 4.0;
        for _ in 0..4 {
            self.velocity += (k * (self.target - self.value) - c * self.velocity) * h;
            self.value += self.velocity * h;
        }
    }

    /// Snaps to the target once there; true when at rest.
    fn settle(&mut self) -> bool {
        if (self.target - self.value).abs() < 0.001 && self.velocity.abs() < 0.001 {
            self.value = self.target;
            self.velocity = 0.0;
            true
        } else {
            false
        }
    }
}

/// A pointer turning a carousel.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    x0: f32,
    pos0: f32,
    moved: bool,
    last_x: f32,
    last_t: f64,
    /// Logical units per second.
    v: f32,
}

/// What a carousel keeps between frames.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Turning {
    /// Where the row is, in cards; it counts on past the ends of a wrapping row.
    pos: Spring,
    /// The front card's extra turn, in degrees.
    swing: Spring,
    /// The front card as the runtime last set or saw it.
    selected: usize,
    /// The app's selection and card count when the runtime last followed them.
    app: usize,
    n: usize,
    born: f64,
    drag: Option<Drag>,
}

impl Turning {
    fn new(sh: &Shelf, now: f64) -> Turning {
        Turning {
            pos: Spring::at(sh.selected as f32),
            swing: Spring::default(),
            selected: sh.selected,
            app: sh.selected,
            n: sh.n,
            born: now,
            drag: None,
        }
    }

    /// The front card: the runtime's, unless the app chose another or
    /// changed the cards since the runtime last followed it.
    fn front(&self, sh: &Shelf) -> usize {
        if self.n != sh.n || self.app != sh.selected {
            sh.selected
        } else {
            self.selected
        }
    }

    /// Follows the app: a new card count puts the row on its selection; a
    /// card the app chose turns the row the short way round to it.
    fn follow(&mut self, sh: &Shelf) {
        if self.n != sh.n {
            self.n = sh.n;
            self.app = sh.selected;
            self.selected = sh.selected;
            self.pos = Spring::at(sh.selected as f32);
            if let Some(g) = self.drag.as_mut() {
                g.pos0 = sh.selected as f32;
                g.x0 = g.last_x;
            }
            return;
        }
        self.app = sh.selected;
        if self.selected != sh.selected && self.drag.is_none() {
            let mut delta = sh.selected as i32 - self.selected as i32;
            if sh.wraps && sh.n > 0 {
                let count = sh.n as i32;
                delta = delta.rem_euclid(count);
                if delta > count / 2 {
                    delta -= count;
                }
            }
            self.pos.target += delta as f32;
            self.selected = sh.selected;
        }
    }
}

/// A carousel's settings and size, read from its node.
#[derive(Clone, Copy, Debug)]
struct Shelf {
    selected: usize,
    n: usize,
    wraps: bool,
    card: (f32, f32),
    places: crate::widgets::Places,
    /// How much the cards shrink to fit the carousel's height.
    s: f32,
}

fn shelf<M>(layout: &Layout<M>, i: usize) -> Option<Shelf> {
    let n = &layout.nodes[i];
    let Widget::Carousel { selected, card, wraps, places } = &n.el.widget else { return None };
    let count = n.el.children.len();
    let room = card.1 * crate::widgets::CAROUSEL_ROOM;
    Some(Shelf {
        selected: (*selected).min(count.saturating_sub(1)),
        n: count,
        wraps: wraps.unwrap_or(count >= 4),
        card: *card,
        places: *places,
        s: (n.rect.h / room).clamp(0.05, 1.0),
    })
}

/// The direct children of node `i`.
fn children<M>(layout: &Layout<M>, i: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut k = i + 1;
    while k < layout.nodes[i].end {
        out.push(k);
        k = layout.nodes[k].end;
    }
    out
}

/// How far card `k` is from the front when the row is at `pos`.
fn card_distance(k: usize, pos: f32, n: usize, wraps: bool) -> f32 {
    let mut d = k as f32 - pos;
    if wraps && n > 0 {
        let nf = n as f32;
        d = d.rem_euclid(nf);
        if d > nf / 2.0 {
            d -= nf;
        }
    }
    d
}

/// A carousel's cards near enough to draw, and how far each is from the
/// front, far ones first.
fn visible_cards(pos: f32, n: usize, wraps: bool) -> Vec<(usize, f32)> {
    let mut out: Vec<(usize, f32)> =
        (0..n).map(|k| (k, card_distance(k, pos, n, wraps))).filter(|(_, d)| d.abs() < 2.95).collect();
    out.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    out
}

/// What clips node `c` of the carousel card at `root`: its scrolling
/// ancestors inside the card, in layout coordinates, as the layout clips
/// them; None when nothing in the card does. The carousel's own clip is
/// applied on screen, where the card is drawn turned.
fn card_clip<M>(layout: &Layout<M>, root: usize, c: usize) -> Option<Rect> {
    layout
        .ancestry(c)
        .skip(1)
        .take_while(|&k| k >= root)
        .filter(|&k| layout.nodes[k].el.scroll)
        .map(|k| layout.nodes[k].rect)
        .reduce(|a, b| a.intersect(&b))
}

/// Computes a scroll container's child clip in target space using the scroll
/// container's own `origin`, skipping the scissor when it matches `screen_clip`.
fn next_scroll_clip(parent: Option<Rect>, rect: Rect, origin: (f32, f32), screen_clip: Rect) -> Option<Rect> {
    let next = crate::paint::combine_clip(parent, rect, origin);
    (parent.is_some() || next != screen_clip).then_some(next)
}

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    let c1 = 1.70158;
    1.0 + (c1 + 1.0) * t * t * t + c1 * t * t
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Room around a carousel card's picture for its shadow, in logical units.
const CARD_PAD: f32 = 12.0;

/// Seconds a focus "pop" lasts.
const POP_SECONDS: f64 = 0.22;
/// Fade-out of a toast.
const TOAST_FADE: f64 = 0.3;

#[derive(Default)]
pub struct Runtime {
    pub focus: Option<Id>,
    focus_rect: Option<Rect>,
    /// Where the focus sits within its scrolling content and how big its
    /// scrollers' viewports are, to notice when a layout change may have
    /// taken it out of view.
    focus_geometry: Option<(Rect, Vec<(f32, f32)>)>,
    /// The root (page) the focus was on.
    focus_root: Option<Id>,
    focus_at: f64,
    pub mode: Option<InputMode>,
    hovered: Option<Id>,
    pressed: Option<(Id, u32)>,
    pub scroll: HashMap<Id, ScrollState>,
    anim: HashMap<Id, f32>,
    seen: HashMap<Id, f64>,
    scope_focus: HashMap<Id, Id>,
    reveal: bool,
    sounds: Vec<Sfx>,
    carousels: HashMap<Id, Turning>,
}

fn slider_value(w: &Widget) -> Option<f32> {
    match w {
        Widget::Slider { value } => Some(*value),
        Widget::ListRow { trailing: Trailing::Slider(v, _), .. } => Some(*v),
        _ => None,
    }
}

/// The slider's track, left and right, in a widget at `r`.
fn slider_track(w: &Widget, r: Rect, theme: &Theme) -> Option<(f32, f32)> {
    match w {
        Widget::Slider { .. } => {
            let inset = crate::widgets::SLIDER_TRACK_INSET;
            Some((r.x + inset, r.right() - inset))
        }
        Widget::ListRow { trailing: Trailing::Slider(..), .. } => {
            let right = r.right() - theme.density.padding;
            let bw = (r.w * 0.42).min(340.0);
            Some((right - bw, right - 12.0))
        }
        _ => None,
    }
}

/// The sound of pressing `w`: a switch or check box turning on or off, or a choice.
fn press_sound(w: &Widget) -> Sfx {
    match w {
        Widget::Switch(on) | Widget::ListRow { trailing: Trailing::Switch(on) | Trailing::Check(on), .. } => {
            if *on {
                Sfx::Off
            } else {
                Sfx::On
            }
        }
        _ => Sfx::Confirm,
    }
}

/// The value an animated widget moves toward.
fn anim_target(w: &Widget) -> Option<f32> {
    match w {
        Widget::Switch(on) | Widget::ListRow { trailing: Trailing::Switch(on), .. } => {
            Some(if *on { 1.0 } else { 0.0 })
        }
        Widget::Tab { selected, .. } => Some(if *selected { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Whether a widget moves by itself.
fn live(w: &Widget) -> bool {
    matches!(
        w,
        Widget::Spinner | Widget::Field { cursor: true, .. } | Widget::ListRow { trailing: Trailing::Spinner, .. }
    )
}

/// Sets the sizes of the shell's parts from the density.
pub(crate) fn apply_density<M>(el: &mut Element<M>, theme: &Theme) {
    if let Some(part) = el.shell {
        part.apply(el, theme);
    }
    for c in &mut el.children {
        apply_density(c, theme);
    }
}

impl Runtime {
    pub fn new() -> Runtime {
        Runtime::default()
    }

    /// The current scroll offset of a container, for layout.
    pub fn offset(&self, id: Id) -> f32 {
        self.scroll.get(&id).map_or(0.0, |s| s.offset)
    }

    pub fn mode(&self) -> InputMode {
        self.mode.unwrap_or(InputMode::Pad)
    }

    /// Sounds to play for what happened since the last call.
    pub fn take_sounds(&mut self) -> Vec<Sfx> {
        std::mem::take(&mut self.sounds)
    }

    fn set_focus<M>(&mut self, layout: &Layout<M>, i: usize, now: f64) {
        let n = &layout.nodes[i];
        if self.focus != Some(n.id) {
            self.focus = Some(n.id);
            self.focus_at = now;
        }
        self.focus_rect = Some(n.rect);
        self.focus_geometry = Some(self.focus_geometry(layout, i));
        self.focus_root = layout.nodes.first().map(|r| r.id);
        for a in layout.scope(i) {
            if layout.nodes[a].el.focus_scope {
                self.scope_focus.insert(layout.nodes[a].id, n.id);
            }
        }
    }

    /// Node `i` in its scrolling content, and its scrollers' viewport sizes.
    fn focus_geometry<M>(&self, layout: &Layout<M>, i: usize) -> (Rect, Vec<(f32, f32)>) {
        let mut viewports = Vec::new();
        let mut at = layout.nodes[i].scroller;
        while let Some(s) = at {
            let vp = layout.nodes[s].rect.inset(layout.nodes[s].el.padding);
            viewports.push((vp.w, vp.h));
            at = layout.nodes[s].scroller;
        }
        (self.content_rect(layout, i), viewports)
    }

    /// Node `i`'s rectangle with its scrolling ancestors' offsets undone.
    fn content_rect<M>(&self, layout: &Layout<M>, i: usize) -> Rect {
        let mut r = layout.nodes[i].rect;
        let mut at = layout.nodes[i].scroller;
        while let Some(s) = at {
            let id = layout.nodes[s].id;
            let d = self.offset(id);
            match layout.scrolls.get(&id).map(|info| info.axis) {
                Some(crate::element::Axis::Row) => r.x += d,
                _ => r.y += d,
            }
            at = layout.nodes[s].scroller;
        }
        r
    }

    /// Keeps the focus on an element that can take it: the one it was on,
    /// the one a scope remembers, an autofocus element, the nearest to where
    /// it was, or the first.
    pub fn validate_focus<M>(&mut self, layout: &Layout<M>, now: f64) -> Option<usize> {
        let focusable = layout.focusable();
        if let Some(i) = self.focus.and_then(|id| focusable.iter().copied().find(|&i| layout.nodes[i].id == id)) {
            // Scrolling moves it on screen; a reflow or an insertion moves it in
            // its content, and may have taken it out of view.
            let geometry = self.focus_geometry(layout, i);
            if self.focus_geometry.as_ref().is_some_and(|old| !same_geometry(old, &geometry)) {
                self.reveal = true;
            }
            self.set_focus(layout, i, now);
            return Some(i);
        }
        let range = layout.active_range();
        // The outermost scope first: the page or dialog remembers where the focus
        // last was anywhere inside it, which an inner sibling scope cannot.
        let remembered = range.filter(|&i| layout.nodes[i].el.focus_scope).find_map(|s| {
            let want = self.scope_focus.get(&layout.nodes[s].id)?;
            focusable.iter().copied().find(|&i| layout.nodes[i].id == *want && (s..layout.nodes[s].end).contains(&i))
        });
        let auto = || focusable.iter().copied().find(|&i| layout.nodes[i].el.autofocus);
        let nearest = || {
            let r = self.focus_rect?;
            focusable.iter().copied().min_by(|&a, &b| {
                let d = |i: usize| {
                    let n = layout.nodes[i].rect;
                    (n.cx() - r.cx()).hypot(n.cy() - r.cy())
                };
                d(a).total_cmp(&d(b))
            })
        };
        // Nearest to where it was only on the same page; a new page starts at its first element.
        let same_page = self.focus_root.is_some() && self.focus_root == layout.nodes.first().map(|r| r.id);
        let pick = remembered.or_else(auto).or_else(|| if same_page { nearest() } else { None });
        let pick = pick.or_else(|| focusable.first().copied());
        match pick {
            Some(i) => {
                self.set_focus(layout, i, now);
                self.reveal = true;
            }
            None => self.focus = None,
        }
        pick
    }

    /// Applies one frame of input to the laid-out tree; returns the messages sent.
    pub fn process<M: Clone>(&mut self, layout: &Layout<M>, input: &Input, theme: &Theme, now: f64) -> Vec<M> {
        let mut msgs = Vec::new();
        for (id, info) in &layout.scrolls {
            let s = self.scroll.entry(*id).or_default();
            s.max = info.max_offset();
        }
        let mut focus = self.validate_focus(layout, now);
        // Carousels follow the app once per batch: the turns in this input
        // build on each other, not on the selection the layout was built with.
        for i in 0..layout.nodes.len() {
            if let Some(sh) = shelf(layout, i) {
                self.turning(layout.nodes[i].id, &sh, now).follow(&sh);
            }
        }
        for &action in &input.actions {
            let was_pointer = self.mode == Some(InputMode::Pointer);
            self.mode = Some(InputMode::Pad);
            match action {
                Action::Move(dir) => {
                    if let Some(i) = focus {
                        let el = layout.nodes[i].el;
                        if dir.horizontal() && matches!(el.widget, Widget::Carousel { .. }) {
                            self.turn(layout, i, dir.sign() as i32, now, &mut msgs);
                            continue;
                        }
                        if dir.horizontal() && (el.on.change.is_some() || el.on.adjust.is_some()) {
                            self.adjust(layout, i, dir.sign(), &mut msgs);
                            continue;
                        }
                    }
                    if was_pointer && focus.is_some() {
                        // The first press after the mouse shows where the focus is.
                        self.reveal = true;
                        continue;
                    }
                    let candidates = layout.focusable();
                    let from = focus.map(|i| layout.nodes[i].rect);
                    let to = match from {
                        Some(r) => {
                            let rects: Vec<Rect> = candidates.iter().map(|&i| layout.nodes[i].rect).collect();
                            navigate(r, dir, &rects).map(|k| candidates[k])
                        }
                        None => candidates.first().copied(),
                    };
                    if let Some(to) = to {
                        self.set_focus(layout, to, now);
                        focus = Some(to);
                        self.reveal = true;
                        self.sounds.push(Sfx::Move);
                    } else if !self.scroll_on(layout, focus, dir) {
                        // Nothing more that way, and no more content to show
                        // that way either: a knock says so.
                        self.sounds.push(Sfx::Edge);
                    }
                }
                Action::Adjust(steps) => {
                    if let Some(i) = focus {
                        if matches!(layout.nodes[i].el.widget, Widget::Carousel { .. }) {
                            self.turn(layout, i, steps.signum() as i32, now, &mut msgs);
                        } else {
                            self.adjust(layout, i, steps, &mut msgs);
                        }
                    }
                }
                Action::Activate => {
                    let acting = focus.map(|i| self.acting(layout, i));
                    if let Some(i) = acting.filter(|&i| layout.nodes[i].el.on.press.is_some()) {
                        if let Some((m, _)) = &layout.nodes[i].el.on.press {
                            msgs.push(m.clone());
                        }
                        self.sounds.push(press_sound(&layout.nodes[i].el.widget));
                    }
                }
                Action::Secondary => {
                    if let Some((m, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.secondary.as_ref())
                    {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Confirm);
                    }
                }
                Action::Back => {
                    if let Some((m, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.back.as_ref())
                    {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Back);
                    }
                }
                Action::Page(d) => {
                    if let Some((f, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.page.as_ref())
                    {
                        msgs.push(f(d));
                        self.sounds.push(Sfx::Tab);
                    }
                }
                Action::Trigger(d) => {
                    if let Some((f, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.trigger.as_ref())
                    {
                        msgs.push(f(d));
                        self.sounds.push(Sfx::Tab);
                    }
                }
                Action::Tertiary => {
                    if let Some((m, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.tertiary.as_ref())
                    {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Confirm);
                    }
                }
                Action::Menu => {
                    if let Some((m, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.menu.as_ref())
                    {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Confirm);
                    }
                }
                Action::Select => {
                    if let Some((m, _)) =
                        self.scope_handler(layout, focus.map(|i| self.acting(layout, i)), |e| e.on.select_btn.as_ref())
                    {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Tab);
                    }
                }
            }
        }
        if !input.text.is_empty() {
            let range = layout.active_range();
            if let Some(f) = range
                .clone()
                .rev()
                .filter(|&i| layout.reachable(i, &range))
                .find_map(|i| layout.nodes[i].el.on.text.as_ref())
            {
                msgs.extend(input.text.iter().cloned().map(|t| f(t)));
            }
        }
        for &p in &input.pointer {
            self.pointer(layout, p, theme, now, &mut msgs);
        }
        // What lies under a resting mouse changes when the layout or its
        // scale does; the input mode stays as it is.
        if let (Some(InputMode::Pointer), Some((x, y))) = (self.mode, input.hover) {
            self.hovered = layout.hit(x, y).map(|i| layout.nodes[i].id);
        }
        if self.reveal && self.mode() == InputMode::Pad {
            self.reveal_focus(layout, focus);
        }
        self.reveal = false;
        msgs
    }

    fn adjust<M: Clone>(&mut self, layout: &Layout<M>, i: usize, steps: f32, msgs: &mut Vec<M>) {
        let el = layout.nodes[i].el;
        if let (Some((f, step)), Some(v)) = (&el.on.change, slider_value(&el.widget)) {
            let next = (v + steps * step).clamp(0.0, 1.0);
            if (next - v).abs() > 1e-6 {
                msgs.push(f(next));
                self.sounds.push(Sfx::Move);
            }
        } else if let Some(f) = &el.on.adjust {
            msgs.push(f(steps.signum() as i8));
            self.sounds.push(Sfx::Move);
        }
    }

    /// The element whose handlers the focus's buttons use: itself, or a
    /// focused carousel's front card.
    /// A disabled front card acts for nothing: the carousel itself answers,
    /// which has only its ancestors' handlers.
    fn acting<M>(&self, layout: &Layout<M>, i: usize) -> usize {
        let Some(sh) = shelf(layout, i) else { return i };
        let front = self.carousels.get(&layout.nodes[i].id).map_or(sh.selected, |t| t.front(&sh));
        match children(layout, i).get(front) {
            Some(&k) if !layout.nodes[k].el.disabled => k,
            _ => i,
        }
    }

    fn turning(&mut self, id: Id, sh: &Shelf, now: f64) -> &mut Turning {
        self.carousels.entry(id).or_insert_with(|| Turning::new(sh, now))
    }

    /// Turns carousel `i` by `by` cards, or nudges it at either end of a row
    /// that does not wrap.
    fn turn<M: Clone>(&mut self, layout: &Layout<M>, i: usize, by: i32, now: f64, msgs: &mut Vec<M>) {
        let Some(sh) = shelf(layout, i) else { return };
        if sh.n == 0 || by == 0 {
            return;
        }
        let n = sh.n as i32;
        let st = self.turning(layout.nodes[i].id, &sh, now);
        let cur = st.selected as i32;
        let to = if sh.wraps { cur + by } else { (cur + by).clamp(0, n - 1) };
        let toward = by.signum() as f32;
        if to == cur {
            st.swing.velocity -= toward * 160.0;
            self.sounds.push(Sfx::Edge);
            return;
        }
        st.swing.velocity -= toward * 220.0;
        st.pos.target += (to - cur) as f32;
        st.selected = to.rem_euclid(n) as usize;
        let selected = st.selected;
        if let Some(f) = &layout.nodes[i].el.on.select {
            msgs.push(f(selected));
            self.sounds.push(Sfx::Move);
        }
    }

    /// A pointer let go of carousel `i` at (x, y): a drag settles on a card,
    /// a click on a card selects a side card or presses the front one. A
    /// carousel a modal covered since the press does neither.
    #[allow(clippy::too_many_arguments)]
    fn release_carousel<M: Clone>(
        &mut self,
        layout: &Layout<M>,
        i: usize,
        x: f32,
        y: f32,
        now: f64,
        msgs: &mut Vec<M>,
    ) {
        let Some(sh) = shelf(layout, i) else { return };
        let node = &layout.nodes[i];
        let reachable = layout.reachable(i, &layout.active_range());
        let st = self.turning(node.id, &sh, now);
        let drag = st.drag.take();
        if sh.n == 0 || !reachable {
            // The row springs back to its card.
            return;
        }
        let r = node.rect;
        let unit = 0.98 * sh.card.0 * sh.s;
        if let Some(g) = drag.filter(|g| g.moved) {
            // A pointer that rested before letting go flings nothing: the
            // last move's speed fades out over 0.1 s.
            let rest = (now - g.last_t).max(0.0) as f32;
            let v = g.v * (1.0 - rest / 0.1).max(0.0);
            let mut to = (st.pos.value - v / unit * 0.18).round();
            if !sh.wraps {
                to = to.clamp(0.0, (sh.n - 1) as f32);
            }
            st.pos.target = to;
            let selected = (to as i64).rem_euclid(sh.n as i64) as usize;
            let changed = selected != st.selected;
            st.selected = selected;
            if let (true, Some(f)) = (changed, &layout.nodes[i].el.on.select) {
                msgs.push(f(selected));
                self.sounds.push(Sfx::Move);
            }
            return;
        }
        if !(r.contains(x, y) && node.clip.contains(x, y)) {
            return;
        }
        let pos = st.pos.value;
        let hit = visible_cards(pos, sh.n, sh.wraps)
            .into_iter()
            .filter(|&(_, d)| {
                let p = sh.places.place(d);
                let (w, h) = (sh.card.0 * sh.s * p[1], sh.card.1 * sh.s * p[1]);
                let cx = r.cx() + p[0] * sh.card.0 * sh.s;
                (x - cx).abs() <= w / 2.0 && (y - r.cy()).abs() <= h / 2.0
            })
            .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()));
        // The card clicked, by index: mid-turn, its distance from the front
        // still counts from where the row is, not from the selected card.
        let selected = st.selected;
        match hit {
            Some((k, d)) if k == selected => {
                // The selected card opens once it is at the front; on its way there, nothing.
                if d.abs() < 0.5 {
                    let front = Some(self.acting(layout, i)).filter(|&c| c != i);
                    if let Some((m, _)) = front.and_then(|c| layout.nodes[c].el.on.press.as_ref()) {
                        msgs.push(m.clone());
                        self.sounds.push(Sfx::Confirm);
                    }
                }
            }
            Some((k, _)) => {
                let mut by = k as i32 - selected as i32;
                if sh.wraps {
                    let count = sh.n as i32;
                    by = by.rem_euclid(count);
                    if by > count / 2 {
                        by -= count;
                    }
                }
                self.turn(layout, i, by, now, msgs);
            }
            None => {}
        }
    }

    /// The nearest handler from the focus outward, or from the active layer's root.
    fn scope_handler<'a, M, T>(
        &self,
        layout: &'a Layout<M>,
        focus: Option<usize>,
        get: impl Fn(&'a Element<M>) -> Option<&'a T>,
    ) -> Option<&'a T> {
        let range = layout.active_range();
        let start = focus.unwrap_or(range.start);
        if start >= layout.nodes.len() {
            return None;
        }
        layout.scope(start).find_map(|i| get(layout.nodes[i].el))
    }

    fn pointer<M: Clone>(&mut self, layout: &Layout<M>, p: Pointer, theme: &Theme, now: f64, msgs: &mut Vec<M>) {
        match p {
            Pointer::Move { id, x, y } => {
                self.mode = Some(InputMode::Pointer);
                self.hovered = layout.hit(x, y).map(|i| layout.nodes[i].id);
                if let Some((pid, pointer)) = self.pressed {
                    if pointer == id {
                        // A drag ends when its target is disabled or covered by a modal.
                        match layout.index_of(pid).filter(|&i| layout.reachable(i, &layout.active_range())) {
                            Some(i) if matches!(layout.nodes[i].el.widget, Widget::Carousel { .. }) => {
                                self.drag_carousel(layout, i, x, now)
                            }
                            Some(i) => self.drag(layout, i, x, theme, msgs),
                            None => {
                                self.pressed = None;
                                if let Some(t) = self.carousels.get_mut(&pid) {
                                    t.drag = None;
                                }
                            }
                        }
                    }
                }
            }
            Pointer::Down { id, x, y } => {
                self.mode = Some(InputMode::Pointer);
                if let Some(i) = layout.hit(x, y) {
                    self.pressed = Some((layout.nodes[i].id, id));
                    if layout.nodes[i].el.takes_focus() {
                        self.set_focus(layout, i, now);
                    }
                    if let Some(sh) = shelf(layout, i) {
                        let st = self.turning(layout.nodes[i].id, &sh, now);
                        let pos0 = st.pos.value;
                        st.drag = Some(Drag { x0: x, pos0, moved: false, last_x: x, last_t: now, v: 0.0 });
                    }
                    self.drag(layout, i, x, theme, msgs);
                }
            }
            Pointer::Up { id, x, y } => {
                let Some((pid, pointer)) = self.pressed else { return };
                if pointer != id {
                    return;
                }
                self.pressed = None;
                if let Some(i) = layout.index_of(pid).filter(|&i| shelf(layout, i).is_some()) {
                    self.release_carousel(layout, i, x, y, now, msgs);
                    return;
                }
                let Some(i) = layout.hit(x, y).filter(|&i| layout.nodes[i].id == pid) else { return };
                let n = &layout.nodes[i];
                if let (Some(f), Widget::Tab { index, .. }) = (&n.el.on.select, &n.el.widget) {
                    msgs.push(f(*index));
                    self.sounds.push(Sfx::Move);
                } else if slider_value(&n.el.widget).is_some() && n.el.on.change.is_some() {
                    self.sounds.push(Sfx::Move);
                } else if let (Some(f), None) = (&n.el.on.adjust, &n.el.on.press) {
                    // A click on a choice steps it: back on its left half, on elsewhere.
                    msgs.push(f(if x < n.rect.x + n.rect.w * 0.5 { -1 } else { 1 }));
                    self.sounds.push(Sfx::Move);
                } else if let Some(m) = &n.el.on.tap {
                    msgs.push(m.clone());
                    self.sounds.push(if matches!(n.el.widget, Widget::Scrim) { Sfx::Back } else { Sfx::Confirm });
                } else if let Some((m, _)) = &n.el.on.press {
                    msgs.push(m.clone());
                    self.sounds.push(press_sound(&n.el.widget));
                }
            }
            Pointer::Wheel { x, y, dx, dy } => {
                if let Some(i) = layout.scroller_at(x, y) {
                    let info = layout.scrolls.get(&layout.nodes[i].id);
                    let d = match info.map(|s| s.axis) {
                        Some(crate::element::Axis::Row) if dx != 0.0 => dx,
                        Some(crate::element::Axis::Row) => dy,
                        _ => dy,
                    };
                    let s = self.scroll.entry(layout.nodes[i].id).or_default();
                    s.target = (s.target + d).clamp(0.0, s.max);
                }
            }
        }
    }

    /// A dragged carousel follows the pointer, a card per card width.
    fn drag_carousel<M>(&mut self, layout: &Layout<M>, i: usize, x: f32, now: f64) {
        let Some(sh) = shelf(layout, i) else { return };
        let unit = 0.98 * sh.card.0 * sh.s;
        let st = self.turning(layout.nodes[i].id, &sh, now);
        let Some(g) = st.drag.as_mut() else { return };
        if (x - g.x0).abs() > 6.0 {
            g.moved = true;
        }
        let dt = (now - g.last_t) as f32;
        if dt > 0.0 {
            g.v = (x - g.last_x) / dt;
        }
        g.last_x = x;
        g.last_t = now;
        if g.moved {
            st.pos.value = g.pos0 - (x - g.x0) / unit;
            st.pos.velocity = 0.0;
        }
    }

    /// A pressed or dragged slider follows the pointer.
    fn drag<M: Clone>(&mut self, layout: &Layout<M>, i: usize, x: f32, theme: &Theme, msgs: &mut Vec<M>) {
        let n = &layout.nodes[i];
        let (Some((f, _)), Some((x0, x1)), Some(v)) =
            (&n.el.on.change, slider_track(&n.el.widget, n.rect, theme), slider_value(&n.el.widget))
        else {
            return;
        };
        let next = ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
        if (next - v).abs() > 1e-4 {
            msgs.push(f(next));
        }
    }

    /// Scrolls the nearest container of node `i` that can still move toward `dir`.
    /// Scrolls the nearest container of the focus that can still move toward
    /// `dir`; with no focus or none of its own, the topmost scroller of the
    /// active layer (a dialog's long text, a page of text). True when one moved.
    fn scroll_on<M>(&mut self, layout: &Layout<M>, focus: Option<usize>, dir: Dir) -> bool {
        let mut at = focus.and_then(|i| layout.nodes[i].scroller);
        while let Some(s) = at {
            if self.scroll_by(layout, s, dir) {
                return true;
            }
            at = layout.nodes[s].scroller;
        }
        let range = layout.active_range();
        range
            .clone()
            .rev()
            .any(|s| layout.nodes[s].el.scroll && !layout.in_carousel(s) && self.scroll_by(layout, s, dir))
    }

    /// Scrolls container `s` a step toward `dir` when it can; true when it moved.
    fn scroll_by<M>(&mut self, layout: &Layout<M>, s: usize, dir: Dir) -> bool {
        let node = &layout.nodes[s];
        let Some(info) = layout.scrolls.get(&node.id) else { return false };
        let along = matches!(
            (info.axis, dir.horizontal()),
            (crate::element::Axis::Column, false) | (crate::element::Axis::Row, true)
        );
        let state = self.scroll.entry(node.id).or_default();
        let next = (state.target + dir.sign() * info.viewport * 0.4).clamp(0.0, info.max_offset());
        if along && (next - state.target).abs() > 0.5 {
            state.target = next;
            return true;
        }
        false
    }

    /// Scrolls the focus's containers so it is in view, with room for a neighbor.
    fn reveal_focus<M>(&mut self, layout: &Layout<M>, focus: Option<usize>) {
        let Some(i) = focus else { return };
        let r = layout.nodes[i].rect;
        // How far the inner containers' planned scrolling moves the focus.
        let mut moved = (0.0, 0.0);
        let mut at = layout.nodes[i].scroller;
        while let Some(s) = at {
            let node = &layout.nodes[s];
            let Some(info) = layout.scrolls.get(&node.id).copied() else { break };
            let vp = node.rect.inset(node.el.padding);
            let state = self.scroll.entry(node.id).or_default();
            let r = r.offset(moved.0, moved.1);
            let (start, end, lo, hi) = match info.axis {
                crate::element::Axis::Column => (r.y, r.bottom(), vp.y, vp.bottom()),
                crate::element::Axis::Row => (r.x, r.right(), vp.x, vp.right()),
            };
            let before = state.offset;
            let room = ((end - start) * 0.6).min((hi - lo) / 4.0).max(0.0);
            // Positions are on screen at the current offset; the target is where it will be.
            let shift = state.target - state.offset;
            let (start, end) = (start - shift, end - shift);
            if start < lo + room {
                state.target -= lo + room - start;
            } else if end > hi - room {
                state.target += end - (hi - room);
            }
            state.target = state.target.clamp(0.0, info.max_offset());
            // Scrolling this container by d moves the focus by -d for the containers outside it.
            let d = state.target - before;
            match info.axis {
                crate::element::Axis::Column => moved.1 -= d,
                crate::element::Axis::Row => moved.0 -= d,
            }
            at = node.scroller;
        }
    }

    /// Advances scrolling and animated values; true while anything moves.
    pub fn step<M>(&mut self, layout: &Layout<M>, theme: &Theme, now: f64, dt: f32) -> bool {
        let mut moving = false;
        let follow = theme.motion.follow;
        for (id, info) in &layout.scrolls {
            let s = self.scroll.entry(*id).or_default();
            s.max = info.max_offset();
            s.target = s.target.clamp(0.0, s.max);
            let before = s.offset;
            s.offset = approach(s.offset, s.target, follow, dt, 0.3).clamp(0.0, s.max.max(0.0));
            s.velocity = if dt > 0.0 { (s.offset - before) / dt } else { 0.0 };
            moving |= s.offset != s.target;
        }
        let mut alive = std::collections::HashSet::new();
        // Carousel cards not drawn now: their spinners and cursors do not count.
        let mut undrawn: Vec<std::ops::Range<usize>> = Vec::new();
        for i in 0..layout.nodes.len() {
            let Some(sh) = shelf(layout, i) else { continue };
            let pos = self.carousels.get(&layout.nodes[i].id).map_or(sh.selected as f32, |t| t.pos.value);
            let shown = visible_cards(pos, sh.n, sh.wraps);
            for (k, c) in children(layout, i).into_iter().enumerate() {
                if !shown.iter().any(|v| v.0 == k) {
                    undrawn.push(c..layout.nodes[c].end);
                }
            }
        }
        for (i, n) in layout.nodes.iter().enumerate() {
            if let Some(target) = anim_target(&n.el.widget) {
                let v = self.anim.entry(n.id).or_insert(target);
                *v = approach(*v, target, 18.0, dt, 0.01);
                moving |= *v != target;
            }
            if n.el.appear || n.el.layer == Layer::Toast {
                alive.insert(n.id);
                let since = now - *self.seen.entry(n.id).or_insert(now);
                let duration =
                    if n.el.layer == Layer::Toast { TOAST_SECONDS + TOAST_FADE } else { theme.motion.medium as f64 };
                moving |= since < duration;
            }
            // Only visible spinners and cursors keep the screen redrawing.
            moving |=
                live(&n.el.widget) && !n.rect.intersect(&n.clip).is_empty() && !undrawn.iter().any(|r| r.contains(&i));
        }
        self.seen.retain(|id, _| alive.contains(id));
        let mut shelves = std::collections::HashSet::new();
        for (i, n) in layout.nodes.iter().enumerate() {
            let Some(sh) = shelf(layout, i) else { continue };
            shelves.insert(n.id);
            let st = self.carousels.entry(n.id).or_insert_with(|| Turning::new(&sh, now));
            st.follow(&sh);
            if !sh.wraps && st.drag.is_none() {
                st.pos.target = sh.selected as f32;
            }
            if st.drag.is_none() {
                st.pos.step(theme.motion.turn, dt);
            }
            st.swing.step(theme.motion.swing, dt);
            let rest = st.drag.is_none() & st.pos.settle() & st.swing.settle();
            moving |= !rest || ((now - st.born) as f32) < theme.motion.entrance;
        }
        self.carousels.retain(|id, _| shelves.contains(id));
        moving || now - self.focus_at < POP_SECONDS
    }

    /// The hints for the focused element and its scopes, left to right.
    pub fn hints<M>(&self, layout: &Layout<M>, strings: &Strings) -> Vec<Hint> {
        let focused = self.focus.and_then(|id| layout.index_of(id));
        let browse = focused.is_some_and(|i| shelf(layout, i).is_some());
        let focus = focused.map(|i| self.acting(layout, i));
        let mut out = Vec::new();
        let range = layout.active_range();
        let start = focus.unwrap_or(range.start);
        if start >= layout.nodes.len() {
            return out;
        }
        let find = |get: &dyn Fn(&Element<M>) -> Option<Option<String>>| {
            layout.scope(start).find_map(|i| get(layout.nodes[i].el))
        };
        let hint = |glyph, label: String| Hint { glyph, label };
        if let Some(l) = find(&|e| e.on.page.as_ref().map(|p| p.1.clone())) {
            out.push(hint(Glyph::Page, l.unwrap_or_else(|| strings.switch_tab.into())));
        }
        if let Some(l) = find(&|e| e.on.select_btn.as_ref().map(|m| Some(m.1.clone()))) {
            out.push(hint(Glyph::Select, l.unwrap_or_default()));
        }
        if let Some(l) = find(&|e| e.on.menu.as_ref().map(|m| Some(m.1.clone()))) {
            out.push(hint(Glyph::Menu, l.unwrap_or_default()));
        }
        if let Some(l) = find(&|e| e.on.tertiary.as_ref().map(|m| Some(m.1.clone()))) {
            out.push(hint(Glyph::Tertiary, l.unwrap_or_default()));
        }
        if let Some(l) = find(&|e| e.on.secondary.as_ref().map(|m| Some(m.1.clone()))) {
            out.push(hint(Glyph::Secondary, l.unwrap_or_default()));
        }
        if let Some(el) = focus.map(|i| layout.nodes[i].el) {
            if el.on.change.is_some() || el.on.adjust.is_some() {
                out.push(hint(Glyph::Adjust, strings.change.into()));
            }
        }
        if browse {
            out.push(hint(Glyph::Adjust, strings.browse.into()));
        }
        if let Some(l) = find(&|e| e.on.back.as_ref().map(|b| b.1.clone())) {
            out.push(hint(Glyph::Back, l.unwrap_or_else(|| strings.back.into())));
        }
        if let Some((_, l)) = focus.and_then(|i| layout.nodes[i].el.on.press.as_ref()) {
            out.push(hint(Glyph::Activate, l.clone().unwrap_or_else(|| strings.select.into())));
        }
        out
    }

    fn states<M>(&self, layout: &Layout<M>, i: usize, disabled: bool, now: f64) -> States {
        let n = &layout.nodes[i];
        let selected = self.focus == Some(n.id);
        let pop = if selected { 1.0 - theme_ease(((now - self.focus_at) / POP_SECONDS) as f32) } else { 0.0 };
        States {
            hovered: self.hovered == Some(n.id) && self.mode() == InputMode::Pointer,
            focused: selected && self.mode() == InputMode::Pad,
            selected,
            pressed: self.pressed.is_some_and(|(id, _)| id == n.id),
            disabled,
            pop,
        }
    }

    /// The fade (0–1) and slide of an appearing element or toast, or None when it is gone.
    fn appearance<M>(&self, layout: &Layout<M>, i: usize, theme: &Theme, now: f64) -> Option<(f32, f32)> {
        let n = &layout.nodes[i];
        let since = now - self.seen.get(&n.id).copied().unwrap_or(now);
        let t = theme.motion.easing.apply((since / theme.motion.medium as f64) as f32);
        if n.el.layer == Layer::Toast {
            if since > TOAST_SECONDS + TOAST_FADE {
                return None;
            }
            let out = (1.0 - ((since - TOAST_SECONDS) / TOAST_FADE) as f32).clamp(0.0, 1.0);
            return Some((t.min(out), (1.0 - t) * 20.0));
        }
        Some((t, (1.0 - t) * 18.0))
    }

    /// Prepares off-screen carousel card textures before `BeginDrawing()`.
    ///
    /// On tile-based mobile GPUs (Mali / Panfrost), switching into an off-screen
    /// render target inside `BeginDrawing()` splits the main framebuffer render
    /// pass into multiple tile store/reload passes. Calling this before
    /// `BeginDrawing()` keeps every off-screen render cleanly ahead of the main
    /// pass, and skips repainting cards whose content signature has not changed.
    pub fn prepare_targets<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        status: &Status,
        hints: &[Hint],
        swap_ab: bool,
        now: f64,
    ) {
        let mut disabled_until: Option<usize> = None;
        let mut i = 0;
        while i < layout.nodes.len() {
            if disabled_until.is_some_and(|end| end <= i) {
                disabled_until = None;
            }
            let n = &layout.nodes[i];
            if n.clip.is_empty() {
                i = n.end;
                continue;
            }
            if n.el.disabled && disabled_until.is_none() {
                disabled_until = Some(n.end);
            }
            if matches!(n.el.widget, Widget::Carousel { .. }) {
                let disabled = disabled_until.is_some();
                self.prepare_carousel_targets(p, layout, i, disabled, now, status, hints, swap_ab);
                i = n.end;
                continue;
            }
            i += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_carousel_targets<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        i: usize,
        carousel_disabled: bool,
        now: f64,
        status: &Status,
        hints: &[Hint],
        swap_ab: bool,
    ) {
        let Some(sh) = shelf(layout, i) else { return };
        let node = &layout.nodes[i];
        p.keep_target_owner(node.id);
        let cards = children(layout, i);
        let st = self.carousels.get(&node.id).copied().unwrap_or_else(|| Turning::new(&sh, now));
        let (cw, ch) = sh.card;
        let px = p.scale * p.dpi * sh.s;
        let (tw, th) = (((cw + 2.0 * CARD_PAD) * px).round() as u32, ((ch + 2.0 * CARD_PAD) * px).round() as u32);
        let shown = visible_cards(st.pos.value, sh.n, sh.wraps);
        for &(k, _) in &shown {
            let Some(&root) = cards.get(k) else { continue };
            self.paint_carousel_card(p, layout, node.id, root, tw, th, px, carousel_disabled, status, hints, swap_ab);
            p.mark_target_prepared((node.id, layout.nodes[root].id));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_carousel_card<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        carousel_id: Id,
        root: usize,
        tw: u32,
        th: u32,
        px: f32,
        carousel_disabled: bool,
        status: &Status,
        hints: &[Hint],
        swap_ab: bool,
    ) -> raylib_sys::Texture2D {
        let r = layout.nodes[root].rect;
        let origin = (CARD_PAD - r.x, CARD_PAD - r.y);
        let card_id = layout.nodes[root].id;
        let sig = self.card_signature(p, layout, root, tw, th, px, carousel_disabled);
        p.paint_target_cached((carousel_id, card_id), tw, th, sig, origin, px, |p| {
            let mut active_clip: Option<Rect> = None;
            for c in root..layout.nodes[root].end {
                let n = &layout.nodes[c];
                let clip = card_clip(layout, root, c);
                if clip.is_some_and(|cl| cl.intersect(&n.rect).is_empty()) {
                    continue;
                }
                if matches!(n.el.widget, Widget::None) {
                    continue;
                }
                // `paint_target_cached` sets `p.origin = origin`, and `push_clip`
                // translates by `p.origin`, so pass the layout-space clip directly.
                if active_clip != clip {
                    if active_clip.is_some() {
                        p.pop_clip();
                    }
                    if let Some(cl) = clip {
                        p.push_clip(cl);
                    }
                    active_clip = clip;
                }
                // Disabled cards and their parts are drawn disabled.
                let disabled = carousel_disabled
                    || layout.ancestry(c).take_while(|&k| k >= root).any(|k| layout.nodes[k].el.disabled);
                let card_states = States { disabled, ..States::default() };
                let anim = self.anim.get(&n.id).copied().unwrap_or(0.0);
                let cx = DrawCx { states: card_states, anim, status, hints, swap_ab };
                draw(p, &n.el.widget, n.rect, &cx);
            }
            if active_clip.is_some() {
                p.pop_clip();
            }
        })
    }

    /// Computes a content signature for a static carousel card so unchanged
    /// cards reuse their cached off-screen texture during turning animations.
    /// Returns `None` if the card contains live/dynamic widgets.
    #[allow(clippy::too_many_arguments)]
    fn card_signature<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        root: usize,
        tw: u32,
        th: u32,
        px: f32,
        carousel_disabled: bool,
    ) -> Option<u64> {
        use crate::images::{Fit, Key, ALL_CORNERS, TOP_CORNERS};
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        (tw, th, px.to_bits(), p.fonts.generation(), carousel_disabled).hash(&mut h);
        hash_theme(&p.theme, &mut h);
        let root_r = layout.nodes[root].rect;
        for c in root..layout.nodes[root].end {
            let n = &layout.nodes[c];
            if live(&n.el.widget) {
                return None;
            }
            let clip = card_clip(layout, root, c);
            if clip.is_some_and(|cl| cl.intersect(&n.rect).is_empty()) {
                continue;
            }
            let disabled =
                carousel_disabled || layout.ancestry(c).take_while(|&k| k >= root).any(|k| layout.nodes[k].el.disabled);
            (
                n.id,
                disabled,
                (n.rect.x - root_r.x).to_bits(),
                (n.rect.y - root_r.y).to_bits(),
                n.rect.w.to_bits(),
                n.rect.h.to_bits(),
                self.anim.get(&n.id).copied().unwrap_or(0.0).to_bits(),
            )
                .hash(&mut h);
            if let Some(cl) = clip {
                (1u8, (cl.x - root_r.x).to_bits(), (cl.y - root_r.y).to_bits(), cl.w.to_bits(), cl.h.to_bits())
                    .hash(&mut h);
            } else {
                0u8.hash(&mut h);
            }
            match &n.el.widget {
                Widget::None => 0u8.hash(&mut h),
                Widget::Background => 1u8.hash(&mut h),
                Widget::Surface { color, role, radius, elevation, border } => {
                    (2u8, color.map(color_bits), *role as u8, radius.to_bits(), *elevation, *border).hash(&mut h);
                }
                Widget::Scrim => 3u8.hash(&mut h),
                Widget::Text { text, style, size, role, color, wrap, align } => {
                    (
                        4u8,
                        text,
                        *style as u8,
                        size.map(|s| (s.size.to_bits(), s.line.to_bits(), s.weight)),
                        *role as u8,
                        color.map(color_bits),
                        *wrap,
                        *align as u8,
                    )
                        .hash(&mut h);
                }
                Widget::Icon { icon, size, role, color, badge } => {
                    (5u8, icon, size.to_bits(), *role as u8, color.map(color_bits)).hash(&mut h);
                    hash_badge(badge.as_ref(), &mut h);
                }
                Widget::Button { label, icon, style, badge } => {
                    (6u8, label, icon, *style as u8).hash(&mut h);
                    hash_badge(badge.as_ref(), &mut h);
                }
                Widget::ListRow { label, detail, icon, trailing, accent, badge } => {
                    (7u8, label, detail, icon, accent.map(|r| r as u8)).hash(&mut h);
                    hash_trailing(trailing, &mut h);
                    hash_badge(badge.as_ref(), &mut h);
                }
                Widget::Chip { label, selected, icon } => (8u8, label, selected, icon).hash(&mut h),
                Widget::SegmentBar => 9u8.hash(&mut h),
                Widget::Segment { labels, index, selected } => {
                    (10u8, labels.as_slice(), index, selected).hash(&mut h);
                }
                Widget::Section(s) => (11u8, s).hash(&mut h),
                Widget::Switch(on) => (12u8, on).hash(&mut h),
                Widget::Slider { value } => (13u8, value.to_bits()).hash(&mut h),
                Widget::Progress { value, role } => (14u8, value.to_bits(), *role as u8).hash(&mut h),
                Widget::Tile { title, subtitle, color, icon, badge, image } => {
                    (15u8, title, subtitle, color_bits(*color), icon).hash(&mut h);
                    hash_badge(badge.as_ref(), &mut h);
                    let tex_id = image.as_ref().and_then(|src| {
                        let text_h = crate::widgets::tile_text_height(&p.theme, subtitle.is_some());
                        let key = Key::new(
                            src,
                            n.rect.w,
                            (n.rect.h - text_h).max(1.0),
                            px,
                            p.theme.shape.large,
                            TOP_CORNERS,
                            Fit::Cover,
                        );
                        p.images.get(&key).map(|t| t.id)
                    });
                    (image.as_ref(), tex_id).hash(&mut h);
                }
                Widget::Image { src, fit, aspect, radius } => {
                    let rad = radius.unwrap_or(p.theme.shape.medium);
                    let key = Key::new(src, n.rect.w, n.rect.h, px, rad, ALL_CORNERS, *fit);
                    let tex_id = p.images.get(&key).map(|t| t.id);
                    (16u8, src, fit, aspect.to_bits(), radius.map(f32::to_bits), tex_id).hash(&mut h);
                }
                Widget::TabBar => 17u8.hash(&mut h),
                Widget::Tab { label, index, selected } => (18u8, label, index, selected).hash(&mut h),
                Widget::Swatch { color, label, detail } => (19u8, color_bits(*color), label, detail).hash(&mut h),
                Widget::Divider => 20u8.hash(&mut h),
                Widget::Key { face, accent, active } => {
                    21u8.hash(&mut h);
                    match face {
                        crate::element::KeyFace::Text(t) => (0u8, t).hash(&mut h),
                        crate::element::KeyFace::Icon(ic) => (1u8, ic).hash(&mut h),
                    }
                    (accent, active).hash(&mut h);
                }
                Widget::Field { text, placeholder, masked, cursor } => {
                    (22u8, text, placeholder, masked, cursor).hash(&mut h);
                }
                Widget::Toast(t) => (23u8, t).hash(&mut h),
                Widget::Spinner | Widget::Carousel { .. } | Widget::StatusBar | Widget::HintBar | Widget::Custom(_) => {
                    return None;
                }
            }
        }
        Some(h.finish())
    }

    /// Finds the strictly opaque inner rectangle of each settled `Layer::Modal`
    /// surface as `(modal_idx, surface_idx, rect)`, so hidden `Layer::Normal`
    /// widgets and the covered part of any earlier `Widget::Scrim` can be skipped
    /// with zero visual difference.
    fn modal_occluders<M>(
        &self,
        layout: &Layout<M>,
        screen: Rect,
        theme: &Theme,
        now: f64,
    ) -> Vec<(usize, usize, Rect)> {
        let mut out = Vec::new();
        for (modal_idx, modal) in layout.nodes.iter().enumerate() {
            if modal.el.layer != Layer::Modal {
                continue;
            }
            let mut best: Option<(usize, Rect)> = None;
            let mut s_idx = modal_idx;
            while s_idx < modal.end {
                let n = &layout.nodes[s_idx];
                if (s_idx > modal_idx && n.el.layer == Layer::Modal) || matches!(n.el.widget, Widget::Carousel { .. }) {
                    s_idx = n.end;
                    continue;
                }
                if n.clip == screen {
                    if let Widget::Surface { color, role, radius, .. } = &n.el.widget {
                        let col = color.unwrap_or(theme.colors.role(*role));
                        let settled = col.a == 255
                            && layout.ancestry(s_idx).all(|a| {
                                let anc = &layout.nodes[a];
                                if anc.el.appear || anc.el.layer == Layer::Toast {
                                    self.appearance(layout, a, theme, now)
                                        .is_some_and(|(fade, slide)| fade >= 0.999 && slide.abs() <= 0.01)
                                } else {
                                    true
                                }
                            });
                        if settled {
                            let r = n.rect;
                            let inset = radius.min(r.w * 0.5).min(r.h * 0.5).max(1.0);
                            let inner =
                                Rect::new(r.x + 1.0, r.y + inset, (r.w - 2.0).max(0.0), (r.h - 2.0 * inset).max(0.0))
                                    .intersect(&screen);
                            if inner.w > 16.0 && inner.h > 16.0 {
                                let area = inner.w * inner.h;
                                if best.is_none_or(|(_, b)| area > b.w * b.h) {
                                    best = Some((s_idx, inner));
                                }
                            }
                        }
                    }
                }
                s_idx += 1;
            }
            if let Some((surface_idx, r)) = best {
                out.push((modal_idx, surface_idx, r));
            }
        }
        out
    }

    /// Draws the tree: each node over its parent, the focused node over its
    /// siblings, every layer over the ones before it.
    pub fn draw<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        status: &Status,
        hints: &[Hint],
        swap_ab: bool,
        now: f64,
    ) {
        p.begin_pass();
        let screen = layout.nodes.first().map_or(Rect::ZERO, |n| n.rect);
        let base_origin = p.origin;
        let screen_clip = screen.offset(base_origin.0, base_origin.1);
        let theme = p.theme;
        let occluders = self.modal_occluders(layout, screen, &theme, now);
        // (subtree end, opacity and origin to restore)
        let mut restore: Vec<(usize, f32, (f32, f32))> = Vec::new();
        // (subtree end, target-space clip captured at each scrolling ancestor's origin)
        let mut clip_stack: Vec<(usize, Rect)> = Vec::new();
        let mut disabled_until: Option<usize> = None;
        let mut deferred: Option<(usize, States, Option<Rect>)> = None;
        // Deferred keyboard key faces so all key backgrounds batch in ShapeAtlas
        // before drawing icon faces and grouped text faces (90 draws -> 3).
        type KeyFaceItem = (usize, States, f32, (f32, f32), Option<Rect>);
        let mut key_faces: Vec<KeyFaceItem> = Vec::new();
        let focus = self.focus.and_then(|id| layout.index_of(id));
        let mut i = 0;
        // Keep the active scissor across consecutive siblings with the same
        // target-space clip rect so scrolling containers do not flush the
        // render batch on every child.
        let mut active_clip: Option<Rect> = None;
        let set_clip = |p: &mut Painter, active: &mut Option<Rect>, target: Option<Rect>| {
            if *active == target {
                return;
            }
            if active.is_some() {
                p.pop_clip();
            }
            if let Some(r) = target {
                // `target` was already translated by each clipping ancestor's origin.
                let saved = p.origin;
                p.origin = (0.0, 0.0);
                p.push_clip(r);
                p.origin = saved;
            }
            *active = target;
        };
        let flush_key_faces = |p: &mut Painter, active: &mut Option<Rect>, faces: &mut Vec<KeyFaceItem>| {
            if faces.is_empty() {
                return;
            }
            let (saved_o, saved_org) = (p.opacity, p.origin);
            // Pass 1: icon keys (keeps ShapeAtlas bound right after key backgrounds).
            // Pass 2: single-char keys (Font 28 Regular).
            // Pass 3: word keys (Font 22 Bold).
            for pass in 0..3u8 {
                for &(k, states, opacity, origin, want_clip) in faces.iter() {
                    let n = &layout.nodes[k];
                    let Widget::Key { face, accent, active: key_active } = &n.el.widget else { continue };
                    let bucket = match face {
                        crate::element::KeyFace::Icon(_) => 0,
                        crate::element::KeyFace::Text(t) if t.chars().count() == 1 => 1,
                        crate::element::KeyFace::Text(_) => 2,
                    };
                    if bucket != pass {
                        continue;
                    }
                    set_clip(p, active, want_clip);
                    p.opacity = opacity;
                    p.origin = origin;
                    crate::widgets::key_face(p, n.rect, face, *accent, *key_active, &states);
                }
            }
            p.opacity = saved_o;
            p.origin = saved_org;
            faces.clear();
        };
        // A focused leaf is drawn after its siblings so its ring is on top; a
        // focused container is drawn in place, under its children, and only
        // its ring waits (`ring_only`).
        let draw_node = |p: &mut Painter,
                         active: &mut Option<Rect>,
                         faces: &mut Vec<KeyFaceItem>,
                         k: usize,
                         states: States,
                         want_clip: Option<Rect>,
                         ring_only: bool| {
            let n = &layout.nodes[k];
            let container = n.end > k + 1;
            let plain =
                container || matches!(n.el.widget, Widget::None | Widget::Surface { .. } | Widget::Swatch { .. });
            let draws_ring = states.focused && plain && (ring_only || !container);
            let draws_widget = !ring_only && !matches!(n.el.widget, Widget::None);
            if !draws_widget && !draws_ring {
                return;
            }
            set_clip(p, active, want_clip);
            if draws_widget {
                if let Widget::Key { face, accent, active: key_active } = &n.el.widget {
                    crate::widgets::key_bg(p, n.rect, face, *accent, *key_active, &states);
                    faces.push((k, states, p.opacity, p.origin, want_clip));
                    return;
                }
                if matches!(n.el.widget, Widget::Scrim) {
                    if let Some(oq) = scrim_cutout(&occluders, k, n.rect) {
                        let c = p.colors().scrim;
                        let r = n.rect;
                        // Four strips around an opaque modal surface painted after this scrim.
                        p.rect(r.x, r.y, r.w, (oq.y - r.y).max(0.0), 0.0, c);
                        p.rect(r.x, oq.bottom(), r.w, (r.bottom() - oq.bottom()).max(0.0), 0.0, c);
                        p.rect(r.x, oq.y, (oq.x - r.x).max(0.0), oq.h, 0.0, c);
                        p.rect(oq.right(), oq.y, (r.right() - oq.right()).max(0.0), oq.h, 0.0, c);
                        return;
                    }
                }
                let states = if container { States { focused: false, ..states } } else { states };
                let cx = DrawCx { states, anim: self.anim.get(&n.id).copied().unwrap_or(0.0), status, hints, swap_ab };
                draw(p, &n.el.widget, n.rect, &cx);
            }
            if draws_ring {
                p.focus_ring(n.rect.x, n.rect.y, n.rect.w, n.rect.h, p.theme.shape.medium, states.pop);
            }
        };
        while i < layout.nodes.len() {
            while restore.last().is_some_and(|(end, _, _)| *end <= i) {
                let (_, o, origin) = restore.pop().unwrap();
                p.opacity = o;
                p.origin = origin;
            }
            while clip_stack.last().is_some_and(|(end, _)| *end <= i) {
                clip_stack.pop();
            }
            if disabled_until.is_some_and(|end| end <= i) {
                disabled_until = None;
            }
            let n = &layout.nodes[i];
            if n.el.layer != Layer::Normal {
                if let Some((k, s, c)) = deferred.take() {
                    draw_node(p, &mut active_clip, &mut key_faces, k, s, c, layout.nodes[k].end > k + 1);
                }
                flush_key_faces(p, &mut active_clip, &mut key_faces);
            }
            if n.clip.is_empty() || n.rect.intersect(&n.clip.grow(24.0)).is_empty() && n.end == i + 1 {
                i = if n.clip.is_empty() { n.end } else { i + 1 };
                continue;
            }
            // Skip Normal-layer elements completely hidden behind a settled opaque modal sheet.
            if !occluders.is_empty() && n.el.layer == Layer::Normal {
                if n.end == i + 1 {
                    if let Some(pad) = widget_paint_margin(&n.el.widget, &theme) {
                        let bounds = n.rect.grow(pad).intersect(&n.clip);
                        if !bounds.is_empty()
                            && occluders.iter().any(|&(modal_idx, _, oq)| i < modal_idx && rect_contains(&oq, &bounds))
                        {
                            i += 1;
                            continue;
                        }
                    }
                } else if n.clip != screen
                    && occluders.iter().any(|&(modal_idx, _, oq)| n.end <= modal_idx && rect_contains(&oq, &n.clip))
                {
                    i = n.end;
                    continue;
                }
            }
            if n.el.appear || n.el.layer == Layer::Toast {
                match self.appearance(layout, i, &theme, now) {
                    None => {
                        i = n.end;
                        continue;
                    }
                    Some((fade, slide)) => {
                        restore.push((n.end, p.opacity, p.origin));
                        p.opacity *= fade;
                        p.origin.1 += slide;
                    }
                }
            }
            if n.el.disabled && disabled_until.is_none() {
                disabled_until = Some(n.end);
            }
            let states = self.states(layout, i, disabled_until.is_some(), now);
            let want_clip = clip_stack.last().map(|&(_, r)| r);
            if matches!(n.el.widget, Widget::Carousel { .. }) {
                set_clip(p, &mut active_clip, want_clip);
                self.draw_carousel(p, layout, i, states, now, status, hints, swap_ab);
                i = n.end;
                continue;
            }
            if Some(i) == focus && states.focused {
                if n.end > i + 1 {
                    draw_node(p, &mut active_clip, &mut key_faces, i, states, want_clip, false);
                }
                deferred = Some((i, states, want_clip));
            } else {
                draw_node(p, &mut active_clip, &mut key_faces, i, states, want_clip, false);
            }
            if n.el.scroll {
                if let Some(child_clip) = next_scroll_clip(want_clip, n.rect, p.origin, screen_clip) {
                    clip_stack.push((n.end, child_clip));
                }
            }
            i += 1;
        }
        if let Some((k, s, c)) = deferred.take() {
            draw_node(p, &mut active_clip, &mut key_faces, k, s, c, layout.nodes[k].end > k + 1);
        }
        flush_key_faces(p, &mut active_clip, &mut key_faces);
        set_clip(p, &mut active_clip, None);
        p.end_pass();
        p.opacity = 1.0;
        p.origin = (0.0, 0.0);
    }

    /// Draws carousel `i`: uses the off-screen card pictures prepared before
    /// `BeginDrawing()` (lazily painting any missing card if `prepare_targets`
    /// was not called), then draws the front card's shadow, the turned pictures
    /// in a single premultiplied-alpha batch, and the focus ring.
    #[allow(clippy::too_many_arguments)]
    fn draw_carousel<M>(
        &self,
        p: &mut Painter,
        layout: &Layout<M>,
        i: usize,
        states: States,
        now: f64,
        status: &Status,
        hints: &[Hint],
        swap_ab: bool,
    ) {
        let Some(sh) = shelf(layout, i) else { return };
        let node = &layout.nodes[i];
        p.keep_target_owner(node.id);
        let cards = children(layout, i);
        let st = self.carousels.get(&node.id).copied().unwrap_or_else(|| Turning::new(&sh, now));
        let age = (now - st.born) as f32;
        let appear = ease_out_back(age / p.theme.motion.entrance.max(0.01));
        let fade = ease_out_cubic(age / 0.25);
        let (cw, ch) = sh.card;
        let s = sh.s;
        let px = p.scale * p.dpi * s;
        let (tw, th) = (((cw + 2.0 * CARD_PAD) * px).round() as u32, ((ch + 2.0 * CARD_PAD) * px).round() as u32);
        let shown = visible_cards(st.pos.value, sh.n, sh.wraps);
        let mut faces = Vec::with_capacity(shown.len());
        for &(k, d) in &shown {
            let Some(&root) = cards.get(k) else { continue };
            let card_id = layout.nodes[root].id;
            let tex = p.take_prepared_target((node.id, card_id)).unwrap_or_else(|| {
                self.paint_carousel_card(p, layout, node.id, root, tw, th, px, states.disabled, status, hints, swap_ab)
            });
            faces.push((tex, d));
        }
        let (mid_x, mid_y) = (node.rect.cx(), node.rect.cy());
        let radius = p.theme.shape.large * s;
        let shadow = p.theme.elevation.level(2);
        let grow = 0.86 + (1.0 - 0.86) * appear;
        let box_of = |d: f32| {
            let pl = sh.places.place(d);
            let k = pl[1] * grow * s;
            (mid_x + pl[0] * cw * s, cw * k, ch * k)
        };
        for &(_, d) in &shown {
            let near = (1.0 - d.abs()).max(0.0);
            if near > 0.0 {
                let (cx, w, h) = box_of(d);
                p.shadow(cx - w / 2.0, mid_y - h / 2.0, w, h, radius, shadow.spread, shadow.strength * near * fade);
            }
        }
        p.turned_batch(|p| {
            for &(tex, d) in &faces {
                let pl = sh.places.place(d);
                let near = (1.0 - d.abs()).max(0.0);
                let k = pl[1] * grow * s;
                let (cx, w, h) = (mid_x + pl[0] * cw * s, (cw + 2.0 * CARD_PAD) * k, (ch + 2.0 * CARD_PAD) * k);
                p.turned_quads(tex, cx, mid_y, w, h, pl[2] + st.swing.value * near, pl[3] * fade, 3.8 * cw * s);
            }
        });
        if states.focused {
            if let Some(&(_, d)) = shown.iter().min_by(|a, b| a.1.abs().total_cmp(&b.1.abs())) {
                let ring = (1.0 - 2.5 * d.abs()).clamp(0.0, 1.0);
                if ring > 0.0 {
                    let (cx, w, h) = box_of(d);
                    let before = p.opacity;
                    p.opacity *= ring;
                    p.focus_ring(cx - w / 2.0, mid_y - h / 2.0, w, h, radius, states.pop);
                    p.opacity = before;
                }
            }
        }
    }
}

fn same_geometry(a: &(Rect, Vec<(f32, f32)>), b: &(Rect, Vec<(f32, f32)>)) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() <= 0.5;
    let (ra, rb) = (a.0, b.0);
    near(ra.x, rb.x)
        && near(ra.y, rb.y)
        && near(ra.w, rb.w)
        && near(ra.h, rb.h)
        && a.1.len() == b.1.len()
        && a.1.iter().zip(&b.1).all(|(p, q)| near(p.0, q.0) && near(p.1, q.1))
}

fn rect_contains(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x && inner.y >= outer.y && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
}

fn scrim_cutout(occluders: &[(usize, usize, Rect)], scrim_idx: usize, scrim_rect: Rect) -> Option<Rect> {
    occluders
        .iter()
        .filter(|&&(_, surface_idx, oq)| surface_idx > scrim_idx && rect_contains(&scrim_rect, &oq))
        .map(|&(_, _, oq)| oq)
        .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
}

/// Conservative logical margin that a leaf widget's painted output (shadows,
/// focus ring, badges) may extend past its layout rect, or `None` when the
/// widget must never be occlusion-culled.
fn widget_paint_margin(w: &Widget, theme: &Theme) -> Option<f32> {
    match w {
        Widget::Background | Widget::Custom(_) => None,
        Widget::Surface { elevation, .. } => Some((theme.elevation.level(*elevation).spread * 1.35 + 2.0).max(16.0)),
        Widget::Tile { .. } => Some(24.0),
        Widget::Toast(_) => Some(22.0),
        _ => Some(16.0),
    }
}

fn theme_ease(t: f32) -> f32 {
    crate::theme::Easing::Out.apply(t)
}

fn color_bits(c: raylib_sys::Color) -> [u8; 4] {
    [c.r, c.g, c.b, c.a]
}

fn hash_badge<H: std::hash::Hasher>(badge: Option<&crate::element::Badge>, h: &mut H) {
    use std::hash::Hash;
    match badge {
        None => 0u8.hash(h),
        Some(crate::element::Badge::Dot) => 1u8.hash(h),
        Some(crate::element::Badge::Text(t)) => (2u8, t).hash(h),
    }
}

fn hash_trailing<H: std::hash::Hasher>(trailing: &Trailing, h: &mut H) {
    use std::hash::Hash;
    match trailing {
        Trailing::None => 0u8.hash(h),
        Trailing::Chevron => 1u8.hash(h),
        Trailing::Value(v) => (2u8, v).hash(h),
        Trailing::Switch(on) => (3u8, on).hash(h),
        Trailing::Slider(v, t) => (4u8, v.to_bits(), t).hash(h),
        Trailing::Choice(v) => (5u8, v).hash(h),
        Trailing::Check(on) => (6u8, on).hash(h),
        Trailing::Radio(on) => (7u8, on).hash(h),
        Trailing::Spinner => 8u8.hash(h),
    }
}

fn hash_theme<H: std::hash::Hasher>(theme: &Theme, h: &mut H) {
    use std::hash::Hash;
    let c = theme.colors;
    c.dark.hash(h);
    [
        color_bits(c.background_top),
        color_bits(c.background_bottom),
        color_bits(c.surface),
        color_bits(c.surface_variant),
        color_bits(c.outline),
        color_bits(c.on_surface),
        color_bits(c.on_surface_variant),
        color_bits(c.faint),
        color_bits(c.primary),
        color_bits(c.primary_bright),
        color_bits(c.on_primary),
        color_bits(c.focus),
        color_bits(c.focus_bright),
        color_bits(c.focus_keyline),
        color_bits(c.focus_halo),
        color_bits(c.on_focus),
        color_bits(c.focus_text),
        color_bits(c.error),
        color_bits(c.success),
        color_bits(c.warning),
        color_bits(c.shadow),
        color_bits(c.scrim),
    ]
    .hash(h);
    let t = theme.typography;
    for style in [t.display, t.headline, t.title, t.body, t.body_strong, t.label, t.caption] {
        (style.size.to_bits(), style.weight, style.line.to_bits()).hash(h);
    }
    (
        theme.shape.small.to_bits(),
        theme.shape.medium.to_bits(),
        theme.shape.large.to_bits(),
        theme.shape.extra_large.to_bits(),
    )
        .hash(h);
    for sh in theme.elevation.levels {
        (sh.spread.to_bits(), sh.strength.to_bits()).hash(h);
    }
    (
        theme.states.hovered.to_bits(),
        theme.states.focused.to_bits(),
        theme.states.pressed.to_bits(),
        theme.states.disabled.to_bits(),
    )
        .hash(h);
    (
        theme.density.kind as u8,
        theme.density.margin.to_bits(),
        theme.density.gap.to_bits(),
        theme.density.padding.to_bits(),
        theme.density.row_height.to_bits(),
        theme.density.control_height.to_bits(),
        theme.density.min_target.to_bits(),
        theme.density.top_bar.to_bits(),
        theme.density.bottom_bar.to_bits(),
    )
        .hash(h);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Dir;
    use crate::layout::tests::lay;
    use crate::widgets::*;

    #[derive(Clone, Debug, PartialEq)]
    enum Msg {
        Press(u8),
        Value(f32),
        Back,
        Tab(usize),
    }

    fn input(actions: &[Action]) -> Input {
        Input { actions: actions.to_vec(), ..Input::default() }
    }

    fn list() -> Element<Msg> {
        column(
            (0..20)
                .map(|i| list_row(format!("row {i}")).on_press(Msg::Press(i)).height(crate::element::Size::Fixed(60.0)))
                .collect::<Vec<_>>(),
        )
        .scroll()
        .fill()
        .on_back(Msg::Back)
    }

    #[test]
    fn focus_starts_on_the_first_element_and_moves_with_the_pad() {
        let el = list();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        let msgs = rt.process(&l, &input(&[Action::Move(Dir::Down), Action::Activate, Action::Back]), &theme, 0.0);
        assert_eq!(msgs, [Msg::Press(1), Msg::Back]);
        assert_eq!(rt.take_sounds(), [Sfx::Move, Sfx::Confirm, Sfx::Back]);
    }

    #[test]
    fn moving_the_focus_scrolls_it_into_view() {
        let el = list();
        let theme = Theme::default();
        let mut rt = Runtime::new();
        for _ in 0..8 {
            let l = lay(&el, 400.0, 300.0);
            rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        }
        let l = lay(&el, 400.0, 300.0);
        let s = rt.scroll[&l.nodes[0].id];
        // Row 8 spans 480–540; with a neighbor's room it must end above 300 - 36.
        assert!(s.target >= 540.0 - 300.0 + 36.0 - 0.5, "{s:?}");
        assert!(s.target <= s.max);
        for _ in 0..200 {
            rt.step(&l, &theme, 1.0, 0.016);
        }
        assert_eq!(rt.scroll[&l.nodes[0].id].offset, rt.scroll[&l.nodes[0].id].target);
    }

    #[test]
    fn a_click_presses_and_focuses_what_is_under_it_and_hides_the_focus() {
        let el = list();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        let click = Input {
            pointer: vec![Pointer::Down { id: 0, x: 50.0, y: 130.0 }, Pointer::Up { id: 0, x: 50.0, y: 130.0 }],
            ..Input::default()
        };
        assert_eq!(rt.process(&l, &click, &theme, 0.0), [Msg::Press(2)]);
        assert_eq!(rt.mode(), InputMode::Pointer);
        assert_eq!(rt.focus, Some(l.nodes[3].id));
        // A release elsewhere does not press.
        let drag_off = Input {
            pointer: vec![Pointer::Down { id: 0, x: 50.0, y: 130.0 }, Pointer::Up { id: 0, x: 50.0, y: 250.0 }],
            ..Input::default()
        };
        assert!(rt.process(&l, &drag_off, &theme, 0.0).is_empty());
        // The first pad press after the mouse only shows the focus.
        assert!(rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0).is_empty());
        assert_eq!(rt.focus, Some(l.nodes[3].id));
        assert_eq!(rt.mode(), InputMode::Pad);
    }

    #[test]
    fn a_resting_mouse_hovers_what_is_under_it_now() {
        let el = list();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        let moved = Input {
            pointer: vec![Pointer::Move { id: 0, x: 50.0, y: 130.0 }],
            hover: Some((50.0, 130.0)),
            ..Input::default()
        };
        rt.process(&l, &moved, &theme, 0.0);
        let first = rt.hovered;
        assert_eq!(first, Some(l.nodes[3].id));
        // A zoom puts the same window point at another logical position.
        rt.process(&l, &Input { hover: Some((50.0, 250.0)), ..Input::default() }, &theme, 0.0);
        assert_eq!(rt.hovered, Some(l.nodes[5].id));
        assert_eq!(rt.mode(), InputMode::Pointer);
        // While the pad is in use, a resting mouse changes nothing.
        rt.process(
            &l,
            &Input { actions: vec![Action::Move(Dir::Down)], hover: Some((50.0, 250.0)), ..Input::default() },
            &theme,
            0.0,
        );
        rt.process(&l, &Input { hover: Some((50.0, 130.0)), ..Input::default() }, &theme, 0.0);
        assert_eq!(rt.mode(), InputMode::Pad);
        assert_eq!(rt.hovered, Some(l.nodes[5].id));
    }

    #[test]
    fn left_and_right_adjust_a_focused_slider_and_a_drag_sets_it() {
        let inset = crate::widgets::SLIDER_TRACK_INSET;
        let el: Element<Msg> =
            column([slider(0.5).on_change(Msg::Value, 0.1).width(crate::element::Size::Fixed(200.0 + 2.0 * inset))])
                .fill();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        let msgs = rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0);
        assert_eq!(msgs.len(), 1);
        assert!(matches!(msgs[0], Msg::Value(v) if (v - 0.6).abs() < 1e-6));
        let r = l.nodes[1].rect;
        let press =
            Input { pointer: vec![Pointer::Down { id: 0, x: r.x + inset + 50.0, y: r.cy() }], ..Input::default() };
        let msgs = rt.process(&l, &press, &theme, 0.0);
        assert!(matches!(msgs[..], [Msg::Value(v)] if (v - 0.25).abs() < 1e-3), "{msgs:?}");
    }

    #[test]
    fn standalone_slider_pointer_maps_visible_track_endpoints_and_thumb() {
        let inset = crate::widgets::SLIDER_TRACK_INSET;
        let el: Element<Msg> =
            column([slider(0.5).on_change(Msg::Value, 0.1).width(crate::element::Size::Fixed(228.0))]).fill();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        let r = l.nodes[1].rect;
        let x0 = r.x + inset;
        let x1 = r.right() - inset;

        // Pressing the drawn thumb at 0.5 emits no spurious jump.
        let at_thumb =
            Input { pointer: vec![Pointer::Down { id: 0, x: (x0 + x1) * 0.5, y: r.cy() }], ..Input::default() };
        assert!(rt.process(&l, &at_thumb, &theme, 0.0).is_empty());

        // Pressing the visible minimum and maximum maps cleanly to 0.0 and 1.0.
        let at_min = Input { pointer: vec![Pointer::Move { id: 0, x: x0, y: r.cy() }], ..Input::default() };
        assert!(matches!(rt.process(&l, &at_min, &theme, 0.0)[..], [Msg::Value(v)] if v.abs() < 1e-6));
        let at_max = Input { pointer: vec![Pointer::Move { id: 0, x: x1, y: r.cy() }], ..Input::default() };
        assert!(matches!(rt.process(&l, &at_max, &theme, 0.0)[..], [Msg::Value(v)] if (v - 1.0).abs() < 1e-6));
    }

    #[test]
    fn tabs_switch_with_l_and_r_and_clicks() {
        let el: Element<Msg> =
            crate::shell::page("t").tabs(vec!["a".into(), "b".into(), "c".into()], 0, Msg::Tab).into();
        let theme = Theme::default();
        let mut el = el;
        apply_density(&mut el, &theme);
        let l = lay(&el, 1280.0, 720.0);
        let mut rt = Runtime::new();
        assert_eq!(rt.process(&l, &input(&[Action::Page(-1)]), &theme, 0.0), [Msg::Tab(2)]);
        let tabs = l.nodes.iter().find(|n| matches!(n.el.widget, Widget::Tab { index: 1, .. })).unwrap().rect;
        let x = tabs.cx();
        let click = Input {
            pointer: vec![Pointer::Down { id: 0, x, y: tabs.cy() }, Pointer::Up { id: 0, x, y: tabs.cy() }],
            ..Input::default()
        };
        assert_eq!(rt.process(&l, &click, &theme, 0.0), [Msg::Tab(1)]);
    }

    #[test]
    fn tabs_leave_the_focus_to_the_page_body() {
        let body = column([button("first").on_press(Msg::Press(0))]);
        let el: Element<Msg> =
            crate::shell::page("t").tabs(vec!["a".into(), "b".into()], 0, Msg::Tab).body(body).into();
        let l = lay(&el, 1280.0, 720.0);
        let mut rt = Runtime::new();
        let i = rt.validate_focus(&l, 0.0).unwrap();
        assert!(matches!(l.nodes[i].el.widget, Widget::Button { .. }));
    }

    #[test]
    fn a_new_page_starts_at_its_first_element_and_an_old_one_remembers() {
        let theme = Theme::default();
        let view = |tab: usize| -> Element<Msg> {
            let body = column((0..4).map(|i| button(format!("{tab} {i}")).on_press(Msg::Press(i))));
            crate::shell::page("p").key(tab).body(body).into()
        };
        let mut rt = Runtime::new();
        let (a, b) = (view(0), view(1));
        let l = lay(&a, 1280.0, 720.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down), Action::Move(Dir::Down)]), &theme, 0.0);
        let third = rt.focus;
        let l = lay(&b, 1280.0, 720.0);
        let first = rt.validate_focus(&l, 0.0).unwrap();
        assert_eq!(l.nodes[first].el.on.press.as_ref().map(|p| p.0.clone()), Some(Msg::Press(0)));
        let l = lay(&a, 1280.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert_eq!(rt.focus, third);
    }

    #[test]
    fn a_closed_dialog_gives_the_focus_back_to_its_opener() {
        let theme = Theme::default();
        let view = |open: bool| -> Element<Msg> {
            let body = column((0..8).map(|i| button(format!("{i}")).on_press(Msg::Press(i))));
            let d = open.then(|| crate::shell::dialog("d", "").action("ok", Msg::Press(9)).on_back(Msg::Back).into());
            crate::shell::page("p").tabs(vec!["x".into(), "y".into()], 0, Msg::Tab).body(body).overlay(d).into()
        };
        let mut rt = Runtime::new();
        let closed = view(false);
        let l = lay(&closed, 1280.0, 720.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        let b = rt.focus;
        let open = view(true);
        let l = lay(&open, 1280.0, 720.0);
        assert_eq!(rt.process(&l, &input(&[Action::Activate]), &theme, 0.0), [Msg::Press(9)]);
        assert!(
            rt.hints(&l, &Strings::EN).iter().all(|h| h.glyph != Glyph::Page),
            "the page's L/R is not the dialog's"
        );
        assert!(rt.process(&l, &input(&[Action::Page(1)]), &theme, 0.0).is_empty());
        assert_eq!(rt.process(&l, &input(&[Action::Back]), &theme, 0.0), [Msg::Back]);
        let l = lay(&closed, 1280.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert_eq!(rt.focus, b);
    }

    fn click(x: f32, y: f32) -> Input {
        Input { pointer: vec![Pointer::Down { id: 0, x, y }, Pointer::Up { id: 0, x, y }], ..Input::default() }
    }

    #[test]
    fn nested_scrollers_together_bring_the_focus_into_view() {
        use crate::element::Size;
        let inner = column((0..12).map(|i| button(format!("{i}")).on_press(Msg::Press(i)).height(Size::Fixed(60.0))))
            .scroll()
            .fill_width()
            .height(Size::Fixed(300.0));
        let el: Element<Msg> = column([spacer().height(Size::Fixed(400.0)), inner]).scroll().fill();
        let theme = Theme::default();
        let mut rt = Runtime::new();
        for _ in 0..11 {
            let l = lay(&el, 400.0, 300.0);
            rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
            for _ in 0..400 {
                rt.step(&l, &theme, 1.0, 0.016);
            }
        }
        let offset = |id| rt.offset(id);
        let mut cx =
            crate::layout::LayoutCx { theme: &theme, measure: &mut crate::layout::tests::Mono, offset: &offset };
        let l = crate::layout::layout(&el, Rect::new(0.0, 0.0, 400.0, 300.0), &mut cx);
        let f = l.index_of(rt.focus.unwrap()).unwrap();
        let r = l.nodes[f].rect;
        assert!(r.y >= 0.0 && r.bottom() <= 300.0, "the focused row is on screen: {r:?}");
    }

    #[test]
    fn clicking_a_choice_steps_it() {
        let el: Element<Msg> =
            column([list_row("Language").choice("English").on_adjust(|d| Msg::Press(d as u8))]).fill();
        let l = lay(&el, 400.0, 300.0);
        let r = l.nodes[1].rect;
        let mut rt = Runtime::new();
        let theme = Theme::default();
        assert_eq!(rt.process(&l, &click(r.right() - 10.0, r.cy()), &theme, 0.0), [Msg::Press(1)]);
        assert_eq!(rt.process(&l, &click(r.x + 10.0, r.cy()), &theme, 0.0), [Msg::Press(255)]);
    }

    #[test]
    fn a_click_outside_a_dialog_goes_back_and_inside_does_not() {
        let el: Element<Msg> = crate::shell::page("p")
            .overlay(Some(crate::shell::dialog("d", "body").action("ok", Msg::Press(9)).on_back(Msg::Back).into()))
            .into();
        let l = lay(&el, 1280.0, 720.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        assert_eq!(rt.process(&l, &click(20.0, 20.0), &theme, 0.0), [Msg::Back]);
        let sheet = l.nodes.iter().find(|n| matches!(n.el.widget, Widget::Surface { .. })).unwrap().rect;
        assert!(rt.process(&l, &click(sheet.x + 30.0, sheet.y + 30.0), &theme, 0.0).is_empty());
        assert!(l.focusable().iter().all(|&i| !matches!(l.nodes[i].el.widget, Widget::Scrim)));
    }

    #[test]
    fn a_retained_focus_moved_by_an_insertion_is_scrolled_back_into_view() {
        use crate::element::Size;
        let view = |extra: usize| -> Element<Msg> {
            column(
                (0..extra)
                    .map(|i| button(format!("new {i}")).key(("new", i)))
                    .chain([button("kept").on_press(Msg::Press(1)).key("kept").height(Size::Fixed(60.0))])
                    .map(|b| b.height(Size::Fixed(60.0))),
            )
            .scroll()
            .fill()
        };
        let theme = Theme::default();
        let mut rt = Runtime::new();
        let before = view(0);
        let l = lay(&before, 400.0, 300.0);
        rt.process(&l, &Input::default(), &theme, 0.0);
        let after = view(10);
        let l = lay(&after, 400.0, 300.0);
        rt.process(&l, &Input::default(), &theme, 0.0);
        let s = rt.scroll[&l.nodes[0].id];
        assert!(s.target >= 660.0 - 300.0, "scrolled to the kept button: {s:?}");
    }

    #[test]
    fn a_retained_focus_is_revealed_when_its_scroller_shrinks() {
        let el: Element<Msg> = column(
            (0..5).map(|i| button(format!("{i}")).on_press(Msg::Press(i)).height(crate::element::Size::Fixed(60.0))),
        )
        .scroll()
        .fill();
        let theme = Theme::default();
        let mut rt = Runtime::new();
        let l = lay(&el, 400.0, 300.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down); 4]), &theme, 0.0);
        let id = l.nodes[0].id;
        // The last row (y 240–300) fits the 300-unit viewport.
        assert_eq!(rt.scroll[&id].target, 0.0);
        let l = lay(&el, 400.0, 200.0);
        rt.process(&l, &Input::default(), &theme, 0.0);
        assert!(rt.scroll[&id].target >= 100.0, "{:?}", rt.scroll[&id]);
    }

    #[test]
    fn closing_a_dialog_returns_the_focus_to_its_opener_not_a_sibling_scope() {
        let theme = Theme::default();
        let view = |open: bool| -> Element<Msg> {
            let left =
                column([button("l0").on_press(Msg::Press(0)), button("l1").on_press(Msg::Press(1))]).focus_scope();
            let right = column([button("r0").on_press(Msg::Press(2))]).focus_scope();
            let d = open.then(|| crate::shell::dialog("d", "").action("ok", Msg::Press(9)).into());
            crate::shell::page("p").body(row([left, right]).gap(40.0)).overlay(d).into()
        };
        let mut rt = Runtime::new();
        let closed = view(false);
        let l = lay(&closed, 1280.0, 720.0);
        // Visit the right scope, come back left and down to l1.
        rt.process(
            &l,
            &input(&[Action::Move(Dir::Right), Action::Move(Dir::Left), Action::Move(Dir::Down)]),
            &theme,
            0.0,
        );
        let opener = rt.focus;
        let open = view(true);
        let l = lay(&open, 1280.0, 720.0);
        rt.validate_focus(&l, 0.0);
        let l = lay(&closed, 1280.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert_eq!(rt.focus, opener);
    }

    #[test]
    fn a_long_dialog_keeps_its_actions_on_screen() {
        let body = "A very long paragraph. ".repeat(200);
        let el: Element<Msg> = crate::shell::page("p")
            .overlay(Some(crate::shell::dialog("d", body).action("ok", Msg::Press(9)).into()))
            .into();
        let l = lay(&el, 1280.0, 720.0);
        let ok =
            l.nodes.iter().find(|n| matches!(&n.el.widget, Widget::Button { label, .. } if label == "ok")).unwrap();
        assert!(ok.rect.y >= 0.0 && ok.rect.bottom() <= 720.0, "{:?}", ok.rect);
        assert!(l.scrolls.values().any(|s| s.max_offset() > 0.0), "the body scrolls");
    }

    #[test]
    fn the_pad_scrolls_a_long_dialogs_text() {
        let body = "A very long paragraph. ".repeat(200);
        let el: Element<Msg> = crate::shell::page("p")
            .overlay(Some(crate::shell::dialog("d", body).action("ok", Msg::Press(9)).into()))
            .into();
        let l = lay(&el, 1280.0, 720.0);
        let theme = Theme::default();
        let mut rt = Runtime::new();
        rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        assert!(rt.scroll.values().any(|s| s.target > 0.0), "the text scrolled");
        assert_eq!(rt.process(&l, &input(&[Action::Activate]), &theme, 0.0), [Msg::Press(9)], "focus kept on ok");
    }

    #[test]
    fn hints_follow_the_focus_and_its_scopes() {
        let el: Element<Msg> =
            column([list_row("x").on_press_hint(Msg::Press(0), "Open").on_secondary(Msg::Press(1), "Star")])
                .on_back(Msg::Back)
                .on_tertiary(Msg::Press(2), "Search")
                .fill();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        rt.validate_focus(&l, 0.0);
        let hints: Vec<(Glyph, String)> = rt.hints(&l, &Strings::EN).into_iter().map(|h| (h.glyph, h.label)).collect();
        assert_eq!(
            hints,
            [
                (Glyph::Tertiary, "Search".into()),
                (Glyph::Secondary, "Star".into()),
                (Glyph::Back, "Back".into()),
                (Glyph::Activate, "Open".into())
            ]
        );
    }

    #[test]
    fn container_with_only_secondary_action_stays_focusable() {
        let el: Element<Msg> = column([card(text("Item")).on_secondary(Msg::Press(7), "Options")]).fill();
        let l = lay(&el, 400.0, 300.0);
        let mut rt = Runtime::new();
        let theme = Theme::default();
        assert_eq!(rt.process(&l, &input(&[Action::Secondary]), &theme, 0.0), [Msg::Press(7)]);
    }

    fn click_at(x: f32, y: f32) -> Input {
        Input { pointer: vec![Pointer::Down { id: 0, x, y }, Pointer::Up { id: 0, x, y }], ..Input::default() }
    }

    #[test]
    fn an_icon_button_is_square_and_its_hint_names_it() {
        let el: Element<Msg> =
            column([icon_button(crate::icons::Icon::Gear).on_press_hint(Msg::Press(1), "Settings")]).fill();
        let l = lay(&el, 400.0, 300.0);
        let d = Theme::default().density;
        assert_eq!((l.nodes[1].rect.w, l.nodes[1].rect.h), (d.control_height, d.control_height));
        let mut rt = Runtime::new();
        rt.validate_focus(&l, 0.0);
        let hints = rt.hints(&l, &Strings::EN);
        assert!(hints.iter().any(|h| h.glyph == Glyph::Activate && h.label == "Settings"), "{hints:?}");
    }

    #[test]
    fn badges_keep_icons_the_same_size_and_widen_buttons_evenly() {
        use crate::icons::Icon;
        let plain: Element<Msg> = column([icon(Icon::Bag, 40.0), icon_button(Icon::Gear), button("Updates")]);
        let marked: Element<Msg> =
            column([icon(Icon::Bag, 40.0).badge("3"), icon_button(Icon::Gear).dot(), button("Updates").badge("2")]);
        let (a, b) = (lay(&plain, 600.0, 400.0), lay(&marked, 600.0, 400.0));
        assert_eq!(a.nodes[1].rect, b.nodes[1].rect);
        assert_eq!(a.nodes[2].rect, b.nodes[2].rect);
        // Mono measures "2" at 9 wide: the badge is its minimum 26, plus 8 before it.
        assert_eq!(b.nodes[3].rect.w - a.nodes[3].rect.w, BADGE_H + 8.0);
    }

    #[test]
    fn segments_are_as_wide_as_the_widest_take_the_focus_and_select() {
        let el: Element<Msg> =
            column([segmented(vec!["Grid".into(), "List".into(), "Compact".into()], 0, Msg::Tab)]).fill();
        let l = lay(&el, 600.0, 300.0);
        let theme = Theme::default();
        let mut rt = Runtime::new();
        assert_eq!(l.focusable(), [2, 3, 4]);
        assert!(l.nodes[2].rect.w == l.nodes[3].rect.w && l.nodes[3].rect.w == l.nodes[4].rect.w);
        assert_eq!(l.nodes[1].rect.h, theme.density.control_height);
        let msgs = rt.process(&l, &input(&[Action::Move(Dir::Right), Action::Activate]), &theme, 0.0);
        assert_eq!(msgs, [Msg::Tab(1)]);
        let r = l.nodes[4].rect;
        assert_eq!(rt.process(&l, &click_at(r.cx(), r.cy()), &theme, 0.0), [Msg::Tab(2)]);
    }

    #[test]
    fn a_scrolling_row_of_chips_follows_the_focus() {
        let el: Element<Msg> =
            column([row((0..12).map(|i| chip(format!("chip {i}"), i == 0).on_press(Msg::Press(i))))
                .gap(10.0)
                .scroll()
                .fill_width()])
            .fill();
        let theme = Theme::default();
        let mut rt = Runtime::new();
        for _ in 0..8 {
            let l = lay(&el, 400.0, 300.0);
            rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0);
        }
        let l = lay(&el, 400.0, 300.0);
        let target = rt.scroll[&l.nodes[1].id].target;
        let r = l.nodes[l.index_of(rt.focus.unwrap()).unwrap()].rect;
        assert!(target > 0.0 && r.x - target >= 0.0 && r.right() - target <= 400.0, "{target} {r:?}");
    }

    fn shelled(mut el: Element<Msg>) -> Element<Msg> {
        apply_density(&mut el, &Theme::default());
        el
    }

    fn menu_page(open: bool, items: u8) -> Element<Msg> {
        let body = column((0..4).map(|i| button(format!("{i}")).on_press(Msg::Press(i))));
        let m = open.then(|| {
            (0..items)
                .fold(crate::shell::menu("Rocket Snail"), |m, i| m.item(None, format!("item {i}"), Msg::Press(10 + i)))
                .on_back(Msg::Back)
                .into()
        });
        shelled(crate::shell::page("p").body(body).overlay(m).into())
    }

    #[test]
    fn a_menu_focuses_its_first_item_sends_and_closes_back_to_its_opener() {
        let theme = Theme::default();
        let mut rt = Runtime::new();
        let closed = menu_page(false, 3);
        let l = lay(&closed, 960.0, 720.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        let opener = rt.focus;
        let open = menu_page(true, 3);
        let l = lay(&open, 960.0, 720.0);
        assert_eq!(rt.process(&l, &input(&[Action::Move(Dir::Down), Action::Activate]), &theme, 0.0), [Msg::Press(11)]);
        assert_eq!(rt.process(&l, &input(&[Action::Back]), &theme, 0.0), [Msg::Back]);
        assert_eq!(rt.process(&l, &click(20.0, 20.0), &theme, 0.0), [Msg::Back], "a click outside goes back");
        let mut rt2 = Runtime::new();
        rt2.validate_focus(&l, 0.0);
        let first = l.index_of(rt2.focus.unwrap()).unwrap();
        assert!(matches!(&l.nodes[first].el.widget, Widget::ListRow { label, .. } if label == "item 0"));
        let l = lay(&closed, 960.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert_eq!(rt.focus, opener);
    }

    #[test]
    fn a_long_menu_scrolls_inside_a_sheet_that_stays_on_screen() {
        let el = menu_page(true, 30);
        let l = lay(&el, 960.0, 720.0);
        let d = Theme::default().density;
        let sheet = l.nodes.iter().rev().find(|n| matches!(n.el.widget, Widget::Surface { .. })).unwrap().rect;
        assert!(sheet.y >= d.top_bar - 0.5, "{sheet:?}");
        assert!((sheet.bottom() - (720.0 - d.bottom_bar - 12.0)).abs() < 0.5, "{sheet:?}");
        assert!(l.scrolls.values().any(|s| s.max_offset() > 0.0));
        let title =
            l.nodes.iter().find(|n| matches!(&n.el.widget, Widget::Text { text, .. } if text == "Rocket Snail"));
        assert!(title.unwrap().rect.y >= sheet.y);
        let row = l.nodes.iter().find(|n| matches!(&n.el.widget, Widget::ListRow { .. })).unwrap().rect;
        let d = Theme::default().density;
        assert_eq!(title.unwrap().rect.x, row.x + d.padding, "the title lines up with the rows' text");
    }

    #[test]
    fn a_picker_starts_on_its_choice_scrolled_into_view() {
        let theme = Theme::default();
        let options: Vec<String> = (0..20).map(|i| format!("option {i}")).collect();
        let el = shelled(
            crate::shell::page("p")
                .overlay(Some(crate::shell::picker("Language", options, 15, Msg::Tab).on_back(Msg::Back).into()))
                .into(),
        );
        let mut rt = Runtime::new();
        let l = lay(&el, 960.0, 720.0);
        rt.process(&l, &Input::default(), &theme, 0.0);
        let i = l.index_of(rt.focus.unwrap()).unwrap();
        assert!(matches!(&l.nodes[i].el.widget, Widget::ListRow { trailing: Trailing::Radio(true), .. }));
        let scroller = l.nodes[i].scroller.unwrap();
        assert!(rt.scroll[&l.nodes[scroller].id].target > 0.0);
        assert_eq!(rt.process(&l, &input(&[Action::Activate]), &theme, 0.0), [Msg::Tab(15)]);
    }

    #[test]
    fn a_column_holds_a_fill_child_to_its_maximum_and_centers_it() {
        use crate::element::{Justify, Size};
        let el: Element<Msg> =
            column([spacer().fill_width().fill_height().max_height(100.0), spacer().height(Size::Fixed(20.0))])
                .justify(Justify::Center)
                .fill();
        let l = lay(&el, 200.0, 400.0);
        assert_eq!(l.nodes[1].rect.h, 100.0);
        assert_eq!(l.nodes[1].rect.y, 140.0);
        let tight = lay(&el, 200.0, 80.0);
        assert_eq!(tight.nodes[1].rect.h, 60.0, "less room than the maximum: it takes what is left");
    }

    fn shelf_page(selected: usize, n: u8, wraps: Option<bool>) -> Element<Msg> {
        let cards = (0..n)
            .map(|i| {
                tile(format!("game {i}"), crate::theme::rgb(0x336699))
                    .on_press_hint(Msg::Press(i), "Open")
                    .on_secondary(Msg::Press(100 + i), "Options")
            })
            .collect();
        let mut c = carousel(selected, cards, Msg::Tab);
        if let Some(w) = wraps {
            c = c.wraps(w);
        }
        shelled(crate::shell::page("p").body(column([c]).fill()).on_back(Msg::Back).into())
    }

    fn carousel_node<M>(l: &Layout<M>) -> usize {
        l.nodes.iter().position(|n| matches!(n.el.widget, Widget::Carousel { .. })).unwrap()
    }

    #[test]
    fn places_follow_the_shelf_table() {
        let p = crate::widgets::Places::shelf();
        assert_eq!(p.place(0.0), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(p.place(1.0), [0.98, 0.74, -24.0, 0.62]);
        assert_eq!(p.place(-2.0), [-1.59, 0.56, 34.0, 0.26]);
        assert_eq!(p.place(3.0), p.place(7.0));
        let half = p.place(0.5);
        assert!((half[0] - 0.49).abs() < 1e-5 && (half[2] + 12.0).abs() < 1e-5);
        let late = p.place(-2.5);
        assert!((late[0] + 1.795).abs() < 1e-5 && (late[3] - 0.13).abs() < 1e-5);
    }

    #[test]
    fn far_cards_are_hidden_and_drawn_first() {
        let order: Vec<usize> = visible_cards(0.0, 8, true).iter().map(|v| v.0).collect();
        assert_eq!(order.len(), 5);
        assert_eq!(*order.last().unwrap(), 0, "the front card is drawn last");
        assert!(order[..2].contains(&2) && order[..2].contains(&6), "{order:?}");
        let straight: Vec<usize> = visible_cards(0.0, 8, false).iter().map(|v| v.0).collect();
        assert_eq!(straight, [2, 1, 0]);
        assert!(visible_cards(0.0, 8, false).iter().all(|v| v.1.abs() < 2.95));
    }

    #[test]
    fn left_and_right_turn_a_focused_carousel() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        rt.validate_focus(&l, 0.0);
        assert_eq!(
            l.index_of(rt.focus.unwrap()),
            Some(carousel_node(&l)),
            "the carousel takes the focus, not its cards"
        );
        assert_eq!(rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0), [Msg::Tab(1)]);
        let wrapped = shelf_page(7, 8, None);
        let l = lay(&wrapped, 960.0, 720.0);
        let mut rt = Runtime::new();
        assert_eq!(rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0), [Msg::Tab(0)]);
        let end = shelf_page(2, 3, None);
        let l = lay(&end, 960.0, 720.0);
        let mut rt = Runtime::new();
        assert!(rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0).is_empty(), "three cards do not wrap");
        assert!(rt.carousels.values().all(|t| t.swing.velocity < 0.0), "the front card swings instead");
        let tabs: Element<Msg> =
            shelled(crate::shell::page("t").tabs(vec!["a".into(), "b".into()], 0, Msg::Tab).into());
        let l = lay(&tabs, 960.0, 720.0);
        assert!(l.focusable().is_empty(), "tabs still do not take the focus");
    }

    #[test]
    fn the_front_card_answers_the_buttons_and_the_hints() {
        let theme = Theme::default();
        let el = shelf_page(3, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        assert_eq!(
            rt.process(&l, &input(&[Action::Activate, Action::Secondary]), &theme, 0.0),
            [Msg::Press(3), Msg::Press(103)]
        );
        let hints: Vec<(Glyph, String)> = rt.hints(&l, &Strings::EN).into_iter().map(|h| (h.glyph, h.label)).collect();
        assert!(hints.contains(&(Glyph::Secondary, "Options".into())), "{hints:?}");
        assert!(hints.contains(&(Glyph::Adjust, "Browse".into())), "{hints:?}");
        assert!(hints.contains(&(Glyph::Activate, "Open".into())), "{hints:?}");
        assert!(hints.contains(&(Glyph::Back, "Back".into())), "{hints:?}");
    }

    #[test]
    fn clicks_and_drags_turn_a_carousel() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let c = carousel_node(&l);
        let r = l.nodes[c].rect;
        let sh = shelf(&l, c).unwrap();
        let mut rt = Runtime::new();
        assert_eq!(rt.process(&l, &click(r.cx(), r.cy()), &theme, 0.0), [Msg::Press(0)], "the front card opens");
        let side = r.cx() + 0.98 * sh.card.0 * sh.s;
        assert_eq!(rt.process(&l, &click(side, r.cy()), &theme, 0.0), [Msg::Tab(1)], "a side card is chosen");
        let mut rt = Runtime::new();
        let unit = 0.98 * sh.card.0 * sh.s;
        let x0 = r.cx();
        let drag = Input {
            pointer: vec![
                Pointer::Down { id: 0, x: x0, y: r.cy() },
                Pointer::Move { id: 0, x: x0 - unit, y: r.cy() },
                Pointer::Move { id: 0, x: x0 - unit * 2.0, y: r.cy() },
                Pointer::Up { id: 0, x: x0 - unit * 2.0, y: r.cy() },
            ],
            ..Input::default()
        };
        // The moves have no time between them, so no fling: it stops where it was let go.
        assert_eq!(rt.process(&l, &drag, &theme, 0.0), [Msg::Tab(2)]);
    }

    #[test]
    fn a_carousel_shrinks_to_its_room_and_centers_when_there_is_more() {
        use crate::element::{Justify, Size};
        let body = |h: f32| -> Element<Msg> {
            column([
                carousel(
                    0,
                    (0..3).map(|i| tile(format!("{i}"), crate::theme::rgb(0)).on_press(Msg::Press(i))).collect(),
                    Msg::Tab,
                ),
                spacer().height(Size::Fixed(102.0 - 12.0)),
            ])
            .gap(12.0)
            .justify(Justify::Center)
            .width(Size::Fixed(960.0))
            .height(Size::Fixed(h))
        };
        let short = body(470.0);
        let l = lay(&short, 960.0, 470.0);
        let c = carousel_node(&l);
        assert!((l.nodes[c].rect.h - 368.0).abs() < 0.01);
        assert!((shelf(&l, c).unwrap().s - 0.92).abs() < 1e-4);
        let tall = body(1030.0);
        let l = lay(&tall, 960.0, 1030.0);
        let c = carousel_node(&l);
        assert_eq!(l.nodes[c].rect.h, 400.0);
        assert!((l.nodes[c].rect.y - (1030.0 - 502.0) / 2.0).abs() < 0.01, "{:?}", l.nodes[c].rect);
    }

    #[test]
    fn a_settled_carousel_stops_asking_for_frames() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0);
        let turned = shelf_page(1, 8, None);
        let l = lay(&turned, 960.0, 720.0);
        assert!(rt.step(&l, &theme, 0.016, 0.016));
        let mut t = 0.016;
        while t < 3.0 && rt.step(&l, &theme, t, 0.016) {
            t += 0.016;
        }
        assert!(t < 3.0, "still moving after 3 s");
        assert_eq!(rt.carousels.values().next().unwrap().pos.value, 1.0);
    }

    #[test]
    fn a_disabled_front_card_answers_neither_buttons_nor_clicks() {
        let theme = Theme::default();
        let cards = (0..5u8)
            .map(|i| tile(format!("game {i}"), crate::theme::rgb(0)).on_press(Msg::Press(i)).disabled(i == 0))
            .collect();
        let el = shelled(crate::shell::page("p").body(column([carousel(0, cards, Msg::Tab)]).fill()).into());
        let l = lay(&el, 960.0, 720.0);
        let r = l.nodes[carousel_node(&l)].rect;
        let mut rt = Runtime::new();
        assert!(rt.process(&l, &input(&[Action::Activate]), &theme, 0.0).is_empty());
        assert!(rt.process(&l, &click(r.cx(), r.cy()), &theme, 0.0).is_empty());
        assert!(rt.hints(&l, &Strings::EN).iter().all(|h| h.glyph != Glyph::Activate));
    }

    #[test]
    fn a_click_released_off_the_carousel_does_nothing() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let r = l.nodes[carousel_node(&l)].rect;
        let mut rt = Runtime::new();
        let off = Input {
            pointer: vec![
                Pointer::Down { id: 0, x: r.cx(), y: r.cy() },
                Pointer::Up { id: 0, x: r.cx(), y: r.bottom() + 40.0 },
            ],
            ..Input::default()
        };
        assert!(rt.process(&l, &off, &theme, 0.0).is_empty());
        let corner = click(r.cx(), r.y + 2.0);
        assert!(rt.process(&l, &corner, &theme, 0.0).is_empty(), "above the front card is not on it");
    }

    #[test]
    fn a_new_card_count_puts_the_row_on_its_selection() {
        let theme = Theme::default();
        let mut rt = Runtime::new();
        let eight = shelf_page(7, 8, None);
        let l = lay(&eight, 960.0, 720.0);
        assert_eq!(rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0), [Msg::Tab(0)]);
        let wrapped = shelf_page(0, 8, None);
        let l = lay(&wrapped, 960.0, 720.0);
        let mut t = 0.0;
        while rt.step(&l, &theme, t, 0.016) && t < 3.0 {
            t += 0.016;
        }
        assert_eq!(rt.carousels.values().next().unwrap().pos.value, 8.0, "it turned forward past the end");
        let seven = shelf_page(0, 7, None);
        let l = lay(&seven, 960.0, 720.0);
        rt.step(&l, &theme, t, 0.016);
        let st = rt.carousels.values().next().unwrap();
        let shown = visible_cards(st.pos.value, 7, true);
        assert_eq!(shown.last().unwrap().0, 0, "card 0 is in front, as the app says");
        assert_eq!(rt.process(&l, &input(&[Action::Activate]), &theme, t), [Msg::Press(0)]);
    }

    #[test]
    fn a_turn_and_a_press_in_one_batch_press_the_new_front_card() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        let msgs =
            rt.process(&l, &input(&[Action::Move(Dir::Right), Action::Activate, Action::Secondary]), &theme, 0.0);
        assert_eq!(msgs, [Msg::Tab(1), Msg::Press(1), Msg::Press(101)]);
    }

    #[test]
    fn turns_in_one_batch_build_on_each_other() {
        let theme = Theme::default();
        let el = shelf_page(3, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        let msgs = rt.process(&l, &input(&[Action::Move(Dir::Left), Action::Move(Dir::Right)]), &theme, 0.0);
        assert_eq!(msgs, [Msg::Tab(2), Msg::Tab(3)]);
    }

    #[test]
    fn a_drag_held_still_before_letting_go_does_not_fling() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let r = l.nodes[carousel_node(&l)].rect;
        let (x0, y) = (r.cx(), r.cy());
        let at = |p: Pointer| Input { pointer: vec![p], ..Input::default() };
        let release = |up: f64| {
            let mut rt = Runtime::new();
            rt.process(&l, &at(Pointer::Down { id: 0, x: x0, y }), &theme, 0.0);
            rt.process(&l, &at(Pointer::Move { id: 0, x: x0 - 240.0, y }), &theme, 0.1);
            rt.process(&l, &at(Pointer::Up { id: 0, x: x0 - 240.0, y }), &theme, up)
        };
        // 240 units is about one card; let go at once, the speed carries it on.
        assert_eq!(release(0.1), [Msg::Tab(3)]);
        assert_eq!(release(2.1), [Msg::Tab(1)], "after a rest it stops under the pointer");
    }

    #[test]
    fn a_scroller_inside_a_card_clips_its_content() {
        use crate::element::Size;
        let card = column([
            text("header"),
            column((0..10).map(|i| text(format!("line {i}")))).scroll().height(Size::Fixed(60.0)).fill_width(),
            text("footer"),
        ])
        .on_press(Msg::Press(0));
        let el: Element<Msg> = column([carousel(0, vec![card], Msg::Tab)]).fill();
        let l = lay(&el, 960.0, 720.0);
        let root = carousel_node(&l) + 1;
        let scroller = (root..l.nodes[root].end).find(|&k| l.nodes[k].el.scroll).unwrap();
        assert_eq!(card_clip(&l, root, root + 1), None, "the header is not clipped");
        assert_eq!(card_clip(&l, root, scroller), None, "nor the scroller itself");
        assert_eq!(card_clip(&l, root, scroller + 1), Some(l.nodes[scroller].rect));
        let last = l.nodes[scroller].end - 1;
        assert!(l.nodes[last].rect.intersect(&l.nodes[scroller].rect).is_empty(), "the last line is out of view");
    }

    #[test]
    fn a_picker_opens_on_its_option_whatever_a_menu_left() {
        let theme = Theme::default();
        let view = |sheet: u8| -> Element<Msg> {
            let body = column((0..4).map(|i| button(format!("{i}")).on_press(Msg::Press(i))));
            let overlay: Option<Element<Msg>> = match sheet {
                1 => Some(
                    crate::shell::menu("Game")
                        .item(None, "Open", Msg::Press(10))
                        .item(None, "Star", Msg::Press(11))
                        .on_back(Msg::Back)
                        .into(),
                ),
                2 => Some(
                    crate::shell::picker("Language", vec!["a".into(), "b".into(), "c".into()], 0, Msg::Tab)
                        .on_back(Msg::Back)
                        .into(),
                ),
                _ => None,
            };
            shelled(crate::shell::page("p").body(body).overlay(overlay).into())
        };
        let picked = |rt: &Runtime, l: &Layout<Msg>| {
            let i = l.index_of(rt.focus.unwrap()).unwrap();
            matches!(&l.nodes[i].el.widget, Widget::ListRow { trailing: Trailing::Radio(true), .. })
        };
        let mut rt = Runtime::new();
        let (page, menu, picker) = (view(0), view(1), view(2));
        rt.validate_focus(&lay(&page, 960.0, 720.0), 0.0);
        let l = lay(&menu, 960.0, 720.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        // Closed, then the picker opened later.
        rt.validate_focus(&lay(&page, 960.0, 720.0), 0.0);
        let l = lay(&picker, 960.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert!(picked(&rt, &l), "after the menu closed");
        rt.process(&l, &input(&[Action::Move(Dir::Down), Action::Back]), &theme, 0.0);
        let l = lay(&menu, 960.0, 720.0);
        rt.process(&l, &input(&[Action::Move(Dir::Down)]), &theme, 0.0);
        // The menu turned into the picker in one frame.
        let l = lay(&picker, 960.0, 720.0);
        rt.validate_focus(&l, 0.0);
        assert!(picked(&rt, &l), "straight from the menu");
    }

    #[test]
    fn the_wheel_over_a_carousel_scrolls_what_holds_it() {
        use crate::element::Size;
        let cards = (0..3u8)
            .map(|i| {
                column([column((0..20).map(|k| text(format!("{i}.{k}")))).scroll().height(Size::Fixed(200.0))])
                    .on_press(Msg::Press(i))
            })
            .collect();
        let el: Element<Msg> =
            column([carousel(0, cards, Msg::Tab), spacer().height(Size::Fixed(2000.0))]).scroll().fill();
        let l = lay(&el, 960.0, 720.0);
        let r = l.nodes[carousel_node(&l)].rect;
        assert_eq!(l.scroller_at(r.cx(), r.cy()), Some(0), "the page, not a card");
        let mut rt = Runtime::new();
        // The focus lands on the carousel first; then the wheel turns.
        rt.process(&l, &Input::default(), &Theme::default(), 0.0);
        let wheel =
            Input { pointer: vec![Pointer::Wheel { x: r.cx(), y: r.cy(), dx: 0.0, dy: 120.0 }], ..Input::default() };
        rt.process(&l, &wheel, &Theme::default(), 0.0);
        assert_eq!(rt.scroll[&l.nodes[0].id].target, 120.0);
        assert!(l
            .nodes
            .iter()
            .filter(|n| n.el.scroll)
            .skip(1)
            .all(|n| rt.scroll.get(&n.id).is_none_or(|s| s.target == 0.0)));
    }

    #[test]
    fn a_click_during_a_turn_picks_the_card_clicked() {
        let theme = Theme::default();
        let el = shelf_page(0, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        assert_eq!(rt.process(&l, &input(&[Action::Move(Dir::Right)]), &theme, 0.0), [Msg::Tab(1)]);
        // The app took card 1; the row has not moved yet.
        let el = shelf_page(1, 8, None);
        let l = lay(&el, 960.0, 720.0);
        let c = carousel_node(&l);
        let (r, sh) = (l.nodes[c].rect, shelf(&l, c).unwrap());
        let at = |d: f32| r.cx() + sh.places.place(d)[0] * sh.card.0 * sh.s;
        assert!(rt.process(&l, &click(at(1.0), r.cy()), &theme, 0.0).is_empty(), "card 1 is already chosen");
        assert_eq!(rt.process(&l, &click(at(2.0), r.cy()), &theme, 0.0), [Msg::Tab(2)]);
    }

    #[test]
    fn spinners_on_undrawn_carousel_cards_do_not_keep_the_screen_busy() {
        let theme = Theme::default();
        let row = |spinning: u8| -> Element<Msg> {
            let cards = (0..8u8)
                .map(|i| column(if i == spinning { vec![spinner()] } else { vec![] }).on_press(Msg::Press(i)))
                .collect();
            column([carousel(0, cards, Msg::Tab)]).fill()
        };
        let busy = |el: &Element<Msg>| {
            let l = lay(el, 960.0, 720.0);
            let mut rt = Runtime::new();
            rt.step(&l, &theme, 0.0, 0.016);
            rt.step(&l, &theme, 1.0, 0.016)
        };
        assert!(busy(&row(0)), "a spinner on the front card");
        assert!(!busy(&row(4)), "a spinner on a card out of sight");
    }

    #[test]
    fn typing_never_reaches_carousel_cards() {
        let theme = Theme::default();
        let cards =
            (0..5u8).map(|i| column([text(format!("{i}"))]).on_press(Msg::Press(i)).on_text(|_| Msg::Back)).collect();
        let el: Element<Msg> = column([carousel(0, cards, Msg::Tab)]).fill();
        let l = lay(&el, 960.0, 720.0);
        let mut rt = Runtime::new();
        let typed = Input { text: vec![crate::platform::input::TextInput::Char('a')], ..Input::default() };
        assert!(rt.process(&l, &typed, &theme, 0.0).is_empty());
    }

    #[test]
    fn theme_hash_tracks_typography_elevation_and_state_tokens() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let digest = |t: &Theme| {
            let mut h = DefaultHasher::new();
            hash_theme(t, &mut h);
            h.finish()
        };
        let base = Theme::default();
        let base_h = digest(&base);

        let mut typo = base;
        typo.typography.body_strong.weight = crate::platform::fonts::Weight::Regular;
        assert_ne!(digest(&typo), base_h, "typography weight changes hash");

        let mut elev = base;
        elev.elevation.levels[1].strength += 0.1;
        assert_ne!(digest(&elev), base_h, "elevation strength changes hash");

        let mut states = base;
        states.states.disabled = 0.5;
        assert_ne!(digest(&states), base_h, "disabled state opacity changes hash");

        for (name, edit) in [
            ("focus", (|t: &mut Theme| t.colors.focus = crate::theme::rgb(0x112233)) as fn(&mut Theme)),
            ("focus_bright", |t: &mut Theme| t.colors.focus_bright = crate::theme::rgb(0x112233)),
            ("focus_keyline", |t: &mut Theme| t.colors.focus_keyline = crate::theme::rgb(0x112233)),
            ("focus_halo", |t: &mut Theme| t.colors.focus_halo = crate::theme::rgb(0x112233)),
            ("on_focus", |t: &mut Theme| t.colors.on_focus = crate::theme::rgb(0x112233)),
            ("focus_text", |t: &mut Theme| t.colors.focus_text = crate::theme::rgb(0x112233)),
        ] {
            let mut themed = base;
            edit(&mut themed);
            assert_ne!(digest(&themed), base_h, "{name} color role changes hash");
        }
    }

    #[test]
    fn stacked_modal_scrim_only_cuts_out_surfaces_painted_after_it() {
        let theme = Theme::default();
        let dlg: Element<Msg> = crate::shell::dialog("Tall", "Body").action("OK", Msg::Press(0)).into();
        let kb: Element<Msg> = crate::keyboard::Keyboard::new("Name", "").view(|_| Msg::Back);
        let page: Element<Msg> = shelled(
            crate::shell::page("p")
                .body(button("Open").on_press(Msg::Press(0)))
                .overlay(Some(dlg))
                .overlay(Some(kb))
                .into(),
        );
        let l = lay(&page, 960.0, 720.0);
        let screen = l.nodes[0].rect;
        let mut rt = Runtime::new();
        // Settle both modals' entrance animations.
        rt.step(&l, &theme, 0.0, 0.016);
        let occluders = rt.modal_occluders(&l, screen, &theme, 5.0);
        assert_eq!(occluders.len(), 2, "both settled modals report opaque surfaces");
        let scrims: Vec<usize> =
            l.nodes.iter().enumerate().filter_map(|(i, n)| matches!(n.el.widget, Widget::Scrim).then_some(i)).collect();
        assert_eq!(scrims.len(), 2);
        let (dlg_surface_idx, dlg_rect) = (occluders[0].1, occluders[0].2);
        let (kb_surface_idx, kb_rect) = (occluders[1].1, occluders[1].2);
        assert!(scrims[0] < dlg_surface_idx && dlg_surface_idx < scrims[1] && scrims[1] < kb_surface_idx);
        // The upper keyboard scrim must not cut out the earlier dialog surface,
        // and the keyboard's rounded bottom corners must stay outside its cutout.
        assert_eq!(scrim_cutout(&occluders, scrims[1], l.nodes[scrims[1]].rect), Some(kb_rect));
        assert_ne!(scrim_cutout(&occluders, scrims[1], l.nodes[scrims[1]].rect), Some(dlg_rect));
        assert!(kb_rect.bottom() < screen.bottom() - 10.0, "rounded bottom corners stay outside cutout");

        // Carousel cards inside a modal are drawn transformed and must not act as screen-space occluders.
        let cards = (0..3u8).map(|i| crate::widgets::card(text(format!("{i}"))).on_press(Msg::Press(i))).collect();
        let modal_carousel: Element<Msg> = stack([carousel(0, cards, Msg::Tab)]).fill().modal();
        let page2: Element<Msg> =
            shelled(crate::shell::page("p").body(button("Open")).overlay(Some(modal_carousel)).into());
        let l2 = lay(&page2, 960.0, 720.0);
        rt.step(&l2, &theme, 0.0, 0.016);
        assert!(rt.modal_occluders(&l2, l2.nodes[0].rect, &theme, 5.0).is_empty());

        let lv3 = Widget::Surface {
            color: None,
            role: crate::theme::Role::Surface,
            radius: 28.0,
            elevation: 3,
            border: false,
        };
        let lv3_margin = widget_paint_margin(&lv3, &theme).unwrap();
        assert!(lv3_margin >= theme.elevation.level(3).spread * 1.35, "covers level-3 shadow reach");
        assert_eq!(widget_paint_margin(&Widget::Custom(std::rc::Rc::new(|_, _, _| {})), &theme), None);
    }

    #[test]
    fn carousel_card_clip_is_offset_once_into_card_target() {
        use crate::element::Size;
        use crate::geom::Insets;
        let mut scroller: Element<Msg> = column([text("row")]).height(Size::Fixed(80.0));
        scroller.scroll = true;
        let card_el: Element<Msg> = crate::widgets::card(scroller).width(Size::Fixed(200.0)).height(Size::Fixed(120.0));
        let cards =
            vec![crate::widgets::card(text("first")).width(Size::Fixed(200.0)).height(Size::Fixed(120.0)), card_el];
        let page: Element<Msg> =
            column([carousel(0, cards, Msg::Tab)]).padding(Insets { top: 40.0, right: 0.0, bottom: 0.0, left: 120.0 });
        let l = lay(&page, 960.0, 720.0);
        let scroll_idx = l.nodes.iter().position(|n| n.el.scroll).expect("scroller node");
        let root =
            l.ancestry(scroll_idx).skip(1).find(|&k| l.nodes[k].rect.w >= 199.0 && l.nodes[k].rect.h >= 119.0).unwrap();
        let child_idx = scroll_idx + 1;
        let card_rect = l.nodes[root].rect;
        assert!(card_rect.x > 0.0 || card_rect.y > 0.0, "card must sit at a nonzero layout origin: {card_rect:?}");

        let clip = card_clip(&l, root, child_idx).expect("scroller produces a clip");
        let origin = (CARD_PAD - card_rect.x, CARD_PAD - card_rect.y);
        let target_clip = crate::paint::combine_clip(None, clip, origin);
        assert!(
            target_clip.x >= CARD_PAD - 0.5 && target_clip.right() <= CARD_PAD + card_rect.w + 0.5,
            "{target_clip:?}"
        );
        assert!(
            target_clip.y >= CARD_PAD - 0.5 && target_clip.bottom() <= CARD_PAD + card_rect.h + 0.5,
            "{target_clip:?}"
        );
        assert!(!target_clip.is_empty());
    }

    #[test]
    fn scroll_clips_track_each_clipping_ancestors_origin() {
        let screen = Rect::new(0.0, 0.0, 640.0, 480.0);
        // Stationary scroller: a descendant's `.appear()` slide does not alter the captured clip.
        let viewport = Rect::new(0.0, 44.0, 400.0, 200.0);
        let captured = next_scroll_clip(None, viewport, (0.0, 0.0), screen);
        assert_eq!(captured, Some(viewport));

        // A scroller inside a sliding `.appear()` container moves with that container's origin.
        let slid = next_scroll_clip(None, viewport, (0.0, 24.0), screen);
        assert_eq!(slid, Some(Rect::new(0.0, 68.0, 400.0, 200.0)));

        // An inner scroller that slides inside a stationary outer scroller intersects in target space.
        let inner = next_scroll_clip(captured, Rect::new(10.0, 180.0, 300.0, 120.0), (0.0, 24.0), screen);
        assert_eq!(inner, Some(Rect::new(10.0, 204.0, 300.0, 40.0)));

        // Full-screen unshifted scroller skips the redundant scissor.
        assert_eq!(next_scroll_clip(None, screen, (0.0, 0.0), screen), None);
    }
}
