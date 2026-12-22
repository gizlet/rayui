//! # rayui
//!
//! Gizlet-style user interfaces for Rust and raylib: declarative, driven by
//! a gamepad first and ready for pointers, laid out in logical units so one
//! layout fits a 640×480 handheld, a desktop window and a browser.
//!
//! ```no_run
//! use rayui::prelude::*;
//!
//! #[derive(Default)]
//! struct Counter {
//!     n: i32,
//! }
//!
//! #[derive(Clone)]
//! enum Msg {
//!     Add(i32),
//! }
//!
//! impl App for Counter {
//!     type Msg = Msg;
//!
//!     fn view(&self) -> Element<Msg> {
//!         page("Counter")
//!             .body(
//!                 column([
//!                     text(self.n.to_string()).style(Type::Display),
//!                     row([button("-1").on_press(Msg::Add(-1)), button("+1").on_press(Msg::Add(1))]).gap(16.0),
//!                 ])
//!                 .gap(24.0)
//!                 .center()
//!                 .fill(),
//!             )
//!             .into()
//!     }
//!
//!     fn update(&mut self, msg: Msg, _cx: &mut Cx) {
//!         match msg {
//!             Msg::Add(d) => self.n += d,
//!         }
//!     }
//! }
//!
//! fn main() {
//!     rayui::run(Counter::default());
//! }
//! ```
//!
//! See the README for the model: how elements, layout, focus, input and the
//! shell fit together.

pub mod app;
pub mod element;
pub mod focus;
pub mod geom;
pub mod icons;
pub mod images;
pub mod ime;
pub mod keyboard;
pub mod layout;
pub mod media;
pub mod paint;
pub mod platform;
pub mod runtime;
pub mod shell;
pub mod theme;
pub mod widgets;

pub use app::{run, viewport, App, Cx};
pub use raylib_sys as ffi;

/// Everything an app's `view` and `update` usually need.
pub mod prelude {
    pub use crate::app::{run, viewport, App, Cx};
    pub use crate::element::{Align, Badge, ButtonStyle, Element, Justify, Size, Trailing};
    pub use crate::geom::{Dir, Insets, Rect};
    pub use crate::icons::Icon;
    pub use crate::images::{Fit, ImageSource};
    pub use crate::ime::{Candidate, Dictionaries, Ime, ImeAction, Mode};
    pub use crate::keyboard::{Keyboard, KeyboardEvent, KeyboardMsg};
    pub use crate::paint::Painter;
    pub use crate::platform::fonts::Weight;
    pub use crate::platform::input::{Action, Pointer, TextInput};
    pub use crate::platform::sound::Sfx;
    pub use crate::shell::{dialog, menu, page, picker, toast, Nav, Strings};
    pub use crate::theme::{alpha, hex, mix, rgb, ColorScheme, Density, DensityKind, Role, States, Theme, Type};
    pub use crate::widgets::*;
}
