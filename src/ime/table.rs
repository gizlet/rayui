//! Zero-copy read-only dictionary table parsers for offline IME data.
//!
//! Supports both:
//! - Legacy v1 offset tables (`ja.bin` and custom external tables): an `N + 1`
//!   little-endian `u32` offset array followed by sorted `"key val1 val2..."`
//!   UTF-8 records.
//! - `RYZH` v2 structured Chinese tables (`zh.bin`): a 32-byte header pointing
//!   to three uniform [`ScoredTable`] sections (`lex`, `pref`, `abbr`), each
//!   carrying quantized unigram log-probability costs (`1..=255`, lower is
//!   more frequent) and per-row minimum costs for bounded prefix pruning.

use std::cmp::Ordering;
use std::ops::Range;

pub(crate) const RYZH_MAGIC: [u8; 4] = *b"RYZH";
pub(crate) const RYZH_VERSION: u16 = 2;
pub(crate) const RYZH_HEADER_LEN: usize = 32;
pub(crate) const PREFIX_SCAN_LIMIT: usize = 256;

#[inline]
fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[inline]
fn read_u16_le(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes: [u8; 2] = data.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

/// Legacy v1 offset table (`ja.bin` and backwards-compatible external tables).
#[derive(Clone, Copy, Debug)]
pub(crate) struct LegacyTable<'a> {
    data: &'a [u8],
    count: usize,
}

impl<'a> LegacyTable<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < 8 {
            return None;
        }
        let first = read_u32_le(data, 0)? as usize;
        if first < 8 || !first.is_multiple_of(4) || first > data.len() {
            return None;
        }
        let count = first / 4 - 1;
        if count == 0 {
            return None;
        }
        let last = read_u32_le(data, count.checked_mul(4)?)? as usize;
        if last != data.len() {
            return None;
        }
        Some(Self { data, count })
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.count
    }

    #[cfg(test)]
    pub(crate) fn row(&self, index: usize) -> Option<(&'a str, &'a str)> {
        if index >= self.count {
            return None;
        }
        let a = read_u32_le(self.data, index.checked_mul(4)?)? as usize;
        let b = read_u32_le(self.data, index.checked_add(1)?.checked_mul(4)?)? as usize;
        if a > b || b > self.data.len() {
            return None;
        }
        let row = std::str::from_utf8(self.data.get(a..b)?).ok()?;
        row.split_once(' ')
    }

    pub(crate) fn lookup(&self, key: &str) -> Option<&'a str> {
        let key_bytes = key.as_bytes();
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let a = read_u32_le(self.data, mid.checked_mul(4)?)? as usize;
            let b = read_u32_le(self.data, mid.checked_add(1)?.checked_mul(4)?)? as usize;
            if a > b || b > self.data.len() {
                return None;
            }
            let row = self.data.get(a..b)?;
            let sep = row.iter().position(|&byte| byte == b' ')?;
            match row[..sep].cmp(key_bytes) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return std::str::from_utf8(&row[sep + 1..]).ok(),
            }
        }
        None
    }
}

/// Zero-copy sorted key -> `[(word, cost)]` table shared by `LEX`, `PREF`, and `ABBR`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScoredTable<'a> {
    offsets: &'a [u8],
    payload: &'a [u8],
    count: usize,
}

/// Parsed view of a single row in a [`ScoredTable`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScoredRow<'a> {
    pub(crate) min_cost: u8,
    entries: &'a [u8],
}

impl<'a> ScoredRow<'a> {
    pub(crate) fn iter(&self) -> ScoredEntries<'a> {
        ScoredEntries { rest: self.entries }
    }
}

/// Zero-allocation iterator over `(word, cost)` entries in a [`ScoredRow`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScoredEntries<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for ScoredEntries<'a> {
    type Item = (&'a str, u8);

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.len() < 2 {
            self.rest = &[];
            return None;
        }
        let word_len = self.rest[0] as usize;
        let cost = self.rest[1];
        let end = 2usize.checked_add(word_len)?;
        if word_len == 0 || cost == 0 || end > self.rest.len() {
            self.rest = &[];
            return None;
        }
        let word = std::str::from_utf8(&self.rest[2..end]).ok()?;
        self.rest = &self.rest[end..];
        Some((word, cost))
    }
}

impl<'a> ScoredTable<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let count = read_u32_le(bytes, 0)? as usize;
        let offsets_bytes = count.checked_add(1)?.checked_mul(4)?;
        let offsets_end = 4usize.checked_add(offsets_bytes)?;
        if offsets_end > bytes.len() {
            return None;
        }
        let offsets = &bytes[4..offsets_end];
        let payload = &bytes[offsets_end..];
        if read_u32_le(offsets, 0)? as usize != 0 {
            return None;
        }
        if read_u32_le(offsets, count.checked_mul(4)?)? as usize != payload.len() {
            return None;
        }
        Some(Self { offsets, payload, count })
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.count
    }

    fn row_slice(&self, index: usize) -> Option<&'a [u8]> {
        if index >= self.count {
            return None;
        }
        let a = read_u32_le(self.offsets, index.checked_mul(4)?)? as usize;
        let b = read_u32_le(self.offsets, index.checked_add(1)?.checked_mul(4)?)? as usize;
        if a > b || b > self.payload.len() {
            return None;
        }
        self.payload.get(a..b)
    }

    pub(crate) fn row_at(&self, index: usize) -> Option<(&'a str, ScoredRow<'a>)> {
        let slice = self.row_slice(index)?;
        let key_len = *slice.first()? as usize;
        let min_cost_idx = 1usize.checked_add(key_len)?;
        let entries_start = min_cost_idx.checked_add(1)?;
        if key_len == 0 || entries_start > slice.len() {
            return None;
        }
        let key = std::str::from_utf8(&slice[1..min_cost_idx]).ok()?;
        let min_cost = slice[min_cost_idx];
        if min_cost == 0 {
            return None;
        }
        Some((key, ScoredRow { min_cost, entries: &slice[entries_start..] }))
    }

    fn row_key_bytes(&self, index: usize) -> Option<&'a [u8]> {
        let slice = self.row_slice(index)?;
        let key_len = *slice.first()? as usize;
        let end = 1usize.checked_add(key_len)?;
        if key_len == 0 || end > slice.len() {
            return None;
        }
        Some(&slice[1..end])
    }

    pub(crate) fn get(&self, key: &str) -> Option<ScoredRow<'a>> {
        let target = key.as_bytes();
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let row_key = self.row_key_bytes(mid)?;
            match row_key.cmp(target) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return self.row_at(mid).map(|(_, row)| row),
            }
        }
        None
    }

    fn lower_bound_bytes(&self, target: &[u8]) -> usize {
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.row_key_bytes(mid) {
                Some(row_key) if row_key < target => lo = mid + 1,
                _ => hi = mid,
            }
        }
        lo
    }

    /// Returns the half-open row index range whose keys start with `prefix`.
    pub(crate) fn prefix_range(&self, prefix: &str) -> Range<usize> {
        let bytes = prefix.as_bytes();
        if bytes.is_empty() {
            return 0..self.count;
        }
        let lo = self.lower_bound_bytes(bytes);
        let mut upper = bytes.to_vec();
        while let Some(last) = upper.pop() {
            if last < u8::MAX {
                upper.push(last + 1);
                let hi = self.lower_bound_bytes(&upper);
                return lo..hi.max(lo);
            }
        }
        lo..self.count
    }
}

/// Three-section `RYZH` v2 Chinese dictionary view.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ZhTableV2<'a> {
    pub(crate) lex: ScoredTable<'a>,
    pub(crate) pref: ScoredTable<'a>,
    pub(crate) abbr: ScoredTable<'a>,
}

impl<'a> ZhTableV2<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < RYZH_HEADER_LEN || data.get(0..4)? != RYZH_MAGIC {
            return None;
        }
        let version = read_u16_le(data, 4)?;
        let flags = read_u16_le(data, 6)?;
        if version != RYZH_VERSION || flags != 0 {
            return None;
        }
        let section = |off_pos: usize, len_pos: usize| -> Option<ScoredTable<'a>> {
            let off = read_u32_le(data, off_pos)? as usize;
            let len = read_u32_le(data, len_pos)? as usize;
            let end = off.checked_add(len)?;
            if off < RYZH_HEADER_LEN || end > data.len() {
                return None;
            }
            ScoredTable::parse(data.get(off..end)?)
        };
        Some(Self { lex: section(8, 12)?, pref: section(16, 20)?, abbr: section(24, 28)? })
    }
}

/// Parsed Chinese dictionary: `RYZH` v2 or backwards-compatible legacy v1.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PinyinDict<'a> {
    V2(ZhTableV2<'a>),
    V1(LegacyTable<'a>),
}

impl<'a> PinyinDict<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        if data.starts_with(&RYZH_MAGIC) {
            ZhTableV2::parse(data).map(Self::V2)
        } else {
            LegacyTable::parse(data).map(Self::V1)
        }
    }
}
