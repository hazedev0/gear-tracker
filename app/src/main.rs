//! DB Gear Tracker desktop app: captures the game's traffic (read-only), runs the tracker and
//! serves the main window and the overlay.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod eventlog;
mod focus;
mod winstate;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use dbt_core::data::{self, GameData};
use dbt_core::store::{Settings, Store, Wish, DISCIPLINES};
use dbt_core::tracker::{DungeonView, Notice, SetAdvice, Tracker};
use dbt_core::{views, Decoder, GearRef, LiveCapture, TimedEvent};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

#[derive(Debug, Clone, Default, Serialize)]
struct Status {
    npcap_installed: bool,
    capturing: bool,
    device: Option<String>,
    /// a capture or save problem, in plain words; `error_detail` has the technical text (hover)
    error: Option<String>,
    error_detail: Option<String>,
    data_source: String,
    /// the saved data couldn't be read at start, so the tracker started fresh
    data_error: Option<String>,
    data_error_detail: Option<String>,
    /// the download at start failed (offline, or the GitHub copy unusable)
    data_update_error: Option<String>,
    data_update_error_detail: Option<String>,
    /// the overlay is switched on (with "only with the game", it shows while the game is in front)
    overlay_visible: bool,
    /// hotkeys another program already uses
    hotkey_errors: Vec<String>,
    /// this app's version
    version: String,
    /// a newer release on GitHub, found at start
    update: Option<Update>,
}

#[derive(Debug, Clone, Serialize)]
struct Update {
    version: String,
    url: String,
}

const KOFI_URL: &str = "https://ko-fi.com/hazedev";

/// Asks GitHub for the latest release and returns it if it's newer than this build.
fn check_for_update() -> Result<Option<Update>> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", data::repo());
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
    let body = agent.get(&url).set("User-Agent", "dbt-gear-tracker").set("Accept", "application/vnd.github+json").call()?.into_string()?;
    let release: serde_json::Value = serde_json::from_str(&body)?;
    let tag = release["tag_name"].as_str().context("no tag_name")?;
    let page = release["html_url"].as_str().context("no html_url")?;
    // Only ever open a page on GitHub, whatever the reply says.
    if !page.starts_with("https://github.com/") {
        anyhow::bail!("unexpected release page {page}");
    }
    Ok(is_newer(tag, env!("CARGO_PKG_VERSION")).then(|| Update { version: tag.trim_start_matches('v').to_string(), url: page.to_string() }))
}

/// "v0.2.0" > "0.1.3": compares the dotted numbers; anything after a "-" (a pre-release) is ignored.
fn is_newer(tag: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split('-').next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    parts(tag) > parts(current)
}

/// Opens a web page in the default browser.
fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("explorer").arg(url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

struct Inner {
    data: Arc<GameData>,
    store: Store,
    tracker: Tracker,
    status: Status,
    store_path: PathBuf,
    dirty: bool,
    last_save: Instant,
    capture_generation: u64,
    recent: Vec<Notice>,
    /// what's in front, as last seen by the focus watcher
    front: focus::Front,
}

type Shared = Arc<Mutex<Inner>>;

struct AppState(Shared);

fn app_dir() -> PathBuf {
    Store::default_path().parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir)
}

/// Downloaded wiki data if all of it is there, else the copy bundled with the app.
fn load_game_data() -> Result<(GameData, String)> {
    let bundled = data::bundled_data_dir().context("bundled data folder not found")?;
    let cache = app_dir().join("wiki");
    if data::WIKI_FILES.iter().all(|f| cache.join(format!("{f}.json")).exists()) {
        if let Ok(d) = GameData::load(&cache, &bundled) {
            // When download_game_data got it.
            let origin = std::fs::read_to_string(cache.join("origin.txt")).unwrap_or_default();
            let date = origin.rsplit(", ").next().unwrap_or("").trim();
            let source = if date.is_empty() { "downloaded game data".to_string() } else { format!("game data downloaded {date}") };
            return Ok((d, source));
        }
    }
    Ok((GameData::load(&bundled.join("wiki"), &bundled)?, "the game data that came with the app".into()))
}

/// Downloads the game data from the app's GitHub repo. Players never read the wiki directly:
/// the repo's daily wiki-sync workflow copies it there, and only once the app's checks pass.
fn download_game_data() -> Result<()> {
    let cache = app_dir().join("wiki");
    download_from(&data::repo_data_url(), &cache)?;
    let today = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let _ = std::fs::write(cache.join("origin.txt"), format!("from GitHub, {}", date_text(today)));
    Ok(())
}

/// Downloads the three files from `base` into a scratch folder and only puts them in `cache`
/// once the app has read them without errors, so a broken download never replaces good data.
fn download_from(base: &str, cache: &Path) -> Result<()> {
    let bundled = data::bundled_data_dir().context("bundled data folder not found")?;
    let new = cache.join("new");
    std::fs::create_dir_all(&new)?;
    // A stalled connection gives up instead of leaving "Refresh" spinning forever.
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build();
    for f in data::WIKI_FILES {
        let url = format!("{base}{f}.json");
        let body = agent.get(&url).set("User-Agent", "dbt-gear-tracker").call()?.into_string()?;
        serde_json::from_str::<serde_json::Value>(&body).with_context(|| format!("{url} is not JSON"))?;
        std::fs::write(new.join(format!("{f}.json")), body)?;
    }
    GameData::load(&new, &bundled).context("the app can't read it")?;
    for f in data::WIKI_FILES {
        std::fs::rename(new.join(format!("{f}.json")), cache.join(format!("{f}.json")))?;
    }
    Ok(())
}

/// Unix seconds -> "2026-12-20" (UTC).
fn date_text(secs: u64) -> String {
    // Days to civil date (Howard Hinnant's algorithm).
    let z = (secs / 86400) as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// A capture error as players should read it; the technical text stays in `error_detail`.
fn capture_error_text(detail: &str) -> String {
    if detail.contains("Npcap is not installed") {
        "Npcap isn't installed. Get it from npcap.com, then restart the app."
    } else if detail.contains("no network adapter") {
        "No network adapter with an internet connection was found."
    } else if detail.contains("no adapter named") {
        "The network adapter picked in Settings wasn't found. Pick another one, or Automatic."
    } else if detail.contains("capture stopped") {
        "The capture stopped. Press Retry, or restart the app."
    } else {
        "The capture couldn't start. Press Retry, or restart the app."
    }
    .to_string()
}

/// A failed game data download as players should read it.
fn data_error_text(detail: &str) -> String {
    if detail.contains("is not JSON") || detail.contains("can't read it") {
        "The downloaded game data couldn't be read, so the current data is kept."
    } else {
        "Couldn't download the game data. Check your internet connection; the current data is kept."
    }
    .to_string()
}

/// Downloads the latest data, switches to it, and lists any build pieces it changed.
fn update_data(app: &AppHandle, shared: &Shared) -> Result<String> {
    download_game_data()?;
    let (d, source) = load_game_data()?;
    {
        let mut inner = shared.lock().unwrap();
        let d = Arc::new(d);
        inner.data = Arc::clone(&d);
        inner.status.data_source = source.clone();
        inner.status.data_update_error = None;
        inner.status.data_update_error_detail = None;
        let now = now_secs();
        if inner.store.check_gear_changes(&d, now) > 0 {
            inner.dirty = true;
            save_if_due(&mut inner, true);
        }
    }
    let _ = app.emit("changed", ());
    Ok(source)
}

/// Saves your data: at most once a second while kills keep coming, or right away with `force`.
fn save_if_due(inner: &mut Inner, force: bool) {
    if !inner.dirty || (!force && inner.last_save.elapsed() < Duration::from_secs(1)) {
        return;
    }
    match inner.store.save(&inner.store_path) {
        Ok(()) => inner.dirty = false,
        Err(e) => {
            inner.status.error = Some("Couldn't save your data. It tries again after the next kill.".to_string());
            inner.status.error_detail = Some(format!("could not save: {e}"));
        }
    }
    inner.last_save = Instant::now();
}

/// Feeds live game events to the tracker and tells both windows what happened.
fn process(app: &AppHandle, shared: &Shared, events: Vec<TimedEvent>) {
    if events.is_empty() {
        return;
    }
    let mut notices = Vec::new();
    {
        let mut inner = shared.lock().unwrap();
        let data = Arc::clone(&inner.data);
        let Inner { store, tracker, .. } = &mut *inner;
        for e in &events {
            notices.extend(tracker.handle(&data, store, e));
        }
        if !notices.is_empty() {
            inner.dirty = true;
            for n in &notices {
                push_recent(&mut inner.recent, n);
            }
            let len = inner.recent.len();
            if len > 30 {
                inner.recent.drain(..len - 30);
            }
        }
        // Clears, drops and a newly read inventory are saved at once.
        let important = notices.iter().any(|n| matches!(n, Notice::Cleared { .. } | Notice::Drop { .. } | Notice::CharacterLoaded { .. }));
        save_if_due(&mut inner, important);
    }
    let mut changed = false;
    for n in notices {
        if matches!(n, Notice::Changed) {
            changed = true;
        } else {
            let _ = app.emit("notice", &n);
        }
    }
    if changed {
        let _ = app.emit("changed", ());
    }
}

fn start_capture(app: AppHandle, shared: Shared) {
    let generation = {
        let mut inner = shared.lock().unwrap();
        inner.capture_generation += 1;
        inner.status.npcap_installed = dbt_core::npcap::is_installed();
        inner.status.error = None;
        inner.status.error_detail = None;
        inner.capture_generation
    };
    thread::spawn(move || {
        let device = shared.lock().unwrap().store.settings.device.clone();
        let servers = dbt_core::resolve_server();
        let cap = match LiveCapture::start(&servers, device.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                let mut inner = shared.lock().unwrap();
                inner.status.capturing = false;
                let detail = format!("{e:#}");
                inner.status.error = Some(capture_error_text(&detail));
                inner.status.error_detail = Some(detail);
                drop(inner);
                let _ = app.emit("status", ());
                return;
            }
        };
        {
            let mut inner = shared.lock().unwrap();
            inner.status.capturing = true;
            inner.status.device = Some(cap.device.description.clone());
        }
        let _ = app.emit("status", ());
        let mut decoder = Decoder::new(servers);
        let mut log = eventlog::EventLog::new(app_dir().join("logs"));
        loop {
            if shared.lock().unwrap().capture_generation != generation {
                return; // a newer capture replaced this one
            }
            match cap.frames.recv_timeout(Duration::from_millis(500)) {
                Ok(Ok(f)) => {
                    let events = decoder.feed(f.ts, f.linktype, &f.data);
                    if let Some(filter) = decoder.take_filter_change() {
                        cap.set_filter(filter);
                    }
                    log.write(&events);
                    process(&app, &shared, events);
                }
                Ok(Err(e)) => {
                    let mut inner = shared.lock().unwrap();
                    inner.status.capturing = false;
                    inner.status.error = Some(capture_error_text(&e));
                    inner.status.error_detail = Some(e);
                    drop(inner);
                    let _ = app.emit("status", ());
                    return;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    save_if_due(&mut shared.lock().unwrap(), false);
                }
                Err(_) => return,
            }
        }
    });
}

// ------------------------------------------------------------------ commands

fn pet_list(data: &GameData, c: &dbt_core::store::Character) -> Option<Vec<String>> {
    if c.resting_pets.is_none() && c.active_pet.is_none() {
        return None;
    }
    let name = |p: &dbt_core::protocol::Pet, slot: &str| {
        let n = data.pets.get(&p.kind).map_or_else(|| format!("pet {}", p.kind), |i| i.n.clone());
        let level = if p.level == 0 { "level unknown".to_string() } else { format!("level {}", p.level) };
        format!("{n} ({level}, {slot})")
    };
    let mut out: Vec<String> = c.active_pet.iter().map(|p| name(p, "active")).collect();
    out.extend(c.resting_pets.iter().flatten().flatten().map(|p| name(p, "resting")));
    Some(out)
}

fn potion_name(data: &GameData, c: &dbt_core::store::Character) -> Option<String> {
    (c.potion != 0).then(|| data.potions.get(&c.potion).map_or_else(|| format!("potion {}", c.potion), |p| p.n.clone()))
}

/// Every Legendary of a character's class.
fn legendaries<'a>(data: &'a GameData, c: &'a dbt_core::store::Character) -> impl Iterator<Item = GearRef> + 'a {
    data.equipment.gear.iter().filter(move |g| g.r == "L" && g.c == c.class).map(|g| g.gear_ref())
}

#[derive(Serialize)]
struct CharacterSummary {
    name: String,
    class: String,
    level: u32,
    owned: usize,
    /// the class's Legendaries owned (a Mystic of one counts), and how many there are
    legendary_owned: usize,
    legendary_total: usize,
    gear_find: f64,
    gear_find_auto: f64,
    /// the Gear Find that gives a gear event's chances, while one is on; None outside events
    event_gear_find: Option<f64>,
    /// "manual", "game" (read from the last kill) or "estimate" (worn gear)
    gear_find_source: String,
    /// from worn charms, Gold Find runes and pets
    gold_find: f64,
    /// the pets counted, e.g. "Darkheart Apparition (level 20, active)"; None until the game named them
    pets: Option<Vec<String>>,
    /// the potion in effect, if any
    potion: Option<String>,
    /// when the full inventory was last read (0 = never: start the tracker before logging in)
    inventory_synced: f64,
}

#[derive(Serialize)]
struct Overview {
    status: Status,
    character: Option<String>,
    characters: Vec<CharacterSummary>,
    map: Option<String>,
    /// the map's name as players see it
    map_name: Option<String>,
    dungeon: Option<DungeonView>,
    /// which set to wear in this dungeon run
    advice: Option<SetAdvice>,
    settings: Settings,
    builds: Vec<dbt_core::store::Build>,
    recent: Vec<Notice>,
    /// build pieces a data update changed, until dismissed
    gear_changes: Vec<dbt_core::changes::GearChange>,
    /// a gear event is on now (by the settings)
    gear_event_now: bool,
    /// every class's disciplines; the icons are ui/disciplines/<key>.png
    disciplines: Vec<Discipline>,
}

#[derive(Serialize)]
struct Discipline {
    class: &'static str,
    key: &'static str,
    name: &'static str,
}

#[tauri::command]
fn overview(state: State<AppState>) -> Overview {
    let inner = state.0.lock().unwrap();
    let event = Tracker::gear_event_at(&inner.store, now_secs());
    let characters = inner
        .store
        .characters
        .values()
        .map(|c| CharacterSummary {
            name: c.name.clone(),
            class: c.class.clone(),
            level: c.level,
            owned: c.owned.len(),
            legendary_owned: legendaries(&inner.data, c).filter(|g| c.has(*g)).count(),
            legendary_total: legendaries(&inner.data, c).count(),
            gear_find: inner.store.gear_find(c),
            gear_find_auto: c.gear_find_auto,
            event_gear_find: event.then(|| inner.store.settings.odds_gear_find(inner.store.gear_find(c), true)),
            gear_find_source: inner.store.gear_find_source(c).to_string(),
            gold_find: c.gold_find_auto,
            pets: pet_list(&inner.data, c),
            potion: potion_name(&inner.data, c),
            inventory_synced: c.inventory_synced,
        })
        .collect();
    let dungeon = match (&inner.tracker.map, &inner.tracker.map_info) {
        (Some(map), Some(info)) => inner.tracker.dungeon_view(&inner.data, &inner.store, map, info, inner.store.settings.dungeon_show, event),
        _ => None,
    };
    Overview {
        status: inner.status.clone(),
        character: inner.tracker.character.clone(),
        characters,
        map: inner.tracker.map.clone(),
        map_name: inner.tracker.map.as_deref().map(|m| inner.data.map_name(m)),
        dungeon,
        settings: inner.store.settings.clone(),
        builds: inner.store.builds.clone(),
        recent: inner.recent.clone(),
        gear_changes: inner.store.gear_changes.clone(),
        advice: inner.tracker.set_advice(&inner.data, &inner.store),
        gear_event_now: event,
        disciplines: DISCIPLINES.iter().map(|&(class, key, name)| Discipline { class, key, name }).collect(),
    }
}

/// The character the main window is looking at: the given one, the one playing, or the most recent.
fn pick_character<'a>(inner: &'a Inner, name: Option<&str>) -> Option<&'a dbt_core::store::Character> {
    let s = &inner.store;
    name.and_then(|n| s.characters.get(n))
        .or_else(|| inner.tracker.current_character(s))
        .or_else(|| s.characters.values().max_by(|a, b| a.last_seen.total_cmp(&b.last_seen)))
}

#[tauri::command]
fn gear_list(state: State<AppState>, class: String, character: Option<String>) -> Vec<views::GearRow> {
    let inner = state.0.lock().unwrap();
    let c = pick_character(&inner, character.as_deref()).filter(|c| c.class == class);
    views::gear_list(&inner.data, &inner.store, &class, c, Tracker::gear_event_at(&inner.store, now_secs()))
}

#[tauri::command]
fn plan(state: State<AppState>, character: Option<String>) -> Option<views::Plan> {
    let inner = state.0.lock().unwrap();
    let c = pick_character(&inner, character.as_deref())?;
    Some(views::plan(&inner.data, &inner.store, c, Tracker::gear_event_at(&inner.store, now_secs())))
}

#[tauri::command]
fn stats(state: State<AppState>, character: Option<String>) -> Option<views::StatsView> {
    let inner = state.0.lock().unwrap();
    let c = pick_character(&inner, character.as_deref())?;
    Some(views::stats(&inner.data, &inner.store, c))
}

/// Changes builds or settings, and saves at once.
fn mutate<T>(app: &AppHandle, state: &State<AppState>, f: impl Fn(&mut Store) -> T) -> T {
    mutate_shared(app, &state.0, f)
}

fn mutate_shared<T>(app: &AppHandle, shared: &Shared, f: impl Fn(&mut Store) -> T) -> T {
    let out = {
        let mut inner = shared.lock().unwrap();
        let out = f(&mut inner.store);
        // A piece just added to a build is remembered as it is now, so later data changes to
        // it are noticed.
        let (data, now) = (Arc::clone(&inner.data), now_secs());
        inner.store.check_gear_changes(&data, now);
        inner.dirty = true;
        save_if_due(&mut inner, true);
        out
    };
    let _ = app.emit("changed", ());
    out
}

#[tauri::command]
fn create_build(app: AppHandle, state: State<AppState>, name: String, class: String, character: Option<String>) -> u64 {
    if !DISCIPLINES.iter().any(|d| d.0 == class) {
        return 0;
    }
    mutate(&app, &state, |s| s.add_build(name.clone(), class.clone(), character.clone()))
}

/// Adds a build from a share code (decoded by the UI): (new id, pieces left out).
#[tauri::command]
fn import_build(app: AppHandle, state: State<AppState>, build: dbt_core::store::SharedBuild) -> Result<(u64, usize), String> {
    let data = Arc::clone(&state.0.lock().unwrap().data);
    mutate(&app, &state, |s| s.import_build(&data, build.clone())).map_err(|e| e.to_string())
}

#[tauri::command]
fn update_build(app: AppHandle, state: State<AppState>, id: u64, name: String, character: Option<String>, discipline: Option<String>) {
    mutate(&app, &state, |s| {
        if let Some(b) = s.builds.iter_mut().find(|b| b.id == id) {
            // an emptied name box keeps the old name
            let name = dbt_core::store::clean_build_name(&name);
            if !name.is_empty() {
                b.name = name;
            }
            b.character = character.clone();
            b.discipline = discipline.clone().filter(|d| DISCIPLINES.iter().any(|x| x.0 == b.class && x.1 == d));
        }
    })
}

#[tauri::command]
fn delete_build(app: AppHandle, state: State<AppState>, id: u64) {
    mutate(&app, &state, |s| s.builds.retain(|b| b.id != id))
}

#[tauri::command]
fn set_build_item(app: AppHandle, state: State<AppState>, id: u64, gear: GearRef, wanted: bool) {
    mutate(&app, &state, |s| {
        if let Some(b) = s.builds.iter_mut().find(|b| b.id == id) {
            b.items.retain(|g| *g != gear);
            if wanted && b.items.len() < dbt_core::store::MAX_BUILD_ITEMS {
                b.items.push(gear);
            }
        }
    })
}

#[tauri::command]
fn add_wish(app: AppHandle, state: State<AppState>, id: u64, wish: Wish) {
    let wish = wish.cleaned();
    if wish.is_empty() {
        return;
    }
    mutate(&app, &state, |s| {
        if let Some(b) = s.builds.iter_mut().find(|b| b.id == id) {
            if !b.wishes.contains(&wish) && b.wishes.len() < dbt_core::store::MAX_BUILD_WISHES {
                b.wishes.push(wish.clone());
            }
        }
    })
}

#[tauri::command]
fn remove_wish(app: AppHandle, state: State<AppState>, id: u64, wish: Wish) {
    mutate(&app, &state, |s| {
        if let Some(b) = s.builds.iter_mut().find(|b| b.id == id) {
            b.wishes.retain(|w| *w != wish);
        }
    })
}

#[tauri::command]
fn set_settings(app: AppHandle, state: State<AppState>, settings: Settings) {
    let device_changed = {
        let inner = state.0.lock().unwrap();
        inner.store.settings.device != settings.device
    };
    let settings = settings.cleaned();
    let click_through = settings.overlay_click_through;
    mutate(&app, &state, |s| s.settings = settings.clone());
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.set_ignore_cursor_events(click_through);
    }
    apply_overlay(&app, &state.0);
    if device_changed {
        start_capture(app.clone(), Arc::clone(&state.0));
    }
}

#[tauri::command]
fn restart_capture(app: AppHandle, state: State<AppState>) {
    start_capture(app, Arc::clone(&state.0));
}

/// Opens the folder of daily event logs in Explorer, for bug reports.
#[tauri::command]
fn open_logs() -> Result<(), String> {
    let dir = app_dir().join("logs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer").arg(&dir).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Opens one of the app's own web pages: "issues" (report a problem), "kofi" (support) or
/// "update" (the newer release found at start, else the latest release).
#[tauri::command]
fn open_page(state: State<AppState>, page: String) -> Result<(), String> {
    let repo = data::repo();
    let url = match page.as_str() {
        "issues" => format!("https://github.com/{repo}/issues/new/choose"),
        "kofi" => KOFI_URL.to_string(),
        "update" => match &state.0.lock().unwrap().status.update {
            Some(u) => u.url.clone(),
            None => format!("https://github.com/{repo}/releases/latest"),
        },
        _ => return Err(format!("unknown page {page}")),
    };
    open_url(&url)
}

#[tauri::command]
fn devices() -> Result<Vec<String>, String> {
    let npcap = dbt_core::npcap::Npcap::load().map_err(|e| e.to_string())?;
    Ok(npcap.devices().map_err(|e| e.to_string())?.into_iter().filter(|d| !d.ipv4.is_empty()).map(|d| d.description).collect())
}

/// Async and off the main thread: a plain command would freeze both windows while it downloads.
#[tauri::command]
async fn refresh_data(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let shared = Arc::clone(&state.0);
    tauri::async_runtime::spawn_blocking(move || update_data(&app, &shared))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| data_error_text(&format!("{e:#}")))
}

/// "Got it" on the list of build pieces a data update changed.
#[tauri::command]
fn dismiss_gear_changes(app: AppHandle, state: State<AppState>) {
    mutate(&app, &state, |s| s.gear_changes.clear())
}

/// Adds a notice to Recent when it belongs there. An unrecognised monster shows once: a
/// later kill of the same one moves it to the end instead of repeating it every run.
fn push_recent(recent: &mut Vec<Notice>, n: &Notice) {
    if !n.for_recent() {
        return;
    }
    if matches!(n, Notice::Kill { .. }) {
        recent.retain(|x| x != n);
    }
    recent.push(n.clone());
}

#[tauri::command]
fn set_overlay_click_through(app: AppHandle, state: State<AppState>, on: bool) {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.set_ignore_cursor_events(on);
    }
    apply_overlay(&app, &state.0);
    mutate(&app, &state, |s| s.settings.overlay_click_through = on);
}

#[tauri::command]
fn show_main(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// The overlay window, made again from the config if it's gone.
fn overlay_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window("overlay") {
        return Some(w);
    }
    let config = app.config().app.windows.iter().find(|w| w.label == "overlay")?.clone();
    tauri::WebviewWindowBuilder::from_config(app, &config).ok()?.build().ok()
}

/// Switches the overlay on or off (None = the other way round). Returns whether it's on.
fn set_overlay_visible(app: &AppHandle, shared: &Shared, show: Option<bool>) -> bool {
    let on = {
        let mut inner = shared.lock().unwrap();
        let on = show.unwrap_or(!inner.status.overlay_visible);
        inner.status.overlay_visible = on;
        on
    };
    apply_overlay(app, shared);
    let _ = app.emit("status", ());
    on
}

/// Shows or hides the overlay window: when it's on, and (with "only with the game") while the
/// game is in front. While one of our own windows is in front it stays as it is, so clicking
/// the overlay or the main window doesn't make it vanish.
fn apply_overlay(app: &AppHandle, shared: &Shared) {
    // on the main thread, after any window change Tauri has queued there (they can re-show it)
    let (app2, shared2) = (app.clone(), Arc::clone(shared));
    let _ = app.run_on_main_thread(move || apply_overlay_now(&app2, &shared2));
}

fn apply_overlay_now(app: &AppHandle, shared: &Shared) {
    let (on, game_only, front, click_through) = {
        let inner = shared.lock().unwrap();
        let s = &inner.store.settings;
        (inner.status.overlay_visible, s.overlay_with_game_only, inner.front, s.overlay_click_through)
    };
    let showing = app.get_webview_window("overlay").map_or(false, |w| w.is_visible().unwrap_or(false));
    let want = on
        && (!game_only
            || match front {
                focus::Front::Game => true,
                focus::Front::Ours | focus::Front::Unknown => showing,
                focus::Front::Other => false,
            });
    if want == showing {
        return;
    }
    let Some(w) = (if want { overlay_window(app) } else { app.get_webview_window("overlay") }) else { return };
    if want {
        let _ = w.set_ignore_cursor_events(click_through);
        let _ = w.unminimize();
    }
    focus::set_shown(&w, want);
}

/// Follows which window is in front, to show the overlay only with the game.
fn watch_focus(app: AppHandle, shared: Shared) {
    thread::spawn(move || loop {
        thread::sleep(Duration::from_millis(200));
        let front = focus::front();
        let changed = {
            let mut inner = shared.lock().unwrap();
            std::mem::replace(&mut inner.front, front) != front
        };
        if changed {
            apply_overlay(&app, &shared);
        }
    });
}

#[tauri::command]
fn show_overlay(app: AppHandle, state: State<AppState>, show: Option<bool>) -> bool {
    set_overlay_visible(&app, &state.0, show)
}

fn main() {
    let (data, source) = match load_game_data() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("game data: {e:#}");
            std::process::exit(1);
        }
    };
    let store_path = Store::default_path();
    let (store, store_error) = match Store::load(&store_path) {
        Ok(mut s) => {
            s.rename_shared_monsters(&data);
            // Data downloaded last time (or a new bundled copy) may have changed build pieces.
            s.check_gear_changes(&data, now_secs());
            (s, None)
        }
        Err(e) => {
            // Keep the unreadable file for the user and start fresh.
            let _ = std::fs::copy(&store_path, store_path.with_extension("json.broken"));
            (Store::default(), Some(format!("{e:#}")))
        }
    };
    let shared: Shared = Arc::new(Mutex::new(Inner {
        data: Arc::new(data),
        store,
        tracker: Tracker::new(),
        status: Status {
            data_source: source,
            data_error: store_error.as_ref().map(|_| {
                "Your saved data couldn't be read, so the tracker started fresh. The old file is kept as store.json.broken in the app's folder.".to_string()
            }),
            data_error_detail: store_error,
            version: env!("CARGO_PKG_VERSION").to_string(),
            ..Default::default()
        },
        store_path,
        dirty: false,
        last_save: Instant::now(),
        capture_generation: 0,
        recent: Vec::new(),
        front: focus::Front::Unknown,
    }));

    let toggle_overlay = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyG);
    let toggle_lock = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyL);
    let shared_for_keys = Arc::clone(&shared);
    let shared_for_exit = Arc::clone(&shared);

    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut == &toggle_overlay {
                        set_overlay_visible(app, &shared_for_keys, None);
                    } else if shortcut == &toggle_lock {
                        let Some(w) = overlay_window(app) else { return };
                        // Through mutate_shared, like the Settings switch: saved at once.
                        let on = !shared_for_keys.lock().unwrap().store.settings.overlay_click_through;
                        mutate_shared(app, &shared_for_keys, |s| s.settings.overlay_click_through = on);
                        let _ = w.set_ignore_cursor_events(on);
                        apply_overlay(app, &shared_for_keys);
                    }
                })
                .build(),
        )
        .manage(AppState(Arc::clone(&shared)))
        .setup(move |app| {
            let keys = app.global_shortcut();
            let mut hotkey_errors = Vec::new();
            for (key, label) in [(toggle_overlay, "Ctrl+Shift+G"), (toggle_lock, "Ctrl+Shift+L")] {
                if let Err(e) = keys.register(key) {
                    eprintln!("hotkey {label}: {e}");
                    hotkey_errors.push(label.to_string());
                }
            }
            {
                let mut inner = shared.lock().unwrap();
                inner.status.hotkey_errors = hotkey_errors;
                if let Some(w) = app.get_webview_window("overlay") {
                    let _ = w.set_ignore_cursor_events(inner.store.settings.overlay_click_through);
                }
                // On at start; it's made hidden and shows when it should (see apply_overlay).
                inner.status.overlay_visible = true;
                inner.front = focus::front();
            }
            winstate::restore(app.handle());
            winstate::start_saver();
            apply_overlay(app.handle(), &shared);
            watch_focus(app.handle().clone(), Arc::clone(&shared));
            start_capture(app.handle().clone(), Arc::clone(&shared));
            if shared.lock().unwrap().store.settings.update_data_at_start {
                let (app, shared) = (app.handle().clone(), Arc::clone(&shared));
                thread::spawn(move || {
                    // Offline or both sources down: keep what's loaded, and say so in Settings.
                    if let Err(e) = update_data(&app, &shared) {
                        let detail = format!("{e:#}");
                        let mut inner = shared.lock().unwrap();
                        inner.status.data_update_error = Some(data_error_text(&detail));
                        inner.status.data_update_error_detail = Some(detail);
                        drop(inner);
                        let _ = app.emit("status", ());
                    }
                });
            }
            if shared.lock().unwrap().store.settings.check_updates {
                let (app, shared) = (app.handle().clone(), Arc::clone(&shared));
                thread::spawn(move || {
                    // Quietly: offline or no release yet just means no banner.
                    if let Ok(Some(update)) = check_for_update() {
                        shared.lock().unwrap().status.update = Some(update);
                        let _ = app.emit("status", ());
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            winstate::track(window, event);
            // Closing the main window quits; the overlay only hides.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "overlay" {
                    api.prevent_close();
                    let state = window.state::<AppState>();
                    set_overlay_visible(window.app_handle(), &state.0, Some(false));
                } else {
                    let state = window.state::<AppState>();
                    save_if_due(&mut state.0.lock().unwrap(), true);
                    // Close the (hidden) overlay first and let this window close normally: the
                    // app ends with its last window. Quitting with the overlay still open made
                    // WebView2 log "Failed to unregister class Chrome_WidgetWin_0" on the way out.
                    if let Some(overlay) = window.app_handle().get_webview_window("overlay") {
                        let _ = overlay.destroy();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            gear_list,
            plan,
            stats,
            create_build,
            import_build,
            update_build,
            delete_build,
            set_build_item,
            add_wish,
            remove_wish,
            set_settings,
            restart_capture,
            open_logs,
            open_page,
            devices,
            refresh_data,
            dismiss_gear_changes,
            set_overlay_click_through,
            show_main,
            show_overlay,
        ])
        .build(tauri::generate_context!())
        .expect("error while starting the app")
        .run(move |_app, event| {
            // Last save on the way out, however the app is closed.
            if let tauri::RunEvent::Exit = event {
                save_if_due(&mut shared_for_exit.lock().unwrap(), true);
                winstate::flush(true);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
        assert!(!is_newer("v0.1.0-beta", "0.1.0"));
    }
}
