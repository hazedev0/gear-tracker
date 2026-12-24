//! A scripted session through the tracker: entrance warning, kill, wishlist drop, clear.

use std::path::Path;

use dbt_core::data::GameData;
use dbt_core::protocol::{Event, WornGear};
use dbt_core::store::{Show, Store};
use dbt_core::tracker::{Notice, Tracker};
use dbt_core::{GearRef, TimedEvent};

fn load() -> GameData {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("data");
    GameData::load(&dir.join("wiki"), &dir).unwrap()
}

fn ev(ts: f64, event: Event) -> TimedEvent {
    TimedEvent { ts, event }
}

#[test]
fn session() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let shadesplit = GearRef { id: 4, tier: 2 };
    let id = store.add_build("Holy Smash".into(), "Paladin".into(), None);
    store.builds.iter_mut().find(|b| b.id == id).unwrap().items.push(shadesplit);

    let mut all = Vec::new();
    let mut run = |t: &mut Tracker, store: &mut Store, e: TimedEvent| {
        let n = t.handle(&data, store, &e);
        all.extend(n.clone());
        n
    };

    run(&mut t, &mut store, ev(0.0, Event::MapEntered { ent_id: 1, map: "CraftTown".into(), host: String::new(), port: 0 }));
    run(&mut t, &mut store, ev(1.0, Event::CharacterLoaded {
        ent_id: 1,
        name: "Haze".into(),
        class: Some("Paladin".into()),
        level: 34,
        worn: vec![Some(WornGear { gear: GearRef { id: 23, tier: 0 }, charms: [7, 7, 7] }), None, None, None, None, None],
        inventory: Some(vec![GearRef { id: 1, tier: 0 }]),
        charmed: vec![], pets: None,
    }));
    let c = &store.characters["Haze"];
    assert!(c.owned.contains(&GearRef { id: 1, tier: 0 }) && c.owned.contains(&GearRef { id: 23, tier: 0 }));
    // 3x Dim Diamond (+2% each) + the armor's Gear Find bonus rune (+10%)
    assert!((c.gear_find_auto - 0.16).abs() < 1e-9, "{}", c.gear_find_auto);

    // The Dread dungeon's list: the wanted Legendary is in it.
    let key = data.world.dungeons.iter().find(|d| d.n == "Nephit's Quest").unwrap().key.clone();
    let hard = format!("{key}Hard");
    let info = data.map_info(&hard).unwrap();
    let view = t.dungeon_view(&data, &store, &hard, &info, Show::Wanted, false).expect("a view of the dungeon");
    let piece = view.monsters.iter().flat_map(|m| &m.pieces).find(|p| p.gear == shadesplit).expect("Shadesplit listed");
    assert_eq!(piece.wanted_by, vec!["Holy Smash".to_string()]);

    // Inside: the boss dies, then drops the piece.
    run(&mut t, &mut store, ev(3.0, Event::ConnectionOpened { conn: 5 }));
    run(&mut t, &mut store, ev(3.1, Event::MapEntered { ent_id: 1, map: hard.clone(), host: String::new(), port: 0 }));
    // The boss casts one of its powers, then the game reports the kill (Gear Find +105%).
    let boss_power = &data.ents["GrayGhostLordHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    run(&mut t, &mut store, ev(4.0, Event::PowerCast { ent_id: 900, power_id }));
    let killed = |monster_id, gear_mult| Event::MonsterKilled { player_id: 1, monster_id, gear_roll: false, gear_mult, pet_xp: 440, gold: 0 };
    let n = run(&mut t, &mut store, ev(5.0, killed(900, 2.05)));
    // Shown by its name in that dungeon (Gray Ghost Lord is "Nephit" there), counted by the wiki's.
    assert!(n.iter().any(|x| matches!(x, Notice::Kill { monster, .. } if monster == "Nephit")), "{n:?}");
    run(&mut t, &mut store, ev(5.1, killed(900, 2.05))); // reported again: still one kill
    // another player's reward for the same kill is not ours
    run(&mut t, &mut store, ev(5.2, Event::MonsterKilled { player_id: 2, monster_id: 901, gear_roll: false, gear_mult: 2.0, pet_xp: 0, gold: 0 }));
    // a minion (multiplier exactly 1) is not counted
    run(&mut t, &mut store, ev(5.3, killed(902, 1.0)));
    let c = &store.characters["Haze"];
    assert_eq!(c.stats.dungeons[&hard].kills.values().sum::<u32>(), 1);
    assert_eq!(c.stats.dungeons[&hard].kills["Gray Ghost Lord"], 1);
    assert!((c.gear_find_observed.unwrap() - 1.05).abs() < 1e-6, "Gear Find read from the kill");
    assert!((store.gear_find(c) - 1.05).abs() < 1e-6, "the game's value beats the estimate");
    assert!(c.stats.items[&shadesplit].expected > 0.0);

    let n = run(&mut t, &mut store, ev(6.0, Event::GearDropped { loot_id: 1, gear: shadesplit }));
    assert!(n.iter().any(|x| matches!(x, Notice::Drop { wanted_by, .. } if wanted_by == &vec!["Holy Smash".to_string()])));
    run(&mut t, &mut store, ev(7.0, Event::GearReceived { gear: shadesplit }));
    let c = &store.characters["Haze"];
    assert_eq!(c.stats.items[&shadesplit].dropped, 1, "pickup of a seen drop is not a second drop");
    assert!(c.owned.contains(&shadesplit));

    let n = run(&mut t, &mut store, ev(8.0, Event::LevelCompleted { rank: 3 }));
    assert!(n.iter().any(|x| matches!(x, Notice::Cleared { clears: 1, .. })));

    // The store survives a save/load round trip.
    let path = std::env::temp_dir().join(format!("dbt-store-{}.json", std::process::id()));
    store.save(&path).unwrap();
    let back = Store::load(&path).unwrap();
    assert_eq!(back.characters["Haze"].stats.items[&shadesplit].dropped, 1);
    std::fs::remove_file(path).ok();
}

/// A boss rush: clearing a dungeon isn't killing everything in it. Only the kills seen count,
/// for the kill tally and for the expected drops; the dungeon's monster counts only feed the
/// per-run odds shown.
#[test]
fn boss_rush_counts_only_what_died() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let map = "SRN_Mission3Hard".to_string();
    let svar = data.map_info(&map).unwrap();
    let boss_power = &data.ents["YoungDragonGreenHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    for e in [
        Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 },
        Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None },
        Event::PowerCast { ent_id: 900, power_id },
        Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 2.0, pet_xp: 0, gold: 0 },
        Event::LevelCompleted { rank: 1 },
    ] {
        t.handle(&data, &mut store, &ev(1.0, e));
    }
    let c = &store.characters["Haze"];
    let d = &c.stats.dungeons[&map];
    assert_eq!(d.clears, 1);
    assert_eq!(d.kills.values().sum::<u32>(), 1, "the boss only, not the 21 Lieutenants the level has");
    // Every piece's expected drops come from that one kill: no Lieutenant piece was rolled for.
    for (gear, s) in &c.stats.items {
        assert_eq!(s.kills, 1, "{gear}");
    }
    let boss_pieces: f64 = c.stats.items.values().map(|s| s.expected).sum();
    assert!(boss_pieces <= 1.0 + 1e-9, "at most one drop expected from one boss kill: {boss_pieces}");
    // The list still shows how many the dungeon has, for the per-run odds.
    let view = dbt_core::tracker::build_dungeon_view(&data, &store, c, &map, &svar, Show::Wanted, false, None).unwrap();
    assert_eq!(view.monsters.iter().find(|m| m.rank == "Boss").unwrap().kills, 1);
}
/// Dread Meylour's Embers: the Rock Hulks still around after the boss cast what the boss casts
/// (RockMelee, RockRoll), but the dungeon has one boss. Once it's dead they're Rock Hulks, and
/// the boss's pieces count one kill per run, not one per Rock Hulk.
#[test]
fn boss_dies_once() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let map = "OMM_Mission11Hard".to_string();
    let power = |name: &str| *data.powers.iter().find(|(_, n)| *n == name).unwrap().0;
    let slitherstrike = data.equipment.gear.iter().find(|g| g.n.starts_with("Slitherstrike")).unwrap().gear_ref();
    let mut events = vec![
        Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 },
        Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 49, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None },
        // the boss: its spit gives it away
        Event::PowerCast { ent_id: 900, power_id: power("RockMelee") },
        Event::PowerCast { ent_id: 900, power_id: power("RockSpit") },
        Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: false, gear_mult: 2.0, pet_xp: 0, gold: 0 },
    ];
    for id in 901..904 {
        events.push(Event::PowerCast { ent_id: id, power_id: power("RockMelee") });
        events.push(Event::PowerCast { ent_id: id, power_id: power("RockRoll") });
        events.push(Event::MonsterKilled { player_id: 1, monster_id: id, gear_roll: false, gear_mult: 2.0, pet_xp: 0, gold: 0 });
    }
    events.push(Event::LevelCompleted { rank: 3 });
    for e in events {
        t.handle(&data, &mut store, &ev(1.0, e));
    }
    let c = &store.characters["Haze"];
    let d = &c.stats.dungeons[&map];
    assert_eq!(d.kills.get("Rock Hulk King"), Some(&1), "{:?}", d.kills);
    assert_eq!(d.kills.values().sum::<u32>(), 4);
    assert!(d.kills.keys().all(|k| k == "Rock Hulk King" || !k.contains("King")), "{:?}", d.kills);
    let s = &c.stats.items[&slitherstrike];
    assert_eq!(s.kills, 1, "one boss kill");
    let one = s.expected;

    // Next run, the same again: still one kill a run.
    t.handle(&data, &mut store, &ev(2.0, Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 }));
    t.handle(&data, &mut store, &ev(2.0, Event::PowerCast { ent_id: 900, power_id: power("RockSpit") }));
    t.handle(&data, &mut store, &ev(2.0, Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: false, gear_mult: 2.0, pet_xp: 0, gold: 0 }));
    let s = &store.characters["Haze"].stats.items[&slitherstrike];
    assert_eq!(s.kills, 2);
    assert!((s.expected - 2.0 * one).abs() < 1e-12);
}

/// Collection mode wants every missing Legendary of the class, on top of the builds, while it's on.
#[test]
fn collection_mode() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let have = data.equipment.gear.iter().find(|g| g.c == "Paladin" && g.r == "L").unwrap().gear_ref();
    t.handle(&data, &mut store, &ev(1.0, Event::CharacterLoaded {
        ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 49, worn: vec![None; 6], inventory: Some(vec![have]), charmed: vec![], pets: None,
    }));
    let missing = data.equipment.gear.iter().find(|g| g.c == "Paladin" && g.r == "L" && !store.characters["Haze"].has(g.gear_ref())).unwrap().gear_ref();
    let rare = data.equipment.gear.iter().find(|g| g.c == "Paladin" && g.r == "R").unwrap().gear_ref();
    let c = store.characters["Haze"].clone();
    assert!(store.wanted_by(&data, &c, missing).is_empty());
    assert!(store.wanted_pieces(&data, &c).is_empty());

    store.settings.collection_mode = true;
    assert_eq!(store.wanted_by(&data, &c, missing), vec![dbt_core::store::COLLECTION.to_string()]);
    assert!(store.wanted_by(&data, &c, have).is_empty(), "owned already");
    assert!(store.wanted_by(&data, &c, rare).is_empty(), "Legendaries only");
    let wanted = store.wanted_pieces(&data, &c);
    let all_missing = data.equipment.gear.iter().filter(|g| g.c == "Paladin" && g.r == "L" && !c.has(g.gear_ref())).count();
    assert_eq!(wanted.len(), all_missing);
    assert!(!wanted.contains(&have));

    store.settings.collection_mode = false;
    assert!(store.wanted_pieces(&data, &c).is_empty(), "back to the builds only");
}

/// Gear events: the weekly hours (wrapping past Sunday too), and kills during one kept apart
/// from the normal stats, with the Boss drop tallied against each way to count an event.
#[test]
fn gear_event() {
    use dbt_core::store::{EventMode, Settings, WeekTime};
    let mut s = Settings::default();
    let at = |day: u32, h: u32| day * 1440 + h * 60;
    // Game time (Turkey): Saturday 00:00 to Monday 00:00.
    assert!(!s.gear_event_at(at(4, 23)), "Friday 23:00");
    assert!(s.gear_event_at(at(5, 0)) && s.gear_event_at(at(5, 12)) && s.gear_event_at(at(6, 23)));
    assert!(!s.gear_event_at(at(0, 0)), "ends Monday 00:00");
    s.gear_event_start = WeekTime { day: 6, minute: 22 * 60 };
    s.gear_event_end = WeekTime { day: 0, minute: 2 * 60 };
    assert!(s.gear_event_at(at(6, 23)) && s.gear_event_at(at(0, 1)) && !s.gear_event_at(at(0, 3)), "Sunday night into Monday");

    let data = load();
    let mut store = Store::default();
    store.settings.gear_event = EventMode::On;
    let mut t = Tracker::new();
    let map = "SRN_Mission3Hard".to_string();
    let boss_power = &data.ents["YoungDragonGreenHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    let drop = data.droppers(data.map_info(&map).unwrap().dungeon, true).iter().find(|d| d.rank == "Boss").unwrap().gear[0];
    let drop = data.equipment.gear[drop].gear_ref();
    for e in [
        Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 },
        Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None },
        Event::PowerCast { ent_id: 900, power_id },
        Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 4.5, pet_xp: 0, gold: 0 },
        Event::GearDropped { loot_id: 5, gear: drop },
    ] {
        t.handle(&data, &mut store, &ev(1.0, e));
    }
    let c = &store.characters["Haze"];
    assert!(c.stats.items.is_empty(), "nothing in the normal stats");
    assert!(c.stats.event_items.values().any(|s| s.expected > 0.0));
    // more Gear Find: better Rare and Legendary odds from a Boss (Magic ones go down)
    for s in c.stats.event_items.iter().filter(|(g, _)| g.tier > 0).map(|(_, s)| s) {
        assert!(s.expected <= s.expected_double_gear_find + 1e-12 && s.expected_double_gear_find <= s.expected_double_chance + 1e-12);
    }
    // The luck figures take event kills in, as the settings say an event counts.
    use dbt_core::store::EventAssumption;
    let gf = c.item_stats(drop, EventAssumption::GearFind);
    let ch = c.item_stats(drop, EventAssumption::Chance);
    assert!((ch.expected - c.stats.event_items[&drop].expected_double_chance).abs() < 1e-12);
    assert_eq!((gf.dropped, gf.kills), (1, 1));
    assert!((gf.expected - c.stats.event_items[&drop].expected_double_gear_find).abs() < 1e-12);
    assert_eq!(c.stats.event_items[&drop].dropped, 1);
    assert!(c.stats.drops[0].event);
    let b = &c.stats.boss_event;
    assert_eq!((b.kills, b.got.iter().sum::<u32>(), c.stats.boss_normal.kills), (1, 1, 0));
    assert_eq!(b.got[drop.tier as usize], 1);
    // Rare or better: normal < Gear Find doubled < drop odds doubled
    let better = |p: &[f64; 3]| p[1] + p[2];
    assert!(better(&b.normal) < better(&b.double_gear_find) && better(&b.double_gear_find) < better(&b.double_chance));
    println!("Dread boss at +350%: normal {:?} gf x2 {:?} chance x2 {:?}", b.normal, b.double_gear_find, b.double_chance);
}

/// A Dungeon Rift raises the chances of its own run only: shown and counted, Boss kills in a tally
/// of their own.
#[test]
fn rift() {
    use dbt_core::protocol::Rift;
    use dbt_core::store::{EventAssumption, EventMode};
    let data = load();
    let map = "SRN_Mission3Hard".to_string();
    let info = data.map_info(&map).unwrap();
    let boss_power = &data.ents["YoungDragonGreenHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    let enter = |map: &str| Event::MapEntered { ent_id: 1, map: map.into(), host: String::new(), port: 0 };
    let banner = |map: &str| Event::RiftSent {
        map: map.into(),
        rift: Some(Rift { affixes: vec!["Starved".into(), "Bountiful".into()], rewards: Some(0.3) }),
    };
    let setup = |banner: Option<Event>, mode: EventMode| {
        let (mut store, mut t) = (Store::default(), Tracker::new());
        store.settings.gear_event = mode;
        let loaded = Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None };
        for e in [enter(&map), loaded].into_iter().chain(banner) {
            t.handle(&data, &mut store, &ev(1.0, e));
        }
        (store, t)
    };
    // the best chance of a Legendary (all from the Boss here)
    let best = |t: &Tracker, store: &Store| {
        let v = t.dungeon_view(&data, store, &map, &info, Show::All, false).unwrap();
        v.monsters.iter().flat_map(|m| &m.pieces).filter(|p| p.rarity == 'L').map(|p| p.chance).fold(0.0, f64::max)
    };
    let kill = |t: &mut Tracker, store: &mut Store| {
        for e in [Event::PowerCast { ent_id: 900, power_id }, Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 2.0, pet_xp: 0, gold: 0 }] {
            t.handle(&data, store, &ev(2.0, e));
        }
    };
    let expected = |s: &Store| {
        let c = &s.characters["Haze"];
        c.item_refs().into_iter().filter(|g| g.tier == 2).map(|g| c.item_stats(g, EventAssumption::Chance).expected).sum::<f64>()
    };

    let (mut plain_store, mut plain) = setup(None, EventMode::Off);
    let (mut store, mut t) = setup(Some(banner(&map)), EventMode::Off);
    // Kills report +100% Gear Find; the Rift counts as +50% (30% + 25%, capped).
    let factor = 2.5 / 2.0;
    let at_100 = |s: &mut Store| s.characters.get_mut("Haze").unwrap().gear_find_observed = Some(1.0);
    at_100(&mut plain_store);
    at_100(&mut store);
    let (a, b) = (best(&plain, &plain_store), best(&t, &store));
    assert!(a > 0.0 && (b - a * factor).abs() < 1e-9, "{a} -> {b}");
    kill(&mut plain, &mut plain_store);
    kill(&mut t, &mut store);
    assert!((expected(&store) - expected(&plain_store) * factor).abs() < 1e-9);
    let s = &store.characters["Haze"].stats;
    assert_eq!((s.boss_rift.kills, s.boss_normal.kills), (1, 0), "kept out of the normal tally");
    assert!(s.items.is_empty() && s.event_items.is_empty(), "kept out of the normal figures");

    // Saved with its Rift, so another formula (here: a Rift without rewards) can be put in later.
    let mut saved: Store = serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
    let past = &mut saved.characters.get_mut("Haze").unwrap().stats;
    past.recount_rifts();
    assert_eq!(past.rift_items.len(), s.rift_items.len());
    assert!((expected(&saved) - expected(&store)).abs() < 1e-9, "the same after a restart");
    let past = &mut saved.characters.get_mut("Haze").unwrap().stats;
    past.rift_kills[0].rift = Rift { affixes: vec![], rewards: None };
    past.recount_rifts();
    assert!((expected(&saved) - expected(&plain_store)).abs() < 1e-9);

    // A kill with the same chances raises the count; a drop is saved with its Rift.
    let mut again = store.characters["Haze"].stats.clone();
    again.add_rift_kill(dbt_core::store::RiftKill { ts: 9.0, ..again.rift_kills[0].clone() });
    assert_eq!((again.rift_kills.len(), again.rift_kills[0].count), (1, 2));
    let summed = again.rift_items.clone();
    again.recount_rifts();
    assert!(summed.iter().all(|(g, i)| (i.expected - again.rift_items[g].expected).abs() < 1e-9 && i.kills == again.rift_items[g].kills));
    assert!((s.boss_rift.rift_added[2] - s.boss_rift.normal[2] * factor).abs() < 1e-9);
    assert!((s.boss_rift.rift_multiplied[2] - s.boss_rift.normal[2] * 1.3 * 1.25).abs() < 1e-9);
    assert!((store.gear_find(&store.characters["Haze"]) - 1.0).abs() < 1e-6, "the Gear Find shown isn't touched");

    // With a gear event on too, the kill is in neither Boss tally.
    let (mut both_store, mut both) = setup(Some(banner(&map)), EventMode::On);
    kill(&mut both, &mut both_store);
    let s = &both_store.characters["Haze"].stats;
    assert_eq!((s.boss_rift.kills, s.boss_event.kills, s.boss_normal.kills), (0, 0, 0));
    assert!(s.event_items.is_empty() && s.rift_kills[0].event);
    let piece = *s.rift_items.iter().find(|(_, i)| i.expected > 0.0 && i.expected < i.expected_double_chance).unwrap().0;
    let gained = Event::GearDropped { loot_id: 7, gear: piece };
    both.handle(&data, &mut both_store, &ev(2.5, gained));
    let s = &mut both_store.characters.get_mut("Haze").unwrap().stats;
    assert!(s.drops[0].rift.is_some() && s.drops[0].event && s.event_items.is_empty());
    s.recount_rifts();
    assert_eq!(s.rift_items[&piece].dropped, 1);

    // Gone on the next map, and a banner for another map isn't ours.
    t.handle(&data, &mut store, &ev(3.0, enter(&map)));
    t.handle(&data, &mut store, &ev(3.1, banner("SRN_Mission5Hard")));
    assert!(t.dungeon_view(&data, &store, &map, &info, Show::All, false).unwrap().rift.is_none());
}

/// The server can send a drop just before the kill report: it counts the same as after it.
#[test]
fn a_drop_just_before_its_kill_counts_the_same() {
    use dbt_core::store::EventMode;
    let data = load();
    let map = "SRN_Mission3Hard".to_string();
    let boss_power = &data.ents["YoungDragonGreenHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    let piece = {
        let info = data.map_info(&map).unwrap();
        let of = |gi: &usize| (data.equipment.gear[*gi].c == "Paladin").then(|| data.equipment.gear[*gi].gear_ref()).filter(|g| g.tier == 2);
        data.droppers(info.dungeon, info.dread).iter().filter(|d| d.rank == "Boss").flat_map(|d| &d.gear).find_map(of).unwrap()
    };
    // `gap`: from the kill to the drop
    let play = |gap: f64| {
        let (mut store, mut t) = (Store::default(), Tracker::new());
        store.settings.gear_event = EventMode::Off;
        let killed = Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 2.0, pet_xp: 0, gold: 0 };
        let mut events = vec![
            ev(1.0, Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 }),
            ev(1.0, Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None }),
            ev(2.0, Event::PowerCast { ent_id: 900, power_id }),
            ev(10.0, killed),
            ev(10.0 + gap, Event::GearDropped { loot_id: 1, gear: piece }),
        ];
        events.sort_by(|a, b| a.ts.total_cmp(&b.ts));
        for e in &events {
            t.handle(&data, &mut store, e);
        }
        store.characters.remove("Haze").unwrap()
    };
    let (after, before) = (play(0.05), play(-0.05));
    let expected = |c: &dbt_core::store::Character| c.stats.items[&piece].expected;
    assert!(expected(&after) > 0.0 && (expected(&after) - expected(&before)).abs() < 1e-12);
    for c in [&after, &before] {
        assert_eq!((c.stats.boss_normal.kills, c.stats.boss_normal.got, c.stats.items[&piece].dropped), (1, [0, 0, 1], 1));
        assert!(c.owned.contains(&piece));
    }
    // long before the kill it's something else
    assert_eq!(play(-3.0).stats.boss_normal.got, [0; 3]);
}

/// Once a run has given its 2 drops, the Lieutenants after them are no bad luck; a Boss still counts.
#[test]
fn a_used_up_run_expects_nothing_more_before_the_boss() {
    let data = load();
    let map = "CH_Mission1Hard".to_string();
    let info = data.map_info(&map).unwrap();
    let power = |ent: &str| *data.powers.iter().find(|(_, n)| **n == data.ents[ent].p[0]).unwrap().0;
    let lt = data.ents.iter().find(|(k, e)| k.ends_with("Hard") && e.n == "Dog Rogue" && !e.p.is_empty()).unwrap().0.clone();
    let gear = &data.droppers(info.dungeon, true).iter().find(|d| d.monster == "Dog Rogue").unwrap().gear;
    let mine: Vec<GearRef> = gear.iter().map(|&i| &data.equipment.gear[i]).filter(|g| g.c == "Paladin").map(|g| g.gear_ref()).collect();
    let expected = |drops: usize| {
        let mut store = Store::default();
        store.settings.gear_event = dbt_core::store::EventMode::Off;
        let mut t = Tracker::new();
        let mut events = vec![
            Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 },
            Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None },
        ];
        events.extend((0..drops).map(|i| Event::GearDropped { loot_id: i as u32, gear: mine[i] }));
        events.push(Event::PowerCast { ent_id: 900, power_id: power(&lt) });
        events.push(Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 4.5, pet_xp: 110, gold: 0 });
        // a second apart: the drops are older kills', not this one's
        for (i, e) in events.into_iter().enumerate() {
            t.handle(&data, &mut store, &ev(i as f64, e));
        }
        store.characters["Haze"].stats.items.values().map(|s| s.expected).sum::<f64>()
    };
    assert!(expected(1) > 0.0);
    assert_eq!(expected(2), 0.0);
}

/// 18 Gleaming Shards (+8% Gear and Gold Find each) and pets: Gear and Gold Find are known
/// from the login packet, before any kill.
#[test]
fn pets_and_charms_give_finds() {
    use dbt_core::protocol::{OwnedPet, Pet, PetKey, WelcomePets};
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let shards = |id| Some(WornGear { gear: GearRef { id, tier: 2 }, charms: [93, 93, 93] });
    let worn = vec![shards(1180), shards(1181), shards(1182), shards(1179), shards(625), shards(91)];
    let owned = vec![
        OwnedPet { kind: 65, level: 20, copy: 1 }, // Darkheart Apparition: Gold Find, + Gear Find when active
        OwnedPet { kind: 66, level: 20, copy: 1 }, // Dreamscale Dragonette: Gear Find, + Gold Find when active
        OwnedPet { kind: 1, level: 15, copy: 1 },  // Great Horned Owl: Gear Find
        OwnedPet { kind: 15, level: 20, copy: 1 }, // Burrowing Owl: Gold Find
    ];
    let key = |kind| Some(PetKey { kind, copy: 1 });
    let pets = WelcomePets { owned: Some(owned), resting: Some([key(66), key(1), key(15)]), active: key(65), potion: 0 };
    t.handle(&data, &mut store, &ev(1.0, Event::CharacterLoaded {
        ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 49, worn: worn.clone(), inventory: Some(vec![]),
        // the login inventory has every piece's charms: a piece put back on takes them
        charmed: worn.iter().flatten().copied().collect(), pets: Some(pets),
    }));
    let c = &store.characters["Haze"];
    let runes_gear = data.gear_find_from_worn(&worn) - 18.0 * 0.08;
    let runes_gold = data.gold_find_from_worn(&worn) - 18.0 * 0.08;
    // pets: Dreamscale 30% + Owl 24% + Darkheart active 30% Gear; Burrowing 30% + Darkheart 30% Gold
    assert!((c.gear_find_auto - (1.44 + runes_gear + 0.84)).abs() < 1e-9, "{}", c.gear_find_auto);
    assert!((c.gold_find_auto - (1.44 + runes_gold + 0.60)).abs() < 1e-9, "{}", c.gold_find_auto);

    // a map load names only the active pet: swap Darkheart for nothing
    t.handle(&data, &mut store, &ev(2.0, Event::CharacterLoaded {
        ent_id: 2, name: "Haze".into(), class: Some("Paladin".into()), level: 49, worn: worn.clone(), inventory: None,
        charmed: vec![], pets: Some(WelcomePets { owned: None, resting: None, active: None, potion: 13 }),
    }));
    let c = &store.characters["Haze"];
    // + Potion of Gear Find (50%)
    assert!((c.gear_find_auto - (1.44 + runes_gear + 0.54 + 0.50)).abs() < 1e-9, "{}", c.gear_find_auto);
    assert!((c.gold_find_auto - (1.44 + runes_gold + 0.30)).abs() < 1e-9, "{}", c.gold_find_auto);

    // the real shield is put on (the game shows the Vanity look): its runes count instead
    let before = store.characters["Haze"].gear_find_auto;
    // a gear change shows at once (the views refresh), not at the next map load
    let n = t.handle(&data, &mut store, &ev(2.5, Event::GearEquipped { ent_id: 2, slots: [None, None, None, None, None, Some(0)] }));
    assert_eq!(n.iter().filter(|n| matches!(n, Notice::Changed)).count(), 1);
    let c = &store.characters["Haze"];
    let shield_gear = data.gear_find_from_worn(&worn[5..]) - 0.24;
    assert!((c.gear_find_auto - (before - 0.24 - shield_gear)).abs() < 1e-9, "{} vs {}", c.gear_find_auto, before);
    t.handle(&data, &mut store, &ev(2.6, Event::GearEquipped { ent_id: 2, slots: [None, None, None, None, None, Some(91)] }));
    assert!((store.characters["Haze"].gear_find_auto - before).abs() < 1e-9);

    // the server names the gear really worn, with its charms: a piece the character doesn't own
    // means the packet wasn't read right, so it's ignored; the pieces it owns are taken
    let sent = |shield: u16, shield_charms: [u16; 3]| {
        let empty = WornGear { gear: GearRef { id: 0, tier: 0 }, charms: [0; 3] };
        let mut slots = [empty; 6];
        for (s, w) in slots.iter_mut().zip(&worn) {
            // the 2-bit field the packet has there isn't the rarity: the rarity owned counts
            *s = w.map_or(empty, |w| WornGear { gear: GearRef { id: w.gear.id, tier: 0 }, charms: w.charms });
        }
        slots[5] = WornGear { gear: GearRef { id: shield, tier: 0 }, charms: shield_charms };
        Event::WornGearSent { slots }
    };
    t.handle(&data, &mut store, &ev(2.7, sent(2000, [93; 3])));
    assert_eq!(store.characters["Haze"].equipped[5], Some(91));
    t.handle(&data, &mut store, &ev(2.8, sent(0, [0; 3])));
    let c = &store.characters["Haze"];
    assert_eq!(c.equipped[5], Some(0));
    assert!((c.gear_find_auto - (before - 0.24 - shield_gear)).abs() < 1e-9);
    t.handle(&data, &mut store, &ev(2.9, sent(worn[5].unwrap().gear.id, [93; 3])));
    assert!((store.characters["Haze"].gear_find_auto - before).abs() < 1e-9);
    // the server's charms count, not the look's: Gleaming Shard, nothing, and "Infinite Diamond
    // of Wealth" (0x8637: +10% Gear Find, +10% Gold Find from its Legendary Undead secondary)
    let gold_before = store.characters["Haze"].gold_find_auto;
    t.handle(&data, &mut store, &ev(2.95, sent(worn[5].unwrap().gear.id, [93, 0, 0x8637])));
    let c = &store.characters["Haze"];
    assert!((c.gear_find_auto - (before - 0.16 + 0.10)).abs() < 1e-9, "{}", c.gear_find_auto);
    assert!((c.gold_find_auto - (gold_before - 0.16 + 0.10)).abs() < 1e-9, "{}", c.gold_find_auto);
    t.handle(&data, &mut store, &ev(2.97, sent(worn[5].unwrap().gear.id, [93; 3])));
    assert!((store.characters["Haze"].gear_find_auto - before).abs() < 1e-9);

    // the game says the pets changed: Dreamscale active (Gear + Gold), nothing resting
    let n = t.handle(&data, &mut store, &ev(3.0, Event::PetsChanged { ent_id: 2, active: Some(Pet { kind: 66, level: 20 }), resting: [None; 3] }));
    assert!(n.iter().any(|n| matches!(n, Notice::Changed)));
    let c = &store.characters["Haze"];
    assert!((c.gear_find_auto - (1.44 + runes_gear + 0.30 + 0.50)).abs() < 1e-9, "{}", c.gear_find_auto);
    assert!((c.gold_find_auto - (1.44 + runes_gold + 0.30)).abs() < 1e-9, "{}", c.gold_find_auto);
}

/// A piece replaced by a better version (its Rare or Legendary owned) can't drop any more, so
/// kills stop adding expected drops for it.
#[test]
fn outgrown_pieces_get_no_expected_drops() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let map = "SRN_Mission3Hard".to_string();
    let boss_power = &data.ents["YoungDragonGreenHard"].p[0];
    let power_id = *data.powers.iter().find(|(_, n)| *n == boss_power).unwrap().0;
    let boss_gear: Vec<GearRef> = data.droppers(data.map_info(&map).unwrap().dungeon, true).iter().find(|d| d.rank == "Boss").unwrap().gear.iter().map(|&g| data.equipment.gear[g].gear_ref()).collect();
    // A Magic piece the boss drops whose Rare exists; own that Rare.
    let magic = *boss_gear.iter().find(|g| g.tier == 0 && data.gear(GearRef { id: g.id, tier: 1 }).is_some()).expect("a Magic piece with a Rare");
    let rare = GearRef { id: magic.id, tier: 1 };
    for e in [
        Event::MapEntered { ent_id: 1, map: map.clone(), host: String::new(), port: 0 },
        Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 37, worn: vec![None; 6], inventory: Some(vec![rare]), charmed: vec![], pets: None },
        Event::PowerCast { ent_id: 900, power_id },
        Event::MonsterKilled { player_id: 1, monster_id: 900, gear_roll: true, gear_mult: 4.5, pet_xp: 0, gold: 0 },
    ] {
        t.handle(&data, &mut store, &ev(1.0, e));
    }
    let c = &store.characters["Haze"];
    assert!(c.outgrown(magic) && !c.outgrown(rare));
    assert!(!c.stats.items.contains_key(&magic), "no expected drops for the outgrown Magic");
    assert!(c.stats.items.values().any(|s| s.expected > 0.0), "the rest still counts");
}

/// The pet XP of a kill gives its rank away (a Boss four times a Lieutenant's, a Mini Boss
/// twice): the Imperial Champion casts just what the Imperial Guards cast, and the Defector
/// Mage casts nothing the game files give it.
#[test]
fn pet_xp_tells_bosses_from_lieutenants() {
    let data = load();
    let mut store = Store::default();
    let mut t = Tracker::new();
    let power = |n: &str| *data.powers.iter().find(|(_, p)| p.as_str() == n).unwrap().0;
    let kill = |t: &mut Tracker, store: &mut Store, id: u32, powers: &[&str], pet_xp: u32| {
        for p in powers {
            t.handle(&data, store, &ev(1.0, Event::PowerCast { ent_id: id, power_id: power(p) }));
        }
        t.handle(&data, store, &ev(1.0, Event::MonsterKilled { player_id: 1, monster_id: id, gear_roll: true, gear_mult: 4.5, pet_xp, gold: 0 }))
    };
    let enter = |t: &mut Tracker, store: &mut Store, map: &str| {
        for e in [
            Event::MapEntered { ent_id: 1, map: map.into(), host: String::new(), port: 0 },
            Event::CharacterLoaded { ent_id: 1, name: "Haze".into(), class: Some("Paladin".into()), level: 50, worn: vec![None; 6], inventory: Some(vec![]), charmed: vec![], pets: None },
        ] {
            t.handle(&data, store, &ev(1.0, e));
        }
    };
    enter(&mut t, &mut store, "JC_Mission1Hard");
    kill(&mut t, &mut store, 900, &["ShieldBash", "ShieldMelee1"], 110);
    kill(&mut t, &mut store, 901, &["ShieldBash", "ShieldMelee1"], 440);
    enter(&mut t, &mut store, "JC_Mission3Hard");
    kill(&mut t, &mut store, 902, &["DefectorNova", "DefectorMeleeBarrier"], 440);
    let d = &store.characters["Haze"].stats.dungeons;
    let kills = |m: &str| d[m].kills.iter().map(|(k, v)| (k.clone(), *v)).collect::<Vec<_>>();
    assert_eq!(kills("JC_Mission1Hard"), [("Imperial Champion".to_string(), 1), ("Imperial Guard".to_string(), 1)]);
    // not "or Marker": the marker that shows where he teleports to never dies
    assert_eq!(kills("JC_Mission3Hard"), [("Defector Mage".to_string(), 1)]);
}
