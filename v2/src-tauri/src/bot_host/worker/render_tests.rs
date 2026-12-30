use super::*;
use v2_vision::{Capturer, Frame};

#[derive(Clone, Copy)]
enum Corner {
    Plain,
    Decoration,
    Ring,
    Black,
}

struct Fixture {
    frames: Vec<Corner>,
    calls: usize,
}

impl Capturer for Fixture {
    fn recycle(&mut self, _: Vec<u8>) {}

    fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
        let corner = self.frames[self.calls.min(self.frames.len() - 1)];
        self.calls += 1;
        let mut f = Frame { w: 1280, h: 720, stride: 5120,
            bgra: vec![94; 1280 * 720 * 4], dbg: String::new() };
        if matches!(corner, Corner::Black) {
            f.bgra.fill(0);
            return Ok(Some(f));
        }
        for y in 580..710 {
            for x in 1100..1270 {
                f.bgra[(1280*y+x)*4..(1280*y+x)*4+3].fill(22);
            }
        }
        match corner {
            Corner::Decoration => {
                // Exact 19x18 weak rectangle from Codex's v5.0.1 counterexample.
                for y in 641..659 {
                    for x in 1178..1197 {
                        f.bgra[(1280*y+x)*4..(1280*y+x)*4+3].fill(220);
                    }
                }
            }
            Corner::Ring => {
                let (cx, cy) = (1203i32, 644i32);
                for y in cy-36..=cy+36 {
                    for x in cx-36..=cx+36 {
                        let dx = (x-cx) as f32 / 36.0;
                        let dy = (y-cy) as f32 / 36.0;
                        let r2 = dx*dx + dy*dy;
                        let phase = dy.atan2(dx).rem_euclid(std::f32::consts::PI);
                        if (0.50..=1.0).contains(&r2) && phase < 2.42 {
                            let i = (1280*y+x) as usize * 4;
                            f.bgra[i..i+3].fill(255);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(Some(f))
    }

    fn backend_name(&self) -> &'static str { "wgc" }
}

fn verify(frames: Vec<Corner>, valid_geometry: bool) -> (Result<(), String>, usize) {
    let mut capture = Fixture { frames, calls: 0 };
    let result = verify_resize_render_with_loading(&mut capture, (1280, 720),
        Duration::from_millis(300), Duration::from_millis(650), false, || false,
        || valid_geometry);
    (result, capture.calls)
}

#[test]
fn recovery_accepts_complete_weak_decoration_in_two_frames() {
    for corner in [Corner::Plain, Corner::Decoration] {
        let (result, calls) = verify(vec![corner], true);
        assert!(result.is_ok(), "complete stable canvas rejected: {result:?}, frames={calls}");
        assert_eq!(calls, 2);
    }
}

#[test]
fn recovery_waits_for_real_ring_to_clear_and_two_new_frames() {
    let mut fixture = Fixture { frames: vec![Corner::Ring, Corner::Ring, Corner::Ring,
        Corner::Decoration, Corner::Plain], calls: 0 };
    let ring = fixture.next_frame(1).unwrap().unwrap();
    let probes = v2_bot::probes::compute_screen_probes(&ring, &[]);
    assert!(probes.corner_loading_verified);
    fixture.calls = 0;
    let result = verify_resize_render_with_loading(&mut fixture, (1280, 720),
        Duration::from_millis(300), Duration::from_millis(650), false, || false, || true);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fixture.calls, 5);
}

#[test]
fn recovery_rejects_persistent_verified_ring_black_and_wrong_geometry() {
    for (corner, geometry) in [(Corner::Ring, true), (Corner::Black, true), (Corner::Decoration, false)] {
        let (result, _) = verify(vec![corner], geometry);
        assert!(result.is_err());
    }
}