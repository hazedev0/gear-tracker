//! Remembers where the main window and the overlay were and how big, between runs: saved in
//! windows.json next to store.json a second after a move or resize and when a window closes,
//! put back at start. A spot no monitor shows any more (a screen unplugged) is left to the default.
//!
//! Hand-rolled rather than tauri-plugin-window-state: the overlay is hidden and shown by the
//! app and destroyed on exit, and the plugin's own show/hide and close handling would fight that.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, WindowEvent};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Default)]
struct Saved {
    places: BTreeMap<String, Place>,
    /// a change not on disk yet, and when it was made
    changed: Option<Instant>,
    /// put back already: until then the windows' first moves (to the config's spot) aren't kept
    restored: bool,
}

static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

fn path() -> PathBuf {
    dbt_core::store::Store::default_path().with_file_name("windows.json")
}

fn with<T>(f: impl FnOnce(&mut Saved) -> T) -> T {
    let mut g = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(|| Saved {
        places: std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
        changed: None,
        restored: false,
    });
    f(s)
}

fn write(places: &BTreeMap<String, Place>) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = p.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(places) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// Writes the places if a change is due (`force`: now, whatever the time).
pub fn flush(force: bool) {
    let places = with(|s| match s.changed {
        Some(t) if force || t.elapsed() >= Duration::from_secs(1) => {
            s.changed = None;
            Some(s.places.clone())
        }
        _ => None,
    });
    if let Some(p) = places {
        write(&p);
    }
}

/// Whether a window there would show on some monitor: its top strip (where it's dragged from)
/// at least partly on one.
fn on_a_monitor<R: Runtime>(w: &WebviewWindow<R>, p: &Place) -> bool {
    let Ok(monitors) = w.available_monitors() else { return false };
    monitors.iter().any(|m| {
        let (mp, ms) = (m.position(), m.size());
        let (left, top) = (mp.x, mp.y);
        let (right, bottom) = (mp.x + ms.width as i32, mp.y + ms.height as i32);
        p.x + 60 < right && p.x + p.width as i32 - 60 > left && p.y >= top - 10 && p.y + 30 < bottom
    })
}

/// Puts the windows back where they were last time.
pub fn restore<R: Runtime>(app: &AppHandle<R>) {
    let places = with(|s| {
        s.restored = true;
        s.places.clone()
    });
    for (label, p) in places {
        let Some(w) = app.get_webview_window(&label) else { continue };
        if p.width >= 100 && p.height >= 100 {
            let _ = w.set_size(PhysicalSize::new(p.width, p.height));
        }
        if on_a_monitor(&w, &p) {
            let _ = w.set_position(PhysicalPosition::new(p.x, p.y));
        }
        if p.maximized {
            let _ = w.maximize();
        }
    }
}

/// Notes a window's place after it moved or changed size; call from on_window_event.
pub fn track<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {}
        WindowEvent::CloseRequested { .. } => {
            flush(true);
            return;
        }
        _ => return,
    }
    // A minimized window sits far off screen: keep where it was before.
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else { return };
    let label = window.label().to_string();
    with(|s| {
        if !s.restored {
            return;
        }
        let place = s.places.entry(label).or_default();
        place.maximized = maximized;
        // A maximized window keeps the place it goes back to.
        if !maximized {
            *place = Place { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized };
        }
        s.changed = Some(Instant::now());
    });
}

/// Saves a second after the last change, so a drag writes once when it ends.
pub fn start_saver() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_millis(500));
        flush(false);
    });
}
