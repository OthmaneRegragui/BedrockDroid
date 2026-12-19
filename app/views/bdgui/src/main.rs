//! Native BedrockDroid desktop UI.
//!
//! The UI calls the same provisioning and emulator crates as `bdctl`. It never
//! shells out to a package manager or a system Android installation, and every
//! artifact stays under the project home.
//!
//! Startup only: state types live in `model`, workflows in `controller`, and
//! all egui rendering in `view`.

mod controller;
mod model;
mod update;
mod view;

use bd_home::Home;
use eframe::egui;
use model::BedrockGui;
use std::path::PathBuf;
use std::sync::Arc;

const WINDOW_TITLE: &str = "BedrockDroid Launcher";

/// 256x256 RGBA pixels rasterized from `assets/logo.svg`.
pub(crate) const LOGO_RGBA: &[u8] = include_bytes!("../assets/logo-256.rgba");
pub(crate) const LOGO_SIZE: u32 = 256;

fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: LOGO_RGBA.to_vec(),
        width: LOGO_SIZE,
        height: LOGO_SIZE,
    }
}

fn main() {
    let home_arg = match parse_args() {
        Ok(home) => home,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(2);
        }
    };
    let home = match Home::from_env(home_arg.as_deref()) {
        Ok(home) => home,
        Err(error) => {
            eprintln!("error: could not resolve the BedrockDroid home: {error}");
            std::process::exit(1);
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 820.0])
            .with_min_inner_size([1024.0, 680.0])
            .with_icon(Arc::new(window_icon())),
        ..eframe::NativeOptions::default()
    };
    if let Err(error) = eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(move |cc| {
            view::configure_style(&cc.egui_ctx);
            Ok(Box::new(BedrockGui::new(home, cc.egui_ctx.clone())) as Box<dyn eframe::App>)
        }),
    ) {
        eprintln!("error: could not start the BedrockDroid UI: {error}");
        std::process::exit(1);
    }
}

fn parse_args() -> Result<Option<PathBuf>, String> {
    let mut args = std::env::args().skip(1);
    let mut home = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--home" => {
                let value = args
                    .next()
                    .ok_or_else(|| "`--home` requires a directory".to_owned())?;
                home = Some(PathBuf::from(value));
            }
            "--help" | "-h" => {
                println!("usage: bdgui [--home DIR]");
                println!();
                println!(
                    "DIR defaults to $BEDROCKDROID_HOME or .bedrockdroid in the current directory."
                );
                std::process::exit(0);
            }
            value if value.starts_with("--home=") => {
                home = Some(PathBuf::from(&value["--home=".len()..]));
            }
            other => return Err(format!("unrecognized argument `{other}`; try `--help`")),
        }
    }
    Ok(home)
}
