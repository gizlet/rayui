//! Japanese romaji-to-kana and whole-word kanji conversion.

use super::table::LegacyTable;
use super::Candidate;

pub(crate) fn candidates(raw: &str, data: &'static [u8], choices: &mut Vec<Candidate>) {
    let Some(table) = LegacyTable::parse(data) else { return };
    let mut rest = raw;
    let mut hira = String::new();
    while !rest.is_empty() {
        // In konnichiha the second n starts ni. A terminal nn is one ん.
        let max = if rest.starts_with("nn") && rest.as_bytes().get(2).is_some_and(|c| b"aiueoy".contains(c)) {
            1
        } else {
            rest.len().min(4)
        };
        let rule = (1..=max).rev().find_map(|n| table.lookup(&rest[..n]).map(|rule| (n, rule)));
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
    let kanji = table.lookup(&hira);
    let distinct = hira != kata;
    choices.push(Candidate { text: hira.into(), consumed });
    if distinct {
        choices.push(Candidate { text: kata.into(), consumed });
    }
    if let Some(words) = kanji {
        choices.extend(words.split(' ').map(|word| Candidate { text: word.into(), consumed }));
    }
}
