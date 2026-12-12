//! Reuse only complete batches with matching shape, line order and pixels.
//! Store even blank results to preserve alignment.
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
    batch: (usize, usize),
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
    pub(super) fn batch(&self, frame: &Bgra<'_>, lines: &[Line]) -> Option<Vec<Word>> {
        // Other width buckets can grow or shrink. Only the ordered inputs of
        // this inference batch must be identical, not its global offset.
        let first = lines.first()?;
        let key = bounds(first);
        let start = self.entries.iter().enumerate().find_map(|(i, entry)| {
            (entry.batch == (i, lines.len())
                && entry.width == first.padded_width
                && entry.bounds == key)
                .then_some(i)
        })?;
        let entries = self.entries.get(start..start + lines.len())?;
        // A late miss invalidates the entire batch. Clone only after all pixels match.
        for (entry, line) in entries.iter().zip(lines) {
            if entry.batch != (start, lines.len()) {
                return None;
            }
            self.lookup(frame, line, entry)?;
        }
        Some(entries.iter().map(|entry| entry.word.clone()).collect())
    }
    fn lookup(&self, frame: &Bgra<'_>, line: &Line, entry: &Entry) -> Option<()> {
        if self.shape != (frame.w, frame.h) {
            return None;
        }
        if entry.bounds != bounds(line) || entry.width != line.padded_width {
            return None;
        }
        let mut offset = entry.start;
        for row in rows(frame, line) {
            let end = offset + row.len();
            if self.bytes.get(offset..end)? != row {
                return None;
            }
            offset = end;
        }
        Some(())
    }
    pub(super) fn store(
        &mut self,
        frame: &Bgra<'_>,
        lines: &[Line],
        words: &[Word],
        batch_size: usize,
    ) {
        debug_assert_eq!(lines.len(), words.len());
        self.shape = (frame.w, frame.h);
        let mut used = 0;
        self.bytes.clear();
        for batch in lines
            .chunk_by(|a, b| a.padded_width == b.padded_width)
            .flat_map(|bucket| bucket.chunks(batch_size))
        {
            let start = used;
            if start + batch.len() > MAX_LINES {
                break;
            }
            // Partial batches can never be reused. Check the whole batch
            // before cloning text or copying any pixels into the cache.
            let remaining = LIMIT - self.bytes.len();
            let Some(size) = batch.iter().try_fold(0usize, |used, line| {
                let bytes = line.crop.w.checked_mul(line.crop.h)?.checked_mul(4)?;
                used.checked_add(bytes).filter(|&n| n <= remaining)
            }) else {
                break;
            };
            if self.bytes.capacity() < self.bytes.len() + size {
                let target = (self.bytes.len() + size).next_power_of_two().min(LIMIT);
                self.bytes.reserve_exact(target - self.bytes.len());
            }
            for (line, word) in batch.iter().zip(&words[start..]) {
                // Reuse storage only. All text, coordinates and scores come from this frame.
                let mut text = self.entries.get_mut(used)
                    .map(|e| std::mem::take(&mut e.word.text))
                    .unwrap_or_default();
                text.clone_from(&word.text);
                let entry = Entry {
                    bounds: bounds(line),
                    width: line.padded_width,
                    batch: (start, batch.len()),
                    start: self.bytes.len(),
                    word: Word { text, ..*word },
                };
                if used == self.entries.len() {
                    self.entries.push(entry);
                } else {
                    self.entries[used] = entry;
                }
                used += 1;
                for row in rows(frame, line) {
                    self.bytes.extend_from_slice(row);
                }
            }
        }
        self.entries.truncate(used);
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
    cache.store(&frame(&data), &lines, &[word(""), word("比赛")], 4);
    let mut changed = data.clone();
    changed[51] = 1;
    let hits = cache.batch(&frame(&changed), &lines).unwrap();
    assert_eq!(hits[0].text, "");
    assert_eq!(hits[1].text, "比赛");
    assert!(cache.batch(&frame(&data), &lines[..1]).is_none());
    changed[2 * 52 + 4] = 1;
    assert!(cache.batch(&frame(&changed), &lines).is_none());
    let mut resized = frame(&data);
    resized.w = 11;
    assert!(cache.batch(&resized, &lines).is_none());
    assert!(cache.batch(&frame(&data), &[lines[0], line(7.1)]).is_none());
    let mut wide = lines;
    wide[1].padded_width += 48;
    assert!(cache.batch(&frame(&data), &wide).is_none());

    let ptr = cache.entries[1].word.text.as_ptr();
    let next = Word { score: 0.72, x: 0.45, ..word("活动") };
    cache.store(&frame(&data), &lines, &[word("新"), next], 4);
    assert_eq!(cache.entries[1].word.text.as_ptr(), ptr);
    let hits = cache.batch(&frame(&data), &lines).unwrap();
    assert_eq!(hits[1].text, "活动");
    assert_eq!((hits[1].score, hits[1].x), (0.72, 0.45));
    cache.store(&frame(&data), &lines[..1], &[word("")], 4);
    assert_eq!(cache.entries.len(), 1);
    assert!(cache.batch(&frame(&data), &lines).is_none());
    assert!(cache.batch(&frame(&data), &lines[..1]).unwrap()[0].text.is_empty());

    // An oversized second crop must not leave an unusable first crop behind.
    let mut oversized = lines;
    oversized[1].crop.w = LIMIT / 4;
    cache.store(&frame(&data), &oversized, &[word(""), word("比赛")], 4);
    assert!(cache.entries.is_empty() && cache.bytes.is_empty());

    // The first width bucket vanished; the second is still one intact batch.
    let mut prefix = line(2.);
    prefix.padded_width = 16;
    cache.store(
        &frame(&data),
        &[prefix, lines[0], lines[1]],
        &[word("前"), word(""), word("比赛")],
        4,
    );
    assert_eq!(cache.batch(&frame(&data), &lines).unwrap()[1].text, "比赛");
    assert!(cache.batch(&frame(&data), &[lines[1], lines[0]]).is_none());
    assert!(cache.batch(&frame(&changed), &lines).is_none());
}
