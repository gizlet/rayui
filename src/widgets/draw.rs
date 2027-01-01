//! How each widget looks, after Gizlet's launcher.

use super::{badge_width, line_height, BADGE_H, BADGE_TEXT, CHECK_ROOM, DOT};
use crate::element::{Align, Badge, ButtonStyle, KeyFace, Trailing, Widget};
use crate::geom::Rect;
use crate::icons::{self, Icon};
use crate::images::{Fit, ImageSource, Key, ALL_CORNERS, TOP_CORNERS};
use crate::paint::Painter;
use crate::platform::fonts::Weight;
use crate::platform::status::Status;
use crate::shell::Hint;
use crate::theme::{alpha, mix, rgb, States, Type};
use raylib_sys::Color;

/// Horizontal inset of a standalone [`Widget::Slider`] track from its rect
/// edges, matching the 22 lu focused/pressed thumb halo radius.
pub(crate) const SLIDER_TRACK_INSET: f32 = 22.0;

/// What a widget needs besides its rectangle.
pub(crate) struct DrawCx<'a> {
    pub states: States,
    /// The widget's animated value: a switch's knob (0–1), the selected tab.
    pub anim: f32,
    pub status: &'a Status,
    pub hints: &'a [Hint],
    pub swap_ab: bool,
}

fn disabled(p: &Painter, c: Color, s: &States) -> Color {
    if s.disabled {
        alpha(c, p.theme.states.disabled)
    } else {
        c
    }
}

/// The overlay for hovered and pressed states, in `on` (the content color).
fn state_layer(p: &Painter, r: Rect, radius: f32, on: Color, s: &States) {
    let o = p.theme.states.opacity(&States { focused: false, ..*s });
    if o > 0.0 {
        p.rect(r.x, r.y, r.w, r.h, radius, alpha(on, o));
    }
}

fn background_hole(p: &Painter) -> Color {
    let c = p.colors();
    mix(c.background_top, c.background_bottom, 0.5)
}

pub(crate) fn draw(p: &mut Painter, w: &Widget, r: Rect, cx: &DrawCx) {
    let c = p.colors();
    let s = &cx.states;
    match w {
        Widget::None => {}
        Widget::Background => {
            p.gradient_v(r.x, r.y, r.w, r.h, c.background_top, c.background_bottom);
            // A faint glow keeps large dark areas from looking flat.
            let glow = alpha(c.primary, if c.dark { 0.09 } else { 0.1 });
            p.circle_gradient(r.cx(), r.y - r.h * 0.15, r.h.max(r.w * 0.6) * 0.95, glow, alpha(c.primary, 0.0));
        }
        Widget::Surface { color, role, radius, elevation, border } => {
            let sh = p.theme.elevation.level(*elevation);
            let fill = color.unwrap_or(c.role(*role));
            p.shadow_under_opaque(r.x, r.y, r.w, r.h, *radius, sh.spread, sh.strength, fill.a == 255);
            p.rect(r.x, r.y, r.w, r.h, *radius, fill);
            if *border {
                p.outline(r.x, r.y, r.w, r.h, *radius, 1.5, alpha(c.outline, 0.8));
            }
        }
        Widget::Scrim => p.rect(r.x, r.y, r.w, r.h, 0.0, c.scrim),
        Widget::Text { text, style, size, role, color, wrap, align } => {
            let st = size.unwrap_or(p.theme.text(*style));
            let col = disabled(p, color.unwrap_or(c.role(*role)), s);
            let lh = st.size * st.line;
            let lines = if *wrap {
                p.wrap(text, r.w + 0.5, st.size, st.weight)
            } else {
                text.split('\n').map(|line| p.fit(line, r.w + 0.5, st.size, st.weight)).collect()
            };
            let block_h = lh * lines.len().max(1) as f32;
            let y0 = if !*wrap && r.h > block_h { r.y + (r.h - block_h) * 0.5 } else { r.y };
            for (i, line) in lines.iter().enumerate() {
                let cy = y0 + lh * (i as f32 + 0.5);
                match align {
                    Align::Start => p.text_mid(line, r.x, cy, st.size, st.weight, col),
                    Align::Center => p.text_center(line, r.cx(), cy, st.size, st.weight, col),
                    Align::End => p.text_right(line, r.right(), cy, st.size, st.weight, col),
                };
            }
        }
        Widget::Icon { icon, size, role, color, badge } => {
            let col = disabled(p, color.unwrap_or(c.role(*role)), s);
            icon.draw(p, r.cx(), r.cy(), *size, col, background_hole(p));
            if let Some(b) = badge {
                corner_badge(p, b, Rect::new(r.cx() - size / 2.0, r.cy() - size / 2.0, *size, *size), s);
            }
        }
        Widget::Button { label, icon, style, badge } => button(p, r, label, *icon, *style, badge.as_ref(), s),
        Widget::ListRow { label, detail, icon, trailing, accent, badge } => {
            list_row(p, r, label, detail.as_deref(), *icon, trailing, accent.map(|a| c.role(a)), badge.as_ref(), cx)
        }
        Widget::Chip { label, selected, icon } => chip(p, r, label, *selected, *icon, s),
        // The runtime draws a carousel's cards.
        Widget::Carousel { .. } => {}
        Widget::SegmentBar => {
            p.outline(r.x, r.y, r.w, r.h, r.h / 2.0, 1.5, disabled(p, c.outline, s));
        }
        Widget::Segment { labels, index, selected } => {
            segment(p, r, labels.get(*index).map_or("", |l| l.as_str()), *selected, s)
        }
        Widget::Section(label) => {
            let st = p.theme.text(Type::Label);
            let pad = p.theme.density.padding * 0.2;
            let label = p.fit(label, (r.w - pad * 2.0).max(0.0), st.size, Weight::Bold);
            p.text_mid(&label, r.x + pad, r.bottom() - st.size * 1.1, st.size, Weight::Bold, c.on_surface_variant);
        }
        Widget::Switch(_) => {
            let (sw, sh) = (60.0, 34.0);
            let x = r.cx() - sw / 2.0;
            if s.focused {
                p.focus_ring(x, r.cy() - sh / 2.0, sw, sh, sh / 2.0, s.pop);
            }
            switch(p, x, r.cy(), cx.anim, s);
        }
        Widget::Slider { value } => {
            slider(p, r.x + SLIDER_TRACK_INSET, r.cy(), (r.w - 2.0 * SLIDER_TRACK_INSET).max(0.0), *value, s)
        }
        Widget::Progress { value, role } => {
            let h = r.h.min(14.0);
            let y = r.cy() - h / 2.0;
            let fill_c = c.role(*role);
            if *value > 0.0 && r.w > 0.0 {
                let fill_w = (r.w * value).max(h).min(r.w);
                if fill_c.a == 255 && fill_w >= h {
                    // Start the inactive track inside the opaque fill so its grey
                    // edge never bleeds around the bright left semicircle.
                    let tx = r.x + fill_w - h;
                    if r.x + r.w > tx + 0.5 {
                        p.rect(tx, y, r.x + r.w - tx, h, h / 2.0, alpha(c.outline, 0.9));
                    }
                } else {
                    p.rect(r.x, y, r.w, h, h / 2.0, alpha(c.outline, 0.9));
                }
                p.rect(r.x, y, fill_w, h, h / 2.0, fill_c);
            } else {
                p.rect(r.x, y, r.w, h, h / 2.0, alpha(c.outline, 0.9));
            }
        }
        Widget::Spinner => icons::spinner(p, r.cx(), r.cy(), r.w.min(r.h) * 0.4, 4.0, c.primary),
        Widget::Tile { title, subtitle, color, icon, badge, image } => {
            tile(p, r, title, subtitle.as_deref(), *color, *icon, badge.as_ref(), image.as_ref(), s)
        }
        Widget::Image { src, fit, radius, .. } => {
            let radius = radius.unwrap_or(p.theme.shape.medium);
            let px = p.scale * p.dpi;
            let key = Key::new(src, r.w, r.h, px, radius, ALL_CORNERS, *fit);
            let tex = p.images.get(&key);
            if tex.is_none() || *fit == Fit::Contain || s.disabled {
                p.rect(r.x, r.y, r.w, r.h, radius, disabled(p, c.surface_variant, s));
            }
            if let Some(tex) = tex {
                p.texture(tex, r.x, r.y, r.w, r.h, disabled(p, rgb(0xffffff), s));
            }
        }
        Widget::TabBar => p.rect(r.x, r.y, r.w, r.h, r.h / 2.0, alpha(c.surface_variant, 0.7)),
        Widget::Tab { label, .. } => tab(p, r, label, cx.anim, s),
        Widget::Swatch { color, label, detail } => {
            let radius = p.theme.shape.medium;
            let block = 74.0;
            p.shadow(r.x, r.y, r.w, block, radius, 4.0, 0.4);
            p.rect(r.x, r.y, r.w, block, radius, *color);
            p.outline(r.x, r.y, r.w, block, radius, 1.5, alpha(c.outline, 0.7));
            let lh = line_height(&p.theme, Type::BodyStrong);
            let st = p.theme.text(Type::BodyStrong);
            let text_w = (r.w - 4.0).max(0.0);
            let name = p.fit(label, text_w, st.size, st.weight);
            p.text_mid(&name, r.x + 2.0, r.y + block + lh * 0.5, st.size, st.weight, c.on_surface);
            let cap = p.theme.text(Type::Caption);
            let detail = p.fit(detail, text_w, cap.size, cap.weight);
            p.text_mid(&detail, r.x + 2.0, r.y + block + lh * 1.5, cap.size, cap.weight, c.on_surface_variant);
        }
        Widget::Divider => p.rect(r.x, r.cy() - 0.75, r.w, 1.5, 0.0, mix(c.outline, c.background_bottom, 0.2)),
        Widget::Key { face, accent, active } => key(p, r, face, *accent, *active, s),
        Widget::Field { text, placeholder, masked, cursor } => {
            let radius = p.theme.shape.medium;
            p.rect(r.x, r.y, r.w, r.h, radius, c.surface_variant);
            if s.focused {
                p.focus_ring(r.x, r.y, r.w, r.h, radius, s.pop);
            }
            let st = p.theme.text(Type::Body);
            let pad = p.theme.density.padding;
            let shown = if *masked { "•".repeat(text.chars().count()) } else { text.clone() };
            let max_tw = (r.w - pad * 2.0).max(0.0);
            let tw = if shown.is_empty() {
                let ph = p.fit(placeholder, max_tw, st.size, st.weight);
                p.text_mid(&ph, r.x + pad, r.cy(), st.size, st.weight, c.faint);
                0.0
            } else {
                // The end of long text stays in view, where the typing happens.
                let mut visible = shown.clone();
                while p.measure(&visible, st.size, st.weight) > (max_tw - 6.0).max(0.0) && !visible.is_empty() {
                    visible.remove(0);
                }
                p.text_mid(&visible, r.x + pad, r.cy(), st.size, st.weight, c.on_surface)
            };
            if *cursor && (p.time * 2.0) as i64 % 2 == 0 {
                p.rect(r.x + pad + tw + 2.0, r.cy() - st.size * 0.6, 2.5, st.size * 1.2, 1.0, c.primary);
            }
        }
        Widget::Toast(t) => {
            let radius = r.h / 2.0;
            let pad = p.theme.density.padding;
            let lead = 24.0;
            p.shadow(r.x, r.y, r.w, r.h, radius, 14.0, 1.0);
            p.rect(r.x, r.y, r.w, r.h, radius, c.surface_variant);
            p.circle(r.x + pad + 6.0, r.cy(), 6.0, c.primary);
            let st = p.theme.text(Type::Body);
            let shown = p.fit(t, (r.w - pad * 2.0 - lead).max(0.0), st.size, st.weight);
            p.text_mid(&shown, r.x + pad + lead, r.cy(), st.size, st.weight, c.on_surface);
        }
        Widget::StatusBar => status_bar(p, r, cx.status),
        Widget::HintBar => hint_bar(p, r, cx),
        Widget::Custom(f) => {
            let suspended = p.suspend_pass();
            f(p, r, s);
            p.resume_pass(suspended);
        }
    }
}

fn button(
    p: &mut Painter,
    r: Rect,
    label: &str,
    icon: Option<Icon>,
    style: ButtonStyle,
    badge: Option<&Badge>,
    s: &States,
) {
    let c = p.colors();
    let radius = r.h / 2.0;
    let (bg, fg) = match style {
        ButtonStyle::Filled => (Some(c.primary), c.on_primary),
        ButtonStyle::Tonal => (Some(c.surface_variant), c.on_surface),
        ButtonStyle::Outlined | ButtonStyle::Text => (None, c.primary),
        ButtonStyle::Danger => (Some(c.error), rgb(0xffffff)),
    };
    if s.focused {
        p.focus_ring(r.x, r.y, r.w, r.h, radius, s.pop);
    }
    if let Some(bg) = bg {
        if style != ButtonStyle::Tonal {
            p.shadow(r.x, r.y, r.w, r.h, radius, 4.0, 0.35);
        }
        p.rect(r.x, r.y, r.w, r.h, radius, disabled(p, bg, s));
    }
    if style == ButtonStyle::Outlined {
        p.outline(r.x, r.y, r.w, r.h, radius, 2.0, disabled(p, alpha(c.outline, 1.0), s));
    }
    state_layer(p, r, radius, fg, s);
    let fg = disabled(p, fg, s);
    let hole = bg.unwrap_or(background_hole(p));
    if label.is_empty() {
        // An icon button: the icon in the middle, a badge on its corner.
        let size = 28.0;
        if let Some(i) = icon {
            i.draw(p, r.cx(), r.cy(), size, fg, hole);
        }
        if let Some(b) = badge {
            corner_badge(p, b, Rect::new(r.cx() - size / 2.0, r.cy() - size / 2.0, size, size), s);
        }
        return;
    }
    // Icon, label and badge are one group, centred, so the padding before the
    // label equals the padding after the badge.
    let st = p.theme.text(Type::Label);
    let iw = if icon.is_some() { st.size + 10.0 } else { 0.0 };
    let bw = badge.map_or(0.0, |b| badge_width(p, b) + 8.0);
    // The button was sized for the label; leave slack so rounding between
    // measuring and drawing never shortens it. The group stays centred.
    let pad_x = (r.h * 0.6).min(p.theme.density.padding * 2.0);
    let label = p.fit(label, (r.w - pad_x - iw - bw).max(0.0), st.size, st.weight);
    let lw = p.measure(&label, st.size, st.weight);
    let x = r.cx() - (iw + lw + bw) / 2.0;
    if let Some(i) = icon {
        i.draw(p, x + st.size / 2.0, r.cy(), st.size * 1.1, fg, hole);
    }
    p.text_mid(&label, x + iw, r.cy(), st.size, st.weight, fg);
    if let Some(b) = badge {
        inline_badge(p, b, x + iw + lw + 8.0, r.cy(), s);
    }
}

/// A badge with its left edge at `x`, centred on `cy`.
fn inline_badge(p: &mut Painter, b: &Badge, x: f32, cy: f32, s: &States) {
    let c = p.colors();
    let fill = disabled(p, c.error, s);
    match b {
        Badge::Dot => p.circle(x + DOT / 2.0, cy, DOT / 2.0, fill),
        Badge::Text(t) => {
            let w = badge_width(p, b);
            p.rect(x, cy - BADGE_H / 2.0, w, BADGE_H, BADGE_H / 2.0, fill);
            p.text_center(t, x + w / 2.0, cy, BADGE_TEXT, Weight::Bold, disabled(p, rgb(0xffffff), s));
        }
    }
}

/// A badge over the top right corner of an icon's box: its centre is 15% of
/// the box in from that corner.
fn corner_badge(p: &mut Painter, b: &Badge, icon: Rect, s: &States) {
    let (cx, cy) = (icon.right() - icon.w * 0.15, icon.y + icon.h * 0.15);
    let w = badge_width(p, b);
    inline_badge(p, b, cx - w / 2.0, cy, s);
}

/// A leading check or icon and a label, centred as one group in `r`.
#[allow(clippy::too_many_arguments)]
fn check_and_label(
    p: &mut Painter,
    r: Rect,
    label: &str,
    check: bool,
    icon: Option<Icon>,
    fg: Color,
    hole: Color,
    s: &States,
) {
    let c = p.colors();
    let st = p.theme.text(Type::Label);
    let lead = if check || icon.is_some() { CHECK_ROOM } else { 0.0 };
    let label = p.fit(label, (r.w - lead - 20.0).max(0.0), st.size, st.weight);
    let lw = p.measure(&label, st.size, st.weight);
    let x = r.cx() - (lead + lw) / 2.0;
    if check {
        icons::check(p, x + 10.0, r.cy(), 20.0, disabled(p, c.primary, s));
    } else if let Some(i) = icon {
        i.draw(p, x + 10.0, r.cy(), 20.0, fg, hole);
    }
    p.text_mid(&label, x + lead, r.cy(), st.size, st.weight, fg);
}

/// A filter chip: outlined when off; tinted, checked and brighter when on.
fn chip(p: &mut Painter, r: Rect, label: &str, selected: bool, icon: Option<Icon>, s: &States) {
    let c = p.colors();
    let radius = r.h / 2.0;
    if s.focused {
        p.focus_ring(r.x, r.y, r.w, r.h, radius, s.pop);
    }
    let hole = if selected {
        p.rect(r.x, r.y, r.w, r.h, radius, disabled(p, alpha(c.primary, 0.22), s));
        mix(background_hole(p), c.primary, 0.22)
    } else {
        p.outline(r.x, r.y, r.w, r.h, radius, 1.5, disabled(p, c.outline, s));
        background_hole(p)
    };
    state_layer(p, r, radius, c.on_surface, s);
    let fg = disabled(p, if selected { c.on_surface } else { c.on_surface_variant }, s);
    check_and_label(p, r, label, selected, icon, fg, hole, s);
}

/// One segment of a segmented button: a pill inside the track.
fn segment(p: &mut Painter, r: Rect, label: &str, selected: bool, s: &States) {
    let c = p.colors();
    let radius = r.h / 2.0;
    if selected {
        p.rect(r.x, r.y, r.w, r.h, radius, disabled(p, alpha(c.primary, 0.22), s));
    }
    if s.focused {
        p.focus_ring(r.x, r.y, r.w, r.h, radius, s.pop);
    }
    state_layer(p, r, radius, c.on_surface, s);
    let fg = disabled(p, if selected { c.on_surface } else { c.on_surface_variant }, s);
    check_and_label(p, r, label, selected, None, fg, background_hole(p), s);
}

fn switch(p: &Painter, x: f32, cy: f32, t: f32, s: &States) {
    let c = p.colors();
    let (w, h) = (60.0, 34.0);
    let off = mix(c.outline, c.on_surface_variant, 0.35);
    p.rect(x, cy - h / 2.0, w, h, h / 2.0, disabled(p, mix(off, c.primary, t), s));
    let kx = x + h / 2.0 + (w - h) * t;
    p.circle(kx, cy, h / 2.0 - 4.0, disabled(p, rgb(0xffffff), s));
}

fn slider(p: &mut Painter, x: f32, cy: f32, w: f32, v: f32, s: &States) {
    let w = w.max(0.0);
    let c = p.colors();
    let fill_w = w * v;
    let fill_c = disabled(p, c.primary, s);
    if fill_c.a == 255 && fill_w >= 8.0 {
        let tx = x + fill_w - 8.0;
        if x + w > tx + 0.5 {
            p.rect(tx, cy - 4.0, x + w - tx, 8.0, 4.0, alpha(c.outline, 0.9));
        }
    } else {
        p.rect(x, cy - 4.0, w, 8.0, 4.0, alpha(c.outline, 0.9));
    }
    p.rect(x, cy - 4.0, fill_w, 8.0, 4.0, fill_c);
    let kx = x + fill_w;
    if s.focused || s.pressed {
        p.circle(kx, cy, 22.0, alpha(p.focus_color(), 0.2));
    }
    let knob_r = if s.focused || s.pressed { 14.0 } else { 11.0 };
    if s.focused && c.focus_keyline != c.background_bottom {
        p.circle(kx, cy, knob_r + 1.5, disabled(p, c.focus_keyline, s));
    }
    let knob = if s.focused { p.focus_color() } else { c.on_surface };
    p.circle(kx, cy, knob_r, disabled(p, knob, s));
    p.circle(kx, cy, 5.0, if s.focused { c.on_focus } else { c.surface_variant });
}

#[allow(clippy::too_many_arguments)]
fn list_row(
    p: &mut Painter,
    r: Rect,
    label: &str,
    detail: Option<&str>,
    icon: Option<Icon>,
    trailing: &Trailing,
    accent: Option<Color>,
    badge: Option<&Badge>,
    cx: &DrawCx,
) {
    let c = p.colors();
    let s = &cx.states;
    let d = p.theme.density;
    let radius = p.theme.shape.medium;
    // The highlight is inset 7 on every side; at rest the focus ring around it
    // reaches the row's edge, so scrollers and sheets do not clip it.
    let block = r.grow(-7.0);
    if s.focused {
        p.rect(block.x, block.y, block.w, block.h, radius, c.surface_variant);
        p.focus_ring(block.x, block.y, block.w, block.h, radius, s.pop);
    } else if s.hovered || s.pressed {
        let a = if s.pressed { 1.0 } else { 0.7 };
        p.rect(block.x, block.y, block.w, block.h, radius, alpha(c.surface_variant, a));
    } else {
        p.rect(r.x + d.padding, r.bottom() - 1.0, r.w - d.padding * 2.0, 1.0, 0.0, alpha(c.outline, 0.6));
    }
    let hole = if s.focused || s.hovered { c.surface_variant } else { background_hole(p) };
    let cy = r.cy();
    let mut lx = r.x + d.padding;
    if let Some(i) = icon {
        i.draw(p, lx + 14.0, cy, 28.0, disabled(p, accent.unwrap_or(c.on_surface), s), hole);
        lx += 46.0;
    }
    let right = r.right() - d.padding;
    let body = p.theme.text(Type::Body);
    let cap = p.theme.text(Type::Caption);
    let text_c = disabled(p, accent.unwrap_or(c.on_surface), s);
    // The trailing control's visual width from `right`, so the badge and label stop cleanly short of it.
    let bw = badge.map_or(0.0, |b| badge_width(p, b) + 12.0);
    let gap = if badge.is_some() { 12.0 } else { 16.0 };
    let available = (right - lx - bw - gap).max(0.0);
    // Reserve a short label before spending the rest on values, arrows or the slider.
    let value_room = (available - 40.0).max(0.0);
    let value_max = (r.w * 0.45).max(0.0).min(value_room);
    let slider_w = (r.w * 0.42).min(340.0);
    let slider_text_max = (r.w * 0.18).clamp(48.0, 120.0).min((value_room - slider_w - 22.0).max(0.0));
    let slider_fit = match trailing {
        Trailing::Slider(_, Some(t)) => {
            Some(p.fit(t, slider_text_max, cap.size + 2.0, Weight::Regular)).filter(|v| !v.is_empty())
        }
        _ => None,
    };
    let choice_fit = match trailing {
        Trailing::Choice(v) => Some(p.fit(v, value_max.min((value_room - 44.0).max(0.0)), body.size, Weight::Bold)),
        _ => None,
    };
    let tw = match trailing {
        Trailing::None => 0.0,
        Trailing::Chevron => 18.0,
        Trailing::Check(_) | Trailing::Radio(_) | Trailing::Spinner => 24.0,
        Trailing::Switch(_) => 60.0,
        Trailing::Slider(..) => {
            let label_w = slider_fit.as_deref().map_or(22.0, |t| p.measure(t, cap.size + 2.0, Weight::Regular) + 22.0);
            slider_w + label_w
        }
        Trailing::Value(v) => p.measure(v, body.size, body.weight).min(value_max),
        Trailing::Choice(_) => {
            let vw = choice_fit.as_deref().map_or(0.0, |v| p.measure(v, body.size, Weight::Bold));
            vw + 44.0
        }
    };
    let label_w = (right - lx - tw - bw - if tw > 0.0 { gap } else { 0.0 }).max(0.0);
    let (label_cy, detail_cy) = match detail {
        Some(_) => (cy - cap.size * 0.62, cy + body.size * 0.62),
        None => (cy, cy),
    };
    let label = p.fit(label, label_w, body.size, body.weight);
    p.text_mid(&label, lx, label_cy, body.size, body.weight, text_c);
    if let Some(dt) = detail {
        let dt = p.fit(dt, label_w, cap.size, cap.weight);
        p.text_mid(&dt, lx, detail_cy, cap.size, cap.weight, disabled(p, c.on_surface_variant, s));
    }
    if let Some(b) = badge {
        // Left of the trailing control, 12 from it.
        let w = badge_width(p, b);
        let gap = if tw > 0.0 { 12.0 } else { 0.0 };
        inline_badge(p, b, right - tw - gap - w, cy, s);
    }
    match trailing {
        Trailing::None => {}
        Trailing::Chevron => icons::chevron(p, right - 8.0, cy, 22.0, true, alpha(c.on_surface_variant, 0.8)),
        Trailing::Value(v) => {
            let v = p.fit(v, value_max, body.size, body.weight);
            p.text_right(&v, right, cy, body.size, body.weight, disabled(p, c.on_surface_variant, s));
        }
        Trailing::Switch(_) => switch(p, right - 60.0, cy, cx.anim, s),
        Trailing::Slider(v, _) => {
            let bx = right - slider_w;
            if let Some(t) = slider_fit.as_deref() {
                p.text_right(t, bx - 22.0, cy, cap.size + 2.0, Weight::Regular, c.on_surface_variant);
            }
            slider(p, bx, cy, (slider_w - 12.0).max(0.0), *v, s);
        }
        Trailing::Choice(_) => {
            let v = choice_fit.as_deref().unwrap_or("");
            let vw = p.measure(v, body.size, Weight::Bold);
            p.text_mid(v, right - 22.0 - vw, cy, body.size, Weight::Bold, disabled(p, c.primary, s));
            if s.focused || s.hovered {
                icons::chevron(p, right - 22.0 - vw - 16.0, cy, 18.0, false, c.on_surface_variant);
                icons::chevron(p, right - 6.0, cy, 18.0, true, c.on_surface_variant);
            }
        }
        Trailing::Check(on) => {
            if *on {
                icons::check(p, right - 12.0, cy, 24.0, disabled(p, c.primary, s));
            }
        }
        Trailing::Radio(on) => {
            let col = if *on { c.primary } else { c.on_surface_variant };
            p.ring(right - 12.0, cy, 9.5, 12.0, 0.0, 360.0, disabled(p, col, s));
            if *on {
                p.circle(right - 12.0, cy, 6.0, disabled(p, c.primary, s));
            }
        }
        Trailing::Spinner => icons::spinner(p, right - 12.0, cy, 11.0, 3.0, c.primary),
    }
}

#[allow(clippy::too_many_arguments)]
fn tile(
    p: &mut Painter,
    r: Rect,
    title: &str,
    subtitle: Option<&str>,
    color: Color,
    icon: Option<Icon>,
    badge: Option<&Badge>,
    image: Option<&ImageSource>,
    s: &States,
) {
    let c = p.colors();
    let radius = p.theme.shape.large;
    // The art takes whatever height the title and subtitle leave, so a tile
    // given more than it asked for (a carousel card) gets a taller cover.
    let text_h = super::tile_text_height(&p.theme, subtitle.is_some());
    // The cover is prepared at the tile's resting size, so the focus pop
    // only stretches it.
    let cover = image.and_then(|src| {
        let px = p.scale * p.dpi;
        let key = Key::new(src, r.w, (r.h - text_h).max(1.0), px, radius, TOP_CORNERS, Fit::Cover);
        p.images.get(&key)
    });
    let grow = s.pop * 3.0 + if s.focused { 3.0 } else { 0.0 };
    let r = r.grow(grow);
    if s.focused {
        p.focus_ring(r.x, r.y, r.w, r.h, radius, s.pop);
    }
    let fill = if s.hovered || s.focused { c.surface_variant } else { c.surface };
    p.shadow_under_opaque(r.x, r.y, r.w, r.h, radius, if s.focused { 12.0 } else { 6.0 }, 0.7, fill.a == 255);
    let art_h = super::tile_art_height(&p.theme, r.h, subtitle.is_some());
    let art_color = disabled(p, color, s);
    let opaque_art = art_h > radius + 1.0 && !s.disabled && (cover.is_some() || art_color.a == 255);
    if opaque_art {
        // Draw the bottom info strip (tucked 1 lu under the art edge) so the
        // grey card body never bleeds around the top rounded corners. When a
        // cover texture is shown, keep a 1 lu inset backing behind it in case
        // the cover PNG itself has transparent areas.
        let overlap = 1.0f32.min((art_h - radius).max(0.0));
        p.rect_bottom_rounded(r.x, r.y + art_h - overlap, r.w, r.h - art_h + overlap, radius, fill);
        if cover.is_some() && r.w > 2.0 && art_h > 2.0 {
            p.rect_top_rounded(r.x + 1.0, r.y + 1.0, r.w - 2.0, art_h - 1.0, (radius - 1.0).max(0.0), fill);
        }
    } else {
        p.rect(r.x, r.y, r.w, r.h, radius, fill);
    }
    if let Some(tex) = cover {
        p.texture(tex, r.x, r.y, r.w, art_h, disabled(p, rgb(0xffffff), s));
    } else if art_h > 0.0 {
        p.rect_top_rounded(r.x, r.y, r.w, art_h, radius.min(art_h), art_color);
        let glow = alpha(rgb(0xffffff), 0.12);
        let gr = (art_h * 0.45).min(r.w * 0.3);
        p.circle_gradient(r.x + r.w - gr - 4.0, r.y + gr + 4.0, gr, glow, alpha(rgb(0xffffff), 0.0));
        if let Some(i) = icon {
            let size = (art_h * 0.42).min(r.w * 0.24);
            i.draw(p, r.cx(), r.y + art_h / 2.0, size, alpha(rgb(0xffffff), 0.92), color);
        }
    }
    match badge {
        Some(Badge::Text(b)) => {
            let st = p.theme.text(Type::Caption);
            let b = p.fit(b, (r.w - 40.0).max(0.0), st.size, Weight::Bold);
            let bw = p.measure(&b, st.size, Weight::Bold) + 20.0;
            let (bx, by) = (r.right() - bw - 10.0, r.y + 10.0);
            p.rect(bx, by, bw, st.size + 12.0, (st.size + 12.0) / 2.0, alpha(rgb(0x000000), 0.45));
            p.text_center(&b, bx + bw / 2.0, by + (st.size + 12.0) / 2.0, st.size, Weight::Bold, rgb(0xffffff));
        }
        Some(Badge::Dot) => p.circle(r.right() - 16.0, r.y + 16.0, DOT / 2.0, disabled(p, c.error, s)),
        None => {}
    }
    state_layer(p, r, radius, c.on_surface, &States { hovered: false, ..*s });
    let pad = 14.0;
    let bs = p.theme.text(Type::BodyStrong);
    let lh = line_height(&p.theme, Type::BodyStrong);
    let t = p.fit(title, r.w - pad * 2.0, bs.size, bs.weight);
    let ty = r.y + art_h + 12.0 + lh / 2.0;
    p.text_mid(&t, r.x + pad, ty, bs.size, bs.weight, disabled(p, c.on_surface, s));
    if let Some(sub) = subtitle {
        let cap = p.theme.text(Type::Caption);
        let cap_lh = line_height(&p.theme, Type::Caption);
        let sub = p.fit(sub, r.w - pad * 2.0, cap.size, cap.weight);
        p.text_mid(&sub, r.x + pad, r.y + art_h + 12.0 + lh + cap_lh / 2.0, cap.size, cap.weight, c.on_surface_variant);
    }
}

/// One tab; `on` (0–1) fades its highlight in as it becomes the selected one.
fn tab(p: &mut Painter, r: Rect, label: &str, on: f32, s: &States) {
    let c = p.colors();
    let radius = r.h / 2.0;
    p.rect(r.x, r.y, r.w, r.h, radius, alpha(c.primary, on));
    if on < 0.5 {
        state_layer(p, r, radius, c.on_surface, s);
    }
    let st = p.theme.text(Type::Label);
    let col = mix(c.on_surface_variant, c.on_primary, on);
    let l = p.fit(label, r.w - 12.0, st.size, st.weight);
    p.text_center(&l, r.cx(), r.cy(), st.size, st.weight, disabled(p, col, s));
}

fn key_colors(p: &Painter, face: &KeyFace, accent: bool, active: bool, s: &States) -> (Color, Color) {
    let c = p.colors();
    let bg = if s.focused {
        p.focus_color()
    } else if accent {
        alpha(c.primary, 0.85)
    } else if matches!(face, KeyFace::Icon(_)) {
        c.surface_variant
    } else if c.dark {
        alpha(rgb(0xffffff), 0.08)
    } else {
        rgb(0xe9ecf1)
    };
    let fg = if s.focused {
        c.on_focus
    } else if accent {
        c.on_primary
    } else if active {
        c.primary
    } else {
        c.on_surface
    };
    (bg, fg)
}

pub(crate) fn key_bg(p: &Painter, r: Rect, face: &KeyFace, accent: bool, active: bool, s: &States) {
    let c = p.colors();
    let radius = p.theme.shape.medium - 2.0;
    let (bg, fg) = key_colors(p, face, accent, active, s);
    p.rect(r.x, r.y, r.w, r.h, radius, bg);
    if s.focused && c.focus_keyline != c.background_bottom {
        p.outline(r.x, r.y, r.w, r.h, radius, 1.5, c.focus_keyline);
    }
    state_layer(p, r, radius, fg, s);
}

pub(crate) fn key_face(p: &mut Painter, r: Rect, face: &KeyFace, accent: bool, active: bool, s: &States) {
    let (bg, fg) = key_colors(p, face, accent, active, s);
    match face {
        KeyFace::Text(t) => {
            let size = if t.chars().count() == 1 { 28.0 } else { 22.0 };
            let weight = if t.chars().count() == 1 { Weight::Regular } else { Weight::Bold };
            p.text_center(t, r.cx(), r.cy(), size, weight, fg);
        }
        KeyFace::Icon(i) => i.draw(p, r.cx(), r.cy(), 28.0, fg, bg),
    }
}

fn key(p: &mut Painter, r: Rect, face: &KeyFace, accent: bool, active: bool, s: &States) {
    key_bg(p, r, face, accent, active, s);
    key_face(p, r, face, accent, active, s);
}

fn status_bar(p: &mut Painter, r: Rect, status: &Status) {
    let c = p.colors();
    let cy = r.cy();
    let mut x = r.right();
    if let Some(b) = &status.battery {
        let h = 18.0;
        x -= h * 2.0 + 6.0;
        let fill = if b.charging {
            c.success
        } else if b.percent <= 15 {
            c.error
        } else {
            c.on_surface
        };
        icons::battery(p, x, cy, h, b.percent, b.charging, c.on_surface, fill);
        let label = format!("{}%", b.percent);
        x -= p.measure(&label, 22.0, Weight::Regular) + 10.0;
        p.text_mid(&label, x, cy, 22.0, Weight::Regular, c.on_surface_variant);
        x -= 24.0;
    }
    let time = status.time_text();
    x -= p.measure(&time, 28.0, Weight::Display);
    p.text_mid(&time, x, cy, 28.0, Weight::Display, c.on_surface);
}

fn hint_bar(p: &mut Painter, r: Rect, cx: &DrawCx) {
    let c = p.colors();
    let margin = p.theme.density.margin;
    p.rect(r.x + margin * 0.5, r.y, r.w - margin, 1.5, 0.0, mix(c.outline, c.background_bottom, 0.2));
    let cy = r.cy();
    let hole = background_hole(p);
    icons::gamepad(p, r.x + margin + 18.0, cy, 34.0, c.on_surface_variant, hole);
    if cx.status.gamepads > 0 {
        let n = format!("× {}", cx.status.gamepads);
        p.text_mid(&n, r.x + margin + 44.0, cy, 21.0, Weight::Regular, c.on_surface_variant);
    }
    let (size, radius) = (23.0, 14.0);
    let mut x = r.right() - margin;
    let left_limit = r.x + margin + 110.0;
    for h in cx.hints.iter().rev() {
        let g = h.glyph.text(cx.swap_ab);
        let lw = p.measure(&h.label, size, Weight::Regular);
        let gw = if g.chars().count() == 1 { radius * 2.0 } else { icons::pill_width(p, g, radius * 2.0) };
        if x - lw - 8.0 - gw < left_limit {
            break;
        }
        x -= lw;
        p.text_mid(&h.label, x, cy, size, Weight::Regular, c.on_surface);
        x -= 8.0;
        if g.chars().count() == 1 {
            icons::button_glyph(p, g, x - radius, cy, radius, c.on_surface, hole);
        } else {
            icons::pill_glyph(p, g, x - gw / 2.0, cy, radius * 2.0, c.on_surface, hole);
        }
        x -= gw + 28.0;
    }
}
