//! Offline multilingual input method (Chinese Pinyin and Japanese romaji).
//!
//! Only committed text belongs in an app's field value; the editable reading
//! and candidate list live inside [`Ime`] and are rebuilt on edits, never on
//! draw. Applications can use the bundled tables (`ime-bundled`, enabled by
//! default) or supply their own generated [`Dictionaries`].

mod pinyin;
mod romaji;
mod table;

use std::borrow::Cow;

pub(crate) const MAX_READING: usize = 32;
pub(crate) const MAX_RECENT: usize = 64;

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
    // Bounded in-memory MRU session frequency boost `(key, word)` — never written to disk.
    recent: Vec<(String, String)>,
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
            recent: Vec::new(),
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
            let committed_key = self.reading[..choice.consumed].trim_end_matches('\'').to_owned();
            let committed_word = choice.text.to_string();
            text.push_str(&choice.text);
            text.push_str(rest);
            if self.mode == Mode::Pinyin && committed_word != committed_key {
                self.record_recent(&committed_key, &committed_word);
            }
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
        let consumed = choice.consumed;
        let committed_key = self.reading[..consumed].trim_end_matches('\'').to_owned();
        let committed_word = choice.text.to_string();
        text.push_str(&choice.text);
        if self.mode == Mode::Pinyin && committed_word != committed_key {
            self.record_recent(&committed_key, &committed_word);
        }
        self.reading.drain(..consumed);
        self.refresh();
        true
    }

    fn record_recent(&mut self, key: &str, word: &str) {
        if key.is_empty() || word.is_empty() {
            return;
        }
        if let Some(pos) = self.recent.iter().position(|(k, w)| k == key && w == word) {
            let pair = self.recent.remove(pos);
            self.recent.insert(0, pair);
        } else {
            self.recent.insert(0, (key.to_owned(), word.to_owned()));
            self.recent.truncate(MAX_RECENT);
        }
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
            Mode::Pinyin => pinyin::candidates(raw, self.dictionaries.pinyin, &self.recent, &mut self.choices),
            Mode::Romaji => romaji::candidates(raw, self.dictionaries.japanese, &mut self.choices),
        }
        // Always allow literal input, including unfinished spellings, via L.
        self.choices.push(Candidate { text: raw.clone().into(), consumed: raw.len() });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::table::{LegacyTable, PinyinDict, ScoredTable, ZhTableV2, PREFIX_SCAN_LIMIT};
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

    fn verify_scored_table(table: ScoredTable<'_>, name: &str) {
        assert!(table.len() > 0, "{name} should not be empty");
        let mut previous = "";
        for i in 0..table.len() {
            let (key, row) = table.row_at(i).unwrap_or_else(|| panic!("{name} row {i} malformed"));
            assert!(key > previous, "{name} keys out of order: {previous:?} >= {key:?}");
            assert!(key.len() <= MAX_READING, "{name} key too long: {key:?}");
            let mut count = 0usize;
            let mut prev_cost = 0u8;
            for (word, cost) in row.iter() {
                assert!(!word.is_empty() && cost >= 1, "{name} invalid entry in {key:?}");
                if count == 0 {
                    assert_eq!(row.min_cost, cost, "{name} min_cost mismatch on {key:?}");
                } else {
                    assert!(cost >= prev_cost, "{name} unsorted costs in {key:?}");
                }
                prev_cost = cost;
                count += 1;
            }
            assert!(count > 0, "{name} empty row for {key:?}");
            assert!(table.get(key).is_some(), "{name} binary search missed {key:?}");
            previous = key;
        }
    }

    #[test]
    fn dictionaries_are_sorted_and_all_rows_are_reachable() {
        let zh = ZhTableV2::parse(TEST_DICTIONARIES.pinyin).expect("zh.bin must be valid RYZH v2");
        verify_scored_table(zh.lex, "zh.lex");
        verify_scored_table(zh.pref, "zh.pref");
        verify_scored_table(zh.abbr, "zh.abbr");

        // Build-time invariant: every plain prefix whose full LEX range exceeds
        // PREFIX_SCAN_LIMIT is precomputed in PREF.
        let mut prefix_counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for i in 0..zh.lex.len() {
            let (key, _) = zh.lex.row_at(i).unwrap();
            for len in 1..=key.len() {
                let prefix = &key[..len];
                if !prefix.contains('\'') {
                    *prefix_counts.entry(prefix).or_insert(0) += 1;
                }
            }
        }
        for (prefix, count) in prefix_counts {
            if zh.pref.get(prefix).is_none() {
                assert!(count <= PREFIX_SCAN_LIMIT, "hot prefix {prefix:?} ({count} rows) missing from PREF");
            }
        }

        let ja = LegacyTable::parse(TEST_DICTIONARIES.japanese).expect("ja.bin must be valid v1");
        let mut previous = "";
        for i in 0..ja.len() {
            let (key, values) = ja.row(i).unwrap();
            assert!(key > previous && !values.is_empty());
            assert_eq!(ja.lookup(key), Some(values));
            if key.is_ascii() {
                assert!(key.len() <= 4);
                if let Some((_, carry)) = values.split_once(' ') {
                    assert!(key.ends_with(carry) && key.len() > carry.len());
                }
            }
            previous = key;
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
            ("lv", "绿"),
            ("zhongwenshurufa", "中文输入法"),
            ("zhizizhangji", "质子掌机"),
            ("woxiangwanyouxi", "我想玩游戏"),
            ("zhegeyouxihenhaowan", "这个游戏很好玩"),
            ("baokemeng", "宝可梦"),
            ("kaiyuanzhangji", "开源掌机"),
            ("saierdachuanshuo", "塞尔达传说"),
            ("wodeshijie", "我的世界"),
            ("wangzherongyao", "王者荣耀"),
            ("guaiwulieren", "怪物猎人"),
            ("yuanshen", "原神"),
            ("fangan", "方案"),
            ("moniqi", "模拟器"),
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
    fn pinyin_supports_abbreviations_prefixes_and_partial_trailing_syllables() {
        // Abbreviations (initials).
        for (raw, expected) in [("nh", "你好"), ("mnq", "模拟器"), ("bkm", "宝可梦")] {
            let ime = draft(Mode::Pinyin, raw);
            assert_eq!(ime.choices()[0].text, expected, "abbr {raw}");
            assert_eq!(ime.choices()[0].consumed, raw.len());
        }
        for (raw, expected) in [("zg", "中国"), ("yx", "游戏"), ("zz", "质子"), ("wd", "我的")] {
            let ime = draft(Mode::Pinyin, raw);
            assert!(
                ime.page().iter().any(|c| c.text == expected && c.consumed == raw.len()),
                "abbr {raw} missing {expected} on first page: {:?}",
                ime.page()
            );
        }
        assert!(draft(Mode::Pinyin, "sz").choices().iter().any(|c| c.text == "设置" && c.consumed == 2));

        // Prefix completion (hot PREF + bounded LEX range scan).
        for (raw, expected) in [
            ("zh", "中"),
            ("zhongg", "中国"),
            ("baokem", "宝可梦"),
            ("saier", "塞尔达"),
            ("moniq", "模拟器"),
            ("nih", "你好"),
        ] {
            let ime = draft(Mode::Pinyin, raw);
            assert!(
                ime.page().iter().any(|c| c.text == expected && c.consumed == raw.len()),
                "prefix {raw} missing {expected} on first page: {:?}",
                ime.page()
            );
        }

        // Multi-syllable with incomplete trailing syllable.
        let ime = draft(Mode::Pinyin, "woxiangwanyoux");
        assert_eq!(ime.choices()[0].text, "我想玩游戏");
        assert_eq!(ime.choices()[0].consumed, "woxiangwanyoux".len());

        // Multi-word abbreviation can commit a prefix and keep the remainder editable.
        let mut ime = draft(Mode::Pinyin, "wdsj");
        let wd_idx = ime.choices().iter().position(|c| c.text == "我的" && c.consumed == 2).unwrap();
        let mut text = String::new();
        assert!(ime.commit_candidate(wd_idx, &mut text, 16));
        assert_eq!((text.as_str(), ime.reading()), ("我的", "sj"));
    }

    #[test]
    fn session_mru_promotes_repeated_choice_without_touching_disk() {
        let mut ime = Ime::new(TEST_DICTIONARIES);
        ime.set_mode(Mode::Pinyin);
        let mut text = String::new();
        for c in "fangan".chars() {
            assert!(ime.input(&mut text, 32, c));
        }
        assert_eq!(ime.choices()[0].text, "方案");
        let alt_idx = ime.choices().iter().position(|c| c.text == "反感").expect("反感 should exist");
        assert!(ime.commit_candidate(alt_idx, &mut text, 32));
        assert_eq!(text, "反感");

        // Re-typing fangan in the same session boosts 反感 ahead of 方案.
        for c in "fangan".chars() {
            assert!(ime.input(&mut text, 32, c));
        }
        assert_eq!(ime.choices()[0].text, "反感");
        ime.cancel();

        // Committing a non-default composed sentence promotes that whole sentence on repeat.
        for c in "nihaoshijie".chars() {
            assert!(ime.input(&mut text, 64, c));
        }
        assert_eq!(ime.choices()[0].text, "你好世界");
        let alt_sent_idx = ime
            .choices()
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, c)| c.consumed == "nihaoshijie".len() && c.text != "nihaoshijie")
            .expect("should have a non-default composed sentence")
            .0;
        let alt_sent = ime.choices()[alt_sent_idx].text.to_string();
        assert!(ime.commit_candidate(alt_sent_idx, &mut text, 64));
        for c in "nihaoshijie".chars() {
            assert!(ime.input(&mut text, 64, c));
        }
        assert_eq!(ime.choices()[0].text, alt_sent);
    }

    #[test]
    fn legacy_v1_chinese_table_remains_compatible() {
        // Build a minimal valid v1 table: "ni 你 拟", "nihao 你好".
        let rows = ["ni 你 拟", "nihao 你好"];
        let mut blob = vec![0u8; 4 * (rows.len() + 1)];
        for (i, row) in rows.iter().enumerate() {
            let off = blob.len() as u32;
            blob[i * 4..i * 4 + 4].copy_from_slice(&off.to_le_bytes());
            blob.extend_from_slice(row.as_bytes());
        }
        let end = blob.len() as u32;
        blob[rows.len() * 4..rows.len() * 4 + 4].copy_from_slice(&end.to_le_bytes());
        let leaked: &'static [u8] = Box::leak(blob.into_boxed_slice());

        assert!(matches!(PinyinDict::parse(leaked), Some(PinyinDict::V1(_))));
        let mut ime = Ime::new(Dictionaries::new(leaked, &[]));
        assert!(ime.set_mode(Mode::Pinyin));
        let mut text = String::new();
        for c in "nihao".chars() {
            assert!(ime.input(&mut text, 16, c));
        }
        assert_eq!(ime.choices()[0].text, "你好");
        assert_eq!(ime.choices()[1].text, "你");
    }

    #[test]
    fn corrupt_tables_and_edge_case_readings_never_panic() {
        // Too-short RYZH headers are not advertised as usable dictionaries.
        assert!(PinyinDict::parse(b"RYZH").is_none());
        let mut short_ime = Ime::new(Dictionaries::new(b"RYZH", &[]));
        assert!(!short_ime.set_mode(Mode::Pinyin));

        // Malformed RYZH headers >= 8 bytes must be rejected cleanly instead of panicking or misparsing as v1.
        for bad in [&b"RYZH\x02\x00\x00\x00short"[..], b"RYZH\x03\x00\x00\x00012345678901234567890123"] {
            assert!(PinyinDict::parse(bad).is_none());
            let mut ime = Ime::new(Dictionaries::new(bad, &[]));
            assert!(ime.set_mode(Mode::Pinyin));
            let mut text = String::new();
            assert!(ime.input(&mut text, 16, 'n'));
            assert_eq!(ime.choices().len(), 1);
            assert_eq!(ime.choices()[0].text, "n");
        }

        // Apostrophe edge cases and single-letter hot prefixes stay safe and non-empty.
        for spelling in ["z", "zh", "xi'", "xi''an"] {
            let ime = draft(Mode::Pinyin, spelling);
            assert!(ime.choices().last().is_some_and(|c| c.text == spelling));
        }
        assert!(draft(Mode::Pinyin, "z").choices().len() > 1);
        assert!(draft(Mode::Pinyin, "xi'").choices()[0].text != "xi'");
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
