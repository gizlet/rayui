//! Spatial focus navigation: a direction moves the focus to the nearest
//! element that way, judged by the elements' rectangles on screen. Pages need
//! no focus order of their own; grids, lists, sidebars and keyboards with
//! keys of different widths all work from their layout.

use crate::geom::{Dir, Rect};

/// The candidate the focus moves to from `from` in direction `dir`, as an
/// index into `candidates`.
pub fn navigate(from: Rect, dir: Dir, candidates: &[Rect]) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, c) in candidates.iter().enumerate() {
        if let Some(score) = score(&from, dir, c) {
            if best.is_none_or(|(_, s)| score < s) {
                best = Some((i, score));
            }
        }
    }
    best.map(|(i, _)| i)
}

/// How far `c` is from `from` going `dir`, or None when it is not that way.
fn score(from: &Rect, dir: Dir, c: &Rect) -> Option<f32> {
    const EPS: f32 = 0.5;
    // Distance along the direction, edge to edge, and whether c lies beyond from.
    let (ahead, along) = match dir {
        Dir::Down => (c.cy() > from.cy() + EPS && c.bottom() > from.bottom() + EPS, c.y - from.bottom()),
        Dir::Up => (c.cy() < from.cy() - EPS && c.y < from.y - EPS, from.y - c.bottom()),
        Dir::Right => (c.cx() > from.cx() + EPS && c.right() > from.right() + EPS, c.x - from.right()),
        Dir::Left => (c.cx() < from.cx() - EPS && c.x < from.x - EPS, from.x - c.right()),
    };
    if !ahead {
        return None;
    }
    // Gap across the direction: zero when the two overlap side by side.
    let (a0, a1, b0, b1, ca, cb) = if dir.horizontal() {
        (from.y, from.bottom(), c.y, c.bottom(), from.cy(), c.cy())
    } else {
        (from.x, from.right(), c.x, c.right(), from.cx(), c.cx())
    };
    let across = (b0 - a1).max(a0 - b1).max(0.0);
    Some(along.max(0.0) + across * 3.0 + (ca - cb).abs() * 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize, rows: usize) -> Vec<Rect> {
        (0..rows)
            .flat_map(|r| (0..cols).map(move |c| Rect::new(c as f32 * 110.0, r as f32 * 110.0, 100.0, 100.0)))
            .collect()
    }

    #[test]
    fn moves_through_a_grid() {
        let g = grid(3, 3);
        assert_eq!(navigate(g[4], Dir::Right, &g), Some(5));
        assert_eq!(navigate(g[4], Dir::Left, &g), Some(3));
        assert_eq!(navigate(g[4], Dir::Up, &g), Some(1));
        assert_eq!(navigate(g[4], Dir::Down, &g), Some(7));
        assert_eq!(navigate(g[2], Dir::Right, &g), None);
        assert_eq!(navigate(g[6], Dir::Down, &g), None);
    }

    #[test]
    fn crosses_from_a_sidebar_to_the_nearest_row() {
        let sidebar: Vec<Rect> = (0..6).map(|i| Rect::new(0.0, i as f32 * 60.0, 300.0, 50.0)).collect();
        let rows: Vec<Rect> = (0..6).map(|i| Rect::new(340.0, i as f32 * 70.0, 600.0, 60.0)).collect();
        let all: Vec<Rect> = sidebar.iter().chain(&rows).copied().collect();
        // The third category (y 120–170) overlaps the second row (70–130) and
        // the third (140–200); the third's middle is nearer.
        let to = navigate(sidebar[2], Dir::Right, &all).unwrap();
        assert_eq!(all[to], rows[2]);
        assert_eq!(navigate(rows[0], Dir::Left, &all), Some(0));
    }

    #[test]
    fn keyboard_rows_land_on_the_key_below() {
        // Ten narrow keys above a row of shift (1.5), symbols (1.5), space (3.5), backspace (1.5), done (2).
        let letters: Vec<Rect> = (0..10).map(|i| Rect::new(i as f32 * 60.0, 0.0, 56.0, 50.0)).collect();
        let widths = [1.5, 1.5, 3.5, 1.5, 2.0];
        let mut x = 0.0;
        let bottom: Vec<Rect> = widths
            .iter()
            .map(|w| {
                let r = Rect::new(x, 60.0, w * 60.0 - 4.0, 50.0);
                x += w * 60.0;
                r
            })
            .collect();
        let all: Vec<Rect> = letters.iter().chain(&bottom).copied().collect();
        assert_eq!(all[navigate(letters[0], Dir::Down, &all).unwrap()], bottom[0]);
        assert_eq!(all[navigate(letters[4], Dir::Down, &all).unwrap()], bottom[2]);
        assert_eq!(all[navigate(letters[9], Dir::Down, &all).unwrap()], bottom[4]);
        assert_eq!(all[navigate(bottom[2], Dir::Up, &all).unwrap()], letters[4]);
    }
}
