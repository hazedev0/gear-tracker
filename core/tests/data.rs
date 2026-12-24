//! Checks the bundled data (gear-tracker/data, built by tools/build_data.py) end to end.

use std::path::Path;

use dbt_core::data::GameData;
use dbt_core::odds::{piece_chance, rank_odds};
use dbt_core::store::Show;
use dbt_core::GearRef;

fn load() -> GameData {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("data");
    GameData::load(&dir.join("wiki"), &dir).expect("bundled data (run tools/build_data.py)")
}

#[test]
fn maps_resolve_to_dungeons() {
    let data = load();
    let m = data.map_info("SRN_Mission5Hard").unwrap();
    assert_eq!(data.dungeon(m.dungeon).n, "Citadel of the Vizier");
    assert!(m.dread);
    assert!(!data.map_info("SRN_Mission5").unwrap().dread);
    assert!(data.map_info("CraftTown").is_none());
    assert_eq!(data.ent("GoblinBoss2Hard").unwrap().n, "Tak-Ogg");
}

#[test]
fn legendary_from_gray_ghost_lord() {
    let data = load();
    let shadesplit = data.gear_index(GearRef { id: 4, tier: 2 }).unwrap();
    assert_eq!(data.equipment.gear[shadesplit].n, "Shadesplit, Hoard of Shadows");
    let sources = data.sources(shadesplit);
    assert!(!sources.is_empty());
    let (dungeon, dread, monsters) = &sources[0];
    assert!(*dread, "Legendary gear only drops in Dread");
    assert!(monsters.iter().any(|m| m == "Gray Ghost Lord"));

    let p0 = piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Paladin", shadesplit, 0.0, None);
    let p1 = piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Paladin", shadesplit, 1.0, None);
    let legendary = rank_odds(&data, "Boss", true, 0.0)[2];
    assert!(p0 > 0.0 && p0 <= legendary);
    assert!((p1 / p0 - 2.0).abs() < 1e-9, "+100% Gear Find doubles a Boss's Legendary odds");
    // nothing for another class, nothing in normal mode
    assert_eq!(piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Mage", shadesplit, 0.0, None), 0.0);
    assert_eq!(piece_chance(&data, *dungeon, false, "Gray Ghost Lord", "Paladin", shadesplit, 0.0, None), 0.0);
    println!("Shadesplit per Gray Ghost Lord kill: {:.3}% (+0% GF), {:.3}% (+100% GF)", p0 * 100.0, p1 * 100.0);
}

/// A dungeon only lists what drops there: a monster's gear from another dungeon (Lizard Heavy's
/// from Tower of the Tuatara, say) never shows up in one where it also appears (Svar's Spite).
#[test]
fn dungeons_only_list_their_own_drops() {
    let data = load();
    for (di, d) in data.world.dungeons.iter().enumerate() {
        for dread in [false, true] {
            for dropper in data.droppers(di, dread) {
                for &gi in &dropper.gear {
                    let g = &data.equipment.gear[gi];
                    let here = g.dr.iter().filter_map(|&i| data.equipment.drops.get(i)).any(|x| {
                        x.d == d.n && (x.h == 1) == dread && x.b.iter().chain(&x.e).any(|m| *m == dropper.monster)
                    });
                    assert!(here, "{} ({}) listed for {} in {}{}", g.n, g.id, dropper.monster, d.n, if dread { " Dread" } else { "" });
                }
            }
        }
    }
    let svar = data.map_info("SRN_Mission3Hard").unwrap();
    assert!(!data.droppers(svar.dungeon, true).iter().any(|x| x.monster == "Lizard Heavy"));
    assert!(data.ranked_monsters(svar.dungeon).iter().any(|(m, _)| *m == "Lizard Heavy"), "it's there, just drops nothing");
    let tower = (0..data.world.dungeons.len()).find(|&i| data.droppers(i, true).iter().any(|x| x.monster == "Lizard Heavy"));
    assert!(tower.is_some(), "Lizard Heavy drops gear somewhere");

    // The in-dungeon list for a character with nothing: only Svar's Spite's own droppers.
    let store = dbt_core::store::Store::default();
    let c = dbt_core::store::Character { name: "T".into(), class: "Paladin".into(), ..Default::default() };
    let view = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Missing, false, None).unwrap();
    let with_pieces: Vec<&str> = view.monsters.iter().filter(|m| !m.pieces.is_empty()).map(|m| m.name.as_str()).collect();
    assert_eq!(with_pieces, ["General Svar"]);
    // "Wishlisted" with no builds and no Collection lists nothing, not everything missing
    let wanted = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Wanted, false, None).unwrap();
    assert!(wanted.monsters.iter().all(|m| m.pieces.is_empty()));

    // Owning a piece hides it from "wishlisted" and "missing", but "all" still lists it.
    let all = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::All, false, None).unwrap();
    let first = all.monsters.iter().flat_map(|m| &m.pieces).map(|p| p.gear).find(|g| g.tier == 0).unwrap();
    let mut c = c;
    c.owned.insert(first);
    let listed = |show: Show| {
        let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, show, false, None).unwrap();
        v.monsters.iter().flat_map(|m| &m.pieces).map(|p| (p.gear, p.owned)).collect::<Vec<_>>()
    };
    let total = all.monsters.iter().map(|m| m.pieces.len()).sum::<usize>();
    assert_eq!(listed(Show::All).len(), total);
    assert!(listed(Show::All).contains(&(first, true)));
    assert_eq!(listed(Show::Missing).len(), total - 1);
    assert!(listed(Show::Wanted).is_empty(), "no builds: nothing wishlisted");
    // With a build wanting one other piece, "wishlisted" lists only that one.
    let other = listed(Show::Missing)[0].0;
    let mut store = store;
    store.builds.push(dbt_core::store::Build { name: "b".into(), class: "Paladin".into(), items: vec![other], id: 1, character: None, wishes: vec![], discipline: None });
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Wanted, false, None).unwrap();
    assert_eq!(v.monsters.iter().flat_map(|m| &m.pieces).map(|p| p.gear).collect::<Vec<_>>(), [other]);
}

#[test]
fn bosses_have_a_tell() {
    let data = load();
    let svar = data.map_info("SRN_Mission3Hard").unwrap();
    assert!(data.is_boss_power(svar.dungeon, true, "DragonPounce"));
    assert!(!data.is_boss_power(svar.dungeon, true, "LizardStaggerStrike"));
}

#[test]
fn charms_give_gear_find() {
    use dbt_core::protocol::WornGear;
    let data = load();
    let worn = vec![
        Some(WornGear { gear: GearRef { id: 23, tier: 0 }, charms: [7, 7, 7] }),
        None,
        Some(WornGear { gear: GearRef { id: 94, tier: 1 }, charms: [25, 25, 25] }),
    ];
    let gf = data.gear_find_from_worn(&worn);
    assert!(gf >= 0.21 - 1e-9, "3x Dim Diamond + 3x Superb Diamond = +21% at least, got {gf}");
}

/// "Any Legendary weapon with Expertise and Gear Find": every matching piece is wanted until
/// one is owned, and only those pieces.
#[test]
fn wishes_want_any_matching_piece() {
    use dbt_core::store::{Character, Store, Wish};
    let data = load();
    let wish = Wish { slot: "Weapon".into(), rarity: "L".into(), stat: "Expertise".into(), bonus: "Gear Find".into(), ..Default::default() };
    let hits: Vec<GearRef> = data
        .equipment
        .gear
        .iter()
        .filter(|g| g.c == "Paladin" && wish.matches(&data, g))
        .map(|g| g.gear_ref())
        .collect();
    println!("{} pieces match: {:?}", hits.len(), hits.iter().map(|r| &data.gear(*r).unwrap().n).collect::<Vec<_>>());
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|r| r.tier == 2));

    let mut store = Store::default();
    let id = store.add_build("Farm".into(), "Paladin".into(), None);
    store.builds.iter_mut().find(|b| b.id == id).unwrap().wishes.push(wish);
    let mut c = Character { name: "T".into(), class: "Paladin".into(), ..Default::default() };
    assert_eq!(store.wanted_by(&data, &c, hits[0]), ["Farm"]);
    assert_eq!(store.wanted_pieces(&data, &c), {
        let mut h = hits.clone();
        h.sort();
        h
    });
    let other = data.equipment.gear.iter().find(|g| g.c == "Paladin" && g.r == "L" && g.s != "Weapon").unwrap();
    assert!(store.wanted_by(&data, &c, other.gear_ref()).is_empty());

    // owning one fulfils it
    c.owned.insert(*hits.last().unwrap());
    assert!(store.wanted_by(&data, &c, hits[0]).is_empty());
    assert!(store.wanted_pieces(&data, &c).is_empty());
}

/// Owning the Rare or Legendary of a piece means the versions below it no longer drop
/// (2026-11-07: Haze has 94R and 97R; Svar's Hoard Shield 94M and Illyric Vambraces 97M were
/// listed as missing).
#[test]
fn a_higher_version_counts_as_owning_the_lower_ones() {
    let data = load();
    let svar = data.map_info("SRN_Mission3Hard").unwrap();
    let store = dbt_core::store::Store::default();
    let mut c = dbt_core::store::Character { name: "T".into(), class: "Paladin".into(), ..Default::default() };
    let r = |s: &str| GearRef::parse(s).unwrap();
    c.owned.extend([r("94R"), r("97R")]);
    assert!(c.has(r("94M")) && c.has(r("94R")) && !c.has(r("94L")) && !c.has(r("95M")));
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Missing, false, None).unwrap();
    let missing: Vec<String> = v.monsters.iter().flat_map(|m| &m.pieces).map(|p| p.gear.to_string()).collect();
    for gone in ["94M", "94R", "97M", "97R"] {
        assert!(!missing.contains(&gone.to_string()), "{gone} in {missing:?}");
    }
    assert!(missing.contains(&"94L".to_string()) && missing.contains(&"97L".to_string()), "{missing:?}");

    // A build naming the Magic one doesn't want it any more.
    let mut store = store;
    store.builds.push(dbt_core::store::Build { name: "b".into(), class: "Paladin".into(), items: vec![r("94M")], id: 1, character: None, wishes: vec![], discipline: None });
    assert!(store.wanted_pieces(&data, &c).is_empty());
}

/// The wiki calls Refuge of the Damned's boss and its Lieutenant priests both "Priest of
/// Krassnil" (2026-11-07: the boss showed x15, every priest in the level).
#[test]
fn monsters_sharing_a_name_are_told_apart_by_rank() {
    let data = load();
    let refuge = data.map_info("EG_Mission5Hard").unwrap();
    let (boss, lt) = ("Priest of Krassnil (Boss)", "Priest of Krassnil (Lieutenant)");
    assert_eq!(data.monster_count(refuge.dungeon, boss), 1);
    assert_eq!(data.monster_count(refuge.dungeon, lt), 14);
    // Its 35 attack markers share its name but never drop anything.
    assert_eq!(data.monster_count(data.map_info("JC_Mission6").unwrap().dungeon, "Nightmare Dragon"), 1);
    let droppers = data.droppers(refuge.dungeon, true);
    assert_eq!(droppers.iter().find(|d| d.monster == boss).unwrap().rank, "Boss");
    assert_eq!(droppers.iter().find(|d| d.monster == lt).unwrap().rank, "Lieutenant");
    assert_eq!(data.monster_name(refuge.dungeon, boss), "Ahjani, Priest of Meylour");

    let cast = |ent: &str| data.ents[ent].p.iter().cloned().collect::<std::collections::HashSet<_>>();
    assert_eq!(data.identify(refuge.dungeon, true, &cast("FirePriestWizardHard")).candidates, [boss]);
    assert_eq!(data.identify(refuge.dungeon, true, &cast("FirePriestHard")).candidates, [lt]);

    // the overlay: one boss, and the Lieutenants on their own
    let c = dbt_core::store::Character { name: "T".into(), class: "Paladin".into(), ..Default::default() };
    let store = dbt_core::store::Store::default();
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "EG_Mission5Hard", &refuge, Show::All, false, None).unwrap();
    let b = v.monsters.iter().find(|m| m.rank == "Boss").unwrap();
    assert_eq!((b.name.as_str(), b.count), ("Ahjani, Priest of Meylour", 1));

    // Kills saved under the old name: "either" where both are there, the one there otherwise.
    let mut store = dbt_core::store::Store::default();
    let mut c = c;
    c.stats.dungeons.entry("EG_Mission5Hard".into()).or_default().kills.insert("Priest of Krassnil".into(), 2);
    c.stats.dungeons.entry("AC_Mission4Hard".into()).or_default().kills.insert("Nephit".into(), 4);
    store.characters.insert("T".into(), c);
    store.rename_shared_monsters(&data);
    let s = &store.characters["T"].stats.dungeons;
    assert_eq!(s["EG_Mission5Hard"].kills.keys().collect::<Vec<_>>(), [&format!("{boss} or {lt}")]);
    assert_eq!(s["AC_Mission4Hard"].kills.keys().collect::<Vec<_>>(), ["Nephit (Boss)"], "the boss there");
}

/// Monster types the wiki lists but no level places keep out of names and ranks
/// (2026-12-22: an unplaced "Defector Mage" Lieutenant renamed the boss "Defector Mage (Boss)",
/// and an unplaced Mini Boss "Jackal Rogue" made the Lieutenants Mini Bosses).
#[test]
fn unplaced_monsters_change_nothing() {
    let data = load();
    let alley = data.world.dungeons.iter().position(|d| d.n == "Back Alley Deals").expect("Back Alley Deals");
    let here = data.ranked_monsters(alley);
    assert!(here.contains(&("Defector Mage", "Boss")), "{here:?}");
    let witch = data.map_info("CH_Mission1Hard").unwrap();
    let here = data.ranked_monsters(witch.dungeon);
    assert!(here.contains(&("Jackal Rogue", "Lieutenant")), "{here:?}");
    let mut seen = std::collections::HashSet::new();
    assert!(here.iter().all(|m| seen.insert(*m)), "listed twice: {here:?}");
}

/// A data update that changes a build piece is listed once, with what changed, until dismissed.
#[test]
fn changed_build_pieces_are_listed() {
    use dbt_core::changes::PieceFacts;
    let data = load();
    let shadesplit = GearRef { id: 4, tier: 2 };
    let gone = GearRef { id: 9999, tier: 0 };
    let mut store = dbt_core::store::Store::default();
    store.builds.push(dbt_core::store::Build { name: "Tank".into(), class: "Paladin".into(), items: vec![shadesplit], id: 1, character: None, wishes: vec![], discipline: None });

    // First sight: only remembered.
    assert_eq!(store.check_gear_changes(&data, 1.0), 0);
    assert!(store.gear_changes.is_empty());
    let now = store.known_gear[&shadesplit].clone();
    assert_eq!(now, PieceFacts::of(&data, shadesplit).unwrap());
    assert_eq!(store.check_gear_changes(&data, 2.0), 0, "nothing changed");

    // As if the piece had been different before this data: lower level, one extra drop place.
    let mut before = now.clone();
    before.level = now.level - 1;
    before.drops.push("Nowhere (Dread): Nobody".into());
    store.known_gear.insert(shadesplit, before);
    // And a piece the wiki no longer lists.
    store.builds[0].items.push(gone);
    store.known_gear.insert(gone, PieceFacts { name: "Old Sword".into(), ..Default::default() });

    assert_eq!(store.check_gear_changes(&data, 3.0), 2);
    let c = store.gear_changes.iter().find(|c| c.gear == Some(shadesplit)).unwrap();
    assert_eq!(c.builds, ["Tank"]);
    assert_eq!(c.changes, [format!("Level: {} → {}", now.level - 1, now.level), "No longer drops in Nowhere (Dread): Nobody".to_string()]);
    let g = store.gear_changes.iter().find(|c| c.gear == Some(gone)).unwrap();
    assert_eq!((g.name.as_str(), g.changes.len()), ("Old Sword", 1));

    // Reported once; later checks add nothing.
    assert_eq!(store.check_gear_changes(&data, 4.0), 0);
    assert_eq!(store.gear_changes.len(), 2);

    // A piece taken out of every build is no longer followed.
    store.builds[0].items.retain(|g| *g != shadesplit);
    store.check_gear_changes(&data, 5.0);
    assert!(!store.known_gear.contains_key(&shadesplit));
}

/// The Sand Leviathan (Greater Sand Worm) gets its attacks from its room's script, and shoots
/// like the Sand Worms: only its bite (SandWormMeleeL) names it.
#[test]
fn sand_leviathan_is_told_by_its_bite() {
    let data = load();
    let unrest = data.map_info("SD_Mission5Hard").unwrap();
    let set = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<std::collections::HashSet<_>>();
    assert_eq!(data.identify(unrest.dungeon, true, &set(&["SandWormMeleeL"])).candidates, ["Greater Sand Worm"]);
    assert_eq!(data.identify(unrest.dungeon, true, &set(&["SandWormShot", "SandWormMeleeL"])).candidates, ["Greater Sand Worm"]);
    assert_eq!(data.identify(unrest.dungeon, true, &set(&["SandWormShot"])).candidates, ["Sand Worm"]);
    assert_eq!(data.identify(unrest.dungeon, true, &set(&["SandWormMelee", "SandWormShot"])).candidates, ["Sand Worm"]);
}

/// Every charm decodes from a charm slot's 16 bits (9-bit CharmID, 5-bit secondary type, 2-bit
/// rarity), and every secondary type a charm can have matches a charm of each size.
#[test]
fn every_charm_and_secondary_is_known() {
    use dbt_core::data::CHARM_TYPES;
    let data = load();
    assert!(data.charms.len() >= 96);
    for (&id, c) in &data.charms {
        assert!(id < 512, "{id} doesn't fit 9 bits");
        assert!(c.size >= 1 && c.size <= 10 && !c.t.is_empty(), "{id} {c:?}");
    }
    // the realm, class and armor types (Trog ... Armor) come in every size
    for ty in &CHARM_TYPES[1..10] {
        for size in 1..=10 {
            assert!(data.charms.values().any(|c| c.t == *ty && c.size == size), "{ty} {size}");
        }
    }
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
    let bits = |id: u16, secondary: u16, rarity: u16| id | secondary << 9 | rarity << 14;
    // a plain charm: its own Gear / Gold Find
    assert!(close(data.charm_finds(93), (0.08, 0.08))); // Gleaming Shard
    assert!(close(data.charm_finds(55), (0.10, 0.0))); // Infinite Diamond
    // Infinite Diamond of Wealth (recorded 0x8637): Undead secondary at Legendary, half at Rare
    assert_eq!(bits(55, 3, 2), 0x8637);
    assert!(close(data.charm_finds(0x8637), (0.10, 0.10)));
    assert!(close(data.charm_finds(bits(55, 3, 1)), (0.10, 0.05)));
    // a Trog secondary finds gear: Dim Ruby (size 2) with Trog at Legendary
    assert!(close(data.charm_finds(bits(11, 1, 2)), (0.02, 0.0)));
    // other secondaries find nothing; unknown charms and types count as nothing
    assert!(close(data.charm_finds(bits(55, 7, 2)), (0.10, 0.0)));
    assert!(close(data.charm_finds(bits(55, 31, 2)), (0.10, 0.0)));
    assert!(close(data.charm_finds(500), (0.0, 0.0)));
    assert!(close(data.charm_finds(0), (0.0, 0.0)));
}
#[test]
fn collection_plans_with_every_build_switched_off() {
    let data = load();
    let mut store = dbt_core::store::Store::default();
    let id = store.add_build("Smash".into(), "Paladin".into(), None);
    store.builds.iter_mut().find(|b| b.id == id).unwrap().discipline = Some("Templar".into());
    store.settings.disciplines_off.insert("Templar".into());
    let c = dbt_core::store::Character { name: "T".into(), class: "Paladin".into(), ..Default::default() };
    let p = dbt_core::views::plan(&data, &store, &c, false);
    assert_eq!((p.builds, p.builds_on, p.total_wanted), (1, 0, 0));

    // Collection on: every Paladin Legendary is wanted, with no build switched on.
    store.settings.collection_mode = true;
    let p = dbt_core::views::plan(&data, &store, &c, false);
    let legendaries = data.equipment.gear.iter().filter(|g| g.c == "Paladin" && g.r == "L").count();
    assert_eq!(p.total_wanted, legendaries);
    assert!(!p.dungeons.is_empty());

    // Best chance per run first; the number of pieces, then the name, only break ties.
    for w in p.dungeons.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        assert!(a.chance_any_per_run >= b.chance_any_per_run, "{} before {}", a.dungeon, b.dungeon);
        if a.chance_any_per_run == b.chance_any_per_run {
            assert!((b.pieces.len(), &a.dungeon) <= (a.pieces.len(), &b.dungeon), "{} before {}", a.dungeon, b.dungeon);
        }
    }
    assert!(p.dungeons.windows(2).any(|w| w[0].pieces.len() < w[1].pieces.len()), "not by the number of pieces");
}

#[test]
fn imports_a_shared_build() {
    use dbt_core::store::{SharedBuild, Store, Wish};
    let data = load();
    let mut store = Store::default();
    store.add_build("Smash".into(), "Paladin".into(), None);
    let pal = data.equipment.gear.iter().find(|g| g.c == "Paladin" && g.r == "L").unwrap().gear_ref();
    let rogue = data.equipment.gear.iter().find(|g| g.c == "Rogue").unwrap().gear_ref();
    let wish = Wish { slot: "Weapon".into(), rarity: "L".into(), ..Default::default() };
    let shared = SharedBuild {
        name: "Smash".into(),
        class: "Paladin".into(),
        discipline: Some("Templar".into()),
        items: vec![pal, rogue, pal],
        wishes: vec![wish.clone(), Wish::default()],
    };
    let (id, skipped) = store.import_build(&data, shared.clone()).unwrap();
    assert_eq!(skipped, 2, "the Rogue piece and the repeat");
    let b = store.builds.iter().find(|b| b.id == id).unwrap();
    assert_eq!((b.name.as_str(), b.items.clone(), b.wishes.clone(), b.discipline.as_deref()), ("Smash (2)", vec![pal], vec![wish], Some("Templar")));

    // A discipline of another class is dropped; an unknown class is refused.
    let (id, _) = store.import_build(&data, SharedBuild { discipline: Some("Flameseer".into()), ..shared.clone() }).unwrap();
    assert_eq!(store.builds.iter().find(|b| b.id == id).unwrap().discipline, None);
    assert!(store.import_build(&data, SharedBuild { class: "Bard".into(), ..shared }).is_err());
}

/// The plan for a Dread dungeon whose Lieutenants of one kind (`lieutenants` of them) and one Boss
/// have just these many Legendaries left for a Paladin, all wanted, at +400% Gear Find. The rest
/// is owned. Real droppers, with the number of monsters set by hand.
fn farm(lieutenants: u32, from_lt: usize, from_boss: usize) -> dbt_core::views::PlanDungeon {
    farm_in(lieutenants, from_lt, from_boss, false)
}

fn farm_in(lieutenants: u32, from_lt: usize, from_boss: usize, event: bool) -> dbt_core::views::PlanDungeon {
    let mut data = load();
    let legendary = |data: &GameData, gear: &[usize]| -> Vec<GearRef> {
        gear.iter().map(|&i| &data.equipment.gear[i]).filter(|g| g.c == "Paladin" && g.tier() == 2).map(|g| g.gear_ref()).collect()
    };
    // A Dread dungeon where a Lieutenant and the Boss have enough Legendaries nothing else drops.
    let (di, lt, boss, wanted) = (0..data.world.dungeons.len())
        .find_map(|di| {
            let ds = data.droppers(di, true);
            let own = |rank: &str, n: usize| {
                ds.iter().filter(|d| d.rank == rank).find_map(|d| {
                    let elsewhere: Vec<GearRef> = ds.iter().filter(|o| o.monster != d.monster).flat_map(|o| legendary(&data, &o.gear)).collect();
                    let mut only: Vec<_> = legendary(&data, &d.gear).into_iter().filter(|g| !elsewhere.contains(g)).collect();
                    only.truncate(n);
                    (only.len() == n).then(|| (d.monster.clone(), only))
                })
            };
            let ((lt, a), (boss, b)) = (own("Lieutenant", from_lt)?, own("Boss", from_boss)?);
            Some((di, lt, boss, [a, b].concat()))
        })
        .expect("a dungeon that fits");
    let key = data.world.dungeons[di].key.clone();
    data.monster_counts.entry(key.clone()).or_default().extend([(lt, lieutenants), (boss, 1)]);

    let mut c = dbt_core::store::Character { name: "T".into(), class: "Paladin".into(), gear_find_observed: Some(4.0), ..Default::default() };
    c.owned.extend(data.equipment.gear.iter().map(|g| g.gear_ref()).filter(|g| !wanted.contains(g)));
    let mut store = dbt_core::store::Store::default();
    store.builds.push(dbt_core::store::Build { name: "b".into(), class: "Paladin".into(), items: wanted, id: 1, character: None, wishes: vec![], discipline: None });
    let map = format!("{key}Hard");
    dbt_core::views::plan(&data, &store, &c, event).dungeons.into_iter().find(|d| d.map == map).unwrap()
}

const BOSS: f64 = 0.065; // 1.3% x 5
const LIEUTENANT: f64 = 0.003003003003003003 * 5.0; // "1.5%"

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} instead of {b}");
}

/// A kill rolls once and then picks a piece: 2 left on the Boss are still 6.5% together.
#[test]
fn pieces_share_one_roll() {
    let d = farm(1, 0, 2);
    assert_eq!(d.pieces.len(), 2);
    d.pieces.iter().for_each(|p| near(p.chance_per_run, BOSS / 2.0));
    near(d.chance_any_per_run, BOSS);
}

/// One piece left on the only Lieutenant and one on the Boss: two separate rolls.
#[test]
fn separate_kills_are_separate_rolls() {
    let d = farm(1, 1, 1);
    assert_eq!(d.pieces.len(), 2);
    near(d.pieces.iter().map(|p| p.chance_per_run).sum(), LIEUTENANT + BOSS);
    near(d.chance_any_per_run, 1.0 - (1.0 - LIEUTENANT) * (1.0 - BOSS));
}

/// Ten Lieutenants with 3 pieces left: ten rolls, not thirty.
#[test]
fn many_lieutenants_roll_once_each() {
    let d = farm(10, 3, 0);
    assert_eq!(d.pieces.len(), 3);
    // The first drop is any of the 3, the second any of the 2 left, and there is no third.
    let none = (1.0 - LIEUTENANT).powi(10);
    let one = 10.0 * LIEUTENANT * (1.0 - LIEUTENANT).powi(9);
    let two_or_more = 1.0 - none - one;
    for p in &d.pieces {
        near(p.monsters[0].chance, LIEUTENANT / 3.0);
        near(p.chance_per_run, (one + 2.0 * two_or_more) / 3.0);
    }
    near(d.chance_any_per_run, 1.0 - none);
}

/// A gear event doubles the drop odds on top of Gear Find: at +400% a Dread Boss's Legendary goes
/// from 6.5% to 13%, a Lieutenant's from 1.5% to 3.0%. It helps without any Gear Find too.
#[test]
fn gear_events_raise_the_chances() {
    let d = farm_in(1, 1, 1, true);
    let (lt, boss) = (2.0 * LIEUTENANT, 0.13);
    d.pieces.iter().for_each(|p| assert!([lt, boss].iter().any(|x| (p.monsters[0].chance - x).abs() < 1e-9)));
    near(d.chance_any_per_run, 1.0 - (1.0 - lt) * (1.0 - boss));
    let (data, s) = (load(), dbt_core::store::Settings::default());
    let legendary = |gf: f64, event| rank_odds(&data, "Boss", true, s.odds_gear_find(gf, event))[2];
    near(legendary(0.0, true), 2.0 * legendary(0.0, false));
    // Only the Boss's Rare and Legendary odds double: its total is 100% either way.
    near(rank_odds(&data, "Boss", true, s.odds_gear_find(0.0, true)).iter().sum(), 1.0);
}

/// The run maths against playing the run many times over, in the dungeons where it gets the most
/// complicated, with the rules written out the plain way.
#[test]
fn run_chances_match_simulated_runs() {
    std::thread::scope(|s| {
        for map in ["CH_Mission1Hard", "SRN_Mission5Hard", "EG_Mission5Hard"] {
            s.spawn(move || simulate_runs(map));
        }
    });
}

fn simulate_runs(map: &str) {
    use dbt_core::odds::run_chances;
    let data = load();
    let max = data.stats.max_gear_drops_per_run as usize;
    assert_eq!(max, 2);
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    {
        let info = data.map_info(map).unwrap();
        let ds = data.droppers(info.dungeon, true);
        // A third of the pieces owned already.
        let mut c = dbt_core::store::Character { class: "Paladin".into(), ..Default::default() };
        c.owned.extend(data.equipment.gear.iter().filter(|g| g.id % 3 == 0 && g.tier() < 2).map(|g| g.gear_ref()));
        let wanted = |i: usize| data.equipment.gear[i].tier() == 2;
        let exact = run_chances(&data, info.dungeon, true, "Paladin", 4.0, Some(&c), wanted);

        // The same order of kills: Bosses last, the rest evenly mixed.
        let mut kills = Vec::new();
        for (m, d) in ds.iter().enumerate() {
            let n = data.monster_count(info.dungeon, &d.monster).max(1);
            kills.extend((0..n).map(|k| (d.rank == "Boss", (k as f64 + 0.5) / n as f64, m)));
        }
        kills.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let runs = 60_000;
        let (mut any, mut got) = (0, std::collections::HashMap::<(String, usize), u32>::new());
        for _ in 0..runs {
            let mut me = c.clone();
            let (mut drops, mut hit) = (0, false);
            for &(boss, _, m) in &kills {
                if !boss && drops >= max {
                    continue;
                }
                let odds = rank_odds(&data, &ds[m].rank, true, 4.0);
                let r = random();
                let Some(tier) = (0..3).find(|&t| r < odds[..=t].iter().sum::<f64>()) else { continue };
                let pool: Vec<usize> = ds[m].gear.iter().copied().filter(|&i| {
                    let g = &data.equipment.gear[i];
                    g.c == "Paladin" && g.tier() as usize == tier && !me.has(g.gear_ref())
                }).collect();
                if pool.is_empty() {
                    continue;
                }
                let i = pool[(random() * pool.len() as f64) as usize];
                me.owned.insert(data.equipment.gear[i].gear_ref());
                drops += 1;
                hit |= wanted(i);
                *got.entry((ds[m].monster.clone(), i)).or_default() += 1;
            }
            any += hit as u32;
        }
        let check = |p: f64, n: u32, what: &str| {
            let (f, sd) = (n as f64 / runs as f64, (p * (1.0 - p) / runs as f64).sqrt());
            assert!((f - p).abs() < 5.0 * sd + 1e-4, "{map} {what}: {p} worked out, {f} played");
        };
        check(exact.any_wanted, any, "any");
        assert!(got.keys().all(|k| exact.pieces.contains_key(k)));
        for (k, &p) in &exact.pieces {
            check(p, got.get(k).copied().unwrap_or(0), &k.0);
        }
        println!("{map}: any Legendary {:.2}%, {} pieces", exact.any_wanted * 100.0, exact.pieces.len());
    }
}

/// A Magic piece can drop and then its Rare version, using up both drops of the run.
#[test]
fn a_lower_version_first_still_leaves_the_higher_one() {
    use dbt_core::odds::run_chances;
    let mut data = load();
    let gear = |r: GearRef| data.gear_index(r);
    // A Dread Lieutenant with the Magic and the Rare version of one piece.
    let (di, monster, magic, rare) = (0..data.world.dungeons.len())
        .find_map(|di| data.droppers(di, true).iter().filter(|d| d.rank == "Lieutenant").find_map(|d| d.gear.iter().find_map(|&i| {
            let g = &data.equipment.gear[i];
            let up = gear(GearRef { id: g.id, tier: 1 })?;
            let only_here = data.droppers(di, true).iter().all(|o| o.monster == d.monster || !(o.gear.contains(&i) || o.gear.contains(&up)));
            (g.c == "Paladin" && g.tier() == 0 && d.gear.contains(&up) && only_here).then(|| (di, d.monster.clone(), i, up))
        })))
        .expect("a Lieutenant with both versions");
    let key = data.world.dungeons[di].key.clone();
    data.monster_counts.entry(key).or_default().insert(monster.clone(), 2);
    let mut c = dbt_core::store::Character { class: "Paladin".into(), ..Default::default() };
    c.owned.extend(data.equipment.gear.iter().enumerate().filter(|(i, g)| *i != magic && *i != rare && g.id != data.equipment.gear[magic].id).map(|(_, g)| g.gear_ref()));
    let run = run_chances(&data, di, true, "Paladin", 4.0, Some(&c), |i| i == rare);
    let [m, r, l] = rank_odds(&data, "Lieutenant", true, 4.0);
    // Rare: on either kill, also after the Magic one. Not after the piece's Legendary version.
    near(run.any_wanted, r + (1.0 - r - l) * r);
    // Magic: not any more once a higher version has dropped.
    near(run.pieces[&(monster, magic)], m + (1.0 - m - r - l) * m);
}

/// Every dungeon, at every stage of a collection, is worked out fast enough to redraw with.
#[test]
fn every_run_is_quick_to_work_out() {
    let data = load();
    for (di, d) in data.world.dungeons.iter().enumerate() {
        for dread in [false, true] {
            for class in ["Paladin", "Rogue", "Mage"] {
                let t = std::time::Instant::now();
                let run = dbt_core::odds::run_chances(&data, di, dread, class, 8.0, None, |_| true);
                let ms = t.elapsed().as_millis();
                assert!(run.any_wanted >= 0.0 && run.pieces.values().all(|p| (0.0..=1.0 + 1e-9).contains(p)), "{}", d.n);
                assert!(ms < 1000, "{} {class}: {ms} ms", d.n);
                if ms > 20 {
                    println!("{} {class} dread {dread}: {ms} ms, {} pieces", d.n, run.pieces.len());
                }
            }
        }
    }
}

/// Owned pieces leave the pool: 0 for them, more for the rest. They still count as dropping there.
#[test]
fn owned_pieces_leave_the_pool() {
    let data = load();
    let info = data.map_info("SRN_Mission3Hard").unwrap();
    let boss = data.droppers(info.dungeon, true).iter().find(|d| d.rank == "Boss").unwrap();
    let mine: Vec<usize> = boss.gear.iter().copied().filter(|&i| data.equipment.gear[i].c == "Paladin" && data.equipment.gear[i].tier() == 1).collect();
    assert!(mine.len() > 1);
    let mut c = dbt_core::store::Character { class: "Paladin".into(), ..Default::default() };
    let chance = |c: &dbt_core::store::Character, i: usize| piece_chance(&data, info.dungeon, true, &boss.monster, "Paladin", i, 0.0, Some(c));
    let roll = rank_odds(&data, "Boss", true, 0.0)[1];
    near(chance(&c, mine[1]), roll / mine.len() as f64);
    c.owned.insert(data.equipment.gear[mine[0]].gear_ref());
    near(chance(&c, mine[0]), 0.0);
    near(chance(&c, mine[1]), roll / (mine.len() - 1) as f64);

    let row = dbt_core::views::gear_list(&data, &dbt_core::store::Store::default(), "Paladin", Some(&c), false).into_iter().find(|r| r.gear == data.equipment.gear[mine[0]].gear_ref()).unwrap();
    assert!(row.owned && row.sources.iter().flat_map(|s| &s.monsters).all(|m| m.drops && m.chance == 0.0));
}

/// The wiki's rules for Gear Find and gear events, in Dread at several Gear Finds. A Boss: Rare
/// and Legendary odds x (1 + Gear Find), x2 in an event, taken from Magic, which is gone once they
/// reach 100% together. Lieutenants and Mini Bosses: the whole drop chance x the same, up to 100%.
#[test]
fn odds_follow_the_wiki() {
    let (data, s) = (load(), dbt_core::store::Settings::default());
    // Gear Find, event, a Dread Boss's Magic, Rare and Legendary in %
    for (gf, event, boss) in [
        (0.0, true, [80.8, 16.6, 2.6]),
        (4.0, false, [52.0, 41.5, 6.5]),
        (4.0, true, [4.0, 83.0, 13.0]),
        (5.0, true, [0.0, 86.46, 13.54]),
    ] {
        let odds = rank_odds(&data, "Boss", true, s.odds_gear_find(gf, event));
        (0..3).for_each(|i| assert!((odds[i] * 100.0 - boss[i]).abs() < 0.005, "+{gf} {event}: {odds:?}"));
    }
    for (event, legendary) in [(false, 1.5), (true, 3.0)] {
        let odds = rank_odds(&data, "Lieutenant", true, s.odds_gear_find(4.0, event));
        assert!((odds[2] * 100.0 - legendary).abs() < 0.005, "Lieutenant {event}: {odds:?}");
    }
    for gf in [0.0, 1.0, 3.54, 4.0, 5.0, 9.0, 12.0] {
        for (event, times) in [(false, 1.0), (true, 2.0)] {
            let m = (1.0 + gf) * times;
            let odds = |rank: &str| rank_odds(&data, rank, true, s.odds_gear_find(gf, event));
            let (rare, legendary) = (0.083 * m, 0.013 * m);
            let both = rare + legendary;
            let boss = odds("Boss");
            near(boss[0], (1.0 - both).max(0.0));
            near(boss[1], rare / both.max(1.0));
            near(boss[2], legendary / both.max(1.0));
            for (rank, total) in [("Lieutenant", 0.03), ("MiniBoss", 0.098)] {
                let (now, base) = (odds(rank), rank_odds(&data, rank, true, 0.0));
                near(base.iter().sum(), total);
                near(now.iter().sum(), (total * m).min(1.0));
                (0..3).for_each(|i| near(now[i] / now.iter().sum::<f64>(), base[i] / total));
            }
        }
    }
}
