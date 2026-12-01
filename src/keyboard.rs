//! The on-screen keyboard: a sheet of keys the focus moves over, which a
//! physical keyboard can also type into.
//!
//! The app keeps a [`Keyboard`] in its state while text is being entered,
//! shows [`Keyboard::view`] as a page overlay, and passes the
//! [`KeyboardMsg`]s it sends to [`Keyboard::update`]. Every row spans the
//! same ten key units, so the grid keeps its width in both layers; together
//! the letter and symbol layers reach every printable ASCII character.

use crate::element::{Element, KeyFace, Size, Widget};
use crate::geom::Insets;
use crate::icons::Icon;
use crate::platform::input::TextInput;
use crate::shell::Strings;
use crate::theme::{Role, Type};
use crate::widgets::{column, field, key, row, stack, text};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Char(char),
    Shift,
    Symbols,
    Backspace,
    Space,
    Done,
}

impl Key {
    /// Width in key units.
    pub fn width(self) -> f32 {
        match self {
            Key::Char(_) => 1.0,
            Key::Shift | Key::Symbols | Key::Backspace => 1.5,
            Key::Done => 2.0,
            Key::Space => 3.5,
        }
    }
}

/// The width of every row, in key units.
pub const COLUMNS: f32 = 10.0;

const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
const SYMBOLS: [&str; 4] = ["1234567890", "!@#$%^&*()", "`~=+[]{}\\|", ";:'\",./<>?"];

#[derive(Clone, Debug, PartialEq)]
pub enum KeyboardMsg {
    Key(Key),
    /// Typed on a physical keyboard.
    Text(TextInput),
    /// B: deletes, or cancels when there is nothing to delete.
    Back,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyboardEvent {
    Submit(String),
    Cancel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Keyboard {
    pub title: String,
    pub text: String,
    /// Shows dots instead of the text, for passwords.
    pub masked: bool,
    pub max_len: usize,
    pub shift: bool,
    pub symbols: bool,
}

impl Keyboard {
    pub fn new(title: impl Into<String>, text: impl Into<String>) -> Keyboard {
        Keyboard { title: title.into(), text: text.into(), masked: false, max_len: 200, shift: false, symbols: false }
    }

    pub fn masked(mut self, masked: bool) -> Keyboard {
        self.masked = masked;
        self
    }

    pub fn max_len(mut self, n: usize) -> Keyboard {
        self.max_len = n;
        self
    }

    pub fn rows(&self) -> Vec<Vec<Key>> {
        let src = if self.symbols { SYMBOLS } else { LETTERS };
        let upper = self.shift && !self.symbols;
        let mut rows: Vec<Vec<Key>> = src
            .iter()
            .map(|s| s.chars().map(|c| Key::Char(if upper { c.to_ascii_uppercase() } else { c })).collect())
            .collect();
        rows.push(vec![Key::Shift, Key::Symbols, Key::Space, Key::Backspace, Key::Done]);
        rows
    }

    /// Applies a message; returns what the app should do when the text is done.
    pub fn update(&mut self, msg: KeyboardMsg) -> Option<KeyboardEvent> {
        match msg {
            KeyboardMsg::Key(k) => return self.press(k),
            KeyboardMsg::Text(TextInput::Char(c)) => self.type_char(c),
            KeyboardMsg::Text(TextInput::Backspace) => {
                self.text.pop();
            }
            KeyboardMsg::Text(TextInput::Submit) => return Some(KeyboardEvent::Submit(self.text.clone())),
            KeyboardMsg::Text(TextInput::Cancel) => return Some(KeyboardEvent::Cancel),
            KeyboardMsg::Back => {
                if self.text.pop().is_none() {
                    return Some(KeyboardEvent::Cancel);
                }
            }
        }
        None
    }

    fn press(&mut self, key: Key) -> Option<KeyboardEvent> {
        match key {
            Key::Char(c) => {
                self.type_char(c);
                if self.shift && !self.symbols {
                    self.shift = false;
                }
            }
            Key::Shift => self.shift = !self.shift,
            Key::Symbols => self.symbols = !self.symbols,
            Key::Backspace => {
                self.text.pop();
            }
            Key::Space => self.type_char(' '),
            Key::Done => return Some(KeyboardEvent::Submit(self.text.clone())),
        }
        None
    }

    pub fn type_char(&mut self, c: char) {
        if !c.is_control() && self.text.chars().count() < self.max_len {
            self.text.push(c);
        }
    }

    /// The keyboard sheet, over a scrim. `map` wraps its messages in the app's.
    pub fn view<M: Clone + 'static>(&self, map: impl Fn(KeyboardMsg) -> M + 'static) -> Element<M> {
        let s = Strings::current();
        let map: Rc<dyn Fn(KeyboardMsg) -> M> = Rc::new(map);
        let mut rows = Vec::new();
        for (r, keys) in self.rows().into_iter().enumerate() {
            let cells = keys.into_iter().enumerate().map(|(c, k)| {
                let face = match k {
                    Key::Char(ch) => KeyFace::Text(ch.to_string()),
                    Key::Shift => KeyFace::Icon(if self.shift { Icon::ShiftOn } else { Icon::Shift }),
                    Key::Symbols => KeyFace::Text(if self.symbols { "ABC" } else { "#+=" }.into()),
                    Key::Backspace => KeyFace::Icon(Icon::Backspace),
                    Key::Space => KeyFace::Text(s.space.into()),
                    Key::Done => KeyFace::Text(s.done.into()),
                };
                let mut el = key(face, k == Key::Done, k == Key::Shift && self.shift)
                    .width(Size::Fill(k.width()))
                    .on_press(map(KeyboardMsg::Key(k)))
                    .key(("key", r, c));
                if r == 1 && c == 0 {
                    el = el.autofocus();
                }
                el
            });
            rows.push(row(cells.collect::<Vec<_>>()).gap(8.0).fill_width());
        }
        let (m1, m2, m3, m4) = (map.clone(), map.clone(), map.clone(), map.clone());
        let sheet = column([
            text(self.title.clone()).style(Type::Title).fill_width(),
            field(self.text.clone(), "").masked(self.masked).cursor(true),
            column(rows).gap(8.0).fill_width(),
        ])
        .gap(16.0)
        .fill_width()
        .padding(Insets { top: 26.0, right: 40.0, bottom: 26.0, left: 40.0 });
        let mut sheet = sheet;
        sheet.widget = Widget::Surface { color: None, role: Role::Surface, radius: 28.0, elevation: 3, border: false };
        let scrim = Element::new(Widget::Scrim).fill();
        stack([scrim, column([sheet]).fill().justify(crate::element::Justify::End)])
            .fill()
            .modal()
            .appear()
            .on_text(move |t| m1(KeyboardMsg::Text(t)))
            .on_back_hint(m2(KeyboardMsg::Back), s.delete)
            .on_tertiary(m3(KeyboardMsg::Key(Key::Space)), s.space)
            .on_menu(m4(KeyboardMsg::Key(Key::Done)), s.done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_spans_the_grid_and_the_layers_reach_all_of_ascii() {
        let mut kb = Keyboard::new("t", "");
        let mut typed = std::collections::BTreeSet::new();
        for (symbols, shift) in [(false, false), (false, true), (true, false)] {
            kb.symbols = symbols;
            kb.shift = shift;
            for row in kb.rows() {
                assert_eq!(row.iter().map(|k| k.width()).sum::<f32>(), COLUMNS);
                typed.extend(row.iter().filter_map(|k| if let Key::Char(c) = k { Some(*c) } else { None }));
            }
        }
        typed.insert(' ');
        assert_eq!(typed, (' '..='~').collect());
    }

    #[test]
    fn shift_types_one_capital_and_back_deletes_then_cancels() {
        let mut kb = Keyboard::new("t", "");
        kb.update(KeyboardMsg::Key(Key::Shift));
        kb.update(KeyboardMsg::Key(Key::Char('H')));
        kb.update(KeyboardMsg::Key(Key::Char('i')));
        kb.update(KeyboardMsg::Text(TextInput::Char('!')));
        assert_eq!(kb.text, "Hi!");
        assert!(!kb.shift);
        assert_eq!(kb.update(KeyboardMsg::Key(Key::Done)), Some(KeyboardEvent::Submit("Hi!".into())));
        for _ in 0..3 {
            assert_eq!(kb.update(KeyboardMsg::Back), None);
        }
        assert_eq!(kb.update(KeyboardMsg::Back), Some(KeyboardEvent::Cancel));
    }

    #[test]
    fn stops_at_the_length_limit() {
        let mut kb = Keyboard::new("t", "").max_len(2);
        for c in "abc".chars() {
            kb.type_char(c);
        }
        assert_eq!(kb.text, "ab");
    }
}
