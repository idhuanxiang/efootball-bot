//! Keep the existing logical minimum unless the active Windows work area cannot
//! fit it. Fit the outer rectangle, but pass a physical client size to Tauri.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FitAxis {
    minimum: u32,
    size: u32,
    position: i32,
}

fn fit_axis(
    work_start: i32,
    work_len: u32,
    current_start: i32,
    current_inner: u32,
    frame: u32,
    min_logical: f64,
    scale: f64,
) -> FitAxis {
    let cap = work_len.saturating_sub(frame).max(1);
    let minimum = ((min_logical * scale).ceil() as u32).clamp(1, cap);
    let size = current_inner.clamp(minimum, cap);
    // Monitor origins can be negative. Use wide arithmetic before clamping the
    // outer origin so a top/left taskbar is respected as well.
    let min_start = i64::from(work_start);
    let max_start = min_start + i64::from(work_len.saturating_sub(size.saturating_add(frame)));
    let position = i64::from(current_start)
        .clamp(min_start, max_start)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    FitAxis {
        minimum,
        size,
        position,
    }
}

#[cfg(target_os = "windows")]
mod native {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};
    use tauri::{Manager, PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, WindowEvent};

    #[derive(PartialEq)]
    struct MonitorBasis {
        position: PhysicalPosition<i32>,
        size: PhysicalSize<u32>,
        scale: f64,
        minimum: PhysicalSize<u32>,
    }

    #[derive(Default)]
    struct State {
        scheduled: AtomicBool,
        move_timer_active: AtomicBool,
        move_deadline: Mutex<Option<Instant>>,
        previous: Mutex<Option<MonitorBasis>>,
    }

    pub(super) fn install<R: Runtime>(window: &WebviewWindow<R>) {
        let state = Arc::new(State::default());
        let w = window.clone();
        let event_state = state.clone();
        window.on_window_event(move |event| match event {
            WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Resized(_) => {
                if let Ok(mut deadline) = event_state.move_deadline.lock() {
                    *deadline = None;
                }
                schedule(&w, &event_state);
            }
            WindowEvent::Moved(_) => {
                schedule_moved(&w, &event_state);
            }
            _ => {}
        });
        schedule(window, &state);
    }

    fn schedule_moved<R: Runtime>(window: &WebviewWindow<R>, state: &Arc<State>) {
        if let Ok(mut deadline) = state.move_deadline.lock() {
            *deadline = Some(Instant::now() + Duration::from_millis(180));
        }
        if state.move_timer_active.swap(true, Ordering::AcqRel) {
            return;
        }
        let w = window.clone();
        let pending = state.clone();
        if std::thread::Builder::new()
            .name("main-dpi-debounce".into())
            .spawn(move || {
                loop {
                    let wait = match pending.move_deadline.lock() {
                        Ok(mut guard) => match *guard {
                            Some(target) => {
                                let now = Instant::now();
                                if target > now {
                                    target - now
                                } else {
                                    *guard = None;
                                    pending.move_timer_active.store(false, Ordering::Release);
                                    break;
                                }
                            }
                            None => {
                                pending.move_timer_active.store(false, Ordering::Release);
                                break;
                            }
                        },
                        Err(_) => {
                            pending.move_timer_active.store(false, Ordering::Release);
                            break;
                        }
                    };
                    std::thread::sleep(wait);
                }
                schedule(&w, &pending);
            })
            .is_err()
        {
            state.move_timer_active.store(false, Ordering::Release);
            schedule(window, state);
        }
    }

    fn schedule<R: Runtime>(window: &WebviewWindow<R>, state: &Arc<State>) {
        if state.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let w = window.clone();
        let pending = state.clone();
        // Defer until the native DPI/move handler has applied its suggested rect
        // and coalesce duplicate move/resize notifications.
        if window
            .run_on_main_thread(move || {
                pending.scheduled.store(false, Ordering::Release);
                let _ = apply(&w, &pending);
            })
            .is_err()
        {
            state.scheduled.store(false, Ordering::Release);
        }
    }

    fn apply<R: Runtime>(window: &WebviewWindow<R>, state: &State) -> tauri::Result<()> {
        if window.is_minimized()? || window.is_maximized()? || window.is_fullscreen()? {
            return Ok(());
        }
        let Some(monitor) = window.current_monitor()? else {
            return Ok(());
        };
        let Some(config) = window
            .app_handle()
            .config()
            .app
            .windows
            .iter()
            .find(|config| config.label == window.label())
        else {
            return Ok(());
        };
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        if !scale.is_finite() || scale <= 0.0 || work.size.width == 0 || work.size.height == 0 {
            return Ok(());
        }
        let inner = window.inner_size()?;
        let outer = window.outer_size()?;
        let pos = window.outer_position()?;
        let x = super::fit_axis(
            work.position.x,
            work.size.width,
            pos.x,
            inner.width,
            outer.width.saturating_sub(inner.width),
            config.min_width.unwrap_or(1.0),
            scale,
        );
        let y = super::fit_axis(
            work.position.y,
            work.size.height,
            pos.y,
            inner.height,
            outer.height.saturating_sub(inner.height),
            config.min_height.unwrap_or(1.0),
            scale,
        );
        let next = MonitorBasis {
            position: work.position,
            size: work.size,
            scale,
            minimum: PhysicalSize::new(x.minimum, y.minimum),
        };
        let changed = state
            .previous
            .lock()
            .map_or(true, |basis| basis.as_ref() != Some(&next));
        if changed {
            window.set_min_size(Some(next.minimum))?;
        }
        let resize = x.size != inner.width || y.size != inner.height;
        if resize {
            window.set_size(PhysicalSize::new(x.size, y.size))?;
        }
        // Don't fight normal dragging on a monitor that already fits.
        if (changed || resize) && (x.position != pos.x || y.position != pos.y) {
            window.set_position(PhysicalPosition::new(x.position, y.position))?;
        }
        if changed {
            if let Ok(mut basis) = state.previous.lock() {
                *basis = Some(next);
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub fn install<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    native::install(window);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_normal_scale_preserves_designed_minimum_and_current_size() {
        assert_eq!(
            fit_axis(0, 1920, 120, 1280, 0, 1080.0, 1.0),
            FitAxis {
                minimum: 1080,
                size: 1280,
                position: 120
            }
        );
    }

    #[test]
    fn at_125_percent_fits_height_above_taskbar() {
        assert_eq!(
            fit_axis(0, 728, -61, 1000, 4, 680.0, 1.25),
            FitAxis {
                minimum: 724,
                size: 724,
                position: 0
            }
        );
    }

    #[test]
    fn at_150_percent_respects_negative_monitor_coordinates_and_side_taskbar() {
        assert_eq!(
            fit_axis(-1400, 1400, -1750, 1920, 8, 1080.0, 1.5),
            FitAxis {
                minimum: 1392,
                size: 1392,
                position: -1400
            }
        );
    }

    #[test]
    fn preserves_logical_minimum_when_display_has_room_for_it() {
        assert_eq!(
            fit_axis(40, 1878, 12, 1280, 4, 1080.0, 1.5),
            FitAxis {
                minimum: 1620,
                size: 1620,
                position: 40
            }
        );
    }

    #[test]
    fn a_partially_off_screen_rect_is_clamped_to_the_nearest_edge() {
        assert_eq!(
            fit_axis(-1920, 1920, -500, 1200, 8, 1080.0, 1.0),
            FitAxis {
                minimum: 1080,
                size: 1200,
                position: -1208
            }
        );
    }
}
