//! The handheld's controls read straight from evdev on Gizlet OS.
//!
//! The R36S reports its buttons and sticks as `r36s_Gamepad` and its volume
//! keys as `gpio-keys-vol`. raylib's DRM platform only knows a fixed
//! mapping, so the launcher reads Linux's standard gamepad codes itself:
//! BTN_EAST is A, BTN_SOUTH B, BTN_NORTH X and BTN_WEST Y. Keyboards are
//! left to raylib. Devices are rescanned every two seconds for hotplug.
//!
//! Gizlet OS changes the volume itself when the keys of
//! `/dev/input/gizlet-volume-keys` (or `GIZLET_VOLUME_KEYS_DEVICE`) are
//! pressed, whatever app is in front. Those keys are reported apart, as
//! [`RawInput::system`](super::input::RawInput::system), so an app can show
//! them without acting on them a second time.

use super::input::{Button, RawPad};
use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const KEY_CNT: usize = 0x300;

const KEY_A: usize = 30;
const KEY_VOLUMEDOWN: usize = 114;
const KEY_VOLUMEUP: usize = 115;
const KEY_POWER: usize = 116;
const BTN_SOUTH: usize = 0x130;
const BTN_EAST: usize = 0x131;
const BTN_NORTH: usize = 0x133;
const BTN_WEST: usize = 0x134;
const BTN_TL: usize = 0x136;
const BTN_TR: usize = 0x137;
const BTN_TL2: usize = 0x138;
const BTN_TR2: usize = 0x139;
const BTN_SELECT: usize = 0x13a;
const BTN_START: usize = 0x13b;
const BTN_MODE: usize = 0x13c;
const BTN_THUMBL: usize = 0x13d;
const BTN_THUMBR: usize = 0x13e;
const BTN_DPAD_UP: usize = 0x220;
const BTN_DPAD_DOWN: usize = 0x221;
const BTN_DPAD_LEFT: usize = 0x222;
const BTN_DPAD_RIGHT: usize = 0x223;

const ABS_X: usize = 0x00;
const ABS_Y: usize = 0x01;
const ABS_Z: usize = 0x02;
const ABS_RX: usize = 0x03;
const ABS_RY: usize = 0x04;
const ABS_RZ: usize = 0x05;
const ABS_HAT0X: usize = 0x10;
const ABS_HAT0Y: usize = 0x11;
const ABS_CNT: usize = 0x40;

const MAP: [(usize, Button); 20] = [
    (BTN_DPAD_UP, Button::Up),
    (BTN_DPAD_DOWN, Button::Down),
    (BTN_DPAD_LEFT, Button::Left),
    (BTN_DPAD_RIGHT, Button::Right),
    (BTN_EAST, Button::A),
    (BTN_SOUTH, Button::B),
    (BTN_NORTH, Button::X),
    (BTN_WEST, Button::Y),
    (BTN_TL, Button::L1),
    (BTN_TR, Button::R1),
    (BTN_TL2, Button::L2),
    (BTN_TR2, Button::R2),
    (BTN_SELECT, Button::Select),
    (BTN_START, Button::Start),
    (BTN_MODE, Button::Home),
    (BTN_THUMBL, Button::L3),
    (BTN_THUMBR, Button::R3),
    (KEY_VOLUMEUP, Button::VolumeUp),
    (KEY_VOLUMEDOWN, Button::VolumeDown),
    (KEY_POWER, Button::Power),
];

/// The D-pad direction a hat axis `code` at `value` points in, if any.
fn hat_button(code: usize, value: i32) -> Option<Button> {
    match (code, value.signum()) {
        (ABS_HAT0X, -1) => Some(Button::Left),
        (ABS_HAT0X, 1) => Some(Button::Right),
        (ABS_HAT0Y, -1) => Some(Button::Up),
        (ABS_HAT0Y, 1) => Some(Button::Down),
        _ => None,
    }
}

/// `_IOC(_IOC_READ, 'E', nr, size)`.
fn eviocg(nr: u64, size: usize) -> u64 {
    (2 << 30) | ((size as u64) << 16) | ((b'E' as u64) << 8) | nr
}

fn bit(bits: &[u8], n: usize) -> bool {
    bits.get(n / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
}

#[derive(Clone, Copy, Default)]
struct Abs {
    value: i32,
    min: i32,
    max: i32,
    flat: i32,
}

impl Abs {
    /// -1..1 around the middle of the range, with the driver's dead zone.
    fn centered(self) -> f32 {
        let half = (self.max - self.min) as f32 / 2.0;
        if half <= 0.0 {
            return 0.0;
        }
        let v = self.value as f32 - (self.min as f32 + half);
        if v.abs() <= self.flat as f32 {
            0.0
        } else {
            (v / half).clamp(-1.0, 1.0)
        }
    }

    /// 0..1 from the bottom of the range.
    fn ranged(self) -> f32 {
        let span = (self.max - self.min) as f32;
        if span <= 0.0 {
            0.0
        } else {
            ((self.value - self.min) as f32 / span).clamp(0.0, 1.0)
        }
    }
}

struct Device {
    path: String,
    fd: OwnedFd,
    name: String,
    gamepad: bool,
    /// The system turns this device's volume keys into volume changes.
    system_volume: bool,
    keys: Vec<bool>,
    abs: [Abs; ABS_CNT],
    has_abs: [bool; ABS_CNT],
}

impl Device {
    fn open(path: &str) -> Option<Device> {
        let c = std::ffi::CString::new(path).ok()?;
        let raw = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut keys = [0u8; KEY_CNT / 8];
        if unsafe { libc::ioctl(raw, eviocg(0x20 + EV_KEY as u64, keys.len()) as _, keys.as_mut_ptr()) } < 0 {
            return None;
        }
        let gamepad =
            (BTN_SOUTH..=BTN_THUMBR).any(|b| bit(&keys, b)) || (BTN_DPAD_UP..=BTN_DPAD_RIGHT).any(|b| bit(&keys, b));
        let extra = [KEY_VOLUMEUP, KEY_VOLUMEDOWN, KEY_POWER].iter().any(|&k| bit(&keys, k));
        // Keyboards are raylib's.
        if bit(&keys, KEY_A) || !(gamepad || extra) {
            return None;
        }
        let mut name = [0u8; 256];
        unsafe { libc::ioctl(raw, eviocg(0x06, name.len() - 1) as _, name.as_mut_ptr()) };
        let name = CStr::from_bytes_until_nul(&name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut abs_bits = [0u8; ABS_CNT / 8];
        unsafe { libc::ioctl(raw, eviocg(0x20 + EV_ABS as u64, abs_bits.len()) as _, abs_bits.as_mut_ptr()) };
        let mut abs = [Abs::default(); ABS_CNT];
        let mut has_abs = [false; ABS_CNT];
        for (code, slot) in abs.iter_mut().enumerate() {
            if !bit(&abs_bits, code) {
                continue;
            }
            let mut info: libc::input_absinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::input_absinfo>();
            if unsafe { libc::ioctl(raw, eviocg(0x40 + code as u64, size) as _, &mut info) } == 0 {
                *slot = Abs { value: info.value, min: info.minimum, max: info.maximum, flat: info.flat };
                has_abs[code] = true;
            }
        }
        // Buttons already held when the launcher starts.
        let mut held = [0u8; KEY_CNT / 8];
        unsafe { libc::ioctl(raw, eviocg(0x18, held.len()) as _, held.as_mut_ptr()) };
        let keys = (0..KEY_CNT).map(|k| bit(&held, k)).collect();
        // The configured device, or the default, may be a symlink to the node.
        let configured = std::env::var_os("GIZLET_VOLUME_KEYS_DEVICE").filter(|device| !device.is_empty());
        let system_volume = [configured.as_deref(), Some("/dev/input/gizlet-volume-keys".as_ref())]
            .into_iter()
            .flatten()
            .any(|device| {
                device == path || std::fs::canonicalize(device).is_ok_and(|node| node == std::path::Path::new(path))
            });
        Some(Device { path: path.to_string(), fd, name, gamepad, system_volume, keys, abs, has_abs })
    }

    /// Applies pending events, adding each button that went down to
    /// `presses`, even if it went up again in the same batch. False when the
    /// device is gone.
    fn read(&mut self, presses: &mut RawPad) -> bool {
        let mut events: [libc::input_event; 64] = unsafe { std::mem::zeroed() };
        loop {
            let size = std::mem::size_of_val(&events);
            let n = unsafe { libc::read(self.fd.as_raw_fd(), events.as_mut_ptr().cast(), size) };
            if n < 0 {
                return std::io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN);
            }
            if n == 0 {
                return false;
            }
            let count = n as usize / std::mem::size_of::<libc::input_event>();
            for e in &events[..count] {
                let code = e.code as usize;
                match e.type_ {
                    EV_KEY if code < KEY_CNT && e.value != 2 => {
                        if e.value == 1 && !self.keys[code] {
                            if let Some(&(_, b)) = MAP.iter().find(|&&(key, _)| key == code) {
                                if !self.system_handles(b) {
                                    presses.set(b);
                                }
                            }
                        }
                        self.keys[code] = e.value != 0;
                    }
                    EV_ABS if code < ABS_CNT => {
                        // A hat D-pad pressed into a direction it was not in.
                        if let Some(b) = hat_button(code, e.value) {
                            if hat_button(code, self.abs[code].value) != Some(b) {
                                presses.set(b);
                            }
                        }
                        self.abs[code].value = e.value;
                    }
                    _ => {}
                }
            }
            if count < events.len() {
                return true;
            }
        }
    }

    /// The system acts on this device's volume keys for every app.
    fn system_handles(&self, b: Button) -> bool {
        self.system_volume && matches!(b, Button::VolumeUp | Button::VolumeDown)
    }

    fn apply(&self, pad: &mut RawPad, system: &mut RawPad) {
        for (code, b) in MAP {
            if self.keys[code] {
                if self.system_handles(b) {
                    system.set(b);
                } else {
                    pad.set(b);
                }
            }
        }
        for code in [ABS_HAT0X, ABS_HAT0Y] {
            if let Some(b) = hat_button(code, self.abs[code].value).filter(|_| self.has_abs[code]) {
                pad.set(b);
            }
        }
        for (slot, code) in [ABS_X, ABS_Y, ABS_RX, ABS_RY].into_iter().enumerate() {
            if self.has_abs[code] {
                pad.merge_axis(slot, self.abs[code].centered());
            }
        }
        for (slot, code) in [(4, ABS_Z), (5, ABS_RZ)] {
            if self.has_abs[code] {
                pad.merge_axis(slot, self.abs[code].ranged());
            }
        }
    }
}

#[derive(Default)]
pub struct Evdev {
    devices: Vec<Device>,
    scanned: Option<f64>,
}

impl Evdev {
    /// Reads pending events.
    pub fn poll(&mut self, time: f64) {
        self.poll_presses(time, &mut RawPad::default());
    }

    /// Reads pending events, adding the buttons pressed since the last poll
    /// to `presses`, including ones released again before this poll.
    pub fn poll_presses(&mut self, time: f64, presses: &mut RawPad) {
        if self.scanned.is_none_or(|t| time - t > 2.0) {
            self.scanned = Some(time);
            self.scan();
        }
        self.devices.retain_mut(|d| d.read(presses));
    }

    fn scan(&mut self) {
        let Ok(dir) = std::fs::read_dir("/dev/input") else { return };
        let mut paths: Vec<String> = dir
            .flatten()
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p.rsplit('/').next().is_some_and(|n| n.starts_with("event")))
            .collect();
        paths.sort();
        for path in paths {
            if !self.devices.iter().any(|d| d.path == path) {
                if let Some(d) = Device::open(&path) {
                    self.devices.push(d);
                }
            }
        }
    }

    pub fn pads(&self) -> Vec<String> {
        self.devices.iter().filter(|d| d.gamepad).map(|d| d.name.clone()).collect()
    }

    /// Adds the devices' state to `pad`, and the keys the system handles to
    /// `system`; true when a gamepad is among the devices.
    pub fn state(&self, pad: &mut RawPad, system: &mut RawPad) -> bool {
        for d in &self.devices {
            d.apply(pad, system);
            if d.gamepad && pad.name.is_none() {
                pad.name = Some(d.name.clone());
            }
        }
        self.devices.iter().any(|d| d.gamepad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    /// A gamepad that also has the system's volume keys and a hat D-pad,
    /// read from the other end of a socket.
    fn test_device() -> (Device, UnixStream) {
        let (reader, writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut has_abs = [false; ABS_CNT];
        has_abs[ABS_HAT0X] = true;
        has_abs[ABS_HAT0Y] = true;
        let device = Device {
            path: String::new(),
            fd: reader.into(),
            name: String::new(),
            gamepad: true,
            system_volume: true,
            keys: vec![false; KEY_CNT],
            abs: [Abs::default(); ABS_CNT],
            has_abs,
        };
        (device, writer)
    }

    fn send(writer: &UnixStream, events: &[(u16, usize, i32)]) {
        for &(type_, code, value) in events {
            let mut event: libc::input_event = unsafe { std::mem::zeroed() };
            event.type_ = type_;
            event.code = code as u16;
            event.value = value;
            let size = std::mem::size_of_val(&event);
            assert_eq!(unsafe { libc::write(writer.as_raw_fd(), (&raw const event).cast(), size) }, size as isize);
        }
    }

    #[test]
    fn taps_released_in_the_same_batch_are_still_presses() {
        let (mut device, writer) = test_device();
        // Left and A tapped, the system's volume key tapped, and X only repeating.
        send(
            &writer,
            &[
                (EV_KEY, BTN_DPAD_LEFT, 1),
                (EV_KEY, BTN_DPAD_LEFT, 0),
                (EV_KEY, BTN_EAST, 1),
                (EV_KEY, BTN_EAST, 0),
                (EV_KEY, KEY_VOLUMEUP, 1),
                (EV_KEY, KEY_VOLUMEUP, 0),
                (EV_KEY, BTN_NORTH, 2),
            ],
        );
        let mut presses = RawPad::default();
        assert!(device.read(&mut presses));
        assert!(presses.down(Button::Left) && presses.down(Button::A));
        assert_eq!(presses.buttons.iter().filter(|&&pressed| pressed).count(), 2);
        let (mut held, mut system) = (RawPad::default(), RawPad::default());
        device.apply(&mut held, &mut system);
        assert!(!held.buttons.contains(&true) && !system.buttons.contains(&true), "all released");
        let mut next = RawPad::default();
        assert!(device.read(&mut next));
        assert!(!next.buttons.contains(&true), "a press counts once");
    }

    #[test]
    fn hat_taps_released_in_the_same_batch_are_still_presses() {
        let (mut device, writer) = test_device();
        // Down tapped; Right pushed, swung to Left and back to neutral.
        send(
            &writer,
            &[
                (EV_ABS, ABS_HAT0Y, 1),
                (EV_ABS, ABS_HAT0Y, 0),
                (EV_ABS, ABS_HAT0X, 1),
                (EV_ABS, ABS_HAT0X, -1),
                (EV_ABS, ABS_HAT0X, 0),
            ],
        );
        let mut presses = RawPad::default();
        assert!(device.read(&mut presses));
        assert!(presses.down(Button::Down) && presses.down(Button::Right) && presses.down(Button::Left));
        assert_eq!(presses.buttons.iter().filter(|&&pressed| pressed).count(), 3);
        let (mut held, mut system) = (RawPad::default(), RawPad::default());
        device.apply(&mut held, &mut system);
        assert!(!held.buttons.contains(&true), "back at neutral");
        // Held Up shows as held; another report of it is not a new press.
        send(&writer, &[(EV_ABS, ABS_HAT0Y, -1)]);
        let mut presses = RawPad::default();
        assert!(device.read(&mut presses));
        assert!(presses.down(Button::Up));
        send(&writer, &[(EV_ABS, ABS_HAT0Y, -1)]);
        let mut again = RawPad::default();
        assert!(device.read(&mut again));
        assert!(!again.buttons.contains(&true));
        device.apply(&mut held, &mut system);
        assert!(held.down(Button::Up));
    }
}
