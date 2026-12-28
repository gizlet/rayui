//! The on-screen keyboard: a sheet of keys the focus moves over, which a
//! physical keyboard can also type into.
//!
//! The app keeps a [`Keyboard`] in its state while text is being entered,
//! shows [`Keyboard::view`] as a page overlay, and passes the
//! [`KeyboardMsg`]s it sends to [`Keyboard::update`]. Every row spans the
//! same ten key units, so the grid keeps its width in both layers; together
//! the letter and symbol layers reach every printable ASCII character.
//!
//! Offline Chinese Pinyin and Japanese romaji composition works out of the box
//! whenever dictionaries are available (bundled by default through the
//! `ime-bundled` feature, or supplied via [`Keyboard::with_ime`]): `Select`
//! cycles input modes, `L`/`R` pick candidates, `L2`/`R2` turn candidate pages,
//! `Y` / `Space` / `Start` commit, and `X` cancels the pending reading.
//! Password fields (`masked(true)`) and fields with `ime_enabled(false)` stay
//! literal.

use crate::element::{Align, Element, KeyFace, Size, Widget};
use crate::geom::{Insets, Rect};
use crate::icons::{self, Icon};
use crate::ime::{Ime, ImeAction, Mode, PAGE_SIZE};
use crate::platform::fonts::Weight;
use crate::platform::input::TextInput;
use crate::shell::{ShellPart, Strings};
use crate::theme::{alpha, Role, TextStyle, Theme, Type};
use crate::widgets::{column, custom, field, key, row, stack, text};
use std::rc::Rc;

/// Rows of keys in each layer.
const ROWS: f32 = 5.0;
/// The sheet's padding and the gaps between its title, field and rows.
const SHEET_PAD: f32 = 26.0;
const SHEET_GAP: f32 = 16.0;
const ROW_GAP: f32 = 8.0;
/// Screen left above the sheet.
const ABOVE: f32 = 24.0;
/// Height of the language-switcher track on the right of the title row.
const MODE_BAR_H: f32 = 32.0;
/// Tighter vertical padding and gaps when the IME candidate strip and compact
/// hint row are shown so the sheet still fits short zoomed screens.
const IME_SHEET_TOP: f32 = 18.0;
const IME_SHEET_BOTTOM: f32 = 12.0;
const IME_SHEET_GAP: f32 = 8.0;
const IME_ROW: f32 = 36.0;
const HINT_ROW: f32 = 22.0;

/// The height of the keys and the field on a screen `screen_h` units tall:
/// the theme's control height, or less, so the sheet with the theme's title
/// fits when a zoom leaves fewer units, but never under 36.
pub(crate) fn control_height(theme: &Theme, screen_h: f32) -> f32 {
    let (d, title) = (&theme.density, theme.text(Type::Title));
    let title_h = (title.size * title.line).max(MODE_BAR_H);
    let fixed = 2.0 * SHEET_PAD + title_h + 2.0 * SHEET_GAP + (ROWS - 1.0) * ROW_GAP + ABOVE;
    d.control_height.min((screen_h - fixed) / (ROWS + 1.0)).max(36.0)
}

/// Same as [`control_height`], reserving vertical room for the IME candidate
/// strip and compact hint line.
pub(crate) fn control_height_ime(theme: &Theme, screen_h: f32) -> f32 {
    let (d, title) = (&theme.density, theme.text(Type::Title));
    let title_h = (title.size * title.line).max(MODE_BAR_H);
    let fixed = IME_SHEET_TOP
        + IME_SHEET_BOTTOM
        + title_h
        + 4.0 * IME_SHEET_GAP
        + IME_ROW
        + (ROWS - 1.0) * ROW_GAP
        + HINT_ROW
        + ABOVE;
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
    /// An input-method action from the sheet's controls or an app's custom mapping.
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
    /// Shared offline composition state. Applications can also map custom
    /// controls to [`KeyboardMsg::Ime`] without reimplementing candidate handling.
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
            ime_enabled: true,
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
        self.ime_enabled && !self.masked && self.ime.has_languages()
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
                match action {
                    ImeAction::Commit => self.commit_ime(),
                    ImeAction::CommitCandidate(i) => {
                        self.ime.commit_candidate(i, &mut self.text, self.max_len);
                    }
                    other => {
                        self.ime.control(other);
                    }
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
        let allows_ime = self.allows_ime();
        let show_ime_bar = allows_ime && self.ime.mode() != Mode::Latin;
        let composing = allows_ime && self.ime.composing();
        let ctrl_part = if show_ime_bar { ShellPart::KeyboardControlIme } else { ShellPart::KeyboardControl };

        let mut rows = Vec::new();
        for (r, keys) in self.rows().into_iter().enumerate() {
            let cells = keys.into_iter().enumerate().map(|(c, k)| {
                let face = match k {
                    Key::Char(ch) => KeyFace::Text(ch.to_string()),
                    Key::Shift => KeyFace::Icon(if self.shift { Icon::ShiftOn } else { Icon::Shift }),
                    Key::Symbols => KeyFace::Text(if self.symbols { "ABC" } else { "#+=" }.into()),
                    Key::Backspace => KeyFace::Icon(Icon::Backspace),
                    Key::Space => KeyFace::Text(if composing { s.ime_commit() } else { s.space }.into()),
                    Key::Done => KeyFace::Text(if composing { s.ime_commit() } else { s.done }.into()),
                };
                let mut el = key(face, k == Key::Done, k == Key::Shift && self.shift)
                    .width(Size::Fill(k.width()))
                    .on_press(map(KeyboardMsg::Key(k)))
                    .key(("key", r, c))
                    .shell(ctrl_part);
                if r == 1 && c == 0 {
                    el = el.autofocus();
                }
                el
            });
            rows.push(row(cells.collect::<Vec<_>>()).gap(ROW_GAP).fill_width());
        }

        let header = if allows_ime {
            let mut select_pill =
                row([text("SELECT").text_style(TextStyle::new(14.0, Weight::Bold)).role(Role::OnSurfaceVariant)])
                    .center()
                    .padding(Insets::xy(10.0, 2.0))
                    .height(Size::Fixed(24.0))
                    .on_tap(map(KeyboardMsg::Ime(ImeAction::CycleLanguage)));
            select_pill.widget =
                Widget::Surface { color: None, role: Role::SurfaceVariant, radius: 12.0, elevation: 0, border: true };

            let mode_pills: Vec<Element<M>> = self
                .ime
                .available_modes()
                .into_iter()
                .map(|mode| {
                    let active = mode == self.ime.mode();
                    let mut pill = row([text(mode.label())
                        .text_style(TextStyle::new(17.0, if active { Weight::Bold } else { Weight::Regular }))
                        .role(if active { Role::OnPrimary } else { Role::OnSurfaceVariant })])
                    .center()
                    .padding(Insets::xy(12.0, 0.0))
                    .height(Size::Fixed(MODE_BAR_H - 6.0))
                    .key(("ime_mode", mode as u8))
                    .on_tap(map(KeyboardMsg::Ime(ImeAction::SetMode(mode))));
                    if active {
                        pill.widget = Widget::Surface {
                            color: None,
                            role: Role::Primary,
                            radius: (MODE_BAR_H - 6.0) * 0.5,
                            elevation: 0,
                            border: false,
                        };
                    }
                    pill
                })
                .collect();
            let mut track =
                row(mode_pills).gap(2.0).align(Align::Center).padding(Insets::all(3.0)).height(Size::Fixed(MODE_BAR_H));
            track.widget = Widget::Surface {
                color: None,
                role: Role::SurfaceVariant,
                radius: MODE_BAR_H * 0.5,
                elevation: 0,
                border: false,
            };
            row([text(self.title.clone()).style(Type::Title).width(Size::Fill(1.0)), select_pill, track])
                .gap(10.0)
                .align(Align::Center)
                .fill_width()
        } else {
            text(self.title.clone()).style(Type::Title).fill_width()
        };

        let input_box = if composing {
            let consumed = self.ime.choices().get(self.ime.selected()).map_or(self.ime.reading().len(), |c| c.consumed);
            composing_field(self.text.clone(), self.ime.reading().to_string(), consumed).shell(ctrl_part)
        } else {
            field(self.text.clone(), "").masked(self.masked).cursor(true).shell(ctrl_part)
        };

        let mut sheet_children = vec![header, input_box];
        if show_ime_bar {
            sheet_children.push(self.candidate_bar(&s, &map));
        }
        sheet_children.push(column(rows).gap(ROW_GAP).fill_width());
        if show_ime_bar {
            let has_pages = self.ime.choices().len() > PAGE_SIZE;
            sheet_children.push(ime_hint_row(composing, has_pages, s));
        }

        let (sheet_gap, pad_top, pad_bottom) = if show_ime_bar {
            (IME_SHEET_GAP, IME_SHEET_TOP, IME_SHEET_BOTTOM)
        } else {
            (SHEET_GAP, SHEET_PAD, SHEET_PAD)
        };
        let mut sheet = column(sheet_children).gap(sheet_gap).fill_width().padding(Insets {
            top: pad_top,
            right: 40.0,
            bottom: pad_bottom,
            left: 40.0,
        });
        sheet.widget = Widget::Surface { color: None, role: Role::Surface, radius: 28.0, elevation: 3, border: false };
        let scrim = Element::new(Widget::Scrim).fill();
        let m_text = map.clone();
        let mut root = stack([scrim, column([sheet]).fill().justify(crate::element::Justify::End)])
            .fill()
            .modal()
            .appear()
            .on_text(move |t| m_text(KeyboardMsg::Text(t)))
            .on_back_hint(map(KeyboardMsg::Back), s.delete)
            .on_tertiary(
                map(if composing { KeyboardMsg::Ime(ImeAction::Commit) } else { KeyboardMsg::Key(Key::Space) }),
                if composing { s.ime_commit() } else { s.space },
            )
            .on_menu(map(KeyboardMsg::Key(Key::Done)), if composing { s.ime_commit() } else { s.done });
        if allows_ime {
            root = root.on_select(map(KeyboardMsg::Ime(ImeAction::CycleLanguage)), s.ime_switch());
        }
        if composing {
            let m_page = map.clone();
            let m_trig = map.clone();
            root = root
                .on_page_hint(
                    move |d| {
                        m_page(KeyboardMsg::Ime(if d < 0 {
                            ImeAction::PreviousCandidate
                        } else {
                            ImeAction::NextCandidate
                        }))
                    },
                    s.ime_choose(),
                )
                .on_trigger(move |d| {
                    m_trig(KeyboardMsg::Ime(if d < 0 { ImeAction::PreviousPage } else { ImeAction::NextPage }))
                })
                .on_secondary(map(KeyboardMsg::Ime(ImeAction::Cancel)), s.cancel);
        }
        root
    }

    fn candidate_bar<M: Clone + 'static>(&self, s: &Strings, map: &Rc<dyn Fn(KeyboardMsg) -> M>) -> Element<M> {
        if !self.ime.composing() {
            let hint = match self.ime.mode() {
                Mode::Pinyin => s.ime_pinyin_hint(),
                Mode::Romaji => s.ime_romaji_hint(),
                Mode::Latin => "",
            };
            return row([text(hint).style(Type::Caption).role(Role::OnSurfaceVariant)])
                .align(Align::Center)
                .padding(Insets::xy(14.0, 0.0))
                .height(Size::Fixed(IME_ROW))
                .fill_width();
        }
        let start = self.ime.page_start();
        let selected = self.ime.selected();
        let pills: Vec<Element<M>> = self
            .ime
            .page()
            .iter()
            .enumerate()
            .map(|(offset, cand)| {
                let idx = start + offset;
                let active = idx == selected;
                let mut pill = row([text(cand.text.as_ref())
                    .text_style(TextStyle::new(21.0, if active { Weight::Bold } else { Weight::Regular }))
                    .role(if active { Role::OnPrimary } else { Role::OnSurface })])
                .center()
                .padding(Insets::xy(14.0, 0.0))
                .height(Size::Fixed(IME_ROW))
                .key(("ime_cand", idx))
                .on_tap(map(KeyboardMsg::Ime(ImeAction::CommitCandidate(idx))));
                pill.widget = Widget::Surface {
                    color: None,
                    role: if active { Role::Primary } else { Role::SurfaceVariant },
                    radius: IME_ROW * 0.5,
                    elevation: 0,
                    border: false,
                };
                pill
            })
            .collect();

        let mut bar_children = vec![row(pills).gap(8.0).align(Align::Center).width(Size::Fill(1.0))];
        if self.ime.too_long() {
            bar_children.push(text(s.ime_too_long()).text_style(TextStyle::new(19.0, Weight::Bold)).role(Role::Error));
        }
        if self.ime.choices().len() > PAGE_SIZE {
            let pages = self.ime.choices().len().div_ceil(PAGE_SIZE);
            let current = selected / PAGE_SIZE + 1;
            let pager_btn = |glyph: &'static str, action: ImeAction| {
                let mut b =
                    row([text(glyph).text_style(TextStyle::new(20.0, Weight::Bold)).role(Role::OnSurfaceVariant)])
                        .center()
                        .width(Size::Fixed(28.0))
                        .height(Size::Fixed(28.0))
                        .on_tap(map(KeyboardMsg::Ime(action)));
                b.widget = Widget::Surface {
                    color: None,
                    role: Role::SurfaceVariant,
                    radius: 14.0,
                    elevation: 0,
                    border: false,
                };
                b
            };
            bar_children.push(
                row([
                    pager_btn("‹", ImeAction::PreviousPage),
                    text(format!("{current}/{pages}"))
                        .text_style(TextStyle::new(18.0, Weight::Regular))
                        .role(Role::OnSurfaceVariant),
                    pager_btn("›", ImeAction::NextPage),
                ])
                .gap(6.0)
                .align(Align::Center),
            );
        }
        row(bar_children).gap(12.0).align(Align::Center).height(Size::Fixed(IME_ROW)).fill_width()
    }
}

/// Text field showing committed text followed by the underlined active reading.
fn composing_field<M>(committed: String, reading: String, consumed: usize) -> Element<M> {
    custom(move |p, r, _| {
        p.draw_pass(|p| {
            let c = p.colors();
            let radius = p.theme.shape.medium;
            p.rect(r.x, r.y, r.w, r.h, radius, c.surface_variant);
            let st = p.theme.text(Type::Body);
            let pad = p.theme.density.padding;
            let max_tw = (r.w - pad * 2.0 - 6.0).max(0.0);
            let split = consumed.min(reading.len());
            let (head, tail) =
                if reading.is_char_boundary(split) { reading.split_at(split) } else { (reading.as_str(), "") };
            let head_w = p.measure(head, st.size, Weight::Bold);
            let tail_w = p.measure(tail, st.size, Weight::Bold);
            let committed_w = p.measure(&committed, st.size, st.weight);
            let scroll_x = (committed_w + head_w + tail_w - max_tw).max(0.0);
            p.push_clip(Rect::new(r.x + pad, r.y, (r.w - pad * 2.0).max(0.0), r.h));
            let mut x = r.x + pad - scroll_x;
            if !committed.is_empty() {
                x += p.text_mid(&committed, x, r.cy(), st.size, st.weight, c.on_surface);
            }
            let underline_y = r.cy() + st.size * 0.56;
            if !head.is_empty() {
                let w = p.text_mid(head, x, r.cy(), st.size, Weight::Bold, c.primary);
                p.rect(x, underline_y, w, 2.5, 1.25, c.primary);
                x += w;
            }
            if !tail.is_empty() {
                let w = p.text_mid(tail, x, r.cy(), st.size, Weight::Bold, c.on_surface_variant);
                p.rect(x, underline_y, w, 2.0, 1.0, alpha(c.primary, 0.35));
                x += w;
            }
            p.rect(x + 2.0, r.cy() - st.size * 0.6, 2.5, st.size * 1.2, 1.0, c.primary);
            p.pop_clip();
        });
    })
    .fill_width()
}

/// Compact IME button hints shown along the bottom of the keyboard sheet.
/// Only buttons invariant under A/B swap are listed here.
fn ime_hint_row<M>(composing: bool, has_pages: bool, s: Strings) -> Element<M> {
    custom(move |p, r, _| {
        p.draw_pass(|p| {
            let c = p.colors();
            let mut items: Vec<(&'static str, &'static str)> = Vec::with_capacity(5);
            if composing {
                items.push(("L R", s.ime_choose()));
                if has_pages {
                    items.push(("L2 R2", s.ime_pages()));
                }
                items.push(("X", s.cancel));
                items.push(("Y", s.ime_commit()));
                items.push(("SELECT", s.ime_switch()));
            } else {
                items.push(("SELECT", s.ime_switch()));
                items.push(("Y", s.space));
                items.push(("START", s.done));
            }
            let (size, glyph_h) = (18.0, 20.0);
            let radius = glyph_h * 0.5;
            let cy = r.cy();
            let mut x = r.right();
            for &(glyph, label) in items.iter().rev() {
                let lw = p.measure(label, size, Weight::Regular);
                let gw = if glyph.chars().count() == 1 { glyph_h } else { icons::pill_width(p, glyph, glyph_h) };
                if x - lw - 6.0 - gw < r.x {
                    break;
                }
                x -= lw;
                p.text_mid(label, x, cy, size, Weight::Regular, c.on_surface_variant);
                x -= 6.0;
                if glyph.chars().count() == 1 {
                    icons::button_glyph(p, glyph, x - radius, cy, radius, c.on_surface_variant, c.surface);
                } else {
                    icons::pill_glyph(p, glyph, x - gw * 0.5, cy, glyph_h, c.on_surface_variant, c.surface);
                }
                x -= gw + 18.0;
            }
        });
    })
    .height(Size::Fixed(HINT_ROW))
    .fill_width()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::tests::TEST_DICTIONARIES;

    fn ime_keyboard(title: &str, text: &str) -> Keyboard {
        Keyboard::new(title, text).with_ime(Ime::new(TEST_DICTIONARIES))
    }

    #[test]
    fn ime_actions_keep_composition_out_of_committed_text_until_commit() {
        let mut kb = ime_keyboard("t", "");
        assert!(kb.allows_ime());
        kb.update(KeyboardMsg::Ime(ImeAction::CycleLanguage));
        assert_eq!(kb.ime.mode(), Mode::Pinyin);
        for c in "nihao".chars() {
            kb.update(KeyboardMsg::Text(TextInput::Char(c)));
        }
        assert_eq!(kb.text, "");
        assert_eq!(kb.ime.reading(), "nihao");
        kb.update(KeyboardMsg::Ime(ImeAction::Commit));
        assert_eq!(kb.text, "你好");
        assert!(kb.ime.reading().is_empty());
        assert_eq!(kb.update(KeyboardMsg::Key(Key::Done)), Some(KeyboardEvent::Submit("你好".into())));
    }

    #[test]
    fn masked_and_opted_out_fields_remain_literal() {
        let mut masked = Keyboard::new("password", "").masked(true).with_ime(Ime::new(TEST_DICTIONARIES));
        masked.update(KeyboardMsg::Text(TextInput::Char('n')));
        assert_eq!(masked.text, "n");
        assert!(!masked.allows_ime());

        let mut plain = ime_keyboard("path", "").ime_enabled(false);
        plain.update(KeyboardMsg::Text(TextInput::Char('n')));
        assert_eq!(plain.text, "n");
        assert!(!plain.allows_ime());

        let empty = Keyboard::new("empty", "").with_ime(Ime::new(crate::ime::Dictionaries::empty()));
        assert!(!empty.allows_ime());
    }

    #[test]
    fn keyboard_view_drives_ime_end_to_end_with_gamepad_and_pointer() {
        use crate::layout::tests::lay;
        use crate::platform::input::{Action, Input, Pointer};
        use crate::runtime::{apply_density, Runtime};

        let theme = Theme::default();
        let mut rt = Runtime::new();
        let mut kb = ime_keyboard("Name", "");

        let step = |kb: &mut Keyboard, rt: &mut Runtime, input: Input| -> Option<KeyboardEvent> {
            let mut el = kb.view(|m| m);
            apply_density(&mut el, &theme);
            let l = lay(&el, 960.0, 720.0);
            let msgs = rt.process(&l, &input, &theme, 0.0);
            let mut ev = None;
            for m in msgs {
                if let Some(e) = kb.update(m) {
                    ev = Some(e);
                }
            }
            ev
        };

        // Select switches from Latin -> Pinyin.
        assert_eq!(step(&mut kb, &mut rt, Input { actions: vec![Action::Select], ..Input::default() }), None);
        assert_eq!(kb.ime.mode(), Mode::Pinyin);
        // Typing "nihao" composes without committing.
        assert_eq!(
            step(&mut kb, &mut rt, Input { text: "nihao".chars().map(TextInput::Char).collect(), ..Input::default() }),
            None
        );
        assert_eq!(kb.text, "");
        assert_eq!(kb.ime.reading(), "nihao");
        // R moves to the next candidate ("你"), L2/R2 turns pages, X cancels.
        assert_eq!(step(&mut kb, &mut rt, Input { actions: vec![Action::Page(1)], ..Input::default() }), None);
        assert_eq!(kb.ime.selected(), 1);
        assert_eq!(step(&mut kb, &mut rt, Input { actions: vec![Action::Trigger(1)], ..Input::default() }), None);
        assert!(kb.ime.selected() >= PAGE_SIZE);
        assert_eq!(step(&mut kb, &mut rt, Input { actions: vec![Action::Secondary], ..Input::default() }), None);
        assert!(!kb.ime.composing());
        assert_eq!(kb.text, "");

        // Switch to Japanese by clicking the "かな" pill directly (without stealing focus).
        let mut el = kb.view(|m| m);
        apply_density(&mut el, &theme);
        let l = lay(&el, 960.0, 720.0);
        let kana_rect =
            l.nodes.iter().find(|n| matches!(&n.el.widget, Widget::Text { text, .. } if text == "かな")).unwrap().rect;
        let click_kana = Input {
            pointer: vec![
                Pointer::Down { id: 0, x: kana_rect.cx(), y: kana_rect.cy() },
                Pointer::Up { id: 0, x: kana_rect.cx(), y: kana_rect.cy() },
            ],
            ..Input::default()
        };
        assert_eq!(step(&mut kb, &mut rt, click_kana), None);
        assert_eq!(kb.ime.mode(), Mode::Romaji);

        // Type "nihongo" and click the "日本語" candidate pill to commit it.
        step(&mut kb, &mut rt, Input { text: "nihongo".chars().map(TextInput::Char).collect(), ..Input::default() });
        let mut el = kb.view(|m| m);
        apply_density(&mut el, &theme);
        let l = lay(&el, 960.0, 720.0);
        let kanji_rect = l
            .nodes
            .iter()
            .find(|n| matches!(&n.el.widget, Widget::Text { text, .. } if text == "日本語"))
            .unwrap()
            .rect;
        let click_kanji = Input {
            pointer: vec![
                Pointer::Down { id: 0, x: kanji_rect.cx(), y: kanji_rect.cy() },
                Pointer::Up { id: 0, x: kanji_rect.cx(), y: kanji_rect.cy() },
            ],
            ..Input::default()
        };
        assert_eq!(step(&mut kb, &mut rt, click_kanji), None);
        assert_eq!(kb.text, "日本語");
        assert!(!kb.ime.composing());
        // Start submits once composing is finished.
        assert_eq!(
            step(&mut kb, &mut rt, Input { actions: vec![Action::Menu], ..Input::default() }),
            Some(KeyboardEvent::Submit("日本語".into()))
        );
    }

    #[test]
    fn pager_remains_clickable_after_too_long_rejection() {
        use crate::layout::tests::lay;
        use crate::platform::input::{Input, Pointer};
        use crate::runtime::{apply_density, Runtime};

        let theme = Theme::default();
        let mut rt = Runtime::new();
        let mut kb = ime_keyboard("Short", "").max_len(1);
        kb.update(KeyboardMsg::Ime(ImeAction::SetMode(Mode::Pinyin)));
        for c in "nihao".chars() {
            kb.update(KeyboardMsg::Text(TextInput::Char(c)));
        }
        // Committing the 2-char "你好" exceeds max_len(1) and sets too_long.
        kb.update(KeyboardMsg::Ime(ImeAction::Commit));
        assert!(kb.ime.too_long());
        assert!(kb.text.is_empty());

        // The pager stays visible alongside the error so pointer users can still page.
        let mut el = kb.view(|m| m);
        apply_density(&mut el, &theme);
        let l = lay(&el, 960.0, 720.0);
        let next_rect = l
            .nodes
            .iter()
            .find(|n| matches!(&n.el.widget, Widget::Text { text, .. } if text == "›"))
            .expect("pager next button stays rendered while too_long")
            .rect;
        let click_next = Input {
            pointer: vec![
                Pointer::Down { id: 0, x: next_rect.cx(), y: next_rect.cy() },
                Pointer::Up { id: 0, x: next_rect.cx(), y: next_rect.cy() },
            ],
            ..Input::default()
        };
        for m in rt.process(&l, &click_next, &theme, 0.0) {
            kb.update(m);
        }
        assert!(!kb.ime.too_long());
        assert!(kb.ime.selected() >= PAGE_SIZE);
    }

    #[test]
    fn the_sheet_fits_a_short_screen_at_touch_density() {
        use crate::layout::{layout, tests::Mono, LayoutCx};
        use crate::theme::Density;

        // Touch density keeps its controls on a full-height screen.
        assert_eq!(control_height(&Theme::default().with_density(Density::comfortable()), 720.0), 72.0);
        assert_eq!(control_height(&Theme::default(), 720.0), 58.0);
        assert_eq!(control_height_ime(&Theme::default().with_density(Density::comfortable()), 720.0), 72.0);
        assert_eq!(control_height_ime(&Theme::default(), 720.0), 58.0);
        // At 140% zoom a 4:3 screen holds 514 units of height, with the
        // default title and with an app's much larger one, in both Latin and
        // active IME modes.
        let (w, h) = (686.0, 720.0 / 1.4);
        crate::app::set_viewport(w, h);
        let default = Theme::default().with_density(Density::comfortable());
        let mut large = default;
        large.typography.title = TextStyle::new(72.0, Weight::Display);
        let mut composing = ime_keyboard("Name", "你好");
        composing.update(KeyboardMsg::Ime(ImeAction::SetMode(Mode::Pinyin)));
        for c in "shijie".chars() {
            composing.update(KeyboardMsg::Text(TextInput::Char(c)));
        }
        for (label, kb) in [("latin", ime_keyboard("Name", "")), ("ime", composing)] {
            for theme in [default, large] {
                let mut el = kb.view(|m| m);
                crate::runtime::apply_density(&mut el, &theme);
                let no_scroll = |_| 0.0;
                let mut cx = LayoutCx { theme: &theme, measure: &mut Mono, offset: &no_scroll };
                let l = layout(&el, Rect::new(0.0, 0.0, w, h), &mut cx);
                let top = l.nodes.iter().map(|n| n.rect.y).fold(f32::INFINITY, f32::min);
                let bottom = l.nodes.iter().map(|n| n.rect.bottom()).fold(0.0, f32::max);
                let title = theme.typography.title.size;
                assert!(
                    top >= -0.01 && bottom <= h + 0.01,
                    "{label} title {title}: the sheet spans {top}..{bottom} of {h}"
                );
            }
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
