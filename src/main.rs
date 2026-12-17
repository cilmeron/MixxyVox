#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

mod ac3_spdif;
mod dsp;
mod model;
mod recorder;
mod tray;
mod ui;
mod wasapi;

use eframe::egui;
use ui::app::MixxyVoxApp;

fn main() -> eframe::Result<()> {
    let start_in_tray = std::env::args().any(|a| a == "--tray" || a == "--minimized");
    let icon = build_app_icon();
    let mut vp = egui::ViewportBuilder::default()
        .with_title(tray::MAIN_WINDOW_TITLE)
        .with_inner_size([1240.0, 720.0])
        .with_min_inner_size([1120.0, 650.0])
        .with_icon(icon);
    if start_in_tray {
        vp = vp.with_visible(false);
    }
    let options = eframe::NativeOptions {
        viewport: vp,
        ..Default::default()
    };

    eframe::run_native(
        "MixxyVox Banana 5.1",
        options,
        Box::new(|cc| Ok(Box::new(MixxyVoxApp::new(cc)))),
    )
}

/// Generates a crisp 64×64 RGBA Dark Studio mixer icon procedurally (zero external bitmap files).
fn build_app_icon() -> egui::IconData {
    let size = 64usize;
    let mut rgba = vec![0u8; size * size * 4];
    let bars = [(14usize, 44usize, [34u8, 211, 238]), (28, 52, [167, 139, 250]), (42, 40, [52, 211, 153])];

    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let border = x < 3 || x >= size - 3 || y < 3 || y >= size - 3;
            let mut col = if border { [34, 211, 238, 255] } else { [14, 19, 29, 255] };

            for &(bx, bh, rgb) in &bars {
                if x >= bx && x < bx + 8 && y >= size - 8 - bh && y < size - 8 {
                    col = [rgb[0], rgb[1], rgb[2], 255];
                }
            }
            rgba[idx..idx + 4].copy_from_slice(&col);
        }
    }

    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}
