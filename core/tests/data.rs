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

    let p0 = piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Paladin", shadesplit, 0.0);
    let p1 = piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Paladin", shadesplit, 1.0);
    let legendary = rank_odds(&data, "Boss", true, 0.0)[2];
    assert!(p0 > 0.0 && p0 <= legendary);
    assert!((p1 / p0 - 2.0).abs() < 1e-9, "+100% Gear Find doubles a Boss's Legendary odds");
    // nothing for another class, nothing in normal mode
    assert_eq!(piece_chance(&data, *dungeon, true, "Gray Ghost Lord", "Mage", shadesplit, 0.0), 0.0);
    assert_eq!(piece_chance(&data, *dungeon, false, "Gray Ghost Lord", "Paladin", shadesplit, 0.0), 0.0);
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
    let view = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Missing).unwrap();
    let with_pieces: Vec<&str> = view.monsters.iter().filter(|m| !m.pieces.is_empty()).map(|m| m.name.as_str()).collect();
    assert_eq!(with_pieces, ["General Svar"]);
    // "Wishlisted" with no builds and no Collection lists nothing, not everything missing
    let wanted = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Wanted).unwrap();
    assert!(wanted.monsters.iter().all(|m| m.pieces.is_empty()));

    // Owning a piece hides it from "wishlisted" and "missing", but "all" still lists it.
    let all = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::All).unwrap();
    let first = all.monsters.iter().flat_map(|m| &m.pieces).map(|p| p.gear).find(|g| g.tier == 0).unwrap();
    let mut c = c;
    c.owned.insert(first);
    let listed = |show: Show| {
        let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, show).unwrap();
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
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Wanted).unwrap();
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
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "SRN_Mission3Hard", &svar, Show::Missing).unwrap();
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
    let v = dbt_core::tracker::build_dungeon_view(&data, &store, &c, "EG_Mission5Hard", &refuge, Show::All).unwrap();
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
    let p = dbt_core::views::plan(&data, &store, &c);
    assert_eq!((p.builds, p.builds_on, p.total_wanted), (1, 0, 0));

    // Collection on: every Paladin Legendary is wanted, with no build switched on.
    store.settings.collection_mode = true;
    let p = dbt_core::views::plan(&data, &store, &c);
    let legendaries = data.equipment.gear.iter().filter(|g| g.c == "Paladin" && g.r == "L").count();
    assert_eq!(p.total_wanted, legendaries);
    assert!(!p.dungeons.is_empty());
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
