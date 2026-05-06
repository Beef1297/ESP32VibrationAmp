mod app;
mod serial;
mod state;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ESP32 DAC Controller v3 (Rust)")
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([920.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ESP32 DAC Controller v3 (Rust)",
        options,
        Box::new(|_cc| Ok(Box::new(app::App::new()))),
    )
}
