//! Offline multilingual input method (Chinese Pinyin and Japanese romaji).
//!
//! Only committed text belongs in an app's field value; the editable reading
//! and candidate list live inside [`Ime`] and are rebuilt on edits, never on
//! draw. Applications can use the bundled tables (`ime-bundled`, enabled by
//! default) or supply their own generated [`Dictionaries`].

use std::borrow::Cow;
use std::cmp::Ordering;

const MAX_READING: usize = 32;

/// The immutable language data used by an [`Ime`]. Applications can provide
/// their own generated tables, while the optional `ime-bundled` feature makes
/// the standard Chinese and Japanese tables available from [`Ime::bundled`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dictionaries {
    pub pinyin: &'static [u8],
    pub japanese: &'static [u8],
}

impl Dictionaries {
    pub const fn new(pinyin: &'static [u8], japanese: &'static [u8]) -> Self {
        Self { pinyin, japanese }
    }

    pub const fn empty() -> Self {
        Self { pinyin: &[], japanese: &[] }
    }

    pub const fn has_pinyin(&self) -> bool {
        self.pinyin.len() >= 8
    }

    pub const fn has_japanese(&self) -> bool {
        self.japanese.len() >= 8
    }

    pub const fn is_empty(&self) -> bool {
        !self.has_pinyin() && !self.has_japanese()
    }
}

#[cfg(feature = "ime-bundled")]
pub const BUNDLED_DICTIONARIES: Dictionaries =
    Dictionaries::new(include_bytes!("../assets/ime/zh.bin"), include_bytes!("../assets/ime/ja.bin"));

#[cfg(feature = "ime-bundled")]
pub const BUNDLED_NOTICES: &str = include_str!("../assets/ime/NOTICES.txt");
pub const PAGE_SIZE: usize = 5;

// build_ime.py writes an offset table followed by sorted "reading value ..."
// records. Leave the tables in read-only storage, including all homophones.
fn lookup(data: &'static [u8], key: &str) -> Option<&'static str> {
    if data.len() < 8 {
        return None;
    }
    let read = |i: usize| -> Option<usize> {
        let start = i.checked_mul(4)?;
        let end = start.checked_add(4)?;
        Some(u32::from_le_bytes(data.get(start..end)?.try_into().ok()?) as usize)
    };
    let first = read(0)?;
    if first < 8 || first % 4 != 0 || first > data.len() {
        return None;
    }
    let count = first / 4 - 1;
    let last = read(count)?;
    if last != data.len() || count == 0 {
        return None;
    }
    let (mut lo, mut hi) = (0, count - 1);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let a = read(mid)?;
        let b = read(mid + 1)?;
        if a > b || b > data.len() {
            return None;
        }
        let row = data.get(a..b)?;
        let end = row.iter().position(|&b| b == b' ')?;
        match row[..end].cmp(key.as_bytes()) {
            Ordering::Less => lo = mid + 1,
            Ordering::Greater => {
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            }
            Ordering::Equal => return std::str::from_utf8(&row[end + 1..]).ok(),
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeAction {
    /// Cycle through the available input modes (Latin, Pinyin, Japanese romaji).
    CycleLanguage,
    /// Switch directly to a specific input mode (ignored if its table is absent).
    SetMode(Mode),
    PreviousCandidate,
    NextCandidate,
    PreviousPage,
    NextPage,
    SelectCandidate(usize),
    /// Select candidate `index` and commit it (handled by [`crate::keyboard::Keyboard::update`]
    /// or [`Ime::commit_candidate`]).
    CommitCandidate(usize),
    /// Commit the currently highlighted candidate (handled by [`crate::keyboard::Keyboard::update`]
    /// or [`Ime::commit`]).
    Commit,
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Latin,
    Pinyin,
    Romaji,
}

impl Mode {
    pub const fn label(self) -> &'static str {
        match self {
            Mode::Latin => "ABC",
            Mode::Pinyin => "拼音",
            Mode::Romaji => "かな",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub text: Cow<'static, str>,
    // ASCII bytes consumed. Selecting 你 in nihao keeps hao editable.
    pub consumed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ime {
    dictionaries: Dictionaries,
    mode: Mode,
    reading: String,
    choices: Vec<Candidate>,
    selected: usize,
    too_long: bool,
}

impl Default for Ime {
    fn default() -> Self {
        #[cfg(feature = "ime-bundled")]
        {
            Self::bundled()
        }
        #[cfg(not(feature = "ime-bundled"))]
        {
            Self::new(Dictionaries::empty())
        }
    }
}

impl Ime {
    pub fn new(dictionaries: Dictionaries) -> Self {
        Self {
            dictionaries,
            mode: Mode::Latin,
            reading: String::new(),
            choices: Vec::new(),
            selected: 0,
            too_long: false,
        }
    }

    #[cfg(feature = "ime-bundled")]
    pub fn bundled() -> Self {
        Self::new(BUNDLED_DICTIONARIES)
    }

    pub fn dictionaries(&self) -> Dictionaries {
        self.dictionaries
    }

    /// Whether at least one non-Latin dictionary is loaded.
    pub fn has_languages(&self) -> bool {
        !self.dictionaries.is_empty()
    }

    /// Whether `mode` is supported by the loaded dictionaries.
    pub fn supports(&self, mode: Mode) -> bool {
        match mode {
            Mode::Latin => true,
            Mode::Pinyin => self.dictionaries.has_pinyin(),
            Mode::Romaji => self.dictionaries.has_japanese(),
        }
    }

    /// The input modes available with the loaded dictionaries, in cycle order.
    pub fn available_modes(&self) -> Vec<Mode> {
        let mut modes = vec![Mode::Latin];
        if self.dictionaries.has_pinyin() {
            modes.push(Mode::Pinyin);
        }
        if self.dictionaries.has_japanese() {
            modes.push(Mode::Romaji);
        }
        modes
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Switches directly to `mode` if supported, cancelling any pending draft.
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if !self.supports(mode) {
            return false;
        }
        if self.mode != mode || self.composing() {
            self.cancel();
            self.mode = mode;
            true
        } else {
            false
        }
    }

    pub fn label(&self) -> &'static str {
        self.mode.label()
    }

    pub fn reading(&self) -> &str {
        &self.reading
    }
    pub fn composing(&self) -> bool {
        !self.reading.is_empty()
    }
    pub fn choices(&self) -> &[Candidate] {
        &self.choices
    }
    pub fn selected(&self) -> usize {
        self.selected
    }
    pub fn page(&self) -> &[Candidate] {
        let start = self.page_start();
        &self.choices[start..(start + PAGE_SIZE).min(self.choices.len())]
    }
    pub fn page_start(&self) -> usize {
        self.selected / PAGE_SIZE * PAGE_SIZE
    }
    /// The committed text followed by the editable reading for a field view.
    pub fn display_text(&self, committed: &str) -> String {
        if self.reading.is_empty() {
            committed.to_owned()
        } else {
            format!("{committed}{}", self.reading)
        }
    }

    pub fn too_long(&self) -> bool {
        self.too_long
    }

    /// Keys shared by on-screen keyboards and live search bars. L/R and
    /// triggers retain their usual actions when no syllable is pending.
    ///
    /// [`ImeAction::Commit`] and [`ImeAction::CommitCandidate`] require the
    /// destination text buffer and return `false` here; handle them through
    /// [`Ime::commit`], [`Ime::commit_candidate`], or
    /// [`crate::keyboard::Keyboard::update`].
    pub fn control(&mut self, action: ImeAction) -> bool {
        match action {
            ImeAction::CycleLanguage => {
                let modes = self.available_modes();
                if modes.len() <= 1 {
                    return false;
                }
                let pos = modes.iter().position(|&m| m == self.mode).unwrap_or(0);
                self.cancel();
                self.mode = modes[(pos + 1) % modes.len()];
            }
            ImeAction::SetMode(mode) => return self.set_mode(mode),
            ImeAction::Cancel => {
                if !self.composing() {
                    return false;
                }
                self.cancel();
            }
            ImeAction::Commit | ImeAction::CommitCandidate(_) => return false,
            ImeAction::SelectCandidate(index) => {
                if index >= self.choices.len() {
                    return false;
                }
                self.selected = index;
                self.too_long = false;
                return true;
            }
            _ if !self.composing() => return false,
            ImeAction::PreviousCandidate | ImeAction::NextCandidate | ImeAction::PreviousPage | ImeAction::NextPage => {
                let count = self.choices.len();
                let back = matches!(action, ImeAction::PreviousCandidate | ImeAction::PreviousPage);
                if count > PAGE_SIZE && matches!(action, ImeAction::PreviousPage | ImeAction::NextPage) {
                    let pages = count.div_ceil(PAGE_SIZE);
                    let page = (self.selected / PAGE_SIZE + if back { pages - 1 } else { 1 }) % pages;
                    self.selected = (page * PAGE_SIZE + self.selected % PAGE_SIZE).min(count - 1);
                } else {
                    self.selected = (self.selected + if back { count - 1 } else { 1 }) % count;
                }
                self.too_long = false;
            }
        }
        true
    }

    /// Commits the highlighted candidate to `text`, leaving any unconsumed
    /// spelling editable when a shorter candidate was selected.
    pub fn commit(&mut self, text: &mut String, limit: usize) -> bool {
        self.accept(text, limit)
    }

    /// Selects candidate `index` and commits it to `text`.
    pub fn commit_candidate(&mut self, index: usize, text: &mut String, limit: usize) -> bool {
        if index >= self.choices.len() {
            return false;
        }
        self.selected = index;
        self.accept(text, limit)
    }

    pub fn cancel(&mut self) {
        self.reading.clear();
        self.refresh();
    }

    pub fn backspace(&mut self, text: &mut String) -> bool {
        if self.reading.pop().is_some() {
            self.refresh();
            true
        } else {
            text.pop().is_some()
        }
    }

    pub fn input(&mut self, text: &mut String, limit: usize, c: char) -> bool {
        if c.is_control() {
            return false;
        }
        if self.composing() && c == ' ' {
            return self.accept(text, limit);
        }
        if text.chars().count() >= limit {
            return false;
        }
        let composing_key =
            c.is_ascii_alphabetic() || (c == '\'' && self.composing()) || (c == '-' && self.mode == Mode::Romaji);
        if self.mode != Mode::Latin && composing_key {
            if self.reading.len() == MAX_READING {
                self.too_long = true;
                return false;
            }
            self.reading.push(c.to_ascii_lowercase());
            self.refresh();
            return true;
        }
        // Preserve the order of draft and literal characters, even if the
        // highlighted word only covers a prefix of the reading.
        if !self.finish_before_literal(text, limit) {
            return false;
        }
        text.push(c);
        true
    }

    pub fn finish_before_literal(&mut self, text: &mut String, limit: usize) -> bool {
        if let Some(choice) = self.choices.get(self.selected) {
            let rest = &self.reading[choice.consumed..];
            if text.chars().count() + choice.text.chars().count() + rest.len() >= limit {
                self.too_long = true;
                return false;
            }
            text.push_str(&choice.text);
            text.push_str(rest);
            self.cancel();
        }
        true
    }

    /// A word either fits in its entirety or remains editable.
    pub fn accept(&mut self, text: &mut String, limit: usize) -> bool {
        let Some(choice) = self.choices.get(self.selected) else { return false };
        if text.chars().count() + choice.text.chars().count() > limit {
            self.too_long = true;
            return false;
        }
        text.push_str(&choice.text);
        self.reading.drain(..choice.consumed);
        self.refresh();
        true
    }

    fn refresh(&mut self) {
        self.choices.clear();
        self.selected = 0;
        self.too_long = false;
        if !self.composing() {
            return;
        }
        let raw = &self.reading;
        match self.mode {
            Mode::Latin => unreachable!(),
            Mode::Pinyin => pinyin(raw, self.dictionaries.pinyin, &mut self.choices),
            Mode::Romaji => japanese(raw, self.dictionaries.japanese, &mut self.choices),
        }
        // Always allow literal input, including unfinished spellings, via L.
        self.choices.push(Candidate { text: raw.clone().into(), consumed: raw.len() });
    }
}

fn pinyin(raw: &str, data: &'static [u8], choices: &mut Vec<Candidate>) {
    if lookup(data, raw).is_none() {
        if let Some(phrase) = segment(raw, data) {
            choices.push(Candidate { text: phrase.into(), consumed: raw.len() });
        }
    }
    // Longest word first, then let the user choose a shorter prefix and
    // convert the remainder separately. Skip a separator after that prefix.
    for end in (1..=raw.len()).rev() {
        if let Some(words) = lookup(data, &raw[..end]) {
            let consumed = end + usize::from(raw[end..].starts_with('\''));
            choices.extend(words.split(' ').map(|word| Candidate { text: word.into(), consumed }));
        }
    }
}

/// Prefer the fewest dictionary words, breaking ties in favour of a longer
/// first word. A partial syllable at the end must not be silently dropped.
fn segment(raw: &str, data: &'static [u8]) -> Option<String> {
    let mut best = [None; MAX_READING + 1];
    best[raw.len()] = Some((0, "", raw.len()));
    for start in (0..raw.len()).rev() {
        for end in (start + 1..=raw.len()).rev() {
            let next = end + usize::from(raw[end..].starts_with('\''));
            let Some((cost, _, _)) = best[next] else { continue };
            if best[start].is_some_and(|(n, _, _)| n <= cost + 1) {
                continue;
            }
            let key = &raw[start..end];
            if matches!(key, "m" | "n") {
                continue;
            }
            if let Some(words) = lookup(data, key) {
                best[start] = Some((cost + 1, words.split(' ').next()?, next));
            }
        }
    }
    let mut start = 0;
    let mut phrase = String::new();
    while start < raw.len() {
        let (_, word, next) = best[start]?;
        phrase.push_str(word);
        start = next;
    }
    Some(phrase)
}

fn japanese(raw: &str, data: &'static [u8], choices: &mut Vec<Candidate>) {
    let mut rest = raw;
    let mut hira = String::new();
    while !rest.is_empty() {
        // In konnichiha the second n starts ni. A terminal nn is one ん.
        let max = if rest.starts_with("nn") && rest.as_bytes().get(2).is_some_and(|c| b"aiueoy".contains(c)) {
            1
        } else {
            rest.len().min(4)
        };
        let rule = (1..=max).rev().find_map(|n| lookup(data, &rest[..n]).map(|rule| (n, rule)));
        let Some((n, rule)) = rule else {
            // e.g. sh while waiting for the i in shi.
            hira.push_str(&rest[..1]);
            rest = &rest[1..];
            continue;
        };
        let (kana, carry) = rule.split_once(' ').unwrap_or((rule, ""));
        hira.push_str(kana);
        rest = &rest[n - carry.len()..];
    }
    if hira == raw {
        return;
    }
    let kata: String = hira
        .chars()
        .map(|ch| match ch {
            'ぁ'..='ゖ' => char::from_u32(ch as u32 + 0x60).unwrap(),
            _ => ch,
        })
        .collect();
    let consumed = raw.len();
    let kanji = lookup(data, &hira);
    let distinct = hira != kata;
    choices.push(Candidate { text: hira.into(), consumed });
    if distinct {
        choices.push(Candidate { text: kata.into(), consumed });
    }
    if let Some(words) = kanji {
        choices.extend(words.split(' ').map(|word| Candidate { text: word.into(), consumed }));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const TEST_DICTIONARIES: Dictionaries =
        Dictionaries::new(include_bytes!("../assets/ime/zh.bin"), include_bytes!("../assets/ime/ja.bin"));

    fn draft(mode: Mode, spelling: &str) -> Ime {
        let mut ime = Ime::new(TEST_DICTIONARIES);
        ime.mode = mode;
        let mut text = String::new();
        for c in spelling.chars() {
            assert!(ime.input(&mut text, 64, c));
        }
        assert!(text.is_empty());
        ime
    }

    #[test]
    fn dictionaries_are_sorted_and_all_rows_are_reachable() {
        for (data, japanese) in [(TEST_DICTIONARIES.pinyin, false), (TEST_DICTIONARIES.japanese, true)] {
            let offset = |i: usize| u32::from_le_bytes(data[i * 4..][..4].try_into().unwrap()) as usize;
            let count = offset(0) / 4 - 1;
            assert_eq!(offset(count), data.len());
            let mut previous = "";
            for i in 0..count {
                let row = std::str::from_utf8(&data[offset(i)..offset(i + 1)]).unwrap();
                let (key, values) = row.split_once(' ').unwrap();
                assert!(key > previous && !values.is_empty());
                assert_eq!(lookup(data, key), Some(values));
                if japanese && key.is_ascii() {
                    assert!(key.len() <= 4);
                    if let Some((_, carry)) = values.split_once(' ') {
                        assert!(key.ends_with(carry) && key.len() > carry.len());
                    }
                }
                previous = key;
            }
        }
    }

    #[test]
    fn pinyin_words_phrases_and_separate_syllables() {
        for (raw, expected) in [
            ("nihao", "你好"),
            ("nihaoshijie", "你好世界"),
            ("zhongwen", "中文"),
            ("youxi", "游戏"),
            ("xi'an", "西安"),
            ("chongqing", "重庆"),
            ("nv", "女"),
            ("zhongwenshurufa", "中文输入法"),
            ("zhizizhangji", "质子掌机"),
        ] {
            let ime = draft(Mode::Pinyin, raw);
            assert_eq!(ime.choices()[0].text, expected, "{raw}");
        }
        let mut ime = draft(Mode::Pinyin, "nihao");
        let mut text = String::new();
        ime.control(ImeAction::NextCandidate);
        assert!(ime.accept(&mut text, 2));
        assert_eq!((text.as_str(), ime.reading()), ("你", "hao"));
        assert!(ime.input(&mut text, 2, ' '));
        assert_eq!(text, "你好");
        assert!(!ime.composing());
    }

    #[test]
    fn romaji_handles_n_small_kana_gemination_and_long_vowels() {
        for (raw, expected) in [
            ("konnichiha", "こんにちは"),
            ("konnnichiha", "こんにちは"),
            ("kon'ya", "こんや"),
            ("konnyaku", "こんにゃく"),
            ("kan'i", "かんい"),
            ("hon", "ほん"),
            ("honn", "ほん"),
            ("nya", "にゃ"),
            ("gakkou", "がっこう"),
            ("matcha", "まっちゃ"),
            ("shashin", "しゃしん"),
            ("kyou", "きょう"),
            ("ge-mu", "げーむ"),
            ("xtsu", "っ"),
            ("sh", "sh"),
        ] {
            let ime = draft(Mode::Romaji, raw);
            assert_eq!(ime.choices()[0].text, expected, "{raw}");
        }
        let ime = draft(Mode::Romaji, "nihongo");
        let choices: Vec<_> = ime.choices().iter().map(|c| c.text.as_ref()).collect();
        assert_eq!(choices, ["にほんご", "ニホンゴ", "日本語", "nihongo"]);
        assert_eq!(draft(Mode::Romaji, "ge-mu").choices()[1].text, "ゲーム");
    }

    #[test]
    fn punctuation_pages_and_draft_limits_preserve_text() {
        let mut ime = draft(Mode::Pinyin, "shi");
        ime.control(ImeAction::PreviousPage);
        assert_eq!(ime.page().last().unwrap().text, "shi");
        ime.control(ImeAction::NextPage);
        assert_eq!(ime.selected(), 0);
        let mut text = String::new();
        assert!(ime.input(&mut text, 8, '!'));
        assert_eq!(text, "是!");
        let mut ime = draft(Mode::Romaji, "nihongo");
        ime.control(ImeAction::NextPage);
        assert_eq!(ime.selected(), 1);
        assert!(!ime.input(&mut text, 6, '。'));
        assert_eq!((text.as_str(), ime.reading()), ("是!", "nihongo"));
        assert!(ime.input(&mut text, 7, '。'));
        assert_eq!(text, "是!ニホンゴ。");
        let mut ime = draft(Mode::Pinyin, &"b".repeat(MAX_READING));
        assert!(!ime.input(&mut text, 64, 'a'));
        assert!(ime.too_long());
        ime.control(ImeAction::CycleLanguage);
        assert!(!ime.composing());
        assert_eq!(text, "是!ニホンゴ。");
    }

    #[test]
    fn selection_wraps_and_edits_never_truncate_committed_text() {
        let mut ime = draft(Mode::Pinyin, "shi");
        let mut text = String::from("雪");
        ime.control(ImeAction::PreviousCandidate);
        assert_eq!(ime.choices()[ime.selected()].text, "shi");
        ime.control(ImeAction::NextCandidate);
        assert_eq!(ime.selected(), 0);
        ime.control(ImeAction::NextPage);
        assert_eq!(ime.selected(), 5);
        ime.backspace(&mut text);
        assert_eq!(ime.selected(), 0);
        assert_eq!(ime.reading(), "sh");
        assert!(ime.control(ImeAction::Cancel));
        assert!(!ime.composing());
        assert_eq!(text, "雪");
        let mut ime = draft(Mode::Pinyin, "nihao");
        assert!(!ime.accept(&mut text, 2));
        assert!(ime.too_long());
        assert_eq!((text.as_str(), ime.reading()), ("雪", "nihao"));
        assert!(ime.accept(&mut text, 3));
        assert_eq!(text, "雪你好");
        assert!(!ime.input(&mut text, 3, 'm'));
        assert!(!ime.too_long());
    }

    #[test]
    fn available_modes_set_mode_and_commit_candidate_follow_loaded_dictionaries() {
        let mut empty = Ime::new(Dictionaries::empty());
        assert!(!empty.has_languages());
        assert_eq!(empty.available_modes(), [Mode::Latin]);
        assert!(!empty.control(ImeAction::CycleLanguage));
        assert!(!empty.set_mode(Mode::Pinyin));
        assert_eq!(empty.mode(), Mode::Latin);

        let mut zh_only = Ime::new(Dictionaries::new(TEST_DICTIONARIES.pinyin, &[]));
        assert!(zh_only.has_languages());
        assert_eq!(zh_only.available_modes(), [Mode::Latin, Mode::Pinyin]);
        assert!(!zh_only.set_mode(Mode::Romaji));
        assert!(zh_only.control(ImeAction::CycleLanguage));
        assert_eq!(zh_only.mode(), Mode::Pinyin);
        assert!(zh_only.control(ImeAction::CycleLanguage));
        assert_eq!(zh_only.mode(), Mode::Latin);

        let mut ime = Ime::new(TEST_DICTIONARIES);
        assert_eq!(ime.available_modes(), [Mode::Latin, Mode::Pinyin, Mode::Romaji]);
        assert!(ime.set_mode(Mode::Romaji));
        assert!(!ime.set_mode(Mode::Romaji));
        let mut text = String::new();
        for c in "nihongo".chars() {
            assert!(ime.input(&mut text, 32, c));
        }
        assert!(ime.commit_candidate(2, &mut text, 32));
        assert_eq!(text, "日本語");
        assert!(!ime.composing());
        assert!(!ime.commit_candidate(0, &mut text, 32));
    }
}
