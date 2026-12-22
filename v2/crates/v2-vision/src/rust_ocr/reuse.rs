//! Reuse exact crops only. Unverified models and fallback paths require whole batches.
//! Store even blank results to preserve alignment.
use super::{Bgra, Line, Word};
const LIMIT: usize = 2 * 1024 * 1024;
const MAX_LINES: usize = 128;

// Audit the first mixed frame and every 64 subsequent mixed frames.
pub(super) struct LineReuse(Option<u8>);

impl LineReuse {
    pub(super) fn new(enabled: bool) -> Self { Self(enabled.then_some(0)) }
    pub(super) fn enabled(&self) -> bool { self.0.is_some() }
    pub(super) fn disable(&mut self) { self.0 = None; }
    pub(super) fn audit_due(&mut self) -> bool {
        let Some(left) = self.0.as_mut() else { return true; };
        if *left == 0 { return true; }
        *left -= 1;
        false
    }
    pub(super) fn verify(&mut self, merged: &[Word], full: &[Word]) {
        let exact = merged.len() == full.len() && merged.iter().zip(full).all(|(a, b)| {
            a.text == b.text && [a.x, a.y, a.w, a.h, a.score].map(f32::to_bits)
                == [b.x, b.y, b.w, b.h, b.score].map(f32::to_bits)
        });
        self.0 = exact.then_some(63);
    }
}

#[derive(Default)]
pub(super) struct MenuCache {
    shape: (u32, u32),
    entries: Vec<Entry>,
    // One bit per line. Collisions still require exact geometry and source pixels.
    buckets: [u128; 32],
    indexed: bool,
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
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Latest(usize),
    Prior(usize),
}

#[derive(Default)]
pub(super) struct Scratch {
    slots: Vec<Option<Hit>>,
    pub(super) misses: Vec<Line>,
}

fn bucket(key: [u32; 4]) -> usize {
    let hash = key.into_iter().fold(0u32, |h, v| h.rotate_left(5) ^ v);
    (hash.wrapping_mul(0x9e3779b9) >> 27) as usize
}

impl MenuCache {
    fn matching_index(&self, frame: &Bgra<'_>, line: &Line) -> Option<usize> {
        if !self.indexed {
            return self
                .entries
                .iter()
                .position(|entry| self.lookup(frame, line, entry).is_some());
        }
        let mut bits = self.buckets[bucket(bounds(line))];
        while bits != 0 {
            let index = bits.trailing_zeros() as usize;
            if self.lookup(frame, line, &self.entries[index]).is_some() {
                return Some(index);
            }
            bits &= bits - 1;
        }
        None
    }
    // Keep only indices while checking overlap. A rejected plan must not
    // clone every matching string or allocate another recognition buffer.
    pub(super) fn partial(&self, frame: &Bgra<'_>, lines: &[Line], scratch: &mut Scratch) -> bool {
        scratch.slots.clear();
        scratch.misses.clear();
        if self.shape != (frame.w, frame.h) || lines.len() > MAX_LINES || self.entries.is_empty() {
            return false;
        }
        for line in lines {
            let hit = self.matching_index(frame, line);
            if hit.is_none() {
                scratch.misses.push(*line);
                if scratch.misses.len() * 4 > lines.len() * 3 { return false; }
            }
            scratch.slots.push(hit.map(Hit::Latest));
        }
        !scratch.misses.is_empty()
    }

    // partial() has already verified every source pixel. Only skip a second
    // scan when line indices and the original batch boundaries are identical.
    pub(super) fn complete(&self, lines: &[Line], scratch: &Scratch, size: usize) -> Option<Vec<Word>> {
        if lines.is_empty() || !scratch.misses.is_empty() || scratch.slots.len() != lines.len()
            || !scratch.slots.iter().enumerate().all(|(i, slot)| *slot == Some(Hit::Latest(i)))
        {
            return None;
        }
        let entries = self.entries.get(..lines.len())?;
        let mut start = 0;
        for batch in lines.chunk_by(|a, b| a.padded_width == b.padded_width)
            .flat_map(|bucket| bucket.chunks(size))
        {
            if entries[start].batch != (start, batch.len()) { return None; }
            start += batch.len();
        }
        Some(entries.iter().map(|entry| entry.word.clone()).collect())
    }

    // Only consult the preceding snapshot after a verified overlap with
    // the latest menu. A newly uncovered row must match its original pixels.
    pub(super) fn fill_misses(&self, frame: &Bgra<'_>, scratch: &mut Scratch) {
        if self.shape != (frame.w, frame.h) { return; }
        let mut slots = scratch.slots.iter_mut().filter(|s| s.is_none());
        scratch.misses.retain(|line| {
            let slot = slots.next().expect("one slot per missed line");
            if let Some(i) = self.matching_index(frame, line) {
                *slot = Some(Hit::Prior(i));
                return false;
            }
            true
        });
    }

    pub(super) fn merge(&self, prior: &Self, scratch: &Scratch, fresh: Vec<Word>) -> Option<Vec<Word>> {
        if fresh.len() != scratch.misses.len() { return None; }
        let mut fresh = fresh.into_iter();
        scratch.slots.iter().map(|hit| match hit {
            Some(Hit::Prior(i)) => Some(prior.entries.get(*i)?.word.clone()),
            Some(Hit::Latest(i)) => Some(self.entries.get(*i)?.word.clone()),
            None => fresh.next(),
        }).collect()
    }
    pub(super) fn batch(&self, frame: &Bgra<'_>, lines: &[Line]) -> Option<impl Iterator<Item = Word> + '_> {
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
        Some(entries.iter().map(|entry| entry.word.clone()))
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
        self.indexed = self.entries.len() > 8;
        if self.indexed {
            self.buckets.fill(0);
            for (index, entry) in self.entries.iter().enumerate() {
                self.buckets[bucket(entry.bounds)] |= 1u128 << index;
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
    cache.store(&frame(&data), &lines, &[word(""), word("比赛")], 4);
    // A hash collision must not change the first exact hit, even after a shrink.
    cache.buckets.fill(3);
    cache.indexed = true;
    assert_eq!(cache.matching_index(&frame(&data), &lines[1]), Some(1));
    cache.store(&frame(&data), &lines[..1], &[word("")], 4);
    assert_eq!(cache.matching_index(&frame(&data), &lines[1]), None);
    cache.store(&frame(&data), &lines, &[word(""), word("比赛")], 4);
    let mut changed = data.clone();
    changed[51] = 1;
    let hits = cache.batch(&frame(&changed), &lines).unwrap().collect::<Vec<_>>();
    assert_eq!(hits[0].text, "");
    assert_eq!(hits[1].text, "比赛");
    assert!(cache.batch(&frame(&data), &lines[..1]).is_none());
    changed[2 * 52 + 4] = 1;
    assert!(cache.batch(&frame(&changed), &lines).is_none());
    let mut scratch = Scratch::default();
    assert!(cache.partial(&frame(&changed), &lines, &mut scratch));
    assert_eq!(scratch.misses.len(), 1);
    assert!(cache.merge(&cache, &scratch, vec![]).is_none());
    let merged = cache.merge(&cache, &scratch, vec![word("新")]).unwrap();
    assert_eq!(merged[0].text, "新");
    assert_eq!(merged[1].text, "比赛");
    let mut prior = MenuCache::default();
    prior.store(&frame(&changed), &lines, &[word("旧行"), word("不可覆盖")], 4);
    prior.fill_misses(&frame(&changed), &mut scratch);
    assert!(scratch.misses.is_empty());
    let restored = cache.merge(&prior, &scratch, vec![]).unwrap();
    assert_eq!(restored[0].text, "旧行");
    assert_eq!(restored[1].text, "比赛");
    assert!(cache.complete(&lines, &scratch, 4).is_none());
    let mut other = changed.clone();
    other[2 * 52 + 4] = 2;
    assert!(cache.partial(&frame(&other), &lines, &mut scratch));
    prior.fill_misses(&frame(&other), &mut scratch);
    assert_eq!(scratch.misses.len(), 1);
    let ptr = scratch.misses.as_ptr();
    assert!(!cache.partial(&frame(&data), &lines, &mut scratch));
    assert_eq!(cache.complete(&lines, &scratch, 4).unwrap()[1].text, "比赛");
    assert!(cache.complete(&lines, &scratch, 1).is_none());
    assert!(cache.partial(&frame(&changed), &lines, &mut scratch));
    assert_eq!(ptr, scratch.misses.as_ptr());
    let mut policy = LineReuse::new(true);
    assert!(policy.audit_due());
    policy.verify(&hits, &hits);
    for _ in 0..63 { assert!(!policy.audit_due()); }
    assert!(policy.audit_due());
    let mut different = hits.clone();
    different[1].score = 0.89;
    policy.verify(&hits, &different);
    assert!(!policy.enabled());
    assert!(!LineReuse::new(false).enabled());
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
    let hits = cache.batch(&frame(&data), &lines).unwrap().collect::<Vec<_>>();
    assert_eq!(hits[1].text, "活动");
    assert_eq!((hits[1].score, hits[1].x), (0.72, 0.45));
    cache.store(&frame(&data), &lines[..1], &[word("")], 4);
    assert_eq!(cache.entries.len(), 1);
    assert!(cache.batch(&frame(&data), &lines).is_none());
    assert!(cache.batch(&frame(&data), &lines[..1]).unwrap().next().unwrap().text.is_empty());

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
    assert_eq!(cache.batch(&frame(&data), &lines).unwrap().nth(1).unwrap().text, "比赛");
    assert!(cache.batch(&frame(&data), &[lines[1], lines[0]]).is_none());
    assert!(cache.batch(&frame(&changed), &lines).is_none());
}
