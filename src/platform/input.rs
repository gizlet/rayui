//! Controls, turned into what components understand.
//!
//! Each frame the physical state of every button is collected into a
//! [`RawPad`] from the keyboard, raylib's gamepads and, on Gizlet OS, the
//! handheld's own evdev devices. Components never see buttons: they get
//! semantic [`Action`]s, with auto-repeat for held directions and the A/B swap
//! applied to controller buttons (the keyboard's Enter and Escape keep their
//! meaning), and [`Pointer`] events from the mouse, and later touch screens.
//!
//! Programs that map buttons themselves, such as a launcher or a button
//! test, read the same state before it becomes actions with
//! [`Controls::read_raw`].

use crate::geom::Dir;
use raylib_sys::{self as ffi, GamepadAxis as Axis, GamepadButton as G, KeyboardKey as K};

/// What the user asked for, whatever they pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// D-pad, left stick or arrow keys. On a focused slider or choice, left
    /// and right become [`Action::Adjust`].
    Move(Dir),
    /// A (or B with A/B swapped), Enter, Space; a tap on a touch screen.
    Activate,
    /// B, Escape, Backspace.
    Back,
    /// Change the focused value by this many steps.
    Adjust(f32),
    /// L and R, Q and E: the previous (-1) or next (1) tab or page.
    Page(i8),
    /// X, I, Tab: the focused element's secondary action, such as starring it.
    Secondary,
    /// Y, U: a page-wide action, such as search or refresh.
    Tertiary,
    /// Start, `=`: the app's menu.
    Menu,
    /// Select, `-`.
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

/// A physical button. Face buttons are named by position, Nintendo style:
/// A right, B bottom, X top, Y left.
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

/// The controls' physical state this frame, before it becomes actions.
#[derive(Clone, Debug, Default)]
pub struct RawInput {
    /// Controllers: the handheld's own devices on Gizlet OS, otherwise every
    /// raylib gamepad, and the web page's virtual controller.
    pub pad: RawPad,
    /// The keyboard's equivalents of the buttons. In text mode only the arrows
    /// count; the other keys type into `text`.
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

/// Keyboard equivalents of the buttons.
const KEYS: [(K, Button); 21] = [
    (K::KEY_UP, Button::Up),
    (K::KEY_DOWN, Button::Down),
    (K::KEY_LEFT, Button::Left),
    (K::KEY_RIGHT, Button::Right),
    (K::KEY_ENTER, Button::A),
    (K::KEY_SPACE, Button::A),
    (K::KEY_K, Button::A),
    (K::KEY_ESCAPE, Button::B),
    (K::KEY_BACKSPACE, Button::B),
    (K::KEY_J, Button::B),
    (K::KEY_I, Button::X),
    (K::KEY_TAB, Button::X),
    (K::KEY_U, Button::Y),
    (K::KEY_Q, Button::L1),
    (K::KEY_E, Button::R1),
    (K::KEY_ONE, Button::L2),
    (K::KEY_THREE, Button::R2),
    (K::KEY_EQUAL, Button::Start),
    (K::KEY_MINUS, Button::Select),
    (K::KEY_RIGHT_BRACKET, Button::VolumeUp),
    (K::KEY_LEFT_BRACKET, Button::VolumeDown),
];

/// Keys that type while a text field takes the keyboard: all but the arrows,
/// which keep moving the focus.
fn text_key(k: K) -> bool {
    !matches!(k, K::KEY_UP | K::KEY_DOWN | K::KEY_LEFT | K::KEY_RIGHT)
}

/// raylib's gamepad buttons; raylib names face buttons by position too.
const PAD_BUTTONS: [(G, Button); 17] = [
    (G::GAMEPAD_BUTTON_LEFT_FACE_UP, Button::Up),
    (G::GAMEPAD_BUTTON_LEFT_FACE_DOWN, Button::Down),
    (G::GAMEPAD_BUTTON_LEFT_FACE_LEFT, Button::Left),
    (G::GAMEPAD_BUTTON_LEFT_FACE_RIGHT, Button::Right),
    (G::GAMEPAD_BUTTON_RIGHT_FACE_RIGHT, Button::A),
    (G::GAMEPAD_BUTTON_RIGHT_FACE_DOWN, Button::B),
    (G::GAMEPAD_BUTTON_RIGHT_FACE_UP, Button::X),
    (G::GAMEPAD_BUTTON_RIGHT_FACE_LEFT, Button::Y),
    (G::GAMEPAD_BUTTON_LEFT_TRIGGER_1, Button::L1),
    (G::GAMEPAD_BUTTON_RIGHT_TRIGGER_1, Button::R1),
    (G::GAMEPAD_BUTTON_LEFT_TRIGGER_2, Button::L2),
    (G::GAMEPAD_BUTTON_RIGHT_TRIGGER_2, Button::R2),
    (G::GAMEPAD_BUTTON_MIDDLE_LEFT, Button::Select),
    (G::GAMEPAD_BUTTON_MIDDLE_RIGHT, Button::Start),
    (G::GAMEPAD_BUTTON_MIDDLE, Button::Home),
    (G::GAMEPAD_BUTTON_LEFT_THUMB, Button::L3),
    (G::GAMEPAD_BUTTON_RIGHT_THUMB, Button::R3),
];

fn raylib_pads() -> Vec<(i32, String)> {
    (0..4)
        .filter(|&i| unsafe { ffi::IsGamepadAvailable(i) })
        .map(|i| unsafe {
            let p = ffi::GetGamepadName(i);
            let name = if p.is_null() {
                format!("Gamepad {}", i + 1)
            } else {
                std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
            };
            (i, name)
        })
        .collect()
}

fn raylib_pad(index: i32, name: String) -> RawPad {
    let mut raw = RawPad { name: Some(name), ..RawPad::default() };
    for (g, b) in PAD_BUTTONS {
        if unsafe { ffi::IsGamepadButtonDown(index, g as i32) } {
            raw.set(b);
        }
    }
    let axes = [
        Axis::GAMEPAD_AXIS_LEFT_X,
        Axis::GAMEPAD_AXIS_LEFT_Y,
        Axis::GAMEPAD_AXIS_RIGHT_X,
        Axis::GAMEPAD_AXIS_RIGHT_Y,
        Axis::GAMEPAD_AXIS_LEFT_TRIGGER,
        Axis::GAMEPAD_AXIS_RIGHT_TRIGGER,
    ];
    for (slot, a) in raw.axes.iter_mut().zip(axes) {
        let v = unsafe { ffi::GetGamepadAxisMovement(index, a as i32) };
        // Triggers rest at -1 or 0 depending on the mapping; only the pressed half counts.
        *slot = if matches!(a, Axis::GAMEPAD_AXIS_LEFT_TRIGGER | Axis::GAMEPAD_AXIS_RIGHT_TRIGGER) {
            v.clamp(0.0, 1.0)
        } else {
            v
        };
    }
    raw
}

/// A held control that maps to an action, before auto-repeat.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    Move(Dir),
    Activate,
    Back,
    Page(i8),
    Secondary,
    Tertiary,
    Menu,
    Select,
}

impl Held {
    /// Every held control, in the order its actions are reported.
    const ORDER: [Held; 12] = [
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
        Held::Menu,
        Held::Select,
    ];

    fn action(self) -> Action {
        match self {
            Held::Move(d) => Action::Move(d),
            Held::Activate => Action::Activate,
            Held::Back => Action::Back,
            Held::Page(p) => Action::Page(p),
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

/// The controls held on `pad`, with A and B swapped when `swap_ab`.
fn held_of(pad: &RawPad, swap_ab: bool, out: &mut Vec<Held>) {
    let (lx, ly) = (pad.axes[0], pad.axes[1]);
    let (a, b) = if swap_ab { (Button::B, Button::A) } else { (Button::A, Button::B) };
    let pairs = [
        (Held::Move(Dir::Up), pad.down(Button::Up) || ly < -STICK),
        (Held::Move(Dir::Down), pad.down(Button::Down) || ly > STICK),
        (Held::Move(Dir::Left), pad.down(Button::Left) || lx < -STICK),
        (Held::Move(Dir::Right), pad.down(Button::Right) || lx > STICK),
        (Held::Activate, pad.down(a)),
        (Held::Back, pad.down(b)),
        (Held::Secondary, pad.down(Button::X)),
        (Held::Tertiary, pad.down(Button::Y)),
        (Held::Page(-1), pad.down(Button::L1)),
        (Held::Page(1), pad.down(Button::R1)),
        (Held::Menu, pad.down(Button::Start)),
        (Held::Select, pad.down(Button::Select)),
    ];
    for (h, down) in pairs {
        if down && !out.contains(&h) {
            out.push(h);
        }
    }
}

/// Keys held when text mode starts or ends must be released before they act
/// again: Escape that closes the on-screen keyboard must not also go back, and
/// Enter that submits must not press the field under it.
#[derive(Default)]
struct KeyGate {
    text_mode: bool,
    blocked: Vec<i32>,
}

impl KeyGate {
    /// Call once a frame with the keys down now.
    fn update(&mut self, text_mode: bool, down: &[i32]) {
        if text_mode != self.text_mode {
            self.text_mode = text_mode;
            self.blocked = down.to_vec();
        } else {
            self.blocked.retain(|k| down.contains(k));
        }
    }

    fn allows(&self, key: i32) -> bool {
        !self.blocked.contains(&key)
    }
}

/// Buttons held on a host's virtual controller, one bit per [`Button`] index.
pub static VIRTUAL_BUTTONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Buttons pressed since the last frame, so a tap released before the next
/// frame still counts as held for one frame.
static VIRTUAL_TAPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The virtual buttons to treat as held this frame; clears the taps.
fn virtual_buttons() -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    VIRTUAL_BUTTONS.load(Relaxed) | VIRTUAL_TAPS.swap(0, Relaxed)
}

/// Presses (`down` != 0) or releases a virtual controller button by its
/// [`Button`] index. The web page calls it as `Module._rayui_virtual_button`.
#[cfg_attr(target_os = "emscripten", no_mangle)]
pub extern "C" fn rayui_virtual_button(index: u32, down: i32) {
    if index as usize >= BUTTONS {
        return;
    }
    let bit = 1 << index;
    if down != 0 {
        VIRTUAL_BUTTONS.fetch_or(bit, std::sync::atomic::Ordering::Relaxed);
        VIRTUAL_TAPS.fetch_or(bit, std::sync::atomic::Ordering::Relaxed);
    } else {
        VIRTUAL_BUTTONS.fetch_and(!bit, std::sync::atomic::Ordering::Relaxed);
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
                        next += REPEAT_EVERY;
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
    /// A and B swapped on controllers, as Gizlet OS's setting asks (`GIZLET_SWAP_AB=1`).
    pub swap_ab: bool,
    repeater: Repeater,
    gate: KeyGate,
    /// Buttons the handheld's devices pressed since the previous read.
    presses: RawPad,
    /// The mouse's last position in window points, which a change of scale
    /// (a zoom or a resize) does not move.
    mouse: Option<(f32, f32)>,
    mouse_down: bool,
    #[cfg(all(target_os = "linux", feature = "gizlet-os"))]
    evdev: super::evdev::Evdev,
}

impl Default for Controls {
    fn default() -> Controls {
        Controls::new(std::env::var("GIZLET_SWAP_AB").is_ok_and(|v| v == "1"))
    }
}

impl Controls {
    pub fn new(swap_ab: bool) -> Controls {
        Controls {
            swap_ab,
            repeater: Repeater::default(),
            gate: KeyGate::default(),
            presses: RawPad::default(),
            mouse: None,
            mouse_down: false,
            #[cfg(all(target_os = "linux", feature = "gizlet-os"))]
            evdev: Default::default(),
        }
    }

    /// Names of the connected controllers.
    pub fn gamepads(&self) -> Vec<String> {
        #[cfg(all(target_os = "linux", feature = "gizlet-os"))]
        {
            let pads = self.evdev.pads();
            if !pads.is_empty() {
                return pads;
            }
        }
        raylib_pads().into_iter().map(|(_, n)| n).collect()
    }

    /// Reads this frame's controls. While `text_mode` is on, the keyboard types
    /// instead of pressing buttons, except for the arrow keys. `scale` converts
    /// window points to logical units.
    pub fn read(&mut self, dt: f32, time: f64, text_mode: bool, scale: f32) -> Input {
        let raw = self.read_raw(time, text_mode);
        let mut input = Input { text: raw.text.clone(), ..Input::default() };
        let mut down = Vec::new();
        held_of(&raw.pad, self.swap_ab, &mut down);
        held_of(&raw.keys, false, &mut down);
        let mut pressed = Vec::new();
        held_of(&self.presses, self.swap_ab, &mut pressed);
        self.repeater.step(&pressed, &down, dt, &mut input.actions);
        input.busy = !down.is_empty() || !pressed.is_empty();

        self.read_mouse(scale, &mut input.pointer);
        input.busy |= self.mouse_down;
        input.hover = self.mouse.map(|(x, y)| (x / scale, y / scale));
        input.raw = raw.merged();
        input
    }

    /// Buttons the handheld's own controllers pressed since the previous
    /// [`Controls::read_raw`], including ones released again before it, so a
    /// quick tap between two frames is not lost. A and B are not swapped, and
    /// the volume keys the system handles are left out. What is held now is
    /// in [`RawInput::pad`]. Only Gizlet OS's evdev devices report presses.
    pub fn presses(&self) -> &RawPad {
        &self.presses
    }

    /// Reads this frame's buttons, sticks and typing without turning them into
    /// actions or applying the A/B swap. While `text_mode` is on, the keyboard
    /// types instead of pressing buttons, except for the arrow keys. Keys held
    /// when `text_mode` changes count again only once released. `time` is in
    /// seconds, for rescanning the handheld's devices.
    pub fn read_raw(&mut self, time: f64, text_mode: bool) -> RawInput {
        let mut input = RawInput::default();
        let down_now: Vec<i32> =
            KEYS.iter().map(|(k, _)| *k as i32).filter(|&k| unsafe { ffi::IsKeyDown(k) }).collect();
        self.gate.update(text_mode, &down_now);
        let gate = &self.gate;
        let key = |k: K| gate.allows(k as i32) && unsafe { ffi::IsKeyDown(k as i32) };
        let key_pressed =
            |k: K| gate.allows(k as i32) && unsafe { ffi::IsKeyPressed(k as i32) || ffi::IsKeyPressedRepeat(k as i32) };
        if text_mode {
            loop {
                let c = unsafe { ffi::GetCharPressed() };
                if c == 0 {
                    break;
                }
                if let Some(ch) = char::from_u32(c as u32) {
                    input.text.push(TextInput::Char(ch));
                }
            }
            if key_pressed(K::KEY_BACKSPACE) {
                input.text.push(TextInput::Backspace);
            }
            if key_pressed(K::KEY_ENTER) {
                input.text.push(TextInput::Submit);
            }
            if key_pressed(K::KEY_ESCAPE) {
                input.text.push(TextInput::Cancel);
            }
        } else {
            // Drain typed characters so they don't arrive when a text field opens later.
            while unsafe { ffi::GetCharPressed() } != 0 {}
        }

        for (k, b) in KEYS {
            if (!text_mode || !text_key(k)) && key(k) {
                input.keys.set(b);
            }
        }

        // The handheld's own devices replace raylib's view of the same gamepad.
        self.presses = RawPad::default();
        #[cfg(all(target_os = "linux", feature = "gizlet-os"))]
        let own = {
            self.evdev.poll_presses(time, &mut self.presses);
            self.evdev.state(&mut input.pad, &mut input.system)
        };
        #[cfg(not(all(target_os = "linux", feature = "gizlet-os")))]
        let own = {
            let _ = time;
            false
        };
        if !own {
            // Every connected controller counts, not only the first.
            for (i, name) in raylib_pads() {
                input.pad.merge(&raylib_pad(i, name));
            }
        }
        // The web page's on-screen handheld is a controller too.
        let virtual_buttons = virtual_buttons();
        for b in Button::ALL {
            if virtual_buttons & (1 << b as u32) != 0 {
                input.pad.set(b);
            }
        }
        input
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

/// Whether the mouse moved from `last` to `now`, both in window points.
fn mouse_moved(last: Option<(f32, f32)>, now: (f32, f32)) -> bool {
    last.is_some_and(|(px, py)| (px - now.0).abs() > 0.01 || (py - now.1).abs() > 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_mouse_moving_is_a_movement() {
        assert!(!mouse_moved(None, (40.0, 30.0)), "the first position");
        assert!(!mouse_moved(Some((40.0, 30.0)), (40.0, 30.0)), "a zoom or resize keeps window points");
        assert!(mouse_moved(Some((40.0, 30.0)), (41.0, 30.0)));
    }

    #[test]
    fn keys_type_in_text_mode_except_the_arrows() {
        assert!(text_key(K::KEY_EQUAL));
        assert!(text_key(K::KEY_ENTER));
        for arrow in [K::KEY_UP, K::KEY_DOWN, K::KEY_LEFT, K::KEY_RIGHT] {
            assert!(!text_key(arrow));
        }
    }

    #[test]
    fn keys_held_across_text_mode_changes_wait_for_release() {
        let (esc, enter) = (K::KEY_ESCAPE as i32, K::KEY_ENTER as i32);
        let mut gate = KeyGate::default();
        gate.update(true, &[]);
        assert!(gate.allows(esc));
        // Escape closes the keyboard and is still down on the next frame.
        gate.update(false, &[esc]);
        assert!(!gate.allows(esc));
        gate.update(false, &[esc]);
        assert!(!gate.allows(esc), "still held");
        gate.update(false, &[]);
        assert!(gate.allows(esc), "released");
        // Enter that opened the keyboard does not type into it.
        gate.update(true, &[enter]);
        assert!(!gate.allows(enter));
    }

    #[test]
    fn a_virtual_tap_between_frames_counts_once() {
        rayui_virtual_button(Button::Down as u32, 1);
        rayui_virtual_button(Button::Down as u32, 0);
        let bit = 1 << Button::Down as u32;
        assert_eq!(virtual_buttons() & bit, bit, "held for the next frame");
        assert_eq!(virtual_buttons() & bit, 0, "and released after it");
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
        // An idle stick on a later controller does not cancel an earlier one.
        let mut pad = RawPad::default();
        pad.merge_axis(1, 0.9);
        pad.merge_axis(1, 0.0);
        assert_eq!(pad.axes[1], 0.9);
    }

    #[test]
    fn swapping_a_and_b_swaps_activate_and_back() {
        let mut pad = RawPad::default();
        pad.set(Button::A);
        let mut held = Vec::new();
        held_of(&pad, false, &mut held);
        assert_eq!(held, [Held::Activate]);
        held.clear();
        held_of(&pad, true, &mut held);
        assert_eq!(held, [Held::Back]);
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
        held_of(&raw.pad, false, &mut held);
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
        // Two taps, each pressed and released between two frames.
        for _ in 0..2 {
            let mut out = Vec::new();
            r.step(&[Held::Activate], &[], 0.1, &mut out);
            assert_eq!(out, [Action::Activate]);
        }
        // A press still held when the frame reads it acts once, and its
        // repeats start from the press.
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
    fn moves_come_before_activation_whatever_reported_them() {
        let mut r = Repeater::default();
        // A tapped on the handheld while the stick is pushed down.
        let mut out = Vec::new();
        r.step(&[Held::Activate], &[Held::Move(Dir::Down)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Down), Action::Activate]);
        // A held on a pad and Down on the keyboard.
        let mut r = Repeater::default();
        let mut out = Vec::new();
        r.step(&[], &[Held::Activate, Held::Move(Dir::Down)], 0.016, &mut out);
        assert_eq!(out, [Action::Move(Dir::Down), Action::Activate]);
    }
}
