//! Writes JSON fixtures for previewing the UI outside the app: replays a capture (with builds
//! wanting pieces from its Dread dungeon) and adds one made-up wishlist drop.
//!
//!   cargo run -p dbt-core --example ui_fixture -- CAPTURE.pcapng OUT_DIR

use std::path::{Path, PathBuf};

use dbt_core::data::GameData;
use dbt_core::protocol::Event;
use dbt_core::store::Store;
use dbt_core::tracker::Tracker;
use dbt_core::{views, GearRef, TimedEvent};
use serde_json::json;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let capture = PathBuf::from(&args[0]);
    let out = PathBuf::from(&args[1]);
    std::fs::create_dir_all(&out)?;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("data");
    let data = GameData::load(&dir.join("wiki"), &dir)?;
    // First pass: who is playing.
    let (name, class) = {
        let (mut store, mut t) = (Store::default(), Tracker::new());
        for e in dbt_core::replay_file(&capture, Vec::new())? {
            t.handle(&data, &mut store, &e);
        }
        let name = t.character.clone().expect("capture has a character");
        let class = store.characters[&name].class.clone();
        (name, class)
    };

    // Two builds wanting Legendaries from the Dread dungeon in the capture, plus one elsewhere.
    let mut store = Store::default();
    let mut t = Tracker::new();
    let mut recent = Vec::new();
    let hard = "SRN_Mission3Hard".to_string();
    let info = data.map_info(&hard).unwrap();
    let here: Vec<GearRef> = data
        .droppers(info.dungeon, true)
        .iter()
        .flat_map(|d| d.gear.iter().map(|&i| &data.equipment.gear[i]))
        .filter(|g| g.c == class && g.r == "L")
        .map(|g| g.gear_ref())
        .collect();
    let b1 = store.add_build("Holy Smash tank".into(), class.clone(), None);
    let b2 = store.add_build("Farm set".into(), class.clone(), Some(name.clone()));
    for b in store.builds.iter_mut() {
        if b.id == b1 {
            b.items = here.iter().take(3).copied().chain([GearRef { id: 4, tier: 2 }]).collect();
            b.wishes.push(dbt_core::store::Wish {
                slot: "Weapon".into(),
                rarity: "L".into(),
                stat: "Expertise".into(),
                bonus: "Gear Find".into(),
                ..Default::default()
            });
        } else if b.id == b2 {
            b.items = here.iter().skip(2).take(3).copied().collect();
        }
    }

    use dbt_core::tracker::Notice;
    let events = dbt_core::replay_file(&capture, Vec::new())?;
    let mut marks = Vec::new();
    let mut advice = None;
    for e in &events {
        for n in t.handle(&data, &mut store, e) {
            let mark = match &n {
                Notice::MapChanged { name, .. } => Some(("map", name.clone())),
                Notice::Kill { monster, rank } if rank == "Boss" => Some(("boss", monster.clone())),
                Notice::Cleared { dungeon, .. } => Some(("clear", format!("Cleared {dungeon}"))),
                _ => None,
            };
            if let Some((kind, label)) = mark {
                marks.push(json!({ "ts": e.ts, "kind": kind, "label": label }));
            }
            if let (Notice::SwapSet { advice: a }, None) = (&n, &advice) {
                advice = Some(a.clone()); // the first one, on the way in
            }
            if matches!(n, Notice::Drop { .. }) {
                recent.push(n);
            }
        }
    }
    let (start, end) = (events[0].ts, events.last().unwrap().ts);
    // a made-up wishlist drop, to show the alert
    let n = t.handle(&data, &mut store, &TimedEvent { ts: 2.0e9, event: Event::GearDropped { loot_id: 1, gear: here[0] } });
    recent.extend(n.into_iter().filter(|n| matches!(n, dbt_core::tracker::Notice::Drop { .. })));

    // DBT_SHOW=missing|all previews the other dungeon lists
    let show = match std::env::var("DBT_SHOW").as_deref() {
        Ok("all") => dbt_core::store::Show::All,
        Ok("missing") => dbt_core::store::Show::Missing,
        _ => dbt_core::store::Show::Wanted,
    };
    store.settings.dungeon_show = show;
    // DBT_EVENT=1 previews a gear event
    let event = std::env::var("DBT_EVENT").is_ok();
    let c = &store.characters[&name];
    let dungeon = t.dungeon_view(&data, &store, &hard, &info, show, event);
    let overview = json!({
        "status": { "npcap_installed": true, "capturing": true, "device": "Realtek Gaming 2.5GbE Family Controller",
                    "error": null, "replaying": false, "data_source": "bundled wiki data", "data_error": null },
        "character": name,
        "characters": store.characters.values().map(|c| json!({
            "name": c.name, "class": c.class, "level": c.level, "owned": c.owned.len(),
            "gear_find": store.gear_find(c), "gear_find_auto": c.gear_find_auto, "gear_find_source": store.gear_find_source(c), "inventory_synced": c.inventory_synced,
            "gold_find": c.gold_find_auto, "legendary_owned": 0, "legendary_total": 1,
            "event_gear_find": event.then(|| store.settings.odds_gear_find(store.gear_find(c), true)) })).collect::<Vec<_>>(),
        "map": hard,
        "map_name": data.map_name(&hard),
        "dungeon": dungeon,
        "advice": advice,
        "settings": store.settings,
        "builds": store.builds,
        "recent": recent,
        "gear_event_now": event,
    });
    let write = |n: &str, v: serde_json::Value| std::fs::write(out.join(format!("{n}.json")), serde_json::to_string(&v).unwrap()).unwrap();
    write("overview", overview);
    write("replay", json!({ "path": capture.display().to_string(), "start": start, "end": end, "pos": start + (end - start) * 0.4, "marks": marks }));
    write("gear_list", serde_json::to_value(views::gear_list(&data, &store, &class, Some(c), event))?);
    write("plan", serde_json::to_value(views::plan(&data, &store, c, event))?);
    write("stats", serde_json::to_value(views::stats(&data, &store, c))?);
    println!("fixtures for {name} ({class}) in {}", out.display());
    Ok(())
}
