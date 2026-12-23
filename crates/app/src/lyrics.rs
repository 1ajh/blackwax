//! Which line of the lyrics is being sung.

use farfromthetree_apple::LyricLine;

/// The last line that has begun at `position` seconds. None before the first, and for lyrics
/// without times.
pub fn line_at(lines: &[LyricLine], position: f64) -> Option<usize> {
    let ms = (position * 1000.0) as u32;
    lines.iter().rposition(|l| l.start_ms.is_some_and(|s| s <= ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_follows_the_song() {
        let line = |start_ms| LyricLine { start_ms, ..LyricLine::default() };
        let timed = [line(Some(1000)), line(Some(2500)), line(None), line(Some(4000))];
        let at = |s| line_at(&timed, s);
        assert_eq!((at(0.5), at(1.0), at(3.0), at(99.0)), (None, Some(0), Some(1), Some(3)));
        assert_eq!(line_at(&[line(None)], 5.0), None);
    }
}
