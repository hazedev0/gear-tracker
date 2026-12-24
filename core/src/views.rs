//! Read-only views for the UI: the item browser, the farm planner and the stats page.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::data::GameData;
use crate::odds;
use crate::protocol::GearRef;
use crate::store::{Character, Store};

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub map: String,
    pub dungeon: String,
    pub zone: String,
    pub dread: bool,
    pub level: u32,
    pub monsters: Vec<SourceMonster>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceMonster {
    pub name: String,
    pub rank: String,
    /// how many the dungeon has (0 = unknown)
    pub count: u32,
    /// it can drop the piece for the class (true for an owned piece too)
    pub drops: bool,
    /// estimated chance per kill at `gear_find`; 0 when it can't drop, or not any more (owned)
    pub chance: f64,
    /// the tracker's own name for it: display names can repeat in a dungeon
    #[serde(skip)]
    pub key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Rune {
    pub name: String,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GearRow {
    pub gear: GearRef,
    pub name: String,
    pub rarity: char,
    pub class: String,
    pub slot: String,
    /// main statistic: Balanced, Attack, Expertise, Defense...
    pub stat: String,
    pub bonus: Vec<Rune>,
    /// ability rune (Rare and Legendary)
    pub ability: Option<Rune>,
    /// the second ability a Legendary's rune also boosts
    pub ability2: String,
    pub effects: Vec<Rune>,
    pub owned: bool,
    pub wanted_by: Vec<String>,
    pub sources: Vec<Source>,
}

fn rune(data: &GameData, i: usize) -> Option<Rune> {
    let (name, desc) = data.equipment.runes.get(i)?;
    Some(Rune { name: name.clone(), desc: desc.clone().unwrap_or_default() })
}

fn gear_row(data: &GameData, store: &Store, i: usize, class: &str, character: Option<&Character>, gear_find: f64) -> GearRow {
    let g = &data.equipment.gear[i];
    let gref = g.gear_ref();
    GearRow {
        gear: gref,
        name: g.n.clone(),
        rarity: gref.rarity(),
        class: g.c.clone(),
        slot: g.s.clone(),
        stat: g.st.clone(),
        bonus: g.bo.iter().filter_map(|&b| rune(data, b)).collect(),
        ability: g.ab.and_then(|a| rune(data, a)),
        ability2: g.a2.clone(),
        effects: g.ef.iter().filter_map(|&e| rune(data, e)).collect(),
        owned: character.map_or(false, |c| c.has(gref)),
        wanted_by: match character {
            Some(c) => store.wanted_by(data, c, gref),
            None => store.builds.iter().filter(|b| b.items.contains(&gref)).map(|b| b.name.clone()).collect(),
        },
        sources: sources_of(data, i, class, character, gear_find),
    }
}

fn sources_of(data: &GameData, gear: usize, class: &str, character: Option<&Character>, gear_find: f64) -> Vec<Source> {
    let zone_name: BTreeMap<&str, &str> = data.world.zones.iter().map(|z| (z.key.as_str(), z.name.as_str())).collect();
    data.sources(gear)
        .into_iter()
        .map(|(di, dread, monsters)| {
            let d = data.dungeon(di);
            Source {
                map: if dread { format!("{}Hard", d.key) } else { d.key.clone() },
                dungeon: d.n.clone(),
                zone: zone_name.get(d.z.as_str()).copied().unwrap_or(&d.z).to_string(),
                dread,
                level: if dread { d.hlv } else { d.lv },
                monsters: monsters
                    .into_iter()
                    .map(|m| SourceMonster {
                        drops: odds::rarity_roll(data, di, dread, &m, class, gear, 0.0) > 0.0,
                        chance: odds::piece_chance(data, di, dread, &m, class, gear, gear_find, character),
                        rank: data.monster_rank(&m).unwrap_or("Lieutenant").to_string(),
                        count: data.monster_count(di, &m),
                        name: data.monster_name(di, &m),
                        key: m,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Every piece for a class, with where it drops, whether it's owned and which builds want it.
/// `event`: with the chances of a gear event.
pub fn gear_list(data: &GameData, store: &Store, class: &str, character: Option<&Character>, event: bool) -> Vec<GearRow> {
    let gear_find = store.settings.odds_gear_find(character.map(|c| store.gear_find(c)).unwrap_or(0.0), event);
    data.equipment
        .gear
        .iter()
        .enumerate()
        .filter(|(_, g)| g.c == class)
        .map(|(i, _)| gear_row(data, store, i, class, character, gear_find))
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanPiece {
    pub gear: GearRef,
    pub name: String,
    pub rarity: char,
    pub slot: String,
    pub wanted_by: Vec<String>,
    pub monsters: Vec<SourceMonster>,
    /// chance per run, killing every one of the listed monsters the dungeon has
    pub chance_per_run: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanDungeon {
    pub map: String,
    pub dungeon: String,
    pub zone: String,
    pub dread: bool,
    pub level: u32,
    pub clears: u32,
    pub pieces: Vec<PlanPiece>,
    /// chance that a run drops at least one of the pieces
    pub chance_any_per_run: f64,
    /// 1 / chance_any_per_run
    pub expected_runs: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub character: String,
    pub class: String,
    pub gear_find: f64,
    /// the chances are those of a gear event
    pub event: bool,
    pub dungeons: Vec<PlanDungeon>,
    /// wanted pieces with no known drop source (troves, vendors, crafting...)
    pub elsewhere: Vec<GearRow>,
    pub owned_wanted: usize,
    pub total_wanted: usize,
    /// builds of the character's class (for it or any character), and how many of them are
    /// switched on (their discipline isn't switched off)
    pub builds: usize,
    pub builds_on: usize,
}

/// Where to farm the pieces this character's builds still need. `event`: with the chances of a
/// gear event.
pub fn plan(data: &GameData, store: &Store, c: &Character, event: bool) -> Plan {
    let gear_find = store.gear_find(c);
    let odds_gear_find = store.settings.odds_gear_find(gear_find, event);
    // Each named piece and each wish counts once towards "owned of wanted".
    let mut named: Vec<GearRef> = store.builds_for(c).flat_map(|b| b.items.iter().copied()).collect();
    named.sort();
    named.dedup();
    let wishes: Vec<_> = store.builds_for(c).flat_map(|b| b.wishes.iter()).collect();
    // Collection mode: each Legendary of the class counts too, unless a build names it already.
    let collected: Vec<GearRef> = data.equipment.gear.iter().filter(|g| store.collecting(c, g)).map(|g| g.gear_ref()).filter(|g| !named.contains(g)).collect();
    let total_wanted = named.len() + wishes.len() + collected.len();
    let owned_wanted = named.iter().filter(|g| c.has(**g)).count()
        + wishes.iter().filter(|w| w.fulfilled_by(data, c).is_some()).count()
        + collected.iter().filter(|g| c.has(**g)).count();
    let builds = store.builds.iter().filter(|b| b.class == c.class && b.character.as_deref().map_or(true, |n| n == c.name)).count();
    let builds_on = store.builds_for(c).count();
    let wanted = store.wanted_pieces(data, c);

    let missing: std::collections::HashSet<usize> = wanted.iter().filter(|g| !c.has(**g)).filter_map(|g| data.gear_index(*g)).collect();
    let mut runs: BTreeMap<String, odds::RunChances> = BTreeMap::new();
    let mut by_map: BTreeMap<String, PlanDungeon> = BTreeMap::new();
    let mut elsewhere = Vec::new();
    for gref in wanted.into_iter().filter(|g| !c.has(*g)) {
        let Some(gi) = data.gear_index(gref) else { continue };
        let g = &data.equipment.gear[gi];
        let sources: Vec<Source> = sources_of(data, gi, &c.class, Some(c), odds_gear_find)
            .into_iter()
            .filter(|s| s.monsters.iter().any(|m| m.drops))
            .collect();
        if sources.is_empty() {
            let mut row = gear_row(data, store, gi, &c.class, Some(c), odds_gear_find);
            row.wanted_by = store.wanted_by(data, c, gref);
            elsewhere.push(row);
            continue;
        }
        for s in sources {
            let monsters: Vec<SourceMonster> = s.monsters.into_iter().filter(|m| m.drops).collect();
            let run = runs.entry(s.map.clone()).or_insert_with(|| {
                let info = data.map_info(&s.map).expect("a source is a dungeon");
                odds::run_chances(data, info.dungeon, info.dread, &c.class, odds_gear_find, Some(c), |i| missing.contains(&i))
            });
            let chance_per_run = monsters.iter().filter_map(|m| run.pieces.get(&(m.key.clone(), gi))).sum();
            let entry = by_map.entry(s.map.clone()).or_insert_with(|| PlanDungeon {
                clears: c.stats.dungeons.get(&s.map).map(|d| d.clears).unwrap_or(0),
                map: s.map.clone(),
                dungeon: s.dungeon.clone(),
                zone: s.zone.clone(),
                dread: s.dread,
                level: s.level,
                pieces: Vec::new(),
                chance_any_per_run: run.any_wanted,
                expected_runs: None,
            });
            entry.pieces.push(PlanPiece {
                gear: gref,
                name: g.n.clone(),
                rarity: gref.rarity(),
                slot: g.s.clone(),
                wanted_by: store.wanted_by(data, c, gref),
                monsters,
                chance_per_run,
            });
        }
    }
    let mut dungeons: Vec<PlanDungeon> = by_map
        .into_values()
        .map(|mut d| {
            d.expected_runs = odds::expected_kills(d.chance_any_per_run);
            // Best rarity first, then the likeliest.
            d.pieces.sort_by(|a, b| b.gear.tier.cmp(&a.gear.tier).then(b.chance_per_run.total_cmp(&a.chance_per_run)));
            d
        })
        .collect();
    // Best chance per run first, then the most pieces, then by name.
    dungeons.sort_by(|a, b| b.chance_any_per_run.total_cmp(&a.chance_any_per_run).then(b.pieces.len().cmp(&a.pieces.len())).then_with(|| a.dungeon.cmp(&b.dungeon)));
    Plan { character: c.name.clone(), class: c.class.clone(), gear_find, event, dungeons, elsewhere, owned_wanted, total_wanted, builds, builds_on }
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsDungeon {
    pub map: String,
    pub dungeon: String,
    pub dread: bool,
    pub clears: u32,
    pub kills: BTreeMap<String, u32>,
    /// the rank of each monster in `kills` ("Boss", "MiniBoss", "Lieutenant"), when known
    pub ranks: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsItem {
    pub gear: GearRef,
    pub name: String,
    pub rarity: char,
    pub kills: u32,
    pub expected: f64,
    pub dropped: u32,
    pub luck: f64,
    pub wanted_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsDrop {
    pub ts: f64,
    pub map: String,
    /// the map's name as players see it
    pub place: String,
    pub gear: GearRef,
    pub name: String,
    pub rarity: char,
    pub event: bool,
}

/// Gear event drops by rarity: got, and expected at the normal odds.
#[derive(Debug, Clone, Default, Serialize)]
pub struct EventRarity {
    pub rarity: char,
    pub dropped: u32,
    pub expected: f64,
    pub expected_double_gear_find: f64,
    pub expected_double_chance: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsView {
    pub dungeons: Vec<StatsDungeon>,
    pub items: Vec<StatsItem>,
    /// pieces from kills during gear events (kept out of `items` and the luck figures)
    pub event: Vec<EventRarity>,
    pub boss_normal: crate::store::BossTally,
    pub boss_event: crate::store::BossTally,
    pub drops: Vec<StatsDrop>,
    pub total_expected: f64,
    pub total_dropped: u32,
    pub luck: f64,
}

pub fn stats(data: &GameData, store: &Store, c: &Character) -> StatsView {
    let dungeons = c
        .stats
        .dungeons
        .iter()
        .map(|(map, s)| {
            let info = data.map_info(map);
            // "A or B" takes A's rank; "Unrecognised Mini Boss" names its own.
            let rank_of = |label: &str| -> Option<String> {
                if let Some(r) = label.strip_prefix("Unrecognised ") {
                    return Some(if r == "Mini Boss" { "MiniBoss".to_string() } else { r.to_string() });
                }
                data.monster_rank(label.split(" or ").next().unwrap_or(label)).map(str::to_string)
            };
            let ranks = s.kills.keys().filter_map(|k| {
                let label = info.as_ref().map_or_else(|| k.clone(), |i| data.monster_label(i.dungeon, k));
                Some((label, rank_of(k)?))
            }).collect();
            StatsDungeon {
                ranks,
                map: map.clone(),
                dungeon: info.as_ref().map(|i| data.dungeon(i.dungeon).n.clone()).unwrap_or_else(|| map.clone()),
                dread: info.as_ref().map_or(false, |i| i.dread),
                clears: s.clears,
                // saved under the wiki names; shown as the game names them there
                kills: match &info {
                    Some(i) => s.kills.iter().fold(BTreeMap::new(), |mut m, (k, v)| {
                        *m.entry(data.monster_label(i.dungeon, k)).or_default() += v;
                        m
                    }),
                    None => s.kills.clone(),
                },
            }
        })
        .collect();
    // Event kills and drops are in, at the event's chances.
    let mut items: Vec<StatsItem> = c
        .item_refs()
        .into_iter()
        .map(|gref| (gref, c.item_stats(gref, store.settings.luck_assumption())))
        .filter_map(|(gref, s)| {
            let gref = &gref;
            let g = data.gear(*gref)?;
            Some(StatsItem {
                gear: *gref,
                name: g.n.clone(),
                rarity: gref.rarity(),
                kills: s.kills,
                expected: s.expected,
                dropped: s.dropped,
                luck: odds::luck(s.dropped, s.expected),
                wanted_by: store.wanted_by(data, c, *gref),
            })
        })
        .collect();
    // Wanted pieces first, then best rarity, then the most expected.
    items.sort_by(|a, b| {
        (!b.wanted_by.is_empty()).cmp(&!a.wanted_by.is_empty()).then(b.gear.tier.cmp(&a.gear.tier)).then(b.expected.total_cmp(&a.expected))
    });
    let drops = c
        .stats
        .drops
        .iter()
        .rev()
        .take(200)
        .filter_map(|d| {
            let g = data.gear(d.gear)?;
            Some(StatsDrop {
                ts: d.ts,
                map: d.map.clone(),
                place: data.map_name(&d.map),
                gear: d.gear,
                name: g.n.clone(),
                rarity: d.gear.rarity(),
                event: d.event,
            })
        })
        .collect();
    let total_expected: f64 = items.iter().map(|i| i.expected).sum();
    let total_dropped: u32 = items.iter().map(|i| i.dropped).sum();
    let mut event: Vec<EventRarity> = ['M', 'R', 'L'].iter().map(|&r| EventRarity { rarity: r, ..Default::default() }).collect();
    for (gref, s) in &c.stats.event_items {
        if let Some(e) = event.iter_mut().find(|e| e.rarity == gref.rarity()) {
            e.dropped += s.dropped;
            e.expected += s.expected;
            e.expected_double_gear_find += s.expected_double_gear_find;
            e.expected_double_chance += s.expected_double_chance;
        }
    }
    StatsView {
        dungeons,
        items,
        event,
        boss_normal: c.stats.boss_normal.clone(),
        boss_event: c.stats.boss_event.clone(),
        drops,
        total_expected,
        total_dropped,
        luck: odds::luck(total_dropped, total_expected),
    }
}
