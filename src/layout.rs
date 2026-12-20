//! Lays out an element tree into rectangles, in two steps per element:
//! measure what the children want, then place them.
//!
//! The result is a flat list of [`Node`]s in tree order (parents before
//! children, so drawing in order paints children on top), with each node's
//! rectangle on screen, its clip, its layer and its subtree's extent. Hit
//! testing and focus navigation work on this list.

use crate::element::{child_id, Align, Axis, Container, Element, Id, Justify, Layer, Size, Widget};
use crate::geom::Rect;
use crate::paint::Measure;
use crate::theme::Theme;
use std::collections::HashMap;

pub struct Node<'a, M> {
    pub el: &'a Element<M>,
    pub id: Id,
    /// On screen, after scrolling.
    pub rect: Rect,
    /// The part of the screen the node may draw on.
    pub clip: Rect,
    pub parent: Option<usize>,
    /// The index of the node that starts this node's layer (0 for the root).
    pub layer: usize,
    /// The nearest scrolling ancestor.
    pub scroller: Option<usize>,
    /// One past the last node of this node's subtree.
    pub end: usize,
}

/// A scrolling container's extent along its axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInfo {
    pub axis: Axis,
    pub viewport: f32,
    pub content: f32,
}

impl ScrollInfo {
    pub fn max_offset(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }
}

pub struct Layout<'a, M> {
    pub nodes: Vec<Node<'a, M>>,
    pub scrolls: HashMap<Id, ScrollInfo>,
}

pub struct LayoutCx<'t, 'm> {
    pub theme: &'t Theme,
    pub measure: &'m mut dyn Measure,
    /// The current scroll offset of a scrolling container.
    pub offset: &'t dyn Fn(Id) -> f32,
}

pub const ROOT_ID: Id = 0x5241_5955_4900_0001;

/// Sizes by element address and width.
type Measured = HashMap<(usize, u32), (f32, f32)>;

thread_local! {
    /// Sizes measured during the current `layout` call, so nested containers
    /// measure each element once per width.
    static MEASURED: std::cell::RefCell<Option<Measured>> = const { std::cell::RefCell::new(None) };
}

/// Lays `root` out over `screen`.
pub fn layout<'a, M>(root: &'a Element<M>, screen: Rect, cx: &mut LayoutCx) -> Layout<'a, M> {
    let mut out = Layout { nodes: Vec::new(), scrolls: HashMap::new() };
    let id = root.key.map_or(ROOT_ID, |k| child_id(ROOT_ID, Some(k), 0));
    // The tree is borrowed for the whole call, so element addresses are stable keys.
    let outer = MEASURED.with(|m| m.replace(Some(HashMap::new())));
    arrange(root, screen, id, None, screen, 0, None, cx, &mut out);
    MEASURED.with(|m| m.replace(outer));
    out
}

fn clamp_w<M>(el: &Element<M>, w: f32) -> f32 {
    el.max_width.map_or(w, |m| w.min(m))
}

fn clamp_h<M>(el: &Element<M>, h: f32) -> f32 {
    el.max_height.map_or(h, |m| h.min(m))
}

/// The size `el` wants when it may be at most `max_w` wide.
pub fn measure<M>(el: &Element<M>, max_w: f32, cx: &mut LayoutCx) -> (f32, f32) {
    let key = (el as *const Element<M> as usize, max_w.to_bits());
    if let Some(size) = MEASURED.with(|m| m.borrow().as_ref().and_then(|c| c.get(&key).copied())) {
        return size;
    }
    let size = measure_uncached(el, max_w, cx);
    MEASURED.with(|m| {
        if let Some(c) = m.borrow_mut().as_mut() {
            c.insert(key, size);
        }
    });
    size
}

fn measure_uncached<M>(el: &Element<M>, max_w: f32, cx: &mut LayoutCx) -> (f32, f32) {
    let max_w = clamp_w(el, max_w).max(0.0);
    if let Widget::Carousel { card, .. } = &el.widget {
        let w = if let Size::Fixed(w) = el.width { w } else { max_w };
        let h = if let Size::Fixed(h) = el.height { h } else { card.1 * crate::widgets::CAROUSEL_ROOM };
        return (clamp_w(el, w), clamp_h(el, h));
    }
    let outer_w = match el.width {
        Size::Fixed(w) => clamp_w(el, w),
        _ => max_w,
    };
    let inner_max = (outer_w - el.padding.horizontal()).max(0.0);
    let (cw, ch) = if el.children.is_empty() {
        crate::widgets::intrinsic(&el.widget, cx.theme, cx.measure, inner_max)
    } else {
        let gaps = el.gap * el.children.len().saturating_sub(1) as f32;
        match el.container {
            Container::Flex(Axis::Row) => {
                // Heights depend on the widths the children will get, as wrapped text grows taller.
                let (widths, _) = row_widths(el, inner_max, cx);
                let mut h: f32 = 0.0;
                for (c, w) in el.children.iter().zip(&widths) {
                    let ch = match c.height {
                        Size::Fixed(v) => clamp_h(c, v),
                        _ => measure(c, *w, cx).1,
                    };
                    h = h.max(ch);
                }
                (widths.iter().sum::<f32>() + gaps, h)
            }
            Container::Flex(Axis::Column) => {
                let mut w: f32 = 0.0;
                let mut h = gaps;
                for c in &el.children {
                    let (cw, ch) = measure_child(c, inner_max, cx);
                    w = w.max(cw);
                    h += ch;
                }
                (w, h)
            }
            Container::Grid { columns } => {
                let n = columns.max(1);
                let cell = cell_width(inner_max, n, el.gap);
                let rows: Vec<f32> = el.children.chunks(n).map(|row| row_height(row, cell, cx)).collect();
                let h = rows.iter().sum::<f32>() + el.gap * rows.len().saturating_sub(1) as f32;
                (inner_max, h)
            }
            Container::Stack => {
                let mut w: f32 = 0.0;
                let mut h: f32 = 0.0;
                for c in &el.children {
                    let (cw, ch) = measure_child(c, inner_max, cx);
                    w = w.max(cw);
                    h = h.max(ch);
                }
                (w, h)
            }
        }
    };
    let pad_h = el.padding.horizontal();
    let w = match el.width {
        Size::Fixed(w) => w,
        _ => {
            let mut w = (cw + pad_h).min(max_w);
            // Guard against f32 rounding down so re-measuring at `w` gives `w - pad_h >= cw`.
            if w - pad_h < cw && w < max_w {
                w = w.next_up().min(max_w);
            }
            w
        }
    };
    let h = match el.height {
        Size::Fixed(h) => h,
        _ => ch + el.padding.vertical(),
    };
    (clamp_w(el, w), clamp_h(el, h))
}

fn measure_child<M>(c: &Element<M>, max_w: f32, cx: &mut LayoutCx) -> (f32, f32) {
    let (w, h) = measure(c, max_w, cx);
    let w = match c.width {
        Size::Fixed(v) => clamp_w(c, v),
        _ => w,
    };
    let h = match c.height {
        Size::Fixed(v) => clamp_h(c, v),
        _ => h,
    };
    (w, h)
}

/// Shares `free` space across `Fill(weight)` children, freezing children that
/// hit their maximum and redistributing the surplus to uncapped siblings.
/// Returns the remaining uncapped weight (0.0 when every Fill child is capped,
/// which leaves space for `Justify`).
fn distribute_fill<M>(
    children: &[Element<M>],
    mains: &mut [f32],
    free: f32,
    size_of: impl Fn(&Element<M>) -> Size,
    max_of: impl Fn(&Element<M>) -> Option<f32>,
) -> f32 {
    let mut active = vec![false; children.len()];
    let mut weight = 0.0f32;
    for (i, c) in children.iter().enumerate() {
        if let Size::Fill(f) = size_of(c) {
            if f > 0.0 {
                active[i] = true;
                weight += f;
            }
        }
    }
    let mut remaining = free.max(0.0);
    while weight > 0.0 {
        let pass_remaining = remaining;
        let pass_weight = weight;
        let mut clamped_any = false;
        for (i, c) in children.iter().enumerate() {
            if !active[i] {
                continue;
            }
            let Size::Fill(f) = size_of(c) else { continue };
            let share = pass_remaining * f / pass_weight;
            if let Some(limit) = max_of(c) {
                let limit = limit.max(0.0);
                if share >= limit {
                    mains[i] = limit;
                    remaining = (remaining - limit).max(0.0);
                    active[i] = false;
                    clamped_any = true;
                }
            }
        }
        if clamped_any {
            weight = children
                .iter()
                .enumerate()
                .filter_map(|(i, c)| match size_of(c) {
                    Size::Fill(f) if active[i] => Some(f),
                    _ => None,
                })
                .sum();
        } else {
            for (i, c) in children.iter().enumerate() {
                if !active[i] {
                    continue;
                }
                let Size::Fill(f) = size_of(c) else { continue };
                mains[i] = remaining * f / weight;
            }
            break;
        }
    }
    weight
}

/// The widths a row's children get in `avail`: fixed widths, then natural
/// widths, then fill children sharing what is left by weight; children that
/// do not fit shrink alike. Also returns the remaining uncapped fill weight.
fn row_widths<M>(el: &Element<M>, avail: f32, cx: &mut LayoutCx) -> (Vec<f32>, f32) {
    let mut mains = Vec::with_capacity(el.children.len());
    for c in &el.children {
        let fill = matches!(c.width, Size::Fill(_)) && !el.scroll;
        mains.push(match c.width {
            Size::Fixed(v) => clamp_w(c, v),
            _ if fill => 0.0,
            _ => measure(c, avail, cx).0,
        });
    }
    let gaps = el.gap * el.children.len().saturating_sub(1) as f32;
    let free = (avail - mains.iter().sum::<f32>() - gaps).max(0.0);
    let weight =
        if el.scroll { 0.0 } else { distribute_fill(&el.children, &mut mains, free, |c| c.width, |c| c.max_width) };
    let over = mains.iter().sum::<f32>() + gaps - avail;
    if !el.scroll && over > 0.0 {
        let flexible = |c: &Element<M>| !matches!(c.width, Size::Fixed(_));
        let shrinkable: f32 = el.children.iter().zip(&mains).filter(|(c, _)| flexible(c)).map(|(_, m)| *m).sum();
        if shrinkable > 0.0 {
            let k = ((shrinkable - over) / shrinkable).max(0.0);
            for (c, m) in el.children.iter().zip(mains.iter_mut()) {
                if flexible(c) {
                    *m *= k;
                }
            }
        }
    }
    (mains, weight)
}

fn cell_width(inner_w: f32, columns: usize, gap: f32) -> f32 {
    ((inner_w - gap * (columns.saturating_sub(1)) as f32) / columns as f32).max(0.0)
}

/// The width a grid child gets in a cell: its fixed or maximum width, at most the cell's.
fn grid_child_width<M>(c: &Element<M>, cell: f32) -> f32 {
    match c.width {
        Size::Fixed(v) => clamp_w(c, v).min(cell),
        _ => clamp_w(c, cell),
    }
}

fn row_height<M>(row: &[Element<M>], cell: f32, cx: &mut LayoutCx) -> f32 {
    row.iter()
        .map(|c| match c.height {
            Size::Fixed(h) => clamp_h(c, h),
            _ => measure(c, grid_child_width(c, cell), cx).1,
        })
        .fold(0.0, f32::max)
}

#[allow(clippy::too_many_arguments)]
fn arrange<'a, M>(
    el: &'a Element<M>,
    rect: Rect,
    id: Id,
    parent: Option<usize>,
    clip: Rect,
    layer: usize,
    scroller: Option<usize>,
    cx: &mut LayoutCx,
    out: &mut Layout<'a, M>,
) {
    let index = out.nodes.len();
    let layer = if el.layer != Layer::Normal { index } else { layer };
    out.nodes.push(Node { el, id, rect, clip, parent, layer, scroller, end: index + 1 });
    let inner = rect.inset(el.padding);
    let child_clip = if el.scroll { clip.intersect(&rect) } else { clip };
    let child_scroller = if el.scroll { Some(index) } else { scroller };
    let offset = if el.scroll { (cx.offset)(id) } else { 0.0 };

    let place = |i: usize, c: &'a Element<M>, r: Rect, cx: &mut LayoutCx, out: &mut Layout<'a, M>| {
        let cid = child_id(id, c.key, i);
        arrange(c, r, cid, Some(index), child_clip, layer, child_scroller, cx, out);
    };

    // A carousel's cards all sit at its middle at card size; the runtime
    // places them in 3D when it draws.
    if let Widget::Carousel { card, .. } = &el.widget {
        for (i, c) in el.children.iter().enumerate() {
            place(i, c, Rect::new(inner.cx() - card.0 / 2.0, inner.cy() - card.1 / 2.0, card.0, card.1), cx, out);
        }
        out.nodes[index].end = out.nodes.len();
        return;
    }
    match el.container {
        Container::Flex(axis) => {
            let row = axis == Axis::Row;
            let (main_avail, cross_avail) = if row { (inner.w, inner.h) } else { (inner.h, inner.w) };
            let n = el.children.len();
            let gaps = el.gap * n.saturating_sub(1) as f32;
            let (mains, crosses, weight) = if row {
                let (mains, weight) = row_widths(el, main_avail, cx);
                (mains, el.children.iter().map(|c| c.height).collect::<Vec<_>>(), weight)
            } else {
                let mut mains = Vec::with_capacity(n);
                let mut crosses = Vec::with_capacity(n);
                for c in &el.children {
                    let w = match c.width {
                        Size::Fixed(v) => clamp_w(c, v),
                        Size::Fill(_) => clamp_w(c, cross_avail),
                        Size::Fit => measure(c, cross_avail, cx).0.min(cross_avail),
                    };
                    let fill = matches!(c.height, Size::Fill(_)) && !el.scroll;
                    mains.push(match c.height {
                        Size::Fixed(v) => clamp_h(c, v),
                        _ if fill => 0.0,
                        _ => measure(c, w, cx).1,
                    });
                    crosses.push(Size::Fixed(w));
                }
                let free = (main_avail - mains.iter().sum::<f32>() - gaps).max(0.0);
                let weight = if el.scroll {
                    0.0
                } else {
                    distribute_fill(&el.children, &mut mains, free, |c| c.height, |c| c.max_height)
                };
                (mains, crosses, weight)
            };
            let used: f32 = mains.iter().sum::<f32>() + gaps;
            let free = (main_avail - used).max(0.0);
            let (mut pos, extra_gap) = if weight > 0.0 || el.scroll {
                (0.0, 0.0)
            } else {
                match el.justify {
                    Justify::Start => (0.0, 0.0),
                    Justify::Center => (free / 2.0, 0.0),
                    Justify::End => (free, 0.0),
                    Justify::SpaceBetween if n > 1 => (0.0, free / (n - 1) as f32),
                    Justify::SpaceBetween => (0.0, 0.0),
                }
            };
            if el.scroll {
                out.scrolls.insert(id, ScrollInfo { axis, viewport: main_avail, content: used });
            }
            pos -= offset;
            for (i, c) in el.children.iter().enumerate() {
                let main = mains[i];
                let cross = if row {
                    match crosses[i] {
                        Size::Fixed(v) => clamp_h(c, v),
                        Size::Fill(_) => clamp_h(c, cross_avail),
                        Size::Fit => measure(c, main, cx).1.min(cross_avail.max(0.0)),
                    }
                } else {
                    match crosses[i] {
                        Size::Fixed(v) => v,
                        _ => cross_avail,
                    }
                };
                let cross_pos = match el.align {
                    Align::Start => 0.0,
                    Align::Center => (cross_avail - cross) / 2.0,
                    Align::End => cross_avail - cross,
                };
                let r = if row {
                    Rect::new(inner.x + pos, inner.y + cross_pos, main, cross)
                } else {
                    Rect::new(inner.x + cross_pos, inner.y + pos, cross, main)
                };
                place(i, c, r, cx, out);
                pos += main + el.gap + extra_gap;
            }
        }
        Container::Grid { columns } => {
            let n = columns.max(1);
            let cell = cell_width(inner.w, n, el.gap);
            let mut y = 0.0;
            let mut rows = 0;
            for (r, chunk) in el.children.chunks(n).enumerate() {
                let h = row_height(chunk, cell, cx);
                for (k, c) in chunk.iter().enumerate() {
                    let i = r * n + k;
                    let w = grid_child_width(c, cell);
                    let slack = match el.align {
                        Align::Start => 0.0,
                        Align::Center => (cell - w) / 2.0,
                        Align::End => cell - w,
                    };
                    let x = inner.x + k as f32 * (cell + el.gap) + slack;
                    // The tallest child determines the row stride. Only Fill stretches to it.
                    let child_h = match c.height {
                        Size::Fit => measure(c, w, cx).1.min(h),
                        Size::Fixed(v) => clamp_h(c, v).min(h),
                        Size::Fill(_) => clamp_h(c, h),
                    };
                    let top = inner.y + y - offset + (h - child_h) * 0.5;
                    place(i, c, Rect::new(x, top, w, child_h), cx, out);
                }
                y += h + el.gap;
                rows += 1;
            }
            let content = if rows > 0 { y - el.gap } else { 0.0 };
            if el.scroll {
                out.scrolls.insert(id, ScrollInfo { axis: Axis::Column, viewport: inner.h, content });
            }
        }
        Container::Stack => {
            for (i, c) in el.children.iter().enumerate() {
                let w = match c.width {
                    Size::Fixed(v) => clamp_w(c, v),
                    Size::Fill(_) => clamp_w(c, inner.w),
                    Size::Fit => measure(c, inner.w, cx).0.min(inner.w),
                };
                let h = match c.height {
                    Size::Fixed(v) => clamp_h(c, v),
                    Size::Fill(_) => clamp_h(c, inner.h),
                    // A child taller than the stack is held to it; a scroller inside takes up the rest.
                    Size::Fit => measure(c, w, cx).1.min(inner.h),
                };
                let x = match el.align {
                    Align::Start => 0.0,
                    Align::Center => (inner.w - w) / 2.0,
                    Align::End => inner.w - w,
                };
                let y = match el.justify {
                    Justify::Start | Justify::SpaceBetween => 0.0,
                    Justify::Center => (inner.h - h) / 2.0,
                    Justify::End => inner.h - h,
                };
                place(i, c, Rect::new(inner.x + x, inner.y + y, w, h), cx, out);
            }
        }
    }
    out.nodes[index].end = out.nodes.len();
}

impl<M> Layout<'_, M> {
    /// The subtree range of the topmost modal layer, or of everything.
    pub fn active_range(&self) -> std::ops::Range<usize> {
        self.nodes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, n)| n.el.layer == Layer::Modal)
            .map_or(0..self.nodes.len(), |(i, n)| i..n.end)
    }

    /// Whether node `i` may take the focus or the pointer now.
    /// A carousel's cards are reached only through the carousel: they take
    /// neither the focus, the pointer nor typing themselves.
    pub fn reachable(&self, i: usize, range: &std::ops::Range<usize>) -> bool {
        range.contains(&i)
            && self.nodes[self.nodes[i].layer].el.layer != Layer::Toast
            && !self.hidden_by_disabled(i)
            && !self.in_carousel(i)
    }

    fn hidden_by_disabled(&self, i: usize) -> bool {
        let mut at = Some(i);
        while let Some(k) = at {
            if self.nodes[k].el.disabled {
                return true;
            }
            at = self.nodes[k].parent;
        }
        false
    }

    /// Nodes that can take the focus now.
    pub fn focusable(&self) -> Vec<usize> {
        let range = self.active_range();
        range
            .clone()
            // Out of view inside a scroller is still reachable: moving there scrolls it in.
            .filter(|&i| {
                let n = &self.nodes[i];
                n.el.takes_focus()
                    && self.reachable(i, &range)
                    && (!n.clip.is_empty() || n.scroller.is_some())
                    && !self.in_carousel(i)
            })
            .collect()
    }

    /// The node a pointer at (x, y) acts on: the topmost interactive one under it.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let range = self.active_range();
        let under = |n: &Node<M>| n.rect.contains(x, y) && n.clip.contains(x, y);
        let i = range.clone().rev().find(|&i| {
            let n = &self.nodes[i];
            (n.el.takes_focus() || n.el.on.select.is_some() || n.el.on.tap.is_some())
                && self.reachable(i, &range)
                && under(n)
                && !self.in_carousel(i)
        })?;
        // A tap target (a scrim) counts only where nothing drawn over it is.
        if self.nodes[i].el.on.tap.is_some() {
            let covered = (self.nodes[i].end..range.end)
                .any(|k| !matches!(self.nodes[k].el.widget, Widget::None) && under(&self.nodes[k]));
            if covered {
                return None;
            }
        }
        Some(i)
    }

    /// The topmost scrolling container under (x, y). Scrollers inside a
    /// carousel's cards are not where they are drawn, so the wheel passes
    /// over them to what holds the carousel.
    pub fn scroller_at(&self, x: f32, y: f32) -> Option<usize> {
        let range = self.active_range();
        range.clone().rev().find(|&i| {
            let n = &self.nodes[i];
            n.el.scroll && n.rect.contains(x, y) && n.clip.contains(x, y) && !self.in_carousel(i)
        })
    }

    /// Whether node `i` is part of a carousel's card: the carousel takes the
    /// focus and the pointer for its cards.
    pub fn in_carousel(&self, i: usize) -> bool {
        self.ancestry(i).skip(1).any(|k| matches!(self.nodes[k].el.widget, Widget::Carousel { .. }))
    }

    pub fn index_of(&self, id: Id) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// Node `i` and its ancestors, nearest first.
    pub fn ancestry(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(i), move |&k| self.nodes[k].parent)
    }

    /// Node `i` and its ancestors up to the root of its modal layer: what
    /// handles its buttons. A dialog's page does not.
    pub fn scope(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(
            Some(i),
            move |&k| {
                if self.nodes[k].el.layer == Layer::Modal {
                    None
                } else {
                    self.nodes[k].parent
                }
            },
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::platform::fonts::Weight;
    use crate::widgets::*;

    pub struct Mono;

    impl Measure for Mono {
        fn text_width(&mut self, text: &str, size: f32, _: Weight) -> f32 {
            text.chars().count() as f32 * size * 0.5
        }
    }

    pub fn lay<M>(root: &Element<M>, w: f32, h: f32) -> Layout<'_, M> {
        let theme = Theme::default();
        let no_scroll = |_| 0.0;
        let mut cx = LayoutCx { theme: &theme, measure: &mut Mono, offset: &no_scroll };
        layout(root, Rect::new(0.0, 0.0, w, h), &mut cx)
    }

    fn rect_of<M>(l: &Layout<M>, i: usize) -> Rect {
        l.nodes[i].rect
    }

    #[test]
    fn a_row_shares_free_space_by_weight() {
        let el: Element<()> =
            row([spacer().width(Size::Fixed(100.0)), spacer().width(Size::Fill(1.0)), spacer().width(Size::Fill(3.0))])
                .gap(10.0)
                .fill();
        let l = lay(&el, 520.0, 100.0);
        assert_eq!(rect_of(&l, 1), Rect::new(0.0, 0.0, 100.0, 0.0));
        assert_eq!(rect_of(&l, 2).x, 110.0);
        assert_eq!(rect_of(&l, 2).w, 100.0);
        assert_eq!(rect_of(&l, 3), Rect::new(220.0, 0.0, 300.0, 0.0));
    }

    #[test]
    fn a_column_stacks_fit_children_and_centers_them() {
        let el: Element<()> =
            column([text("abcd"), text("ab")]).gap(4.0).align(Align::Center).justify(Justify::Center).fill().pad(10.0);
        let l = lay(&el, 200.0, 200.0);
        let size = Theme::default().typography.body.size;
        let line = size * Theme::default().typography.body.line;
        let (a, b) = (rect_of(&l, 1), rect_of(&l, 2));
        assert_eq!(a.w, 4.0 * size * 0.5);
        assert_eq!(a.h, line);
        assert!((a.cx() - 100.0).abs() < 1e-3 && (b.cx() - 100.0).abs() < 1e-3);
        assert!((a.y - (100.0 - (2.0 * line + 4.0) / 2.0)).abs() < 1e-3);
        assert_eq!(b.y, a.bottom() + 4.0);
    }

    #[test]
    fn fill_width_children_span_the_column_and_wrapped_text_grows() {
        let el: Element<()> = column([text("one two three four five six").wrap().fill_width()]).fill();
        let l = lay(&el, 120.0, 400.0);
        let r = rect_of(&l, 1);
        assert_eq!(r.w, 120.0);
        let line = Theme::default().typography.body.size * Theme::default().typography.body.line;
        assert!(r.h >= line * 3.0, "{r:?}");
    }

    #[test]
    fn a_grid_makes_equal_cells_in_rows() {
        let el: Element<()> = grid(3, (0..5).map(|_| spacer().height(Size::Fixed(50.0))).collect()).gap(10.0).fill();
        let l = lay(&el, 320.0, 300.0);
        assert_eq!(rect_of(&l, 1), Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(rect_of(&l, 3), Rect::new(220.0, 0.0, 100.0, 50.0));
        assert_eq!(rect_of(&l, 4), Rect::new(0.0, 60.0, 100.0, 50.0));
        assert_eq!(rect_of(&l, 5), Rect::new(110.0, 60.0, 100.0, 50.0));
    }

    #[test]
    fn a_scroll_container_reports_its_content_and_offsets_children() {
        let el: Element<()> = column((0..10).map(|_| spacer().height(Size::Fixed(100.0)).fill_width())).scroll().fill();
        let theme = Theme::default();
        let offset = |_| 250.0;
        let mut cx = LayoutCx { theme: &theme, measure: &mut Mono, offset: &offset };
        let l = layout(&el, Rect::new(0.0, 0.0, 200.0, 300.0), &mut cx);
        let info = l.scrolls[&l.nodes[0].id];
        assert_eq!((info.viewport, info.content, info.max_offset()), (300.0, 1000.0, 700.0));
        assert_eq!(l.nodes[1].rect.y, -250.0);
        assert_eq!(l.nodes[3].rect.y, -50.0);
        // Children are clipped to the viewport.
        assert_eq!(l.nodes[1].clip, Rect::new(0.0, 0.0, 200.0, 300.0));
        assert_eq!(l.nodes[1].scroller, Some(0));
    }

    #[test]
    fn a_row_that_does_not_fit_shrinks_its_children_alike() {
        let el: Element<()> = row([text("aaaaaaaaaa"), text("aaaaaaaaaa"), spacer().width(Size::Fixed(20.0))]).fill();
        let l = lay(&el, 140.0, 100.0);
        let (a, b, c) = (rect_of(&l, 1), rect_of(&l, 2), rect_of(&l, 3));
        assert_eq!((a.w, b.w, c.w), (60.0, 60.0, 20.0));
        assert_eq!(c.right(), 140.0);
    }

    #[test]
    fn a_row_of_wrapped_text_is_as_tall_as_its_narrowed_children() {
        let words = "one two three four five six";
        let el: Element<()> =
            column([row([text(words).wrap().fill_width(), text(words).wrap().fill_width()]).fill_width(), spacer()])
                .fill();
        let l = lay(&el, 300.0, 600.0);
        let (r, a, below) = (rect_of(&l, 1), rect_of(&l, 2), rect_of(&l, 4));
        assert_eq!(a.w, 150.0);
        assert!(a.h > Theme::default().typography.body.size * 1.35 * 1.5, "{a:?}");
        assert_eq!(r.h, a.h, "the row holds its tallest child");
        assert!(below.y >= a.bottom(), "the next sibling starts below it");
    }

    #[test]
    fn a_fill_sibling_does_not_stop_an_overflowing_row_from_shrinking() {
        let el: Element<()> =
            row([text("aaaaaaaaaa"), spacer().fill_width(), spacer().width(Size::Fixed(40.0))]).fill();
        let l = lay(&el, 100.0, 100.0);
        assert!((rect_of(&l, 3).right() - 100.0).abs() < 1e-3, "the fixed child stays on screen");
        assert!((rect_of(&l, 1).w - 60.0).abs() < 1e-3);
    }

    #[test]
    fn deeply_nested_fit_rows_measure_each_element_once_per_width() {
        struct Count(usize);
        impl Measure for Count {
            fn text_width(&mut self, text: &str, size: f32, _: Weight) -> f32 {
                self.0 += 1;
                text.chars().count() as f32 * size * 0.5
            }
        }
        let mut el: Element<()> = text("x");
        for _ in 0..20 {
            el = row([el]);
        }
        let theme = Theme::default();
        let mut count = Count(0);
        let no_scroll = |_| 0.0;
        let mut cx = LayoutCx { theme: &theme, measure: &mut count, offset: &no_scroll };
        layout(&el, Rect::new(0.0, 0.0, 400.0, 100.0), &mut cx);
        assert!(count.0 < 200, "{} measurements", count.0);
    }

    #[test]
    fn grid_children_keep_their_width_limits() {
        let el: Element<()> = grid(2, vec![text("aaaa aaaa aaaa").wrap().max_width(40.0), spacer()]).fill();
        let l = lay(&el, 410.0, 400.0);
        let a = rect_of(&l, 1);
        assert_eq!(a.w, 40.0, "drawn at the width it was measured at");
        let line = Theme::default().typography.body.size * Theme::default().typography.body.line;
        assert!(a.h >= line * 2.0, "and as tall as that width needs: {a:?}");
    }

    #[test]
    fn keys_keep_ids_when_siblings_move() {
        let a: Element<()> = column([text("x").key("x")]);
        let b: Element<()> = column([text("new"), text("x").key("x")]);
        let (la, lb) = (lay(&a, 100.0, 100.0), lay(&b, 100.0, 100.0));
        assert_eq!(la.nodes[1].id, lb.nodes[2].id);
        assert_ne!(lb.nodes[1].id, lb.nodes[2].id);
    }

    #[test]
    fn hits_the_topmost_interactive_node_and_respects_modals_and_clips() {
        let el: Element<u8> = stack([
            column([button("under").on_press(1).fill_width().height(Size::Fixed(100.0))]).fill(),
            column([button("over").on_press(2).width(Size::Fixed(50.0)).height(Size::Fixed(50.0))]).fill(),
        ])
        .fill();
        let l = lay(&el, 200.0, 200.0);
        let pressed = |i: Option<usize>| i.and_then(|i| l.nodes[i].el.on.press.as_ref().map(|p| p.0));
        assert_eq!(pressed(l.hit(10.0, 10.0)), Some(2));
        assert_eq!(pressed(l.hit(100.0, 10.0)), Some(1));
        assert_eq!(pressed(l.hit(100.0, 150.0)), None);

        let modal: Element<u8> = stack([
            button("page").on_press(1).fill(),
            column([button("ok").on_press(2).width(Size::Fixed(40.0)).height(Size::Fixed(40.0))]).fill().modal(),
        ])
        .fill();
        let l = lay(&modal, 200.0, 200.0);
        let pressed = |i: Option<usize>| i.and_then(|i| l.nodes[i].el.on.press.as_ref().map(|p| p.0));
        assert_eq!(pressed(l.hit(10.0, 10.0)), Some(2));
        assert_eq!(pressed(l.hit(150.0, 150.0)), None, "the page under a modal takes no clicks");
        assert_eq!(l.focusable().len(), 1);

        let clipped: Element<u8> = column([
            button("a").on_press(1).fill_width().height(Size::Fixed(150.0)),
            button("b").on_press(2).fill_width().height(Size::Fixed(150.0)),
        ])
        .scroll()
        .fill();
        let l = lay(&clipped, 100.0, 200.0);
        let pressed = |i: Option<usize>| i.and_then(|i| l.nodes[i].el.on.press.as_ref().map(|p| p.0));
        assert_eq!(pressed(l.hit(50.0, 170.0)), Some(2));
        assert_eq!(pressed(l.hit(50.0, 250.0)), None, "outside the scroll viewport");
    }

    #[test]
    fn disabled_subtrees_take_neither_focus_nor_clicks() {
        let el: Element<u8> = column([column([button("x").on_press(1).fill_width()]).disabled(true)]).fill();
        let l = lay(&el, 100.0, 100.0);
        assert!(l.focusable().is_empty());
        assert!(l.hit(10.0, 10.0).is_none());
    }

    #[test]
    fn an_image_is_as_tall_as_its_aspect_whatever_the_file() {
        let el: Element<()> = column([
            image("missing.png"),
            image(crate::images::ImageSource::bytes("x", b"not a png")).aspect(1.0).max_width(100.0),
        ])
        .fill();
        let l = lay(&el, 320.0, 600.0);
        assert_eq!((rect_of(&l, 1).w, rect_of(&l, 1).h), (320.0, 180.0));
        assert_eq!((rect_of(&l, 2).w, rect_of(&l, 2).h), (100.0, 100.0));
    }

    #[test]
    fn a_tile_given_more_height_grows_its_cover_and_keeps_its_text_at_the_bottom() {
        let theme = Theme::default();
        let el: Element<()> = column([tile("t", crate::theme::rgb(0)).detail("d").width(Size::Fixed(200.0))]);
        let l = lay(&el, 400.0, 600.0);
        let r = rect_of(&l, 1);
        assert!((crate::widgets::tile_art_height(&theme, r.h, true) - 112.0).abs() < 1e-3, "{r:?}");
        let tall = crate::widgets::tile_art_height(&theme, r.h + 80.0, true);
        assert!((tall - 192.0).abs() < 1e-3);
    }

    #[test]
    fn grid_children_keep_their_height_limits() {
        let el: Element<()> =
            grid(2, vec![spacer().fill_height().max_height(40.0), spacer().height(Size::Fixed(200.0))]).fill();
        let l = lay(&el, 400.0, 600.0);
        assert_eq!(rect_of(&l, 1).h, 40.0);
        assert_eq!(rect_of(&l, 2).h, 200.0);
    }

    #[test]
    fn fixed_heights_keep_their_limit_everywhere() {
        let capped = || spacer().width(Size::Fixed(10.0)).height(Size::Fixed(200.0)).max_height(40.0);
        for el in [column([capped()]), row([capped()]), stack([capped()])] {
            let el: Element<()> = el.fill();
            let l = lay(&el, 400.0, 600.0);
            assert_eq!(rect_of(&l, 1).h, 40.0);
        }
        let el: Element<()> = column([column([capped()])]);
        assert_eq!(rect_of(&lay(&el, 400.0, 600.0), 1).h, 40.0, "measured at its limit too");
    }

    #[test]
    fn fixed_widths_keep_their_limit_everywhere() {
        let capped = || spacer().width(Size::Fixed(200.0)).max_width(40.0).height(Size::Fixed(10.0));
        for el in [column([capped()]), row([capped()]), stack([capped()]), grid(2, vec![capped(), spacer()])] {
            let el: Element<()> = el.fill();
            let l = lay(&el, 400.0, 600.0);
            assert_eq!(rect_of(&l, 1).w, 40.0);
        }
    }

    #[test]
    fn grid_centers_natural_heights_without_stretching_images_or_button_targets() {
        let el: Element<u8> = grid(
            4,
            vec![
                image("missing.png").aspect(2.0),
                button("OK").on_press(1),
                spacer().height(Size::Fixed(200.0)),
                spacer().fill_height(),
                text("next row"),
            ],
        )
        .gap(8.0)
        .fill();
        let l = lay(&el, 664.0, 400.0);
        let art = rect_of(&l, 1);
        let button = rect_of(&l, 2);
        assert_eq!(art, Rect::new(0.0, 60.0, 160.0, 80.0));
        assert_eq!(button.h, Theme::default().density.control_height);
        assert_eq!(button.cy(), art.cy());
        assert_eq!(l.hit(button.cx(), button.cy()), Some(2));
        assert_eq!(l.hit(button.cx(), button.y - 4.0), None);
        assert_eq!(rect_of(&l, 4).h, 200.0);
        assert_eq!(rect_of(&l, 5).y, 208.0);
    }

    #[test]
    fn grid_keeps_fixed_child_heights_inside_tall_rows() {
        let el: Element<()> =
            grid(2, vec![spacer().height(Size::Fixed(40.0)), spacer().height(Size::Fixed(200.0))]).fill();
        let l = lay(&el, 400.0, 600.0);
        assert_eq!(rect_of(&l, 1).h, 40.0);
        assert_eq!(rect_of(&l, 2).h, 200.0);
    }

    #[test]
    fn row_centers_when_fill_children_hit_max_width_and_redistributes_surplus() {
        let centered: Element<()> = row([spacer().fill_width().max_width(400.0)]).justify(Justify::Center).fill_width();
        let l = lay(&centered, 800.0, 100.0);
        assert_eq!(rect_of(&l, 1).x, 200.0);
        assert_eq!(rect_of(&l, 1).w, 400.0);

        let shared: Element<()> = column([spacer().fill_height().max_height(400.0), spacer().fill_height()]).fill();
        let l = lay(&shared, 400.0, 960.0);
        assert_eq!(rect_of(&l, 1).h, 400.0);
        assert_eq!(rect_of(&l, 2).h, 560.0);
    }

    #[test]
    fn unwrapped_multiline_text_measures_all_lines_and_toast_clamps_to_max_w() {
        let theme = Theme::default();
        let lh = theme.typography.body.size * theme.typography.body.line;
        let el: Element<()> = column([text("first\nsecond\nthird")]).fill();
        let l = lay(&el, 400.0, 400.0);
        assert!((rect_of(&l, 1).h - 3.0 * lh).abs() < 1e-3);

        let long_toast: Element<()> = Element::new(Widget::Toast("a".repeat(200)));
        let l = lay(&long_toast, 300.0, 100.0);
        assert_eq!(rect_of(&l, 0).w, 300.0);
    }

    #[test]
    fn padded_card_wrapped_text_does_not_phantom_rewrap_on_f32_roundtrip() {
        struct NonExact;
        impl Measure for NonExact {
            fn text_width(&mut self, text: &str, _: f32, _: Weight) -> f32 {
                // Choose a per-char width whose sum + 48.0 - 48.0 rounds down in f32.
                text.chars().count() as f32 * 20.824_001
            }
        }
        let el: Element<()> = column([card(text("aaaaaaaaaa").wrap())]).fill();
        let theme = Theme::default();
        let no_scroll = |_| 0.0;
        let mut cx = LayoutCx { theme: &theme, measure: &mut NonExact, offset: &no_scroll };
        let l = layout(&el, Rect::new(0.0, 0.0, 400.0, 400.0), &mut cx);
        let lh = theme.typography.body.size * theme.typography.body.line;
        assert!((rect_of(&l, 2).h - lh).abs() < 1e-3, "must stay 1 line: {:?}", rect_of(&l, 2));
    }
}
