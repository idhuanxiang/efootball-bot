//! Reuse only batches with identical detector geometry and identical source pixels.
//! Each entry lives for one menu observation. Padding bytes never participate.
use super::{Bgra, Line, Word};

const LIMIT: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct MenuCache {
    shape: (u32, u32),
    entries: Vec<Entry>,
    bytes: Vec<u8>,
}

struct Entry {
    bounds: Vec<[u32; 4]>,
    start: usize,
    words: Vec<Word>,
}

fn bounds(line: &Line) -> [u32; 4] {
    let b = line.bounds;
    [b.x0, b.y0, b.x1, b.y1].map(f32::to_bits)
}

// Frame stride, data length and line crop limits are validated by the caller.
fn rows<'a>(frame: &'a Bgra<'_>, lines: &'a [Line]) -> impl Iterator<Item = &'a [u8]> {
    let stride = frame.stride as usize;
    lines.iter().flat_map(move |line| {
        let r = line.crop;
        (r.y..r.y + r.h).map(move |y| {
            let start = y * stride + r.x * 4;
            &frame.data[start..start + r.w * 4]
        })
    })
}

impl MenuCache {
    pub(super) fn lookup(&self, frame: &Bgra<'_>, batch: &[Line]) -> Option<Vec<Word>> {
        if self.shape != (frame.w, frame.h) { return None; }
        let entry = self.entries.iter().find(|e| {
            e.bounds.len() == batch.len() && e.bounds.iter().copied().eq(batch.iter().map(bounds))
        })?;
        let mut offset = entry.start;
        for row in rows(frame, batch) {
            let end = offset + row.len();
            if self.bytes.get(offset..end)? != row { return None; }
            offset = end;
        }
        Some(entry.words.clone())
    }

    pub(super) fn store(&mut self, frame: &Bgra<'_>, batches: &[&[Line]], outputs: &[Vec<Word>]) {
        self.shape = (frame.w, frame.h);
        self.entries.clear();
        self.bytes.clear();
        for (batch, words) in batches.iter().zip(outputs).take(64) {
            let len: usize = batch.iter().map(|l| l.crop.w * l.crop.h * 4).sum();
            if len > LIMIT - self.bytes.len() { continue; }
            self.entries.push(Entry {
                bounds: batch.iter().map(bounds).collect(),
                start: self.bytes.len(),
                words: words.clone(),
            });
            for row in rows(frame, batch) { self.bytes.extend_from_slice(row); }
        }
    }
}

#[test]
fn exact_crop_ignores_stride_padding_and_rejects_changed_pixels() {
    use super::{Region, TextBox};
    let data = vec![0; 52 * 8];
    let frame = |d| Bgra { w: 12, h: 8, stride: 52, data: d };
    let lines = [Line::new(TextBox { x0: 1., y0: 2., x1: 9., y1: 7. },
        Region::full(&frame(&data)), 320, 48).unwrap()];
    let mut cache = MenuCache::default();
    cache.store(&frame(&data), &[&lines], &[vec![]]);
    let mut padding = data.clone();
    padding[51] = 1;
    assert!(cache.lookup(&frame(&padding), &lines).is_some());
    let mut changed = data.clone();
    changed[2 * 52 + 4] = 1;
    assert!(cache.lookup(&frame(&changed), &lines).is_none());
}
