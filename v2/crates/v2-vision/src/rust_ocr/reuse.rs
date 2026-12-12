//! A width batch is only a scheduling unit. A changed neighbour must not
//! invalidate an unchanged line. Store even blank results to preserve alignment.
use super::{Bgra, Line, Word};
const LIMIT: usize = 2 * 1024 * 1024;
const MAX_LINES: usize = 128;

#[derive(Default)]
pub(super) struct MenuCache {
    shape: (u32, u32),
    entries: Vec<Entry>,
    bytes: Vec<u8>,
}
struct Entry {
    bounds: [u32; 4],
    width: usize,
    start: usize,
    word: Word,
}
fn bounds(line: &Line) -> [u32; 4] {
    let b = line.bounds;
    [b.x0, b.y0, b.x1, b.y1].map(f32::to_bits)
}
// Frame layout and crop bounds were checked before detection. Padding
// outside the line (including other columns in a subview) is never sampled.
fn rows<'a>(frame: &'a Bgra<'_>, line: &Line) -> impl Iterator<Item = &'a [u8]> {
    let stride = frame.stride as usize;
    let r = line.crop;
    (r.y..r.y + r.h).map(move |y| {
        let start = y * stride + r.x * 4;
        &frame.data[start..start + r.w * 4]
    })
}
impl MenuCache {
    pub(super) fn lookup(&self, frame: &Bgra<'_>, line: &Line) -> Option<Word> {
        if self.shape != (frame.w, frame.h) {
            return None;
        }
        let key = bounds(line);
        let entry = self
            .entries
            .iter()
            .find(|e| e.bounds == key && e.width == line.padded_width)?;
        let mut offset = entry.start;
        for row in rows(frame, line) {
            let end = offset + row.len();
            if self.bytes.get(offset..end)? != row {
                return None;
            }
            offset = end;
        }
        Some(entry.word.clone())
    }
    pub(super) fn store(&mut self, frame: &Bgra<'_>, lines: &[Line], words: &[Word]) {
        debug_assert_eq!(lines.len(), words.len());
        self.shape = (frame.w, frame.h);
        self.entries.clear();
        self.bytes.clear();
        for (line, word) in lines.iter().zip(words).take(MAX_LINES) {
            let len = line.crop.w * line.crop.h * 4;
            if len > LIMIT - self.bytes.len() {
                continue;
            }
            self.entries.push(Entry {
                bounds: bounds(line),
                width: line.padded_width,
                start: self.bytes.len(),
                word: word.clone(),
            });
            for row in rows(frame, line) {
                self.bytes.extend_from_slice(row);
            }
        }
    }
}

#[test]
fn changed_neighbour_padding_shape_and_blank_results() {
    use super::{Region, TextBox};
    let data = vec![0; 52 * 8];
    fn frame(d: &[u8]) -> Bgra<'_> {
        Bgra {
            w: 12,
            h: 8,
            stride: 52,
            data: d,
        }
    }
    let line = |x| {
        Line::new(
            TextBox {
                x0: x,
                y0: 2.,
                x1: x + 4.,
                y1: 7.,
            },
            Region::full(&frame(&data)),
            320,
            48,
        )
        .unwrap()
    };
    let lines = [line(1.), line(7.)];
    let word = |text: &str| Word {
        text: text.into(),
        x: 0.,
        y: 0.,
        w: 0.25,
        h: 0.5,
        score: 0.9,
    };
    let mut cache = MenuCache::default();
    cache.store(&frame(&data), &lines, &[word(""), word("比赛")]);
    let mut changed = data.clone();
    changed[51] = 1;
    assert_eq!(cache.lookup(&frame(&changed), &lines[0]).unwrap().text, "");
    changed[2 * 52 + 4] = 1;
    assert!(cache.lookup(&frame(&changed), &lines[0]).is_none());
    assert_eq!(
        cache.lookup(&frame(&changed), &lines[1]).unwrap().text,
        "比赛"
    );
    let mut resized = frame(&data);
    resized.w = 11;
    assert!(cache.lookup(&resized, &lines[1]).is_none());
    assert!(cache.lookup(&frame(&data), &line(7.1)).is_none());
    let mut wide = line(7.);
    wide.padded_width += 48;
    assert!(cache.lookup(&frame(&data), &wide).is_none());
}
