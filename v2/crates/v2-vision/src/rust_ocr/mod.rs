//! In-process PP-OCRv6 for game frames. The host supplies the shared ORT runtime.
mod image;
mod text;

use std::{error::Error, fs, path::Path, sync::Arc};

use ort::{
    environment::Environment,
    session::{builder::{PrepackedWeights, SessionBuilder}, Session},
    value::TensorRef,
};

use crate::{Bgra, Word, REREAD_MAX_W};
use image::{Region, Resampler, DET_NORM, REC_NORM};
use text::{Components, Decoder, TextBox};

const LINE_HEIGHT: usize = 48;
struct LineProfile {
    max_width: usize,
    bucket_width: usize,
    batch_size: usize,
}

impl LineProfile {
    fn for_tier(tiny: bool) -> Self {
        if tiny {
            Self { max_width: 320, bucket_width: 48, batch_size: 16 }
        } else {
            Self { max_width: 640, bucket_width: 32, batch_size: 4 }
        }
    }
}

struct Line {
    bounds: TextBox,
    crop: Region,
    width: usize,
    padded_width: usize,
}

pub(crate) struct RustOcr {
    detector: Session,
    recognizer: Recognition,
    parallel_recognition: Vec<(Recognition, Vec<f32>)>,
    limit: usize,
    profile: LineProfile,
    det_resize: Resampler,
    tensor: Vec<f32>,
    components: Components,
    boxes: Vec<TextBox>,
    lines: Vec<Line>,
}

impl RustOcr {
    pub(crate) fn new(
        env: &Environment,
        det: &Path,
        rec: &Path,
        dict: &Path,
        limit: u32,
        threads: usize,
        tiny: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let session = |threads: usize| -> Result<SessionBuilder, Box<dyn Error>> {
            Ok(Session::builder(env)?
                .with_intra_threads(threads.max(1))?
                .with_intra_op_spinning(true)?
                .with_config_entry("session.intra_op.spin_duration_us", "150")?)
        };
        let dict: Vec<String> = fs::read_to_string(dict)?
            .trim_start_matches('\u{feff}')
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        if dict.is_empty() {
            return Err("OCR dictionary is empty".into());
        }
        // Small has a larger vocabulary and benefits from running several line
        // groups concurrently. Each ORT session gets a share of the CPU budget.
        let count = if tiny { 1 } else { (threads / 2).clamp(1, 4) };
        let rec_threads = (threads / count).max(1);
        let dict: Arc<[String]> = dict.into();
        let weights = (count > 1).then(PrepackedWeights::new);
        let open_rec = |threads| -> Result<Recognition, Box<dyn Error>> {
            let mut builder = session(threads)?;
            if let Some(weights) = &weights {
                builder = builder.with_prepacked_weights(weights)?;
            }
            Ok(Recognition {
                session: builder.commit_from_file(rec)?,
                dict: Arc::clone(&dict),
                resize: Resampler::new(REC_NORM, false),
                decoder: Decoder::default(),
            })
        };
        let detector = session(threads)?.commit_from_file(det)?;
        let recognizer = open_rec(rec_threads)?;
        let mut parallel_recognition = Vec::with_capacity(count - 1);
        for _ in 1..count {
            match open_rec(rec_threads) {
                Ok(worker) => parallel_recognition.push((worker, Vec::new())),
                Err(err) => {
                    eprintln!("[v2-vision] 无法增加 Small OCR 并行会话：{err}");
                    break;
                }
            }
        }
        Ok(Self {
            detector,
            recognizer,
            parallel_recognition,
            limit: limit.max(320) as usize,
            profile: LineProfile::for_tier(tiny),
            det_resize: Resampler::new(DET_NORM, true),
            tensor: Vec::new(),
            components: Components::for_tier(tiny),
            boxes: Vec::new(),
            lines: Vec::new(),
        })
    }

    pub(crate) fn recognize(&mut self, frame: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn Error>> {
        let image = Region::full(frame);
        validate_frame(frame, image)?;
        let scale = (self.limit as f32 / image.w.max(image.h) as f32).min(1.0);
        let w = ((image.w as f32 * scale).round() as usize).clamp(32, self.limit);
        let h = ((image.h as f32 * scale).round() as usize).clamp(32, self.limit);
        let (iw, ih) = (w.next_multiple_of(32), h.next_multiple_of(32));

        {
            self.tensor.resize(3 * iw * ih, 0.0);
            self.det_resize.write(frame, image, (w, h), iw, &mut self.tensor);
            let input = TensorRef::from_array_view(([1, 3, ih, iw], self.tensor.as_slice()))?;
            let result = self.detector.run(ort::inputs![input])?;
            if result.len() == 0 {
                return Err("Missing OCR detector output".into());
            }
            let (shape, probability) = result[0].try_extract_tensor::<f32>()?;
            let [1, 1, dim_h, dim_w] = shape.as_ref() else {
                return Err("Invalid OCR detector shape".into());
            };
            let (ph, pw) = (usize::try_from(*dim_h)?, usize::try_from(*dim_w)?);
            let plane = ph
                .checked_mul(pw)
                .filter(|&len| len > 0)
                .ok_or("Empty OCR detector map")?;
            let values = probability.get(..plane).ok_or("Incomplete OCR detector map")?;
            self.components.detect(
                values,
                pw,
                ph,
                (image.w as f32 / w as f32 * iw as f32 / pw as f32,
                 image.h as f32 / h as f32 * ih as f32 / ph as f32),
                &mut self.boxes,
            );
        }

        self.lines.clear();
        self.lines.extend(self.boxes.iter().filter_map(|&bounds| {
            Line::new(bounds, image, self.profile.max_width, self.profile.bucket_width)
        }));
        self.lines.sort_by_key(|l| l.padded_width);

        let mut words = Vec::with_capacity(self.lines.len());
        let batches = self
            .lines
            .chunk_by(|a, b| a.padded_width == b.padded_width)
            .flat_map(|bucket| bucket.chunks(self.profile.batch_size));
        if self.parallel_recognition.is_empty() {
            for batch in batches {
                self.recognizer.run(frame, image, batch, &mut self.tensor, &mut words)?;
            }
        } else {
            let jobs: Vec<_> = batches.collect();
            match jobs.as_slice() {
                [] => {}
                [batch] => self.recognizer.run(frame, image, batch, &mut self.tensor, &mut words)?,
                _ => recognize_parallel(
                    frame,
                    image,
                    &mut self.recognizer,
                    &mut self.tensor,
                    &mut self.parallel_recognition,
                    &jobs,
                    &mut words,
                )?,
            }
        }
        reading_order(&mut words);
        Ok(words)
    }
    pub(crate) fn recognize_line(
        &mut self,
        frame: &Bgra<'_>,
        bounds: [f32; 4],
    ) -> Result<Option<Word>, Box<dyn Error>> {
        let image = Region::full(frame);
        validate_frame(frame, image)?;
        let [x0, y0, x1, y1] = bounds;
        let Some(line) = Line::new(TextBox { x0, y0, x1, y1 }, image, REREAD_MAX_W as usize, 16) else {
            return Ok(None);
        };
        let mut words = Vec::with_capacity(1);
        self.recognizer.run(frame, image, &[line], &mut self.tensor, &mut words)?;
        Ok(words.pop())
    }
}

impl Line {
    fn new(bounds: TextBox, image: Region, max_width: usize, bucket_width: usize) -> Option<Self> {
        let crop = bounds.crop(image.w, image.h);
        let width = ((crop.w as f32 * (LINE_HEIGHT as f32 / crop.h as f32)).round() as usize)
            .min(max_width);
        (width >= 4).then(|| Self {
            bounds,
            crop,
            width,
            padded_width: width.next_multiple_of(bucket_width),
        })
    }
}

struct Recognition {
    session: Session,
    dict: Arc<[String]>,
    resize: Resampler,
    decoder: Decoder,
}

type RecognitionJob<'a> = (usize, &'a [Line]);
type RecognizedBatch = (usize, Vec<Word>);

impl Recognition {
    fn run_jobs(
        &mut self,
        frame: &Bgra<'_>,
        image: Region,
        tensor: &mut Vec<f32>,
        jobs: Vec<RecognitionJob<'_>>,
    ) -> Result<Vec<RecognizedBatch>, String> {
        jobs.into_iter().map(|(index, batch)| {
            let mut words = Vec::with_capacity(batch.len());
            self.run(frame, image, batch, tensor, &mut words)
                .map_err(|err| err.to_string())?;
            Ok((index, words))
        }).collect()
    }
    fn run(
        &mut self,
        frame: &Bgra<'_>,
        image: Region,
        batch: &[Line],
        tensor: &mut Vec<f32>,
        words: &mut Vec<Word>,
    ) -> Result<(), Box<dyn Error>> {
        let width = batch[0].padded_width;
        let sample = 3 * LINE_HEIGHT * width;
        tensor.resize(batch.len() * sample, 0.0);
        for (row, line) in tensor.chunks_exact_mut(sample).zip(batch) {
            self.resize.write(frame, line.crop, (line.width, LINE_HEIGHT), width, row);
        }
        let input = TensorRef::from_array_view((
            [batch.len(), 3, LINE_HEIGHT, width],
            tensor.as_slice(),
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
            if !text.trim().is_empty() {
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
fn recognize_parallel(
    frame: &Bgra<'_>,
    image: Region,
    primary: &mut Recognition,
    primary_tensor: &mut Vec<f32>,
    workers: &mut [(Recognition, Vec<f32>)],
    batches: &[&[Line]],
    words: &mut Vec<Word>,
) -> Result<(), Box<dyn Error>> {
    let mut ordered: Vec<_> = batches.iter().copied().enumerate().collect();
    ordered.sort_by_key(|(_, batch)| std::cmp::Reverse(batch.len() * batch[0].padded_width));
    let count = (workers.len() + 1).min(batches.len());
    let mut lanes = vec![(0, Vec::new()); count];
    for (index, batch) in ordered {
        let (cost, jobs) = lanes.iter_mut().min_by_key(|(cost, _)| *cost).unwrap();
        *cost += batch.len() * batch[0].padded_width;
        jobs.push((index, batch));
    }
    let mut output = std::thread::scope(|scope| -> Result<Vec<_>, String> {
        let mut lanes = lanes.into_iter();
        let main = lanes.next().unwrap().1;
        let tasks: Vec<_> = workers
            .iter_mut()
            .zip(lanes)
            .map(|((worker, tensor), (_, jobs))| {
                scope.spawn(move || worker.run_jobs(frame, image, tensor, jobs))
            })
            .collect();
        let mut completed = primary.run_jobs(frame, image, primary_tensor, main);
        for task in tasks {
            let result = task.join().unwrap_or_else(|_| Err("Rust OCR 识别线程异常".to_owned()));
            match (&mut completed, result) {
                (Ok(completed), Ok(words)) => completed.extend(words),
                (Ok(_), Err(err)) => completed = Err(err),
                _ => {}
            }
        }
        completed
    })?;
    output.sort_by_key(|(index, _)| *index);
    words.extend(output.into_iter().flat_map(|(_, words)| words));
    Ok(())
}

fn validate_frame(frame: &Bgra<'_>, image: Region) -> Result<(), Box<dyn Error>> {
    let stride = frame.stride as usize;
    if image.w == 0 || image.h == 0 || stride < image.w * 4
        || (image.h - 1).checked_mul(stride).and_then(|n| n.checked_add(image.w * 4))
            .is_none_or(|n| n > frame.data.len())
    {
        return Err("Invalid BGRA frame for OCR".into());
    }
    Ok(())
}

fn reading_order(words: &mut [Word]) {
    let center = |w: &Word| w.y + w.h * 0.5;
    words.sort_by(|a, b| center(a).total_cmp(&center(b)));
    let mut start = 0;
    while start < words.len() {
        let anchor = center(&words[start]);
        let mut height = words[start].h;
        let mut end = start + 1;
        while end < words.len() {
            let next = &words[end];
            if center(next) - anchor > 0.6 * height.max(next.h) {
                break;
            }
            height = height.max(next.h);
            end += 1;
        }
        words[start..end].sort_by(|a, b| a.x.total_cmp(&b.x));
        start = end;
    }
}
