//! Bounded polling for a synchronous capture backend. Dropping this handle
//! disconnects the worker; it never waits for a native call to return.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use crate::{Capturer, Frame, FrameCaptureStamp};

type CapturedFrame = (Frame, Option<FrameCaptureStamp>);

pub(crate) struct CaptureWorker {
    requests: SyncSender<(u32, Vec<u8>)>,
    frames: Receiver<io::Result<Option<CapturedFrame>>>,
    pending: Option<Instant>,
    discard_pending: bool,
    recycle_buf: Vec<u8>,
    last_capture_stamp: Option<FrameCaptureStamp>,
    request_started_at: Option<Instant>,
}

impl CaptureWorker {
    pub(crate) fn open(
        startup_timeout: Duration,
        open: impl FnOnce() -> io::Result<Box<dyn Capturer>> + Send + 'static,
    ) -> io::Result<Self> {
        let (ready, opened) = mpsc::sync_channel(1);
        let (requests, work) = mpsc::sync_channel::<(u32, Vec<u8>)>(1);
        let (output, frames) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("v2-gdi-capture".into())
            .spawn(move || {
                let mut capturer = match open() {
                    Ok(capturer) => capturer,
                    Err(err) => {
                        let _ = ready.send(Err(err));
                        return;
                    }
                };
                if ready.send(Ok(())).is_err() {
                    return;
                }
                while let Ok((timeout_ms, buffer)) = work.recv() {
                    capturer.recycle(buffer);
                    let result = capturer.next_frame(timeout_ms).map(|frame| {
                        frame.map(|frame| (frame, capturer.last_capture_stamp()))
                    });
                    if output.send(result).is_err() {
                        break;
                    }
                }
            })?;
        opened
            .recv_timeout(startup_timeout)
            .map_err(|err| match err {
                RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "GDI 首帧等待超时")
                }
                RecvTimeoutError::Disconnected => io::Error::other("GDI 抓帧线程已退出"),
            })??;
        Ok(Self {
            requests,
            frames,
            pending: None,
            discard_pending: false,
            recycle_buf: Vec::new(),
            last_capture_stamp: None,
            request_started_at: None,
        })
    }

    // A timed-out synchronous copy may finish after the input was released.
    // Keep its request in flight, but never present its result as a new frame.
    pub(crate) fn discard_frames_before(&mut self, cutoff: Instant) {
        self.discard_pending |= self.pending.is_some_and(|start| start < cutoff);
    }

    pub(crate) fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        self.last_capture_stamp = None;
        self.request_started_at = None;
        if self.pending.is_none() {
            let started = Instant::now();
            self.requests
                .try_send((timeout_ms, std::mem::take(&mut self.recycle_buf)))
                .map_err(|_| io::Error::other("GDI 抓帧线程无法接收请求"))?;
            self.pending = Some(started);
        }
        match self
            .frames
            .recv_timeout(Duration::from_millis(u64::from(timeout_ms)))
        {
            Ok(frame) => {
                let request_start = self.pending.take();
                if std::mem::take(&mut self.discard_pending) {
                    if let Some((old, _)) = frame? {
                        self.recycle_buf = old.bgra;
                    }
                    return Ok(None);
                }
                frame.map(|frame| {
                    frame.map(|(frame, stamp)| {
                        self.last_capture_stamp = stamp;
                        self.request_started_at = request_start;
                        frame
                    })
                })
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("GDI 抓帧线程已退出")),
        }
    }

    pub(crate) fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.last_capture_stamp
    }

    #[cfg(any(windows, test))]
    pub(crate) fn input_evidence_at(&self) -> Option<Instant> {
        self.request_started_at
    }

    #[cfg(windows)]
    pub(crate) fn pending_for(&self, age: Duration) -> bool {
        self.pending.is_some_and(|start| start.elapsed() >= age)
    }

    #[cfg(windows)]
    pub(crate) fn recycle(&mut self, buffer: Vec<u8>) {
        self.recycle_buf = buffer;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdi_poll_times_out_without_queuing_another_capture() {
        let (requests, work) = mpsc::sync_channel(1);
        let (output, frames) = mpsc::sync_channel(1);
        let mut worker = CaptureWorker {
            requests,
            frames,
            pending: None,
            discard_pending: false,
            recycle_buf: Vec::new(),
            last_capture_stamp: None,
            request_started_at: None,
        };
        assert!(worker.next_frame(1).unwrap().is_none());
        assert!(work.try_recv().is_ok());
        assert!(worker.next_frame(1).unwrap().is_none());
        assert!(matches!(work.try_recv(), Err(mpsc::TryRecvError::Empty)));
        output.send(Ok(None)).unwrap();
        assert!(worker.next_frame(50).unwrap().is_none());
        assert!(worker.pending.is_none());
        assert!(worker.next_frame(1).unwrap().is_none());
        assert!(work.try_recv().is_ok());
    }

    #[test]
    fn gdi_poll_preserves_stamp_and_clears_it_when_no_frame_arrives() {
        let (requests, work) = mpsc::sync_channel(1);
        let (output, frames) = mpsc::sync_channel(1);
        let mut worker = CaptureWorker {
            requests,
            frames,
            pending: None,
            discard_pending: false,
            recycle_buf: Vec::new(),
            last_capture_stamp: None,
            request_started_at: None,
        };
        assert!(worker.next_frame(0).unwrap().is_none());
        let _ = work.try_recv().unwrap();
        let request_started = worker.pending.unwrap();
        let stamp = FrameCaptureStamp {
            at: Instant::now(),
            source: crate::FrameCaptureSource::GdiCopyComplete,
        };
        let frame = Frame {
            w: 1,
            h: 1,
            stride: 4,
            bgra: vec![1, 2, 3, 255],
            dbg: String::new(),
        };
        output.send(Ok(Some((frame, Some(stamp))))).unwrap();
        assert!(worker.next_frame(0).unwrap().is_some());
        assert_eq!(worker.last_capture_stamp(), Some(stamp));
        assert_eq!(worker.input_evidence_at(), Some(request_started));
        assert!(worker.next_frame(0).unwrap().is_none());
        assert_eq!(worker.last_capture_stamp(), None);
        assert_eq!(worker.input_evidence_at(), None);
    }

    #[test]
    fn gdi_late_copy_is_recycled_once_and_errors_still_surface() {
        let (requests, work) = mpsc::sync_channel(1);
        let (output, frames) = mpsc::sync_channel(1);
        let mut worker = CaptureWorker {
            requests, frames, pending: None, discard_pending: false,
            recycle_buf: Vec::new(), last_capture_stamp: None,
            request_started_at: None,
        };
        let late = |id| Frame { w: 1, h: 1, stride: 4, bgra: vec![id; 4], dbg: String::new() };
        assert!(worker.next_frame(0).unwrap().is_none());
        work.recv().unwrap();
        let cutoff = worker.pending.unwrap() + Duration::from_millis(1);
        worker.discard_frames_before(cutoff);
        worker.discard_frames_before(cutoff - Duration::from_secs(1));
        output.send(Ok(Some((late(1), None)))).unwrap();
        assert!(worker.next_frame(0).unwrap().is_none());
        assert!(worker.last_capture_stamp().is_none());
        output.send(Ok(Some((late(2), None)))).unwrap();
        assert_eq!(worker.next_frame(0).unwrap().unwrap().bgra, vec![2; 4]);
        assert_eq!(work.recv().unwrap().1, vec![1; 4]);
        assert!(worker.next_frame(0).unwrap().is_none());
        work.recv().unwrap();
        worker.discard_frames_before(worker.pending.unwrap() + Duration::from_millis(1));
        output.send(Err(io::Error::other("lost"))).unwrap();
        assert!(worker.next_frame(0).is_err());
    }

    struct TestCapture {
        image_id: u8,
        resume: Option<Receiver<()>>,
        released: SyncSender<()>,
    }

    impl Capturer for TestCapture {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
            if let Some(resume) = self.resume.take() {
                let _ = resume.recv();
            }
            Ok(Some(Frame {
                w: 1,
                h: 1,
                stride: 4,
                bgra: vec![self.image_id, 0, 0, 255],
                dbg: String::new(),
            }))
        }

        fn backend_name(&self) -> &'static str {
            "test"
        }

        fn recycle(&mut self, _buffer: Vec<u8>) {}
    }

    impl Drop for TestCapture {
        fn drop(&mut self) {
            let _ = self.released.send(());
        }
    }

    #[test]
    fn unsuccessful_initialization_is_not_capture_readiness() {
        let error = CaptureWorker::open(Duration::from_secs(2), || {
            Err(io::Error::new(io::ErrorKind::NotFound, "窗口已失效"))
        })
        .err()
        .expect("cannot report readiness after failed startup");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("窗口已失效"));
    }

    #[test]
    fn startup_timeout_drops_a_backend_that_finishes_late() {
        let (resume, blocked) = mpsc::sync_channel(1);
        let (released, cleanup) = mpsc::sync_channel(1);
        let error = CaptureWorker::open(Duration::from_millis(10), move || {
            let _ = blocked.recv();
            Ok(Box::new(TestCapture {
                image_id: 1,
                resume: None,
                released,
            }))
        })
        .err()
        .expect("a blocked startup cannot report readiness");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        resume.send(()).unwrap();
        cleanup.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn drop_and_reopen_gets_a_fresh_capture_while_old_call_is_blocked() {
        let (resume, waiting) = mpsc::sync_channel(1);
        let (old_released, old_cleanup) = mpsc::sync_channel(1);
        let deadline = Duration::from_secs(2);
        let mut old = CaptureWorker::open(deadline, move || {
            Ok(Box::new(TestCapture {
                image_id: 1,
                resume: Some(waiting),
                released: old_released,
            }))
        })
        .unwrap();

        assert!(old.next_frame(1).unwrap().is_none());
        let (stopped, stop_observed) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            drop(old);
            let _ = stopped.send(());
        });
        // If drop joins the capture thread, fail instead of hanging the test.
        stop_observed
            .recv_timeout(deadline)
            .expect("dropping the worker blocked");
        assert!(matches!(
            old_cleanup.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));

        let (new_released, new_cleanup) = mpsc::sync_channel(1);
        let mut new = CaptureWorker::open(deadline, move || {
            Ok(Box::new(TestCapture {
                image_id: 2,
                resume: None,
                released: new_released,
            }))
        })
        .unwrap();
        let frame = new.next_frame(2_000).unwrap().unwrap();
        assert_eq!(frame.bgra[0], 2, "reopen cannot return an old frame");
        drop(new);
        new_cleanup.recv_timeout(deadline).unwrap();
        resume.send(()).unwrap();
        old_cleanup.recv_timeout(deadline).unwrap();
    }
}
