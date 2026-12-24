#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod cli;
mod theme;
mod views;
mod widgets;

use clap::Parser;
use eightmb_core::engine::CompressionEngine;
use eightmb_core::settings::default_data_dir;

use crate::app::EightMbApp;
use crate::cli::{Cli, handle_subcommand};

fn load_window_icon() -> Option<egui::IconData> {
    let png_bytes = include_bytes!("../../../assets/icon.png");
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    Some(egui::IconData {
        width: img.width(),
        height: img.height(),
        rgba: img.into_raw(),
    })
}

#[cfg(windows)]
fn attach_parent_console_if_cli() {
    if std::env::args_os().len() > 1 {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(n_std_handle: u32) -> isize;
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        unsafe {
            // Only attach when stdout isn't already redirected to a file or pipe
            // STD_OUTPUT_HANDLE = (DWORD)-11 = 0xFFFF_FFF5, ATTACH_PARENT_PROCESS = u32::MAX
            let stdout = GetStdHandle(0xFFFF_FFF5_u32);
            if stdout == 0 || stdout == -1 {
                let _ = AttachConsole(u32::MAX);
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    attach_parent_console_if_cli();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();
    if let Some(code) = handle_subcommand(&cli) {
        std::process::exit(code);
    }

    let data_dir = cli.data_dir.unwrap_or_else(default_data_dir);
    let engine = CompressionEngine::new(data_dir);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("8mb.local")
        .with_app_id("8mblocal")
        .with_inner_size([1240.0, 820.0])
        .with_min_inner_size([920.0, 620.0]);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let initial_files = cli.files;
    eframe::run_native(
        "8mb.local",
        options,
        Box::new(move |cc| Ok(Box::new(EightMbApp::new(cc, engine, initial_files)))),
    )
}
