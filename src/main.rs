#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod hotkey;
mod ipc;
mod model;
mod platform;
mod providers;
mod search;
mod service;
mod theme;

use crossbeam_channel::unbounded;
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

use crate::app::{InstallerApp, SEARCH_BAR_HEIGHT, SPOTLIGHT_WIDTH, SpotlightApp};
use crate::config::{AppConfig, service_data_dir, user_data_dir};
use crate::model::{APP_NAME, AppEvent};
use crate::platform::{
    acquire_single_instance, autostart, broadcast_wake, installer, win_daemon,
};
use crate::search::engine::SearchEngine;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_service = args.iter().any(|a| a == "--service");
    let is_install = args.iter().any(|a| a == "--install");
    let is_uninstall = args.iter().any(|a| a == "--uninstall");
    let is_minimized = args.iter().any(|a| a == "--minimized");
    let is_standalone = args.iter().any(|a| a == "--standalone");

    if is_service {
        init_logging(service_data_dir().join("service.log"));
        let _ = service::run_service();
        return;
    }

    if is_install {
        installer::run_install();
        return;
    }

    if is_uninstall {
        installer::run_uninstall();
        return;
    }

    // If launched by double-click from outside `C:\Program Files\SearchFile\` without explicit flags,
    // present the one-click self-installer window (in release builds).
    #[cfg(not(debug_assertions))]
    if !is_minimized && !is_standalone && !installer::is_running_from_install_dir() {
        run_installer_ui();
        return;
    }

    // Also allow explicit `--setup` flag in debug builds to preview the installer window.
    if args.iter().any(|a| a == "--setup") {
        run_installer_ui();
        return;
    }

    // Ensure single UI instance per user session.
    let Some(_guard) = acquire_single_instance() else {
        if !is_minimized {
            broadcast_wake();
        }
        return;
    };

    init_logging(user_data_dir().join("ui.log"));

    let config = AppConfig::load();
    let (event_tx, event_rx) = unbounded::<AppEvent>();
    let autostart_enabled = autostart::get_state().is_enabled();
    let daemon = win_daemon::spawn_daemon(config.hotkey.clone(), autostart_enabled, event_tx.clone());
    let engine = SearchEngine::new(config.clone(), is_standalone, event_tx);

    let icon_rgba = win_daemon::generate_icon_rgba();
    let viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([SPOTLIGHT_WIDTH, SEARCH_BAR_HEIGHT])
        .with_min_inner_size([SPOTLIGHT_WIDTH, SEARCH_BAR_HEIGHT])
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_visible(!is_minimized)
        .with_icon(Arc::new(egui::IconData {
            rgba: icon_rgba,
            width: 32,
            height: 32,
        }));

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            Ok(Box::new(SpotlightApp::new(
                cc,
                config,
                engine,
                daemon,
                event_rx,
                is_minimized,
            )))
        }),
    );
}

fn run_installer_ui() {
    let icon_rgba = win_daemon::generate_icon_rgba();
    let viewport = egui::ViewportBuilder::default()
        .with_title(format!("Cài đặt {APP_NAME}"))
        .with_inner_size([520.0, 410.0])
        .with_min_inner_size([520.0, 410.0])
        .with_maximize_button(false)
        .with_resizable(false)
        .with_icon(Arc::new(egui::IconData {
            rgba: icon_rgba,
            width: 32,
            height: 32,
        }));
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        &format!("Cài đặt {APP_NAME}"),
        options,
        Box::new(|cc| Ok(Box::new(InstallerApp::new(cc)))),
    );
}

fn init_logging(log_path: PathBuf) {
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
            )
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .try_init();
    }
}
