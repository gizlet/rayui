//! The machine: window and frame loop, controls, fonts and sounds.

// Tests read it on any Linux machine.
#[cfg(all(target_os = "linux", any(feature = "gizlet-os", test)))]
#[cfg_attr(not(feature = "gizlet-os"), allow(dead_code))]
pub mod evdev;
pub mod fonts;
pub mod input;
pub mod sound;
pub mod status;
