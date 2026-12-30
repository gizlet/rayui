//! Controls, turned into what components understand.
//!
//! [gizlet-device-input](https://github.com/gizlet/device-input) reads the
//! keyboard, the controllers and, on Gizlet OS, the handheld's own devices,
//! and decides which Gizlet button each key or controller button is, from the
//! player's mapping (`GIZLET_INPUT_CONFIG`), the defaults and Gizlet OS's A/B
//! setting. In a browser the gizlet.io player does the same and hands rayui
//! the result. rayui never sees keys or controller buttons: it turns the
//! Gizlet buttons into semantic [`Action`]s, with auto-repeat for held
//! directions, and the mouse, and later touch screens, into [`Pointer`]
//! events.
//!
//! Programs that map buttons themselves, such as a launcher or a button
//! test, read the same state before it becomes actions with
//! [`Controls::read_raw`].

use crate::geom::Dir;
use gizlet_device_input::{self as device, Frame, InputConfig, Mapped};
pub use gizlet_device_input::{Capabilities, LedPosition, LedZone};
use raylib_sys as ffi;

/// What the user asked for, whatever they pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// D-pad, left stick or arrow keys. On a focused slider or choice, left
    /// and right become [`Action::Adjust`].
    Move(Dir),
    /// A; a tap on a touch screen.
    Activate,
    /// B.
    Back,
    /// Change the focused value by this many steps.
    Adjust(f32),
    /// L1 and R1: the previous (-1) or next (1) tab or page.
    Page(i8),
    /// L2 and R2: fast paging or secondary stepping (-1 / 1).
    Trigger(i8),
    /// X: the focused element's secondary action, such as starring it.
    Secondary,
    /// Y: a page-wide action, such as search or refresh.
    Tertiary,
    /// Start: the app's menu.
    Menu,
    /// Select.
    Select,
}

/// A pointer event, in logical units. Mouse events have id 0; touch points
/// will have their own ids.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down {
        id: u32,
        x: f32,
        y: f32,
    },
    Move {
        id: u32,
        x: f32,
        y: f32,
    },
    Up {
        id: u32,
        x: f32,
        y: f32,
    },
    /// A wheel or trackpad scroll by (dx, dy) logical units.
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextInput {
    Char(char),
    Backspace,
    Submit,
    Cancel,
}

/// A button. The first sixteen are the Gizlet buttons; face buttons are
/// named by position, Nintendo style: A right, B bottom, X top, Y left.
/// Home, the volume keys and Power are the handheld's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L1,
    R1,
    L2,
    R2,
    Select,
    Start,
    Home,
    L3,
    R3,
    VolumeUp,
    VolumeDown,
    Power,
}

impl Button {
    pub const ALL: [Button; BUTTONS] = [
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
        Button::A,
        Button::B,
        Button::X,
        Button::Y,
        Button::L1,
        Button::R1,
        Button::L2,
        Button::R2,
        Button::Select,
        Button::Start,
        Button::Home,
        Button::L3,
        Button::R3,
        Button::VolumeUp,
        Button::VolumeDown,
        Button::Power,
    ];

    /// The button for Gizlet button `index` (device-input's order).
    fn of_gizlet(index: usize) -> Button {
        match index {
            0..=13 => Button::ALL[index],
            14 => Button::L3,
            _ => Button::R3,
        }
    }
}

pub const BUTTONS: usize = 20;

/// The physical state of the controls this frame.
#[derive(Clone, Debug, Default)]
pub struct RawPad {
    /// The controller's name, when one is connected.
    pub name: Option<String>,
    pub buttons: [bool; BUTTONS],
    /// Left X/Y and right X/Y in -1..1, then the left and right triggers in 0..1.
    pub axes: [f32; 6],
}

impl RawPad {
    pub fn down(&self, b: Button) -> bool {
        self.buttons[b as usize]
    }

    pub fn set(&mut self, b: Button) {
        self.buttons[b as usize] = true;
    }

    /// Sets axis `slot` to `value` unless another controller already holds it further.
    pub fn merge_axis(&mut self, slot: usize, value: f32) {
        if value.abs() > self.axes[slot].abs() {
            self.axes[slot] = value;
        }
    }

    /// Adds `other`'s held buttons and its sticks where they are pushed further.
    pub fn merge(&mut self, other: &RawPad) {
        for (a, b) in self.buttons.iter_mut().zip(other.buttons) {
            *a |= b;
        }
        for (slot, b) in other.axes.into_iter().enumerate() {
            self.merge_axis(slot, b);
        }
        if self.name.is_none() {
            self.name.clone_from(&other.name);
        }
    }

    /// The Gizlet buttons `mapped` holds, its sticks as reported and its triggers.
    fn of_mapped(mapped: &Mapped) -> RawPad {
        let mut pad = RawPad::default();
        pad.set_gizlet(&mapped.buttons);
        let [(lx, ly), (rx, ry)] = mapped.raw;
        pad.axes = [lx, ly, rx, ry, mapped.triggers[0], mapped.triggers[1]];
        pad
    }

    fn set_gizlet(&mut self, buttons: &[bool; device::BUTTONS]) {
        for (i, &down) in buttons.iter().enumerate() {
            if down {
                self.set(Button::of_gizlet(i));
            }
        }
    }

    fn set_extras(&mut self, extras: &[bool; 3]) {
        for (e, b) in [
            (device::VOLUME_UP, Button::VolumeUp),
            (device::VOLUME_DOWN, Button::VolumeDown),
            (device::POWER, Button::Power),
        ] {
            if extras[e] {
                self.set(b);
            }
        }
    }
}

/// One frame of input.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Actions started this frame, and repeats of held directions.
    pub actions: Vec<Action>,
    pub pointer: Vec<Pointer>,
    pub text: Vec<TextInput>,
    /// Anything is held down: the frame is not idle.
    pub busy: bool,
    pub raw: RawPad,
    /// Where the mouse rests, in logical units, once it has been seen. A
    /// zoom or resize moves it in logical units without a [`Pointer::Move`].
    pub hover: Option<(f32, f32)>,
}

impl Input {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.pointer.is_empty() && self.text.is_empty() && !self.busy
    }
}

/// The controls' state this frame, before it becomes actions.
#[derive(Clone, Debug, Default)]
pub struct RawInput {
    /// The Gizlet buttons the controllers hold, through the mapping: the
    /// handheld's own devices on Gizlet OS, otherwise every gamepad. In a
    /// browser, everything the player read.
    pub pad: RawPad,
    /// The Gizlet buttons the keyboard holds, through the mapping (empty
    /// when a controller is connected).
    pub keys: RawPad,
    /// Buttons the system already handles for every app, such as Gizlet OS's
    /// volume keys: to show, not to act on.
    pub system: RawPad,
    pub text: Vec<TextInput>,
}

impl RawInput {
    /// Everything held, to show the controls as they are.
    pub fn merged(&self) -> RawPad {
        let mut raw = self.pad.clone();
        raw.merge(&self.system);
        raw.merge(&self.keys);
        raw
    }
}

const REPEAT_DELAY: f32 = 0.38;
const REPEAT_EVERY: f32 = 0.075;
const STICK: f32 = 0.55;

/// A held control that maps to an action, before auto-repeat.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    Move(Dir),
    Activate,
    Back,
    Page(i8),
    Trigger(i8),
    Secondary,
    Tertiary,
    Menu,
    Select,
}

impl Held {
    /// Every held control, in the order its actions are reported.
    const ORDER: [Held; 14] = [
        Held::Move(Dir::Up),
        Held::Move(Dir::Down),
        Held::Move(Dir::Left),
        Held::Move(Dir::Right),
        Held::Activate,
        Held::Back,
        Held::Secondary,
        Held::Tertiary,
        Held::Page(-1),
        Held::Page(1),
        Held::Trigger(-1),
        Held::Trigger(1),
        Held::Menu,
        Held::Select,
    ];

    fn action(self) -> Action {
        match self {
            Held::Move(d) => Action::Move(d),
            Held::Activate => Action::Activate,
            Held::Back => Action::Back,
            Held::Page(p) => Action::Page(p),
            Held::Trigger(t) => Action::Trigger(t),
            Held::Secondary => Action::Secondary,
            Held::Tertiary => Action::Tertiary,
            Held::Menu => Action::Menu,
            Held::Select => Action::Select,
        }
    }

    fn repeats(self) -> bool {
        matches!(self, Held::Move(_))
    }
}

/// The controls held on `pad`. A stick moves the focus past `stick`, and
/// never inside the player's dead zone.
fn held_of(pad: &RawPad, stick: f32, out: &mut Vec<Held>) {
    let (lx, ly) = (pad.axes[0], pad.axes[1]);
    let pairs = [
        (Held::Move(Dir::Up), pad.down(Button::Up) || ly < -stick),
        (Held::Move(Dir::Down), pad.down(Button::Down) || ly > stick),
        (Held::Move(Dir::Left), pad.down(Button::Left) || lx < -stick),
        (Held::Move(Dir::Right), pad.down(Button::Right) || lx > stick),
        (Held::Activate, pad.down(Button::A)),
        (Held::Back, pad.down(Button::B)),
        (Held::Secondary, pad.down(Button::X)),
        (Held::Tertiary, pad.down(Button::Y)),
        (Held::Page(-1), pad.down(Button::L1)),
        (Held::Page(1), pad.down(Button::R1)),
        (Held::Trigger(-1), pad.down(Button::L2)),
        (Held::Trigger(1), pad.down(Button::R2)),
        (Held::Menu, pad.down(Button::Start)),
        (Held::Select, pad.down(Button::Select)),
    ];
    for (h, down) in pairs {
        if down && !out.contains(&h) {
            out.push(h);
        }
    }
}

/// Turns held controls into actions: one on press, then repeats for directions.
#[derive(Default)]
struct Repeater {
    held_for: Vec<(Held, f32, f32)>,
}

impl Repeater {
    /// Adds this frame's actions to `out`: each control in `presses` (pressed
    /// since the last frame, held now or not), each newly held control in
    /// `down`, and repeats of held directions. Actions come in one order
    /// whatever reported them, moves first, so a move and an activation in
    /// the same frame activate what the move reaches.
    fn step(&mut self, presses: &[Held], down: &[Held], dt: f32, out: &mut Vec<Action>) {
        let mut next_held = Vec::new();
        for h in Held::ORDER {
            let held = down.contains(&h);
            if presses.contains(&h) {
                out.push(h.action());
                if held {
                    // A fresh press that is still held: its repeats start over.
                    next_held.push((h, 0.0, REPEAT_DELAY));
                }
                continue;
            }
            if !held {
                continue;
            }
            match self.held_for.iter().find(|(x, _, _)| *x == h) {
                None => {
                    out.push(h.action());
                    next_held.push((h, 0.0, REPEAT_DELAY));
                }
                Some(&(_, t, mut next)) => {
                    let t = t + dt;
                    if h.repeats() && t >= next {
                        // Schedule the next repeat a full interval after `t` so
                        // frame hitches (`dt > REPEAT_EVERY`) never build up
                        // catch-up debt that bursts steps once 60 FPS resumes.
                        next = t + REPEAT_EVERY;
                        out.push(h.action());
                    }
                    next_held.push((h, t, next));
                }
            }
        }
        self.held_for = next_held;
    }
}

/// Reads the controls each frame.
pub struct Controls {
    /// The controllers' A and B are swapped, as Gizlet OS's setting asks; the
    /// hint bar then labels Activate with B. A change applies from the next
    /// read. A mapping from a file decides A and B itself, and is never
    /// swapped.
    pub swap_ab: bool,
    /// The swap the mapping was built with, and the mapping before it.
    applied_swap: bool,
    unswapped: InputConfig,
    input: device::Input,
    repeater: Repeater,
    /// Buttons pressed since the previous read.
    presses: RawPad,
    controllers: Vec<String>,
    /// The mouse's last position in window points, which a change of scale
    /// (a zoom or a resize) does not move.
    mouse: Option<(f32, f32)>,
    mouse_down: bool,
}

impl Default for Controls {
    /// The player's mapping from `GIZLET_INPUT_CONFIG`, or the defaults with
    /// Gizlet OS's A/B setting (`GIZLET_SWAP_AB=1`).
    fn default() -> Controls {
        Controls::new(std::env::var("GIZLET_SWAP_AB").is_ok_and(|v| v == "1"))
    }
}

impl Controls {
    /// The player's mapping, with A and B swapped on controllers when
    /// `swap_ab` and the mapping does not decide them itself.
    pub fn new(swap_ab: bool) -> Controls {
        let mut controls = Controls::with_config(InputConfig::load_mapping());
        controls.swap_ab = swap_ab && !controls.unswapped.from_file;
        controls.sync_swap();
        controls
    }

    /// Rebuilds the mapping when [`Controls::swap_ab`] changed.
    fn sync_swap(&mut self) {
        if self.swap_ab != self.applied_swap {
            self.applied_swap = self.swap_ab;
            let mut config = self.unswapped.clone();
            config.swap_ab(self.swap_ab);
            self.input.config = config;
        }
    }

    pub fn with_config(config: InputConfig) -> Controls {
        Controls {
            swap_ab: false,
            applied_swap: false,
            unswapped: config.clone(),
            input: device::Input::new(config),
            repeater: Repeater::default(),
            presses: RawPad::default(),
            controllers: Vec::new(),
            mouse: None,
            mouse_down: false,
        }
    }

    /// The mapping in use.
    pub fn config(&self) -> &InputConfig {
        &self.input.config
    }

    /// Names of the connected controllers, as of the last read.
    pub fn gamepads(&self) -> Vec<String> {
        self.controllers.clone()
    }

    /// Reads this frame's controls. `scale` converts window points to logical
    /// units.
    pub fn read(&mut self, dt: f32, time: f64, scale: f32) -> Input {
        let raw = self.read_raw(time);
        let stick = STICK.max(self.input.config.deadzone[0]);
        let mut input = Input { text: raw.text.clone(), ..Input::default() };
        let mut down = Vec::new();
        held_of(&raw.pad, stick, &mut down);
        held_of(&raw.keys, stick, &mut down);
        let mut pressed = Vec::new();
        held_of(&self.presses, stick, &mut pressed);
        self.repeater.step(&pressed, &down, dt, &mut input.actions);
        input.busy = !down.is_empty() || !pressed.is_empty();

        self.read_mouse(scale, &mut input.pointer);
        input.busy |= self.mouse_down;
        input.hover = self.mouse.map(|(x, y)| (x / scale, y / scale));
        input.raw = raw.merged();
        input
    }

    /// Buttons pressed since the previous [`Controls::read_raw`], including
    /// ones released again before it, so a quick tap between two frames is
    /// not lost. The volume keys the system handles are left out. What is
    /// held now is in [`RawInput::pad`].
    pub fn presses(&self) -> &RawPad {
        &self.presses
    }

    /// Reads this frame's Gizlet buttons, sticks and typing without turning
    /// them into actions. `time` is in seconds, for rescanning the handheld's
    /// devices.
    pub fn read_raw(&mut self, time: f64) -> RawInput {
        self.sync_swap();
        let mut input = RawInput::default();
        let frame = self.read_frame(time, &mut input.text);
        input.pad = RawPad::of_mapped(&frame.pads);
        input.pad.set_extras(&frame.extras.held);
        if frame.guide {
            input.pad.set(Button::Home);
        }
        input.pad.name = frame.controllers.first().cloned();
        input.keys = RawPad::of_mapped(&frame.keys);
        input.system.set_extras(&frame.extras.system);
        self.presses = RawPad::default();
        self.presses.set_gizlet(&frame.presses);
        self.presses.set_extras(&frame.extras.presses);
        self.controllers = frame.controllers;
        input
    }

    /// The rumble and gamepad LED capabilities currently available.
    pub fn capabilities(&self) -> Capabilities {
        self.input.capabilities()
    }

    /// Plays a dual-motor rumble effect (`strong` and `weak` clamped to `0..=1`)
    /// for `duration_ms` milliseconds. Stops rumble if `duration_ms == 0` or
    /// both magnitudes are `<= 0`.
    pub fn rumble(&mut self, strong: f32, weak: f32, duration_ms: u32) {
        self.input.rumble(strong, weak, duration_ms);
    }

    /// Stops any active rumble effect.
    pub fn stop_rumble(&mut self) {
        self.input.stop_rumble();
    }

    /// Sets every writable gamepad LED zone to `(r, g, b)`.
    pub fn set_led(&mut self, r: u8, g: u8, b: u8) {
        self.input.set_led(r, g, b);
    }

    /// Sets one gamepad LED `zone` (index into [`Capabilities::leds`]) to `(r, g, b)`.
    pub fn set_led_zone(&mut self, zone: usize, r: u8, g: u8, b: u8) {
        self.input.set_led_zone(zone, r, g, b);
    }

    /// Turns off all writable gamepad LED zones.
    pub fn clear_leds(&mut self) {
        self.input.clear_leds();
    }

    fn read_frame(&mut self, time: f64, text: &mut Vec<TextInput>) -> Frame {
        let frame = self.input.read(time);
        collect_text(
            frame.keyboard_is_gamepad,
            || unsafe { ffi::GetCharPressed() },
            |name| {
                let Some(k) = device::key_index(name) else { return false };
                let key = device::raylib::raylib_key(k) as i32;
                unsafe { ffi::IsKeyPressed(key) || ffi::IsKeyPressedRepeat(key) }
            },
            text,
        );
        frame
    }

    fn read_mouse(&mut self, scale: f32, out: &mut Vec<Pointer>) {
        let m = unsafe { ffi::GetMousePosition() };
        let (x, y) = (m.x / scale, m.y / scale);
        let pressed = unsafe { ffi::IsMouseButtonPressed(ffi::MouseButton::MOUSE_BUTTON_LEFT as i32) };
        let released = unsafe { ffi::IsMouseButtonReleased(ffi::MouseButton::MOUSE_BUTTON_LEFT as i32) };
        // The first position is where raylib put the cursor, not a movement.
        if mouse_moved(self.mouse, (m.x, m.y)) {
            out.push(Pointer::Move { id: 0, x, y });
        }
        self.mouse = Some((m.x, m.y));
        if pressed {
            self.mouse_down = true;
            out.push(Pointer::Down { id: 0, x, y });
        }
        if released && self.mouse_down {
            self.mouse_down = false;
            out.push(Pointer::Up { id: 0, x, y });
        }
        let wheel = unsafe { ffi::GetMouseWheelMoveV() };
        if wheel.x != 0.0 || wheel.y != 0.0 {
            out.push(Pointer::Wheel { x, y, dx: -wheel.x * 60.0, dy: -wheel.y * 60.0 });
        }
    }
}

/// Collects typed text when the keyboard is a pure text keyboard (`!keyboard_is_gamepad`),
/// and drains `next_char` otherwise so desktop or browser typing never duplicates virtual-gamepad buttons.
fn collect_text(
    keyboard_is_gamepad: bool,
    mut next_char: impl FnMut() -> i32,
    mut key_pressed: impl FnMut(&str) -> bool,
    text: &mut Vec<TextInput>,
) {
    if keyboard_is_gamepad {
        while next_char() != 0 {}
        return;
    }
    loop {
        let c = next_char();
        if c == 0 {
            break;
        }
        if let Some(ch) = char::from_u32(c as u32) {
            text.push(TextInput::Char(ch));
        }
    }
    if key_pressed("Backspace") {
        text.push(TextInput::Backspace);
    }
    if key_pressed("Enter") {
        text.push(TextInput::Submit);
    }
    if key_pressed("Escape") {
        text.push(TextInput::Cancel);
    }
}

/// Whether the mouse moved from `last` to `now`, both in window points.
fn mouse_moved(last: Option<(f32, f32)>, now: (f32, f32)) -> bool {
    last.is_some_and(|(px, py)| (px - now.0).abs() > 0.01 || (py - now.1).abs() > 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gizlet_device_input::{Pad, Raw};

    #[test]
    fn only_the_mouse_moving_is_a_movement() {
        assert!(!mouse_moved(None, (40.0, 30.0)), "the first position");
        assert!(!mouse_moved(Some((40.0, 30.0)), (40.0, 30.0)), "a zoom or resize keeps window points");
        assert!(mouse_moved(Some((40.0, 30.0)), (41.0, 30.0)));
    }

    #[test]
    fn keyboard_is_gamepad_drains_chars_and_pure_keyboard_collects_text() {
        let mut chars = std::collections::VecDeque::from(['a' as i32, 'b' as i32, 0]);
        let mut text = Vec::new();
        collect_text(true, || chars.pop_front().unwrap_or(0), |_| true, &mut text);
        assert!(chars.is_empty(), "GetCharPressed queue must be drained");
        assert!(text.is_empty(), "virtual gamepad keyboard must not emit TextInput");

        let mut chars = std::collections::VecDeque::from(['h' as i32, 'i' as i32, 0]);
        let mut text = Vec::new();
        collect_text(false, || chars.pop_front().unwrap_or(0), |k| k == "Enter", &mut text);
        assert_eq!(text, [TextInput::Char('h'), TextInput::Char('i'), TextInput::Submit]);
    }

    #[test]
    fn gizlet_buttons_land_on_rayui_buttons() {
        for (i, b) in device::Button::ALL.iter().enumerate() {
            assert_eq!(format!("{:?}", Button::of_gizlet(i)), format!("{b:?}"));
        }
    }

    #[test]
    fn the_default_keys_follow_device_input() {
        let config = InputConfig::default();
        let mut raw = Raw::default();
        for k in ["KeyK", "KeyO", "KeyP"] {
            raw.set_key(k);
        }
        let pad = RawPad::of_mapped(&config.resolve(&raw));
        assert!(pad.down(Button::A) && pad.down(Button::Select) && pad.down(Button::Start));
        let mut esc = Raw::default();
        esc.set_key("Escape");
        esc.set_key("Tab");
        assert_eq!(RawPad::of_mapped(&config.resolve(&esc)).buttons, [false; BUTTONS], "reserved keys press nothing");
    }

    #[test]
    fn swapping_a_and_b_swaps_activate_and_back_on_controllers() {
        let mut east = Pad::default();
        east.buttons[device::position_index("east").unwrap()] = true;
        let raw = Raw { keys: 0, pads: vec![east] };
        let mut held = Vec::new();
        held_of(&RawPad::of_mapped(&InputConfig::default().resolve(&raw)), STICK, &mut held);
        assert_eq!(held, [Held::Activate]);
        let mut swapped = InputConfig::default();
        swapped.swap_ab(true);
        held.clear();
        held_of(&RawPad::of_mapped(&swapped.resolve(&raw)), STICK, &mut held);
        assert_eq!(held, [Held::Back]);
    }

    #[test]
    fn changing_swap_ab_after_construction_swaps_the_controllers() {
        let mut controls = Controls::with_config(InputConfig::default());
        let east = device::position_index("east").unwrap();
        assert!(controls.input.config.gamepad[device::Button::A as usize].contains(&east));
        controls.swap_ab = true;
        controls.sync_swap();
        assert!(controls.input.config.gamepad[device::Button::B as usize].contains(&east));
        controls.swap_ab = false;
        controls.sync_swap();
        assert!(controls.input.config.gamepad[device::Button::A as usize].contains(&east));
    }

    #[test]
    fn a_second_controller_counts() {
        let idle = RawPad { name: Some("one".into()), ..RawPad::default() };
        let mut active = RawPad::default();
        active.set(Button::A);
        let mut pad = RawPad::default();
        for p in [idle, active] {
            pad.merge(&p);
        }
        assert!(pad.down(Button::A));
        assert_eq!(pad.name.as_deref(), Some("one"));
        let mut pad = RawPad::default();
        pad.merge_axis(1, 0.9);
        pad.merge_axis(1, 0.0);
        assert_eq!(pad.axes[1], 0.9);
    }

    #[test]
    fn a_stick_inside_a_large_dead_zone_does_not_move() {
        let pad = RawPad { axes: [0.0, 0.6, 0.0, 0.0, 0.0, 0.0], ..RawPad::default() };
        let mut held = Vec::new();
        held_of(&pad, STICK, &mut held);
        assert_eq!(held, [Held::Move(Dir::Down)]);
        held.clear();
        held_of(&pad, STICK.max(0.7), &mut held);
        assert!(held.is_empty());
    }

    #[test]
    fn system_keys_are_shown_but_do_not_act() {
        let mut raw = RawInput::default();
        raw.pad.name = Some("pad".into());
        raw.system.set(Button::VolumeUp);
        raw.keys.set(Button::A);
        let shown = raw.merged();
        assert!(shown.down(Button::VolumeUp) && shown.down(Button::A));
        assert_eq!(shown.name.as_deref(), Some("pad"));
        let mut held = Vec::new();
        held_of(&raw.pad, STICK, &mut held);
        assert!(held.is_empty());
    }

    #[test]
    fn directions_repeat_and_buttons_do_not() {
        let mut r = Repeater::default();
        let down = [Held::Move(Dir::Down), Held::Activate];
        let mut out = Vec::new();
        r.step(&[], &down, 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Down), Action::Activate]);
        out.clear();
        for _ in 0..30 {
            r.step(&[], &down, 0.02, &mut out);
        }
        assert!(out.len() >= 2 && out.iter().all(|a| *a == Action::Move(Dir::Down)), "{out:?}");
    }

    #[test]
    fn quick_taps_between_frames_each_act_once() {
        let mut r = Repeater::default();
        for _ in 0..2 {
            let mut out = Vec::new();
            r.step(&[Held::Activate], &[], 0.1, &mut out);
            assert_eq!(out, [Action::Activate]);
        }
        let mut out = Vec::new();
        r.step(&[Held::Move(Dir::Right)], &[Held::Move(Dir::Right)], 0.1, &mut out);
        assert_eq!(out, [Action::Move(Dir::Right)]);
        out.clear();
        r.step(&[], &[Held::Move(Dir::Right)], 0.2, &mut out);
        assert!(out.is_empty(), "{out:?}");
        r.step(&[], &[Held::Move(Dir::Right)], 0.2, &mut out);
        assert_eq!(out, [Action::Move(Dir::Right)], "repeats after the delay");
    }

    #[test]
    fn frame_stutter_does_not_burst_back_to_back_repeats_on_recovery() {
        let mut r = Repeater::default();
        let mut out = Vec::new();
        r.step(&[], &[Held::Move(Dir::Right)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Right)]);

        for _ in 0..6 {
            out.clear();
            r.step(&[], &[Held::Move(Dir::Right)], 0.1, &mut out);
        }

        // Immediately after stalled frames recover to 60 FPS, wait a full REPEAT_EVERY.
        for _ in 0..4 {
            out.clear();
            r.step(&[], &[Held::Move(Dir::Right)], 0.016, &mut out);
            assert!(out.is_empty(), "unexpected burst repeat after stutter: {out:?}");
        }
        out.clear();
        r.step(&[], &[Held::Move(Dir::Right)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Right)]);
    }

    #[test]
    fn moves_come_before_activation_whatever_reported_them() {
        let mut r = Repeater::default();
        let mut out = Vec::new();
        r.step(&[Held::Activate], &[Held::Move(Dir::Down)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Down), Action::Activate]);
        let mut r = Repeater::default();
        let mut out = Vec::new();
        r.step(&[], &[Held::Activate, Held::Move(Dir::Down)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Down), Action::Activate]);
    }

    #[test]
    fn controls_feedback_delegation_returns_capabilities_without_panicking() {
        let mut controls = Controls::with_config(InputConfig::default());
        let caps: Capabilities = controls.capabilities();
        assert_eq!(caps.rumble, caps.rumble_devices > 0);
        for zone in &caps.leds {
            let _: LedPosition = zone.position;
            let _: &LedZone = zone;
        }
        controls.rumble(1.0, 0.5, 100);
        controls.rumble(f32::NAN, -1.0, 0);
        controls.stop_rumble();
        controls.set_led(255, 128, 0);
        controls.set_led_zone(0, 10, 20, 30);
        controls.set_led_zone(99, 10, 20, 30);
        controls.clear_leds();
    }

    #[cfg(not(target_os = "emscripten"))]
    #[test]
    fn virtual_gamepad_feeds_pad_without_keyboard_crosstalk() {
        let path = std::env::temp_dir().join(format!("gizlet-rayui-vpad-{}.bin", std::process::id()));
        let mut writer = device::virtual_input::VirtualPadWriter::create(&path).unwrap();
        let mut input = device::Input::with_virtual_input(InputConfig::default(), Some(path.clone()));
        writer.publish(device::Button::A.bit() | device::Button::Down.bit(), 0, [(0.0, 0.0); 2], [0.0; 2], 0).unwrap();

        let frame = input.read(0.0);
        assert!(!frame.keyboard_is_gamepad);
        assert_eq!(frame.controllers, [device::virtual_input::VIRTUAL_CONTROLLER_NAME]);
        let pad = RawPad::of_mapped(&frame.pads);
        let keys = RawPad::of_mapped(&frame.keys);
        assert!(pad.down(Button::A) && pad.down(Button::Down));
        assert_eq!(keys.buttons, [false; BUTTONS]);
        let mut held = Vec::new();
        held_of(&pad, STICK, &mut held);
        assert_eq!(held, [Held::Move(Dir::Down), Held::Activate]);

        let _ = std::fs::remove_file(&path);
    }
}
