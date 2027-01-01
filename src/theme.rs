//! Design tokens, after Material's: color roles, a type scale, shape and
//! elevation levels, state layers, motion and density. Components read every
//! size and color from here, so a theme or density change restyles them all.
//!
//! The default is Gizlet's launcher look in [`ColorScheme::dark`], with
//! [`Density::compact`] for gamepads. [`Density::comfortable`] grows targets
//! and rows to touch size.

use crate::platform::fonts::Weight;
use raylib_sys::Color;

pub const fn rgb(hex: u32) -> Color {
    Color { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 255 }
}

pub const fn rgba(hex: u32, a: u8) -> Color {
    Color { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a }
}

/// `c` with its opacity multiplied by `a`.
pub fn alpha(c: Color, a: f32) -> Color {
    Color { a: (c.a as f32 * a.clamp(0.0, 1.0)) as u8, ..c }
}

/// Linear blend from `a` (t = 0) to `b` (t = 1).
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }
}

/// Parses `#RRGGBB`.
pub fn hex(s: &str) -> Option<Color> {
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(rgb)
}

/// Color roles. Names follow Material where the role matches; `background_*`
/// is the page's vertical gradient.
///
/// # Color rules
///
/// 1. **Focus uses focus roles only.** Gamepad focus is expressed by `focus`,
///    never `primary`. `primary` expresses actions and active/selected values
///    (filled buttons, toggles, slider fills, selected chips, checkmarks,
///    progress). Focus yellow (`#ffd23a`) sits ~160° away from primary blue or
///    green so focused primary controls stay immediately distinguishable.
/// 2. **Three-layer focus ring.** Every focus ring draws via
///    [`crate::paint::Painter::focus_stroke`]: element → separating
///    `focus_halo` gap → pulsing `focus` stroke → thin `focus_keyline`
///    (1.5 lu `#1a1d23` on light schemes for >= 3:1 WCAG 2.4.11 edge contrast;
///    matches `background_bottom` on dark schemes so it stays invisible).
/// 3. **Focus pulse stays within focus roles.** The pulse interpolates between
///    `focus` and `focus_bright`, never `primary_bright`; [`Self::with_primary`]
///    leaves all focus roles intact.
/// 4. **Text on focus-filled surfaces uses `on_focus`** (such as focused
///    on-screen keyboard keys), kept at `#1a1d23` (>= 11:1 on `#ffd23a`).
/// 5. **Focused section headings use `focus_text`** (`#ffd23a` on dark,
///    deep amber `#7a5000` on light, >= 5.6:1 on light backgrounds) instead of
///    drawing the raw focus stroke color as text.
/// 6. **Small-screen light readability.** Light neutral and focus text roles
///    (`on_surface`, `on_surface_variant`, `faint`, `focus_text`) maintain at
///    least 4.5:1 contrast against `background_bottom` (`#e4e7ec`), and light
///    semantic roles (`primary`, `error`, `success`, `warning`) maintain at
///    least 4.5:1 against `surface` (`#ffffff`) with `on_primary` >= 4.5:1 on
///    `primary`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorScheme {
    pub dark: bool,
    pub background_top: Color,
    pub background_bottom: Color,
    pub surface: Color,
    /// Raised or focused surfaces: the focused row, keys, chips.
    pub surface_variant: Color,
    pub outline: Color,
    pub on_surface: Color,
    pub on_surface_variant: Color,
    /// Muted captions, counts, placeholders, ticks, and disabled text.
    pub faint: Color,
    pub primary: Color,
    /// Bright brand highlight derived alongside `primary` (not used for focus).
    pub primary_bright: Color,
    pub on_primary: Color,
    /// Focus indicator stroke, focused key fill, and slider focus knob.
    pub focus: Color,
    /// The bright end of the focus pulse.
    pub focus_bright: Color,
    /// Thin outer keyline around focus rings (`#1a1d23` on light; equals
    /// `background_bottom` on dark so it blends invisibly).
    pub focus_keyline: Color,
    /// Separating halo gap between a focused element and its focus stroke.
    pub focus_halo: Color,
    /// Text and icons drawn on top of a `focus`-filled surface.
    pub on_focus: Color,
    /// Focused section headings and labels.
    pub focus_text: Color,
    pub error: Color,
    pub success: Color,
    pub warning: Color,
    pub shadow: Color,
    pub scrim: Color,
}

impl ColorScheme {
    pub const fn dark() -> ColorScheme {
        ColorScheme {
            dark: true,
            background_top: rgb(0x1d2027),
            background_bottom: rgb(0x121418),
            surface: rgb(0x262a32),
            surface_variant: rgb(0x323743),
            outline: rgb(0x3a3f4b),
            on_surface: rgb(0xf3f5f8),
            on_surface_variant: rgb(0xa4abb8),
            faint: rgb(0x6c7380),
            primary: rgb(0x34b6ff),
            primary_bright: rgb(0x9ee3ff),
            on_primary: rgb(0x06121c),
            focus: rgb(0xffd23a),
            focus_bright: rgb(0xfff0b3),
            focus_keyline: rgb(0x121418),
            focus_halo: rgb(0x15181e),
            on_focus: rgb(0x1a1d23),
            focus_text: rgb(0xffd23a),
            error: rgb(0xff5d63),
            success: rgb(0x3ddc97),
            warning: rgb(0xff9a3d),
            shadow: rgba(0x000000, 150),
            scrim: rgba(0x06080c, 170),
        }
    }

    pub const fn light() -> ColorScheme {
        ColorScheme {
            dark: false,
            background_top: rgb(0xf4f5f7),
            background_bottom: rgb(0xe4e7ec),
            surface: rgb(0xffffff),
            surface_variant: rgb(0xeef0f4),
            outline: rgb(0xd6dae1),
            on_surface: rgb(0x1a1d23),
            on_surface_variant: rgb(0x3f4654),
            faint: rgb(0x5e6675),
            primary: rgb(0x0b6fcb),
            primary_bright: rgb(0x4aa3f0),
            on_primary: rgb(0xffffff),
            focus: rgb(0xffd23a),
            focus_bright: rgb(0xffe78a),
            focus_keyline: rgb(0x1a1d23),
            focus_halo: rgb(0xffffff),
            on_focus: rgb(0x1a1d23),
            focus_text: rgb(0x7a5000),
            error: rgb(0xc93038),
            success: rgb(0x107d56),
            warning: rgb(0xb85609),
            shadow: rgba(0x1e283c, 70),
            scrim: rgba(0x141820, 110),
        }
    }

    /// The same scheme with `primary` (and its bright end) replaced, for an
    /// app's brand color. Focus roles are intentionally left untouched.
    pub fn with_primary(mut self, primary: Color) -> ColorScheme {
        self.primary = primary;
        self.primary_bright = mix(primary, rgb(0xffffff), 0.55);
        let luma = 0.299 * primary.r as f32 + 0.587 * primary.g as f32 + 0.114 * primary.b as f32;
        self.on_primary = if luma > 150.0 { rgb(0x06121c) } else { rgb(0xffffff) };
        self
    }

    /// The color a role names.
    pub fn role(&self, role: Role) -> Color {
        match role {
            Role::OnSurface => self.on_surface,
            Role::OnSurfaceVariant => self.on_surface_variant,
            Role::Faint => self.faint,
            Role::Primary => self.primary,
            Role::OnPrimary => self.on_primary,
            Role::Error => self.error,
            Role::Success => self.success,
            Role::Warning => self.warning,
            Role::Surface => self.surface,
            Role::SurfaceVariant => self.surface_variant,
            Role::Outline => self.outline,
        }
    }
}

/// A color role, for elements that name a role rather than a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    OnSurface,
    OnSurfaceVariant,
    Faint,
    Primary,
    OnPrimary,
    Error,
    Success,
    Warning,
    Surface,
    SurfaceVariant,
    Outline,
}

/// A step of the type scale: size in logical units and weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: Weight,
    /// Line height as a multiple of the size, for wrapped text.
    pub line: f32,
}

impl TextStyle {
    pub const fn new(size: f32, weight: Weight) -> TextStyle {
        TextStyle { size, weight, line: 1.35 }
    }

    pub fn weight(self, weight: Weight) -> TextStyle {
        TextStyle { weight, ..self }
    }

    pub fn size(self, size: f32) -> TextStyle {
        TextStyle { size, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Display,
    Headline,
    Title,
    Body,
    BodyStrong,
    Label,
    Caption,
}

impl Type {
    pub const ALL: [Type; 7] =
        [Type::Display, Type::Headline, Type::Title, Type::Body, Type::BodyStrong, Type::Label, Type::Caption];

    pub fn name(self) -> &'static str {
        match self {
            Type::Display => "Display",
            Type::Headline => "Headline",
            Type::Title => "Title",
            Type::Body => "Body",
            Type::BodyStrong => "Body strong",
            Type::Label => "Label",
            Type::Caption => "Caption",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    /// Big numbers and splash titles.
    pub display: TextStyle,
    /// Page titles.
    pub headline: TextStyle,
    /// Card and dialog titles.
    pub title: TextStyle,
    pub body: TextStyle,
    pub body_strong: TextStyle,
    /// Button labels.
    pub label: TextStyle,
    /// Secondary lines and hints.
    pub caption: TextStyle,
}

impl TypeScale {
    pub const fn gizlet() -> TypeScale {
        TypeScale {
            display: TextStyle::new(56.0, Weight::Display),
            headline: TextStyle::new(34.0, Weight::Display),
            title: TextStyle::new(26.0, Weight::Display),
            body: TextStyle::new(24.0, Weight::Regular),
            body_strong: TextStyle::new(24.0, Weight::Bold),
            label: TextStyle::new(23.0, Weight::Bold),
            caption: TextStyle::new(20.0, Weight::Regular),
        }
    }

    pub fn get(&self, t: Type) -> TextStyle {
        match t {
            Type::Display => self.display,
            Type::Headline => self.headline,
            Type::Title => self.title,
            Type::Body => self.body,
            Type::BodyStrong => self.body_strong,
            Type::Label => self.label,
            Type::Caption => self.caption,
        }
    }
}

/// Corner radii.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub small: f32,
    pub medium: f32,
    pub large: f32,
    pub extra_large: f32,
}

/// A shadow: how far it spreads and how dark it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub spread: f32,
    pub strength: f32,
}

/// Elevation levels 0 (flat) to 3 (dialogs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Elevation {
    pub levels: [Shadow; 4],
}

impl Elevation {
    pub fn level(&self, level: u8) -> Shadow {
        self.levels[(level as usize).min(3)]
    }
}

/// The opacity of the overlay an interaction state draws over a component,
/// and of disabled content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateLayers {
    pub hovered: f32,
    pub focused: f32,
    pub pressed: f32,
    pub disabled: f32,
}

/// Interaction states a component is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct States {
    pub hovered: bool,
    /// Has the focus and the focus is shown (the last input was a gamepad or keys).
    pub focused: bool,
    /// Has the focus, shown or not.
    pub selected: bool,
    pub pressed: bool,
    pub disabled: bool,
    /// 1 right after the focus arrived, easing to 0.
    pub pop: f32,
}

impl StateLayers {
    /// The overlay opacity for `s`.
    pub fn opacity(&self, s: &States) -> f32 {
        if s.disabled {
            0.0
        } else if s.pressed {
            self.pressed
        } else if s.focused {
            self.focused
        } else if s.hovered {
            self.hovered
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    /// Material's standard curve, approximated by ease-in-out cubic.
    Standard,
    /// Decelerating: things arriving.
    Emphasized,
    Out,
}

impl Easing {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::Standard => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Easing::Emphasized => 1.0 - (1.0 - t).powi(5),
            Easing::Out => 1.0 - (1.0 - t).powi(3),
        }
    }
}

/// Durations in seconds and the rate used for smoothed values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub short: f32,
    pub medium: f32,
    pub long: f32,
    pub easing: Easing,
    /// Exponential smoothing rate (1/s) for scrolling and moving highlights.
    pub follow: f32,
    /// A carousel's spring toward its front card: stiffness and damping.
    pub turn: (f32, f32),
    /// The spring that swings a carousel's front card back after a step.
    pub swing: (f32, f32),
    /// Seconds a carousel's cards take to grow in when it first shows.
    pub entrance: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DensityKind {
    Compact,
    Comfortable,
}

/// Sizes that depend on whether the device is driven with a gamepad
/// (compact) or fingers (comfortable). All in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    pub kind: DensityKind,
    /// Screen edge margin.
    pub margin: f32,
    /// Gap between sibling components.
    pub gap: f32,
    /// Inner padding of rows and cards.
    pub padding: f32,
    pub row_height: f32,
    /// Buttons, tabs and keys.
    pub control_height: f32,
    /// The smallest a pointer target may be.
    pub min_target: f32,
    pub top_bar: f32,
    pub bottom_bar: f32,
}

impl Density {
    pub const fn compact() -> Density {
        Density {
            kind: DensityKind::Compact,
            margin: 56.0,
            gap: 16.0,
            padding: 22.0,
            row_height: 66.0,
            control_height: 58.0,
            min_target: 44.0,
            top_bar: 92.0,
            bottom_bar: 72.0,
        }
    }

    pub const fn comfortable() -> Density {
        Density {
            kind: DensityKind::Comfortable,
            margin: 44.0,
            gap: 22.0,
            padding: 26.0,
            row_height: 84.0,
            control_height: 72.0,
            min_target: 64.0,
            top_bar: 100.0,
            bottom_bar: 76.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub colors: ColorScheme,
    pub typography: TypeScale,
    pub shape: Shape,
    pub elevation: Elevation,
    pub states: StateLayers,
    pub motion: Motion,
    pub density: Density,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::dark()
    }
}

impl Theme {
    pub fn dark() -> Theme {
        Theme::with_colors(ColorScheme::dark())
    }

    pub fn light() -> Theme {
        Theme::with_colors(ColorScheme::light())
    }

    pub fn with_colors(colors: ColorScheme) -> Theme {
        Theme {
            colors,
            typography: TypeScale::gizlet(),
            shape: Shape { small: 8.0, medium: 14.0, large: 20.0, extra_large: 28.0 },
            elevation: Elevation {
                levels: [
                    Shadow { spread: 0.0, strength: 0.0 },
                    Shadow { spread: 6.0, strength: 0.5 },
                    Shadow { spread: 12.0, strength: 0.8 },
                    Shadow { spread: 24.0, strength: 1.0 },
                ],
            },
            states: StateLayers { hovered: 0.06, focused: 0.1, pressed: 0.16, disabled: 0.38 },
            motion: Motion {
                short: 0.12,
                medium: 0.22,
                long: 0.36,
                easing: Easing::Standard,
                follow: 20.0,
                turn: (260.0, 24.0),
                swing: (180.0, 11.0),
                entrance: 0.4,
            },
            density: Density::compact(),
        }
    }

    pub fn with_density(mut self, density: Density) -> Theme {
        self.density = density;
        self
    }

    pub fn text(&self, t: Type) -> TextStyle {
        self.typography.get(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_run_from_zero_to_one() {
        for e in [Easing::Linear, Easing::Standard, Easing::Emphasized, Easing::Out] {
            assert_eq!(e.apply(0.0), 0.0);
            assert!((e.apply(1.0) - 1.0).abs() < 1e-6);
            assert!(e.apply(0.5) > 0.0 && e.apply(0.5) < 1.0);
        }
    }

    #[test]
    fn comfortable_targets_are_touch_sized() {
        let (c, t) = (Density::compact(), Density::comfortable());
        assert!(t.row_height > c.row_height && t.min_target >= 64.0);
    }

    #[test]
    fn brand_colors_pick_readable_text() {
        assert_eq!(ColorScheme::dark().with_primary(rgb(0xffe066)).on_primary, rgb(0x06121c));
        assert_eq!(ColorScheme::dark().with_primary(rgb(0x3a2a8a)).on_primary, rgb(0xffffff));
        assert_eq!(hex("#B04B43"), Some(rgb(0xb04b43)));
        assert_eq!(hex("#B04B4"), None);
    }

    #[test]
    fn state_layers_prefer_pressed_over_focus() {
        let s = StateLayers { hovered: 0.1, focused: 0.2, pressed: 0.3, disabled: 0.4 };
        assert_eq!(s.opacity(&States { focused: true, pressed: true, ..States::default() }), 0.3);
        assert_eq!(s.opacity(&States { disabled: true, pressed: true, ..States::default() }), 0.0);
    }

    fn relative_luminance(c: Color) -> f64 {
        let lin = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn light_text_and_semantic_roles_meet_contrast_floor() {
        let l = ColorScheme::light();
        for bg in [l.background_bottom, l.surface] {
            assert!(contrast(l.on_surface, bg) >= 12.0);
            assert!(contrast(l.on_surface_variant, bg) >= 7.0);
            assert!(contrast(l.faint, bg) >= 4.5);
            assert!(contrast(l.focus_text, bg) >= 5.5);
            assert!(contrast(l.on_surface, bg) > contrast(l.on_surface_variant, bg));
            assert!(contrast(l.on_surface_variant, bg) > contrast(l.faint, bg));
        }
        for sem in [l.primary, l.error, l.success, l.warning] {
            assert!(contrast(sem, l.surface) >= 4.5, "semantic {sem:?} on surface");
            assert!(contrast(sem, l.background_bottom) >= 3.8, "semantic {sem:?} on background_bottom");
        }
        assert!(contrast(l.on_primary, l.primary) >= 4.5);
    }

    #[test]
    fn focus_roles_are_high_contrast_and_independent_of_primary() {
        for s in [ColorScheme::light(), ColorScheme::dark()] {
            assert!(contrast(s.on_focus, s.focus) >= 7.0);
            assert!(contrast(s.on_focus, s.focus_bright) >= 7.0);
            let branded = s.with_primary(rgb(0x087b6c));
            assert_eq!(branded.focus, s.focus);
            assert_eq!(branded.focus_bright, s.focus_bright);
            assert_eq!(branded.focus_keyline, s.focus_keyline);
            assert_eq!(branded.focus_halo, s.focus_halo);
            assert_eq!(branded.on_focus, s.on_focus);
            assert_eq!(branded.focus_text, s.focus_text);
        }

        let light = ColorScheme::light();
        assert!(contrast(light.focus_keyline, light.surface) >= 3.0);
        assert!(contrast(light.focus_keyline, light.background_bottom) >= 3.0);
        assert!(contrast(light.focus_keyline, light.primary) >= 3.0);

        let dark = ColorScheme::dark();
        assert_eq!(dark.focus_keyline, dark.background_bottom);
        assert!(contrast(dark.focus, dark.surface) >= 7.0);
        assert!(contrast(dark.focus, dark.surface_variant) >= 7.0);
        assert!(contrast(dark.focus_text, dark.background_bottom) >= 7.0);
    }
}
