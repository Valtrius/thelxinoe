//! Keeps the window's size in logical pixels. The window-state plugin stores physical ones
//! and restores them before the window reaches its screen, so with screens of different
//! scales the size would be multiplied at every start.
use gtk::{gdk, prelude::*};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Mutex};
use tauri::Manager;

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Size {
    width: i32,
    height: i32,
}
/// The last size the user chose, which a maximized or tiled window does not have.
static SIZE: Mutex<Option<Size>> = Mutex::new(None);

fn file(app: &tauri::AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().app_config_dir()?.join("window-size.json"))
}

pub fn restore(app: &tauri::AppHandle, window: &gtk::ApplicationWindow) -> tauri::Result<()> {
    let saved = std::fs::read(file(app)?)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Size>(&bytes).ok())
        .filter(|size| size.width > 0 && size.height > 0);
    if let Some(size) = saved {
        window.resize(size.width, size.height);
        *SIZE.lock().expect("window size") = saved;
    }
    window.connect_size_allocate(|window, _| {
        let chosen = window.window().is_some_and(|surface| {
            !surface.state().intersects(
                gdk::WindowState::MAXIMIZED
                    | gdk::WindowState::FULLSCREEN
                    | gdk::WindowState::TILED
                    | gdk::WindowState::WITHDRAWN,
            )
        });
        if chosen {
            let (width, height) = window.size();
            *SIZE.lock().expect("window size") = Some(Size { width, height });
        }
    });
    Ok(())
}

pub fn save(app: &tauri::AppHandle) -> tauri::Result<()> {
    if let Some(size) = *SIZE.lock().expect("window size") {
        let file = file(app)?;
        if let Some(directory) = file.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(file, serde_json::to_vec(&size)?)?;
    }
    Ok(())
}
