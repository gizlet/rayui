//! Chinese Pinyin candidate generation:
//! - Tier 1: exact full-reading matches (`LEX[raw]`), adjusted by session MRU recency.
//! - Tier 2 (when Tier 1 misses): unified cost-ranked merge of
//!   1. N-best unigram log-probability Viterbi sentence segmentation on `LEX`
//!      (supporting `'` separators and trailing incomplete syllables),
//!   2. bounded `O(log N + 256)` prefix completions via `PREF` / `LEX` range scan,
//!   3. syllable-initial abbreviation (`ABBR`) exact lookup and Viterbi composition.
//! - Tier 3: shorter prefix fallbacks so partial commits keep the remainder editable.

use super::table::{LegacyTable, PinyinDict, ScoredTable, ZhTableV2, PREFIX_SCAN_LIMIT};
use super::{Candidate, MAX_READING, MAX_RECENT};
use std::borrow::Cow;
use std::collections::HashSet;

const VITERBI_K: usize = 3;
const VITERBI_EDGE_WORDS: usize = 3;
const MAX_WORD_SPAN: usize = 24;
const PREFIX_LIMIT: usize = 12;
const MRU_BASE: u32 = MAX_RECENT as u32;
const PREFIX_PENALTY: u32 = 10;
const PARTIAL_TAIL_PENALTY: u32 = 15;
const ABBR_PENALTY: u32 = 12;
const ABBR_VITERBI_PENALTY: u32 = 18;
const ABBR_PREFIX_LIMIT: usize = 5;

pub(crate) fn candidates(raw: &str, data: &'static [u8], recent: &[(String, String)], choices: &mut Vec<Candidate>) {
    let Some(dict) = PinyinDict::parse(data) else { return };
    match dict {
        PinyinDict::V2(table) => candidates_v2(raw, table, recent, choices),
        PinyinDict::V1(legacy) => candidates_v1(raw, legacy, choices),
    }
}

fn mru_rank(recent: &[(String, String)], key: &str, word: &str) -> Option<usize> {
    recent.iter().position(|(k, w)| k == key && w == word)
}

fn mru_viterbi_bonus(recent: &[(String, String)], key: &str, word: &str) -> u8 {
    mru_rank(recent, key, word).map_or(0, |pos| 24u8.saturating_sub((pos / 4) as u8).max(10))
}

fn tier2_score(recent: &[(String, String)], raw: &str, word: &str, base_cost: u32) -> u32 {
    if let Some(rank) = mru_rank(recent, raw, word) {
        rank as u32
    } else {
        MRU_BASE + base_cost
    }
}

fn push_unique(
    choices: &mut Vec<Candidate>,
    seen: &mut HashSet<Cow<'static, str>>,
    text: Cow<'static, str>,
    consumed: usize,
) {
    if seen.insert(text.clone()) {
        choices.push(Candidate { text, consumed });
    }
}

fn candidates_v2(raw: &str, table: ZhTableV2<'static>, recent: &[(String, String)], choices: &mut Vec<Candidate>) {
    if raw.is_empty() || !raw.is_ascii() {
        return;
    }
    let mut seen: HashSet<Cow<'static, str>> = HashSet::new();
    let mut exact_hit = false;
    let mut lex_sentence_hit = false;

    // Tier 1: exact full-reading match in LEX.
    if let Some(row) = table.lex.get(raw) {
        exact_hit = true;
        let has_recent = !recent.is_empty() && recent.iter().any(|(k, _)| k == raw);
        if has_recent {
            let mut ranked: Vec<(Option<usize>, u8, &'static str)> =
                row.iter().map(|(w, cost)| (mru_rank(recent, raw, w), cost, w)).collect();
            // Recently chosen exact-key words come first (most recent first), then table order.
            ranked.sort_by(|a, b| match (a.0, b.0) {
                (Some(ra), Some(rb)) => ra.cmp(&rb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.1.cmp(&b.1),
            });
            for (_, _, word) in ranked {
                push_unique(choices, &mut seen, Cow::Borrowed(word), raw.len());
            }
        } else {
            for (word, _) in row.iter() {
                push_unique(choices, &mut seen, Cow::Borrowed(word), raw.len());
            }
        }
    }

    // Tier 2: full-reading Viterbi sentence, prefix completion, and abbreviation.
    if !exact_hit {
        let mut tier2: Vec<(u32, Cow<'static, str>)> = Vec::new();

        // 2a. Full-reading LEX N-best Viterbi (exact syllables first, then trailing partial syllable).
        let lex_paths = viterbi_table(raw, &table.lex, recent, false);
        if !lex_paths.is_empty() {
            lex_sentence_hit = true;
            for (cost, phrase) in lex_paths {
                let score = tier2_score(recent, raw, &phrase, cost);
                tier2.push((score, Cow::Owned(phrase)));
            }
        } else if !raw.ends_with('\'') {
            for (cost, phrase) in viterbi_lex_partial_tail(raw, &table, recent) {
                let score = tier2_score(recent, raw, &phrase, cost);
                tier2.push((score, Cow::Owned(phrase)));
            }
        }

        // 2b. Direct prefix completion (O(log N) via PREF or bounded <= 256 LEX range scan).
        if !raw.contains('\'') {
            for (word, cost) in prefix_top(&table, raw, PREFIX_LIMIT) {
                let score = tier2_score(recent, raw, word, u32::from(cost) + PREFIX_PENALTY);
                tier2.push((score, Cow::Borrowed(word)));
            }
        }

        // 2c. Abbreviation (initials) exact match + Viterbi composition for multi-word initials.
        if raw.len() >= 2 && !raw.contains('\'') {
            let mut exact_abbr_count = 0usize;
            if let Some(row) = table.abbr.get(raw) {
                for (word, cost) in row.iter() {
                    let score = tier2_score(recent, raw, word, u32::from(cost) + ABBR_PENALTY);
                    tier2.push((score, Cow::Borrowed(word)));
                    exact_abbr_count += 1;
                }
            }
            if raw.len() >= 4 && exact_abbr_count < VITERBI_K {
                for (cost, phrase) in viterbi_table(raw, &table.abbr, recent, true) {
                    let score = tier2_score(recent, raw, &phrase, cost + ABBR_VITERBI_PENALTY);
                    tier2.push((score, Cow::Owned(phrase)));
                }
            }
        }

        tier2.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.as_ref().cmp(b.1.as_ref())));
        for (_, text) in tier2 {
            push_unique(choices, &mut seen, text, raw.len());
        }
    }

    // Tier 3: shorter prefix fallbacks so users can commit a prefix and keep editing the tail.
    let allow_abbr_prefix = !exact_hit && !lex_sentence_hit;
    for end in (1..raw.len()).rev() {
        let prefix = &raw[..end];
        let consumed = end + usize::from(raw[end..].starts_with('\''));
        if let Some(row) = table.lex.get(prefix) {
            for (word, _) in row.iter() {
                push_unique(choices, &mut seen, Cow::Borrowed(word), consumed);
            }
        } else if allow_abbr_prefix && end >= 2 && !prefix.contains('\'') {
            if let Some(row) = table.abbr.get(prefix) {
                for (word, _) in row.iter().take(ABBR_PREFIX_LIMIT) {
                    push_unique(choices, &mut seen, Cow::Borrowed(word), consumed);
                }
            }
        }
    }
}

/// Returns up to `limit` top-frequency completions for `prefix` across `LEX`,
/// in guaranteed worst-case `O(log N + PREFIX_SCAN_LIMIT)` time.
fn prefix_top(table: &ZhTableV2<'static>, prefix: &str, limit: usize) -> Vec<(&'static str, u8)> {
    if prefix.is_empty() || prefix.contains('\'') {
        return Vec::new();
    }
    if let Some(row) = table.pref.get(prefix) {
        return row.iter().take(limit).collect();
    }
    let range = table.lex.prefix_range(prefix);
    let mut best: Vec<(&'static str, u8)> = Vec::with_capacity(limit + 1);
    for idx in range.take(PREFIX_SCAN_LIMIT) {
        let Some((key, row)) = table.lex.row_at(idx) else { continue };
        if key == prefix || key.contains('\'') {
            continue;
        }
        if best.len() == limit && row.min_cost >= best[limit - 1].1 {
            continue;
        }
        for (word, cost) in row.iter().take(2) {
            if best.len() == limit && cost >= best[limit - 1].1 {
                break;
            }
            if let Some(existing) = best.iter_mut().find(|(w, _)| *w == word) {
                if cost < existing.1 {
                    existing.1 = cost;
                    best.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
                }
            } else {
                best.push((word, cost));
                best.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
                best.truncate(limit);
            }
        }
    }
    best
}

/// Generic N-best unigram log-probability Viterbi decoder over any [`ScoredTable`].
fn viterbi_table(
    raw: &str,
    table: &ScoredTable<'static>,
    recent: &[(String, String)],
    require_multi_char: bool,
) -> Vec<(u32, String)> {
    let n = raw.len().min(MAX_READING);
    if n == 0 || n != raw.len() {
        return Vec::new();
    }
    let min_span = if require_multi_char { 2 } else { 1 };
    let mut dp: Vec<Vec<(u32, String)>> = vec![Vec::new(); n + 1];
    dp[n].push((0, String::new()));

    for start in (0..n).rev() {
        if raw.as_bytes()[start] == b'\'' {
            continue;
        }
        let max_end = n.min(start + MAX_WORD_SPAN);
        let mut cands: Vec<(u32, String)> = Vec::new();
        for end in (start + min_span)..=max_end {
            let next = end + usize::from(raw[end..].starts_with('\''));
            if dp[next].is_empty() {
                continue;
            }
            let key = &raw[start..end];
            if require_multi_char && key.contains('\'') {
                continue;
            }
            let Some(row) = table.get(key) else { continue };
            for (word, cost) in row.iter().take(VITERBI_EDGE_WORDS) {
                let eff = u32::from(cost.saturating_sub(mru_viterbi_bonus(recent, key, word)));
                for (tail_cost, tail) in &dp[next] {
                    let mut joined = String::with_capacity(word.len() + tail.len());
                    joined.push_str(word);
                    joined.push_str(tail);
                    cands.push((eff + *tail_cost, joined));
                }
            }
        }
        keep_top_k(&mut cands, VITERBI_K);
        dp[start] = cands;
    }
    std::mem::take(&mut dp[0])
}

/// Viterbi decoder allowing a single incomplete trailing syllable/word prefix at the end of `raw`
/// (e.g. `woxiangwanyoux` -> `我想玩游戏`).
fn viterbi_lex_partial_tail(raw: &str, table: &ZhTableV2<'static>, recent: &[(String, String)]) -> Vec<(u32, String)> {
    let n = raw.len().min(MAX_READING);
    if n < 2 || n != raw.len() {
        return Vec::new();
    }
    let mut dp: Vec<Vec<(u32, String)>> = vec![Vec::new(); n + 1];

    // Seed terminal partial edges (start -> n) where start > 0 so direct full prefix is handled by 2b.
    for start in 1..n {
        if raw.as_bytes()[start] == b'\'' {
            continue;
        }
        let tail_key = &raw[start..n];
        if tail_key.contains('\'') || tail_key.len() > MAX_WORD_SPAN {
            continue;
        }
        let mut edges: Vec<(u32, String)> = prefix_top(table, tail_key, VITERBI_K)
            .into_iter()
            .map(|(w, cost)| (u32::from(cost) + PARTIAL_TAIL_PENALTY, w.to_owned()))
            .collect();
        keep_top_k(&mut edges, VITERBI_K);
        dp[start] = edges;
    }

    for start in (0..n).rev() {
        if raw.as_bytes()[start] == b'\'' {
            continue;
        }
        let mut cands = std::mem::take(&mut dp[start]);
        let max_end = (n - 1).min(start + MAX_WORD_SPAN);
        for end in (start + 1)..=max_end {
            let next = end + usize::from(raw[end..].starts_with('\''));
            if next >= n || dp[next].is_empty() {
                continue;
            }
            let key = &raw[start..end];
            let Some(row) = table.lex.get(key) else { continue };
            for (word, cost) in row.iter().take(VITERBI_EDGE_WORDS) {
                let eff = u32::from(cost.saturating_sub(mru_viterbi_bonus(recent, key, word)));
                for (tail_cost, tail) in &dp[next] {
                    let mut joined = String::with_capacity(word.len() + tail.len());
                    joined.push_str(word);
                    joined.push_str(tail);
                    cands.push((eff + *tail_cost, joined));
                }
            }
        }
        keep_top_k(&mut cands, VITERBI_K);
        dp[start] = cands;
    }
    std::mem::take(&mut dp[0])
}

fn keep_top_k(cands: &mut Vec<(u32, String)>, k: usize) {
    cands.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut kept: Vec<(u32, String)> = Vec::with_capacity(k);
    for (cost, text) in cands.drain(..) {
        if kept.iter().any(|(_, existing)| existing == &text) {
            continue;
        }
        kept.push((cost, text));
        if kept.len() == k {
            break;
        }
    }
    *cands = kept;
}

/// Legacy v1 fallback for external callers supplying custom v1 Chinese tables.
fn candidates_v1(raw: &str, table: LegacyTable<'static>, choices: &mut Vec<Candidate>) {
    if table.lookup(raw).is_none() {
        if let Some(phrase) = segment_v1(raw, table) {
            choices.push(Candidate { text: phrase.into(), consumed: raw.len() });
        }
    }
    for end in (1..=raw.len()).rev() {
        if let Some(words) = table.lookup(&raw[..end]) {
            let consumed = end + usize::from(raw[end..].starts_with('\''));
            choices.extend(words.split(' ').map(|word| Candidate { text: word.into(), consumed }));
        }
    }
}

fn segment_v1(raw: &str, table: LegacyTable<'static>) -> Option<String> {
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
            if let Some(words) = table.lookup(key) {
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
