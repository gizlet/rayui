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
use crate::ime::{Ime, ImeAction};
use crate::platform::input::TextInput;
use crate::shell::{ShellPart, Strings};
use crate::theme::{Role, Theme, Type};
use crate::widgets::{column, field, key, row, stack, text};
use std::rc::Rc;

/// Rows of keys in each layer.
const ROWS: f32 = 5.0;
/// The sheet's padding and the gaps between its title, field and rows.
const SHEET_PAD: f32 = 26.0;
const SHEET_GAP: f32 = 16.0;
const ROW_GAP: f32 = 8.0;
/// Screen left above the sheet.
const ABOVE: f32 = 24.0;

/// The height of the keys and the field on a screen `screen_h` units tall:
/// the theme's control height, or less, so the sheet with the theme's title
/// fits when a zoom leaves fewer units, but never under 36.
pub(crate) fn control_height(theme: &Theme, screen_h: f32) -> f32 {
    let (d, title) = (&theme.density, theme.text(Type::Title));
    let fixed = 2.0 * SHEET_PAD + title.size * title.line + 2.0 * SHEET_GAP + (ROWS - 1.0) * ROW_GAP + ABOVE;
    d.control_height.min((screen_h - fixed) / (ROWS + 1.0)).max(36.0)
}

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
    /// An input-method action from the app's controller mapping.
    Ime(ImeAction),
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
    /// Shared offline composition state. Applications can map their controls
    /// to [`KeyboardMsg::Ime`] without reimplementing candidate handling.
    pub ime: Ime,
    /// Structured fields can opt out while keeping the same keyboard widget.
    pub ime_enabled: bool,
}

impl Keyboard {
    pub fn new(title: impl Into<String>, text: impl Into<String>) -> Keyboard {
        Keyboard {
            title: title.into(),
            text: text.into(),
            masked: false,
            max_len: 200,
            shift: false,
            symbols: false,
            ime: Ime::default(),
            ime_enabled: false,
        }
    }

    pub fn masked(mut self, masked: bool) -> Keyboard {
        self.masked = masked;
        if masked {
            self.ime_enabled = false;
        }
        self
    }

    /// Installs an IME state machine and enables composition for this field.
    pub fn with_ime(mut self, ime: Ime) -> Keyboard {
        self.ime = ime;
        self.ime_enabled = true;
        self
    }

    /// Enables or disables composition for this field. Passwords disable it
    /// automatically through [`Keyboard::masked`].
    pub fn ime_enabled(mut self, enabled: bool) -> Keyboard {
        self.ime_enabled = enabled;
        self
    }

    pub fn allows_ime(&self) -> bool {
        self.ime_enabled && !self.masked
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
            KeyboardMsg::Ime(action) => {
                if !self.allows_ime() {
                    return None;
                }
                if action == ImeAction::Commit {
                    self.commit_ime();
                } else {
                    self.ime.control(action);
                }
            }
            KeyboardMsg::Text(TextInput::Char(c)) => self.type_char(c),
            KeyboardMsg::Text(TextInput::Backspace) => {
                self.backspace();
            }
            KeyboardMsg::Text(TextInput::Submit) => return self.submit(),
            KeyboardMsg::Text(TextInput::Cancel) => {
                if self.allows_ime() && self.ime.composing() {
                    self.ime.cancel();
                } else {
                    return Some(KeyboardEvent::Cancel);
                }
            }
            KeyboardMsg::Back => {
                if !self.backspace() {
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
                self.backspace();
            }
            Key::Space => {
                if self.allows_ime() && self.ime.composing() {
                    self.commit_ime();
                } else {
                    self.type_char(' ');
                }
            }
            Key::Done => {
                if self.allows_ime() && self.ime.composing() {
                    self.commit_ime();
                } else {
                    return self.submit();
                }
            }
        }
        None
    }

    pub fn type_char(&mut self, c: char) {
        if self.allows_ime() {
            let _ = self.ime.input(&mut self.text, self.max_len, c);
        } else {
            self.literal(c);
        }
    }

    fn literal(&mut self, c: char) {
        if !c.is_control() && self.text.chars().count() < self.max_len {
            self.text.push(c);
        }
    }

    fn commit_ime(&mut self) {
        if self.allows_ime() {
            self.ime.commit(&mut self.text, self.max_len);
        }
    }

    fn submit(&mut self) -> Option<KeyboardEvent> {
        if self.allows_ime() && self.ime.composing() {
            self.commit_ime();
            None
        } else {
            Some(KeyboardEvent::Submit(self.text.clone()))
        }
    }

    fn backspace(&mut self) -> bool {
        if self.allows_ime() {
            self.ime.backspace(&mut self.text)
        } else {
            self.text.pop().is_some()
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
                    .key(("key", r, c))
                    .shell(ShellPart::KeyboardControl);
                if r == 1 && c == 0 {
                    el = el.autofocus();
                }
                el
            });
            rows.push(row(cells.collect::<Vec<_>>()).gap(ROW_GAP).fill_width());
        }
        let (m1, m2, m3, m4) = (map.clone(), map.clone(), map.clone(), map.clone());
        let sheet = column([
            text(self.title.clone()).style(Type::Title).fill_width(),
            field(if self.allows_ime() { self.ime.display_text(&self.text) } else { self.text.clone() }, "")
                .masked(self.masked)
                .cursor(true)
                .shell(ShellPart::KeyboardControl),
            column(rows).gap(ROW_GAP).fill_width(),
        ])
        .gap(SHEET_GAP)
        .fill_width()
        .padding(Insets { top: SHEET_PAD, right: 40.0, bottom: SHEET_PAD, left: 40.0 });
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
    fn ime_actions_keep_composition_out_of_committed_text_until_commit() {
        let mut kb = Keyboard::new("t", "").with_ime(Ime::new(crate::ime::Dictionaries::empty()));
        kb.update(KeyboardMsg::Ime(ImeAction::CycleLanguage));
        kb.update(KeyboardMsg::Text(TextInput::Char('n')));
        assert_eq!(kb.text, "");
        assert_eq!(kb.ime.reading(), "n");
        kb.update(KeyboardMsg::Ime(ImeAction::NextCandidate));
        kb.update(KeyboardMsg::Ime(ImeAction::Commit));
        assert_eq!(kb.text, "n");
        assert!(kb.ime.reading().is_empty());
        assert_eq!(kb.update(KeyboardMsg::Key(Key::Done)), Some(KeyboardEvent::Submit("n".into())));
    }

    #[test]
    fn masked_and_opted_out_fields_remain_literal() {
        let mut masked =
            Keyboard::new("password", "").masked(true).with_ime(Ime::new(crate::ime::Dictionaries::empty()));
        masked.update(KeyboardMsg::Text(TextInput::Char('n')));
        assert_eq!(masked.text, "n");
        assert!(!masked.allows_ime());

        let mut plain =
            Keyboard::new("path", "").with_ime(Ime::new(crate::ime::Dictionaries::empty())).ime_enabled(false);
        plain.update(KeyboardMsg::Text(TextInput::Char('n')));
        assert_eq!(plain.text, "n");
        assert!(!plain.allows_ime());
    }

    #[test]
    fn the_sheet_fits_a_short_screen_at_touch_density() {
        use crate::geom::Rect;
        use crate::layout::{layout, tests::Mono, LayoutCx};
        use crate::platform::fonts::Weight;
        use crate::theme::{Density, TextStyle};

        // Touch density keeps its controls on a full-height screen.
        assert_eq!(control_height(&Theme::default().with_density(Density::comfortable()), 720.0), 72.0);
        assert_eq!(control_height(&Theme::default(), 720.0), 58.0);
        // At 140% zoom a 4:3 screen holds 514 units of height, with the
        // default title and with an app's much larger one.
        let (w, h) = (686.0, 720.0 / 1.4);
        crate::app::set_viewport(w, h);
        let default = Theme::default().with_density(Density::comfortable());
        let mut large = default;
        large.typography.title = TextStyle::new(72.0, Weight::Display);
        for theme in [default, large] {
            let mut el = Keyboard::new("Name", "").view(|m| m);
            crate::runtime::apply_density(&mut el, &theme);
            let no_scroll = |_| 0.0;
            let mut cx = LayoutCx { theme: &theme, measure: &mut Mono, offset: &no_scroll };
            let l = layout(&el, Rect::new(0.0, 0.0, w, h), &mut cx);
            let top = l.nodes.iter().map(|n| n.rect.y).fold(f32::INFINITY, f32::min);
            let bottom = l.nodes.iter().map(|n| n.rect.bottom()).fold(0.0, f32::max);
            let title = theme.typography.title.size;
            assert!(top >= -0.01 && bottom <= h + 0.01, "title {title}: the sheet spans {top}..{bottom} of {h}");
        }
        crate::app::set_viewport(1280.0, 720.0);
    }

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
