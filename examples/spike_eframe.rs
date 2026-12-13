//! Spike: measure eframe/egui window creation + first-frame cost, and the
//! cost of re-using an already-created window.
//!
//! Three numbers decide the editor architecture:
//!
//!   1. `run_native -> first ui` — one-time cost of the window, the GL
//!      context and the font atlas.
//!   2. hide -> show — what re-using a kept-alive window costs. This is
//!      what the `D` key actually pays if the window is pre-created.
//!   3. total idle CPU while hidden, to check a parked window is cheap.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static T0: Mutex<Option<Instant>> = Mutex::new(None);

fn main() {
    let t_start = Instant::now();
    *T0.lock().unwrap() = Some(t_start);

    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 600.0])
            .with_title("Spike"),
        ..Default::default()
    };
    let r = eframe::run_native(
        "Spike",
        opts,
        Box::new(
            |_cc| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
                Ok(Box::new(App::default()))
            },
        ),
    );
    eprintln!(
        "[spike] run_native returned ok={} after {} us",
        r.is_ok(),
        t_start.elapsed().as_micros()
    );
}

struct App {
    frames: u32,
    /// Frame at which each phase starts, so the log stays readable.
    phase: Phase,
    show_requested_at: Option<Instant>,
    shows: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Warmup,
    Hide,
    Parked,
    Reshow,
    Done,
}

impl Default for App {
    fn default() -> Self {
        App {
            frames: 0,
            phase: Phase::Warmup,
            show_requested_at: None,
            shows: 0,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        let now = Instant::now();
        let elapsed = T0.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default();
        let log = |msg: String| eprintln!("[spike] {} us: {}", elapsed.as_micros(), msg);

        match self.phase {
            Phase::Warmup => {
                if self.frames == 1 {
                    log("first ui (window + GL + fonts built)".to_string());
                }
                if self.frames >= 20 {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.phase = Phase::Hide;
                    log("hiding window".to_string());
                }
            }
            Phase::Hide => {
                // Give the compositor a moment to actually tear the surface
                // down, then park.
                if self.frames >= 40 {
                    self.phase = Phase::Parked;
                    log("parked (hidden, idle)".to_string());
                }
            }
            Phase::Parked => {
                if self.shows < 3 && self.frames >= 40 + (self.shows + 1) * 30 {
                    self.show_requested_at = Some(now);
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    self.shows += 1;
                    self.phase = Phase::Reshow;
                    log(format!("re-show #{}", self.shows));
                }
            }
            Phase::Reshow => {
                if let Some(t) = self.show_requested_at {
                    log(format!(
                        "re-show #{} landed after {} us",
                        self.shows,
                        now.duration_since(t).as_micros()
                    ));
                    self.show_requested_at = None;
                    if self.shows >= 3 {
                        self.phase = Phase::Done;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        self.phase = Phase::Parked;
                    }
                }
            }
            Phase::Done => {}
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(format!("frame {} {:?}", self.frames, self.phase));
        });

        if self.phase == Phase::Done && self.frames > 400 {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // While hidden eframe still calls this on a repaint request; keep
        // asking so the parked-window CPU number is measured honestly.
        let _ = Duration::from_millis(16);
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}
