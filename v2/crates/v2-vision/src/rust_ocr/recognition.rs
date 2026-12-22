//! Recognition sessions, width-group scheduling and ordered worker results.
use super::{Bgra, Decoder, Error, Line, Region, Resampler, Session, TensorRef, Word, Arc, LINE_HEIGHT};

pub(super) struct Recognition {
    pub(super) session: Session,
    pub(super) dict: Arc<[String]>,
    pub(super) resize: Resampler,
    pub(super) decoder: Decoder,
}

// Each job owns a disjoint output slot. Completion order cannot change reading order.
type RecognitionJob<'a> = (&'a [Line], &'a mut Vec<Word>);

impl Recognition {
    pub(super) fn warmup(&mut self, rows: usize, width: usize, scratch: &mut Vec<f32>) {
        let pixels = super::tensor_view(scratch, rows * 3 * LINE_HEIGHT * width);
        pixels.fill(0.0);
        if let Ok(input) = TensorRef::from_array_view(([rows, 3, LINE_HEIGHT, width], &*pixels)) {
            if let Err(err) = self.session.run(ort::inputs![input]) {
                eprintln!("[v2-vision] OCR 文字识别预热失败，保留正常识别：{err}");
            }
        }
    }

    fn run_jobs(
        &mut self,
        frame: &Bgra<'_>,
        image: Region,
        tensor: &mut Vec<f32>,
        jobs: Vec<RecognitionJob<'_>>,
    ) -> Result<(), String> {
        for (batch, words) in jobs {
            self.run(frame, image, batch, tensor, words).map_err(|err| err.to_string())?;
        }
        Ok(())
    }
    pub(super) fn run(
        &mut self,
        frame: &Bgra<'_>,
        image: Region,
        batch: &[Line],
        tensor: &mut Vec<f32>,
        words: &mut Vec<Word>,
    ) -> Result<(), Box<dyn Error>> {
        self.run_inner(frame, image, batch, tensor, words, false)
    }

    pub(super) fn run_inner(
        &mut self,
        frame: &Bgra<'_>,
        image: Region,
        batch: &[Line],
        tensor: &mut Vec<f32>,
        words: &mut Vec<Word>,
        digits: bool,
    ) -> Result<(), Box<dyn Error>> {
        let width = batch[0].padded_width;
        let sample = 3 * LINE_HEIGHT * width;
        let tensor = super::tensor_view(tensor, batch.len() * sample);
        for (row, line) in tensor.chunks_exact_mut(sample).zip(batch) {
            self.resize.write(frame, line.crop, (line.width, LINE_HEIGHT), width, row);
        }
        let input = TensorRef::from_array_view((
            [batch.len(), 3, LINE_HEIGHT, width],
            &*tensor,
        ))?;
        let result = self.session.run(ort::inputs![input])?;
        if result.len() == 0 {
            return Err("Missing OCR recognizer output".into());
        }
        let (shape, values) = result[0].try_extract_tensor::<f32>()?;
        let [n, first, second] = shape.as_ref() else {
            return Err("Invalid OCR recognizer shape".into());
        };
        let (first, second) = (usize::try_from(*first)?, usize::try_from(*second)?);
        let is_classes = |size| size == self.dict.len() + 1 || size == self.dict.len() + 2;
        let (steps, classes, time_major) = match (is_classes(first), is_classes(second)) {
            (false, true) => (first, second, true),
            (true, _) => (second, first, false),
            _ => return Err("OCR recognizer output does not match its dictionary".into()),
        };
        let per_line = steps
            .checked_mul(classes)
            .filter(|&size| size > 0)
            .ok_or("Empty OCR recognizer output")?;
        if *n != batch.len() as i64 || values.len() != per_line.saturating_mul(batch.len()) {
            return Err("Incomplete OCR recognizer output".into());
        }
        for (row, line) in values.chunks_exact(per_line).zip(batch) {
            let (text, score) = self.decoder.decode(row, steps, classes, time_major, &self.dict);
            let (text, score) = if digits {
                if text.bytes().all(|c| c.is_ascii_digit()) && score >= 0.85 {
                    (text, score)
                } else if let Some(result) = super::digits::beam(row, steps, classes, time_major, &self.dict) {
                    result
                } else {
                    continue;
                }
            } else {
                (text, score)
            };
            // One output per non-numeric input, including blanks, until menu hits are merged.
            if !digits || !text.trim().is_empty() {
                let b = line.bounds;
                let x0 = b.x0 / image.w as f32;
                let y0 = b.y0 / image.h as f32;
                words.push(Word {
                    text,
                    x: x0,
                    y: y0,
                    w: (b.x1 / image.w as f32).min(1.0) - x0,
                    h: (b.y1 / image.h as f32).min(1.0) - y0,
                    score,
                });
            }
        }
        Ok(())
    }
}

/// Give the largest batches to separate workers first. Put results back in
/// batch order so equal-position ties keep the same reading order.
#[allow(clippy::too_many_arguments)]
pub(super) fn recognize_parallel(
    pool: &rayon::ThreadPool,
    frame: &Bgra<'_>,
    image: Region,
    primary: &mut Recognition,
    primary_tensor: &mut Vec<f32>,
    workers: &mut [(Recognition, Vec<f32>)],
    mut ordered: Vec<RecognitionJob<'_>>,
    direct_batches: bool,
) -> Result<(), Box<dyn Error>> {
    ordered.sort_by_key(|(batch, _)| std::cmp::Reverse(batch.len() * batch[0].padded_width));
    // When each session has one batch, keep the sorted assignment and
    // disjoint result slots without allocating a job vector per worker.
    if direct_batches && (2..=4).contains(&ordered.len()) && ordered.len() <= workers.len() + 1 {
        let mut jobs = ordered.into_iter();
        let (main, output) = jobs.next().unwrap();
        let mut results = [const { Ok::<(), String>(()) }; 3];
        let mut first = Ok(());
        pool.in_place_scope(|scope| {
            for (((worker, tensor), (batch, words)), slot) in workers.iter_mut().zip(jobs).zip(&mut results) {
                scope.spawn(move |_| {
                    *slot = worker.run(frame, image, batch, tensor, words).map_err(|e| e.to_string());
                });
            }
            first = primary.run(frame, image, main, primary_tensor, output).map_err(|e| e.to_string());
        });
        first?;
        for result in results { result?; }
        return Ok(());
    }
    let count = (workers.len() + 1).min(ordered.len());
    let mut lanes: Vec<_> = (0..count).map(|_| (0, Vec::new())).collect();
    for (batch, slot) in ordered {
        let (cost, jobs) = lanes.iter_mut().min_by_key(|(cost, _)| *cost).unwrap();
        *cost += batch.len() * batch[0].padded_width;
        jobs.push((batch, slot));
    }
    let mut results: Vec<_> = (0..count).map(|_| Ok(())).collect();
    pool.in_place_scope(|scope| {
        let mut lanes = lanes.into_iter();
        let main = lanes.next().unwrap().1;
        let (first, rest) = results.split_first_mut().unwrap();
        for (((worker, tensor), (_, jobs)), slot) in workers.iter_mut().zip(lanes).zip(rest) {
            scope.spawn(move |_| {
                *slot = worker.run_jobs(frame, image, tensor, jobs);
            });
        }
        *first = primary.run_jobs(frame, image, primary_tensor, main);
    });
    for result in results {
        result?;
    }
    Ok(())
}
