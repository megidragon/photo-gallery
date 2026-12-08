#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod loader;
mod store;
mod transition;
mod util;

use eframe::egui;

fn main() -> eframe::Result<()> {
    // Permite `galeria.exe <carpeta>` para abrir una carpeta directamente.
    let initial = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Galería")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([720.0, 420.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icono.png"))
                    .expect("icono incrustado válido"),
            )
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Galeria",
        options,
        Box::new(move |cc| Ok(Box::new(app::GalleryApp::new(cc, initial)))),
    )
}
