//! Replays a real recorded session through the tracker, if it's there (captures hold the login
//! token, so they aren't part of the project: record one with `dbcap record session1.pcapng`).
//!
//! session1.pcapng (2026-11-05): Haze logs in, walks BridgeTown -> swamp, clears Svar's Spite
//! (SRN_Mission3Hard, Dread) solo, and leaves. No gear dropped.

use std::path::Path;

use dbt_core::data::GameData;
use dbt_core::store::{Show, Store};
use dbt_core::tracker::{Notice, Tracker};

/// session2.pcapng (2026-11-05): Haze in a party clears CH_Mission1Hard; the other player's game
/// runs the dog Lieutenants, so their deaths only show as ENT_DESTROY. The boss drops 260M.
#[test]
fn session2() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let capture = root.join("session2.pcapng");
    if !capture.exists() {
        eprintln!("skipped: no {}", capture.display());
        return;
    }
    let data = GameData::load(&root.join("data").join("wiki"), &root.join("data")).unwrap();
    let (mut store, mut t) = (Store::default(), Tracker::new());
    let mut notices = Vec::new();
    for e in dbt_core::replay_file(&capture, Vec::new()).unwrap() {
        notices.extend(t.handle(&data, &mut store, &e).into_iter().map(|n| (e.ts, n)));
    }
    let c = &store.characters["Haze"];
    let d = &c.stats.dungeons["CH_Mission1Hard"];
    println!("clears {}, kills {:?}", d.clears, d.kills);
    println!("drops {:?}", c.stats.drops);
    assert_eq!(d.clears, 1);
    assert_eq!(d.kills.get("Young Gray Dragon"), Some(&1), "the boss, from our own kill report");
    // Run by the other player's game, seen dying. Dog Alpha and Jackal Alpha cast the same
    // powers, so those kills are "either"; one rogue cast DogStealth, which only Jackal Rogues have.
    assert_eq!(d.kills.get("Dog Alpha or Jackal Alpha"), Some(&9));
    assert_eq!(d.kills.get("Dog Rogue"), Some(&7));
    assert_eq!(d.kills.get("Jackal Rogue"), Some(&1));

    // Lieutenants with the same drops are shown together, with all their kills.
    let info = data.map_info("CH_Mission1Hard").unwrap();
    let view = dbt_core::tracker::build_dungeon_view(&data, &store, c, "CH_Mission1Hard", &info, Show::Missing, false, None).unwrap();
    for m in &view.monsters {
        println!("{} ({}) x{}: {:?}", m.name, m.rank, m.kills, m.pieces.iter().map(|p| &p.name).collect::<Vec<_>>());
    }
    // The level places 8 Dog Alphas, 8 Dog Rogues, 2 Jackal Alphas and a Jackal Rogue: one run
    // gives 19 tries at each of their pieces.
    let dogs = view.monsters.iter().find(|m| m.members.len() == 4).expect("the dogs, grouped");
    assert_eq!(dogs.count, 19);
    let p = &dogs.pieces[0];
    println!("dogs x{}: {} {:.3}% per kill, {:.2}% per run", dogs.count, p.name, p.chance * 100.0, p.chance_run * 100.0);
    // Fewer than 19 rolls' worth: the run stops at 2 drops, of any rarity.
    assert!(p.chance_run > p.chance && p.chance_run < 1.0 - (1.0 - p.chance).powi(19));
    assert_eq!(view.monsters.iter().find(|m| m.rank == "Boss").unwrap().count, 1);
    let gear: Vec<_> = view.monsters.iter().map(|m| m.pieces.iter().map(|p| p.gear).collect::<Vec<_>>()).collect();
    for (i, a) in gear.iter().enumerate() {
        for b in &gear[i + 1..] {
            assert!(a.is_empty() || a != b, "two entries with the same pieces");
        }
    }
    let drops: Vec<String> = c.stats.drops.iter().map(|x| x.gear.to_string()).collect();
    assert_eq!(drops, ["260M"], "the boss's drop, counted once (on the ground, then picked up)");
    assert!(notices.iter().all(|(_, n)| !matches!(n, Notice::Gap)));
}

#[test]
fn session1() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let capture = root.join("session1.pcapng");
    if !capture.exists() {
        eprintln!("skipped: no {}", capture.display());
        return;
    }
    let data = GameData::load(&root.join("data").join("wiki"), &root.join("data")).unwrap();
    let (mut store, mut t) = (Store::default(), Tracker::new());
    // Collection: the Legendaries are what's wanted, so the set advice has something to go by
    store.settings.collection_mode = true;
    let mut notices = Vec::new();
    for e in dbt_core::replay_file(&capture, Vec::new()).unwrap() {
        notices.extend(t.handle(&data, &mut store, &e).into_iter().map(|n| (e.ts, n)));
    }

    let c = &store.characters["Haze"];
    assert_eq!(c.class, "Paladin");
    assert!(c.owned.len() > 100);
    let d = &c.stats.dungeons["SRN_Mission3Hard"];
    let kills: u32 = d.kills.values().sum();
    println!("clears {}, gear-dropping kills {kills}: {:?}", d.clears, d.kills);
    println!("Gear Find from the game: {:?} (estimate {:.2})", c.gear_find_observed, c.gear_find_auto);
    assert_eq!(d.clears, 1);
    assert_eq!(kills, 23, "every Lieutenant and the boss, once each");
    assert_eq!(d.kills.get("Young Green Dragon"), Some(&1), "the boss");
    let unrecognised: u32 = d.kills.iter().filter(|(k, _)| k.starts_with("Unrecognised")).map(|(_, v)| v).sum();
    assert!(unrecognised <= 5, "most kills are recognised by their casts");
    // Lizard Heavy casts Lizard Stagger Strike, which only it has here.
    assert!(d.kills.get("Lizard Heavy").copied().unwrap_or(0) >= 5);
    let gf = c.gear_find_observed.expect("Gear Find read from a kill");
    assert!(gf > 1.5 && gf < 1.7, "{gf}");

    // The full inventory came with the login in this capture.
    assert!(c.inventory_synced > 0.0);

    // Dungeon lists lead with the best rarity.
    let info = data.map_info("SRN_Mission3Hard").unwrap();
    let view = dbt_core::tracker::build_dungeon_view(&data, &store, c, "SRN_Mission3Hard", &info, Show::Missing, false, None).unwrap();
    for m in &view.monsters {
        let tiers: Vec<u8> = m.pieces.iter().map(|p| p.gear.tier).collect();
        assert!(tiers.windows(2).all(|w| w[0] >= w[1]), "{}: {tiers:?}", m.name);
    }
    assert_eq!(view.monsters.iter().flat_map(|m| &m.pieces).next().map(|p| p.rarity), Some('L'));
    // The boss is listed as the game names it there.
    assert!(view.monsters.iter().any(|m| m.name == "General Svar"), "{:?}", view.monsters.iter().map(|m| &m.name).collect::<Vec<_>>());

    // Set advice: only the boss drops gear in Svar's Spite, so Gold Find set on the way in,
    // Gear Find set once the boss fight starts (its first boss-only power), before it dies.
    let swaps: Vec<(f64, String)> = notices
        .iter()
        .filter_map(|(ts, n)| if let Notice::SwapSet { advice } = n { Some((*ts, advice.now.clone())) } else { None })
        .collect();
    println!("set advice: {swaps:?}");
    let boss_kill = notices
        .iter()
        .find(|(_, n)| matches!(n, Notice::Kill { rank, .. } if rank == "Boss"))
        .map(|(ts, _)| *ts)
        .unwrap();
    assert_eq!(swaps.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), ["gold", "gear"]);
    assert!(swaps[1].0 < boss_kill - 5.0, "boss fight spotted well before the kill: {} vs {boss_kill}", swaps[1].0);
}
