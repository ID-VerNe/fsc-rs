//! Spike: measure eframe/egui window creation + first-frame cost on this
//! machine. The whole "D opens the editor in <100 ms" target depends on
//! how expensive an eframe window is to bring up, and whether it can be
//! kept alive and reused instead of destroyed.

fn main() {
    let t0 = std::time::Instant::now();
    eprintln!("[spike] pre-run {}", t0.elapsed().as_micros());

    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 600.0])
            .with_title("Spike"),
        ..Default::default()
    };
    let t1 = std::time::Instant::now();
    let r = eframe::run_native(
        "Spike",
        opts,
        Box::new(|_cc| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
            Ok(Box::new(App::default()))
        }),
    );
    eprintln!(
        "[spike] run_native returned ok={} after {} us",
        r.is_ok(),
        t1.elapsed().as_micros()
    );
}

struct App {
    frames: u32,
    t_start: std::time::Instant,
}

impl Default for App {
    fn default() -> Self {
        App { frames: 0, t_start: std::time::Instant::now() }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        if self.frames == 1 {
            eprintln!(
                "[spike] first ui at {} us",
                self.t_start.elapsed().as_micros()
            );
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label("hello");
        });
        if self.frames > 120 {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}