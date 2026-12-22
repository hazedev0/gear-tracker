//! Game data: the wiki's JSON (gear, where it drops, drop chances) plus ents.json/charms.json
//! from tools/build_data.py, with the lookups the tracker needs.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::protocol::GearRef;

pub const WIKI_FILES: [&str; 3] = ["equipment", "world", "statistics"];

/// The copy of data/wiki in the app's GitHub repo, which a daily workflow keeps up to date and
/// only changes when the new data passes the app's checks. It's the only place the app
/// downloads game data from. Built on GitHub, the repo is the one the app was built
/// from; elsewhere it's `DBT_DATA_REPO` at build time, else the default below.
pub fn repo_data_url() -> String {
    format!("https://raw.githubusercontent.com/{}/main/data/wiki/", repo())
}

/// The app's GitHub repo as "owner/name", picked as described for `repo_data_url`.
pub fn repo() -> &'static str {
    option_env!("DBT_DATA_REPO").or(option_env!("GITHUB_REPOSITORY")).unwrap_or("hazedev0/gear-tracker")
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Gear {
    pub id: u16,
    /// M, R, L or Y (Mystic)
    pub r: String,
    pub n: String,
    /// class: Paladin, Rogue, Mage
    pub c: String,
    /// slot as the wiki names it for the class (Weapon, Staff, Hood...)
    pub s: String,
    pub lv: u32,
    #[serde(default)]
    pub st: String,
    /// bonus runes: indexes into Equipment::runes
    #[serde(default)]
    pub bo: Vec<usize>,
    /// where it drops: indexes into Equipment::drops
    #[serde(default)]
    pub dr: Vec<usize>,
    /// ability rune (Rare and Legendary): index into Equipment::runes
    #[serde(default)]
    pub ab: Option<usize>,
    /// the second ability a Legendary's rune also boosts
    #[serde(default)]
    pub a2: String,
    /// effect runes: indexes into Equipment::runes
    #[serde(default)]
    pub ef: Vec<usize>,
}

impl Gear {
    pub fn tier(&self) -> u8 {
        tier_of(&self.r)
    }

    pub fn gear_ref(&self) -> GearRef {
        GearRef { id: self.id, tier: self.tier() }
    }
}

pub fn tier_of(r: &str) -> u8 {
    match r {
        "M" => 0,
        "R" => 1,
        "L" => 2,
        "Y" => 3,
        _ => 255,
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Drop {
    /// zone key
    pub z: String,
    /// dungeon display name
    pub d: String,
    /// 1 = Dread
    pub h: u8,
    /// bosses
    #[serde(default)]
    pub b: Vec<String>,
    /// lieutenants and mini bosses
    #[serde(default)]
    pub e: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Equipment {
    pub gear: Vec<Gear>,
    pub drops: Vec<Drop>,
    /// [name, description]
    pub runes: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Zone {
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Dungeon {
    /// map name the game uses (ENTER_WORLD / DOOR_STATE); the Dread version adds "Hard"
    pub key: String,
    pub n: String,
    pub z: String,
    pub lv: u32,
    /// Dread level, 0 = no Dread version
    pub hlv: u32,
    #[serde(default)]
    pub b: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Monster {
    pub n: String,
    pub rank: String,
    #[serde(default)]
    pub at: Vec<String>,
}

/// The wiki's monster list as the app uses it: one entry per name and rank, with every place
/// it appears. Since 2026-12-22 the wiki also lists monster types no level places (no `at`),
/// some under a rank the placed one doesn't have ("Defector Mage" as a Lieutenant), and a
/// monster once per place or difficulty. Left in, those would rename monsters ("Defector Mage
/// (Boss)"), change their ranks (Jackal Rogue as a Mini Boss) and list them twice.
fn placed_monsters(monsters: Vec<Monster>) -> Vec<Monster> {
    let mut out: Vec<Monster> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    for m in monsters.into_iter().filter(|m| !m.at.is_empty()) {
        match index.get(&(m.n.clone(), m.rank.clone())) {
            Some(&i) => {
                for a in m.at {
                    if !out[i].at.contains(&a) {
                        out[i].at.push(a);
                    }
                }
            }
            None => {
                index.insert((m.n.clone(), m.rank.clone()), out.len());
                out.push(m);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Deserialize)]
pub struct World {
    pub zones: Vec<Zone>,
    pub dungeons: Vec<Dungeon>,
    pub monsters: Vec<Monster>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct TierWeight {
    pub tier: u8,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GearChance {
    pub normal: HashMap<String, Vec<TierWeight>>,
    pub dread: HashMap<String, Vec<TierWeight>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statistics {
    pub gear_chance: GearChance,
    pub max_gear_drops_per_run: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EntInfo {
    /// display name, as the wiki writes it
    pub n: String,
    /// Lieutenant, MiniBoss or Boss
    pub rank: String,
    /// powers it can cast (MeleePower, RangedPower, Powers)
    #[serde(default)]
    pub p: Vec<String>,
}

/// Powers that give a monster away in one dungeon mode (tools/extract_names.py).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PowerTells {
    /// only the boss(es) cast these
    pub boss: HashSet<String>,
    /// only Lieutenants, Mini Bosses and Bosses cast these
    pub ranked: HashSet<String>,
}

/// Which monster a kill was, worked out from what it cast.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Identified {
    /// wiki names of the monsters it can have been; one when recognised for sure
    pub candidates: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CharmInfo {
    pub n: String,
    /// Gear Find as a fraction (0.02 = +2%)
    pub gf: f64,
    /// Gold Find as a fraction
    #[serde(default)]
    pub gold: f64,
    /// CharmSize (1-10): what a secondary charm type on it is worth
    #[serde(default)]
    pub size: u32,
    /// PrimaryType ("Trog", "Undead", ...; "Undead;Trog" for the event charms)
    #[serde(default)]
    pub t: String,
}

/// The charm types a secondary can be, by its 5-bit index (class_64.const_26).
pub const CHARM_TYPES: [&str; 12] = ["", "Trog", "Infernal", "Undead", "Mythic", "Draconic", "Sylvan", "Melee", "Magic", "Armor", "RespecStone", "CharmRemover"];

/// A potion (02_ConsumableTypes.xml): Gear / Gold Find it adds while in effect.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PotionInfo {
    pub n: String,
    #[serde(default)]
    pub gf: f64,
    #[serde(default)]
    pub gold: f64,
}

/// A pet type (17_PetTypes.xml).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PetInfo {
    pub n: String,
    /// gives Gear Find (ItemFind)
    #[serde(default)]
    pub gf: bool,
    /// gives Gold Find (GoldFind)
    #[serde(default)]
    pub gold: bool,
    /// ClassType: "SigilLegendary01" adds Gear Find and "Lockbox01" Gold Find in the active slot
    #[serde(default)]
    pub cls: String,
}

/// A pet's bonus at a level (class_87.method_150): 10% at level 1, +1% a level, 30% at the
/// top level (20). Level 0 means unknown: counted as level 1.
pub fn pet_bonus(level: u32) -> f64 {
    match level {
        0 | 1 => 0.10,
        l if l >= 20 => 0.30,
        l => 0.10 + (l - 1) as f64 / 100.0,
    }
}

/// One monster that drops gear in one dungeon mode, and what it drops.
#[derive(Debug, Clone, Serialize)]
pub struct Dropper {
    pub monster: String,
    pub rank: String,
    /// indexes into GameData::equipment.gear
    pub gear: Vec<usize>,
}

pub struct GameData {
    pub equipment: Equipment,
    pub world: World,
    pub stats: Statistics,
    pub ents: HashMap<String, EntInfo>,
    pub charms: HashMap<u16, CharmInfo>,
    /// PetID -> pet type
    pub pets: HashMap<u16, PetInfo>,
    /// ConsumableID -> potion
    pub potions: HashMap<u32, PotionInfo>,
    /// PowerID -> PowerName
    pub powers: HashMap<u32, String>,
    /// map name -> the name players see (LevelTypes DisplayName)
    pub levels: HashMap<String, String>,
    /// dungeon map name -> wiki monster name -> the name shown above it in that dungeon
    pub names: HashMap<String, HashMap<String, String>>,
    /// dungeon map name -> wiki monster name -> how many the level places
    pub monster_counts: HashMap<String, HashMap<String, u32>>,
    /// dungeon map name -> mode ("normal", "dread") -> tell-tale powers
    pub dungeon_powers: HashMap<String, HashMap<String, PowerTells>>,
    gear_by_ref: HashMap<GearRef, usize>,
    dungeon_by_key: HashMap<String, usize>,
    monster_rank: HashMap<String, String>,
    /// (dungeon display name, dread) -> droppers
    droppers: HashMap<(String, bool), Vec<Dropper>>,
}

const GEAR_RANKS: [&str; 3] = ["Lieutenant", "MiniBoss", "Boss"];

/// How the tracker names a monster: its wiki name, with the rank added when the wiki has
/// monsters of several ranks under that name ("Priest of Krassnil (Boss)" and "Priest of
/// Krassnil (Lieutenant)" are both in Refuge of the Damned). tools/extract_names.py names them
/// the same way in names.json and monster_counts.json.
pub fn monster_key(name: &str, rank: &str) -> String {
    let rank = match rank {
        "MiniBoss" => "Mini Boss",
        r => r,
    };
    format!("{name} ({rank})")
}

/// A map name split into its dungeon and whether it is the Dread version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapInfo {
    pub dungeon: usize,
    pub dread: bool,
}

impl GameData {
    /// Loads from `wiki_dir` (equipment/world/statistics.json) and `extra_dir` (ents/charms.json).
    pub fn load(wiki_dir: &Path, extra_dir: &Path) -> Result<Self> {
        fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
            let text = std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
            serde_json::from_str(&text).with_context(|| format!("parsing {}", p.display()))
        }
        let charms: HashMap<String, CharmInfo> = read(&extra_dir.join("charms.json"))?;
        let powers: HashMap<String, String> = read(&extra_dir.join("powers.json"))?;
        let levels: HashMap<String, String> = read(&extra_dir.join("levels.json"))?;
        let mut d = Self::build(
            read(&wiki_dir.join("equipment.json"))?,
            read(&wiki_dir.join("world.json"))?,
            read(&wiki_dir.join("statistics.json"))?,
            read(&extra_dir.join("ents.json"))?,
            charms.into_iter().filter_map(|(k, v)| k.parse().ok().map(|k| (k, v))).collect(),
            powers.into_iter().filter_map(|(k, v)| k.parse().ok().map(|k| (k, v))).collect(),
        );
        d.levels = levels;
        // Optional: made by tools/extract_names.py from the level files.
        if extra_dir.join("names.json").exists() {
            d.names = read(&extra_dir.join("names.json"))?;
        }
        if extra_dir.join("pets.json").exists() {
            let pets: HashMap<String, PetInfo> = read(&extra_dir.join("pets.json"))?;
            d.pets = pets.into_iter().filter_map(|(k, v)| k.parse().ok().map(|k| (k, v))).collect();
        }
        if extra_dir.join("potions.json").exists() {
            let potions: HashMap<String, PotionInfo> = read(&extra_dir.join("potions.json"))?;
            d.potions = potions.into_iter().filter_map(|(k, v)| k.parse().ok().map(|k| (k, v))).collect();
        }
        if extra_dir.join("monster_counts.json").exists() {
            d.monster_counts = read(&extra_dir.join("monster_counts.json"))?;
        }
        if extra_dir.join("dungeon_powers.json").exists() {
            d.dungeon_powers = read(&extra_dir.join("dungeon_powers.json"))?;
        }
        Ok(d)
    }

    /// The name players see for a map: "SwampRoadNorthHard" -> "Dread Black Rose Mire".
    pub fn map_name(&self, map: &str) -> String {
        if let Some(n) = self.levels.get(map) {
            return n.clone();
        }
        if let Some(info) = self.map_info(map) {
            let n = &self.dungeon(info.dungeon).n;
            return if info.dread { format!("Dread {n}") } else { n.clone() };
        }
        if let Some(z) = self.world.zones.iter().find(|z| z.key == map) {
            return z.name.clone();
        }
        match map {
            "CraftTown" => "Your Keep".to_string(),
            _ => map.to_string(),
        }
    }

    pub fn build(
        equipment: Equipment,
        world: World,
        stats: Statistics,
        ents: HashMap<String, EntInfo>,
        charms: HashMap<u16, CharmInfo>,
        powers: HashMap<u32, String>,
    ) -> Self {
        let (mut equipment, mut world, mut ents) = (equipment, world, ents);
        world.monsters = placed_monsters(std::mem::take(&mut world.monsters));
        // Names the wiki gives monsters of more than one gear rank get the rank added.
        let mut ranks: HashMap<String, HashSet<String>> = HashMap::new();
        for m in world.monsters.iter().filter(|m| GEAR_RANKS.contains(&m.rank.as_str())) {
            ranks.entry(m.n.clone()).or_default().insert(m.rank.clone());
        }
        let shared: HashSet<String> = ranks.into_iter().filter(|(_, r)| r.len() > 1).map(|(n, _)| n).collect();
        if !shared.is_empty() {
            // A drop list's Lieutenants and Mini Bosses ("e"): the rank the monster of that name
            // has in that dungeon.
            let rank_in = |dungeon: &str, name: &str| {
                let at = |m: &&Monster| m.n == name && m.rank != "Boss" && GEAR_RANKS.contains(&m.rank.as_str());
                world.monsters.iter().filter(at).find(|m| m.at.iter().any(|a| a == dungeon)).or_else(|| world.monsters.iter().find(at)).map_or("Lieutenant".to_string(), |m| m.rank.clone())
            };
            for d in &mut equipment.drops {
                for m in d.b.iter_mut().filter(|m| shared.contains(*m)) {
                    *m = monster_key(m, "Boss");
                }
                for i in 0..d.e.len() {
                    if shared.contains(&d.e[i]) {
                        d.e[i] = monster_key(&d.e[i], &rank_in(&d.d, &d.e[i]));
                    }
                }
            }
            for m in world.monsters.iter_mut().filter(|m| shared.contains(&m.n) && GEAR_RANKS.contains(&m.rank.as_str())) {
                m.n = monster_key(&m.n, &m.rank);
            }
            for e in ents.values_mut().filter(|e| shared.contains(&e.n)) {
                e.n = monster_key(&e.n, &e.rank);
            }
        }
        let gear_by_ref = equipment.gear.iter().enumerate().map(|(i, g)| (g.gear_ref(), i)).collect();
        let dungeon_by_key = world.dungeons.iter().enumerate().map(|(i, d)| (d.key.clone(), i)).collect();
        // (a name can also be a Minion's: the gear rank wins)
        let mut monster_rank: HashMap<String, String> = HashMap::new();
        for m in &world.monsters {
            if GEAR_RANKS.contains(&m.rank.as_str()) || !monster_rank.contains_key(&m.n) {
                monster_rank.insert(m.n.clone(), m.rank.clone());
            }
        }

        let mut droppers: HashMap<(String, bool), Vec<Dropper>> = HashMap::new();
        for (gi, g) in equipment.gear.iter().enumerate() {
            for &di in &g.dr {
                let Some(d) = equipment.drops.get(di) else { continue };
                let list = droppers.entry((d.d.clone(), d.h == 1)).or_default();
                let monsters = d.b.iter().map(|m| (m, "Boss".to_string())).chain(
                    d.e.iter().map(|m| (m, monster_rank.get(m).cloned().unwrap_or_else(|| "Lieutenant".into()))),
                );
                for (m, rank) in monsters {
                    match list.iter_mut().find(|x| &x.monster == m && x.rank == rank) {
                        Some(x) => {
                            if !x.gear.contains(&gi) {
                                x.gear.push(gi)
                            }
                        }
                        None => list.push(Dropper { monster: m.clone(), rank, gear: vec![gi] }),
                    }
                }
            }
        }
        Self {
            equipment,
            world,
            stats,
            ents,
            charms,
            powers,
            levels: HashMap::new(),
            names: HashMap::new(),
            pets: HashMap::new(),
            potions: HashMap::new(),
            dungeon_powers: HashMap::new(),
            monster_counts: HashMap::new(),
            gear_by_ref,
            dungeon_by_key,
            monster_rank,
            droppers,
        }
    }

    /// The name a monster has in game in a dungeon: the wiki names monster types ("Sea Dragon"),
    /// each dungeon names the ones it places ("Meylour's Sacrifice").
    pub fn monster_name(&self, dungeon: usize, monster: &str) -> String {
        self.names
            .get(&self.world.dungeons[dungeon].key)
            .and_then(|m| m.get(monster))
            .cloned()
            .unwrap_or_else(|| monster.to_string())
    }

    /// Whether a power is one only this dungeon's boss casts (no other monster placed there,
    /// minions included, and no player): the first one cast means the boss fight has started.
    pub fn is_boss_power(&self, dungeon: usize, dread: bool, power: &str) -> bool {
        self.tells(dungeon, dread).map_or(false, |t| t.boss.contains(power))
    }

    /// Whether a power is one only this dungeon's Lieutenants, Mini Bosses and Bosses cast (no
    /// minion there and no player has it): a monster that cast one is worth counting when it dies.
    pub fn is_ranked_power(&self, dungeon: usize, dread: bool, power: &str) -> bool {
        self.tells(dungeon, dread).map_or(false, |t| t.ranked.contains(power))
    }

    fn tells(&self, dungeon: usize, dread: bool) -> Option<&PowerTells> {
        self.dungeon_powers.get(&self.world.dungeons[dungeon].key)?.get(if dread { "dread" } else { "normal" })
    }

    /// How many of a monster a dungeon has (from its level file), 0 when unknown.
    pub fn monster_count(&self, dungeon: usize, monster: &str) -> u32 {
        self.monster_counts.get(&self.world.dungeons[dungeon].key).and_then(|m| m.get(monster)).copied().unwrap_or(0)
    }

    /// A saved kill label as shown in a dungeon: "Dog Alpha or Jackal Alpha" maps each name.
    pub fn monster_label(&self, dungeon: usize, label: &str) -> String {
        label.split(" or ").map(|m| self.monster_name(dungeon, m)).collect::<Vec<_>>().join(" or ")
    }

    /// The Lieutenants, Mini Bosses and Bosses that appear in a dungeon (wiki names, with rank).
    /// The game lets all of them roll for gear, even where the wiki lists no gear for them.
    /// Markers are left out: they are invisible script helpers (where a boss teleports to, where
    /// a storm comes down), ranked like the boss they serve, and never die.
    pub fn ranked_monsters(&self, dungeon: usize) -> Vec<(&str, &str)> {
        let name = &self.world.dungeons[dungeon].n;
        self.world
            .monsters
            .iter()
            .filter(|m| m.rank != "Minion" && m.n != "Marker" && m.at.iter().any(|a| a == name))
            .map(|m| (m.n.as_str(), m.rank.as_str()))
            .collect()
    }

    /// Which of a dungeon's Lieutenants, Mini Bosses and Bosses a kill was, from what it cast.
    ///
    /// Powers no candidate has (procs from gear, shared effects) are ignored. The candidates are
    /// the monsters whose power lists hold everything left; if none hold all of it, those that
    /// hold the most. A monster that cast nothing could have been any of the non-bosses.
    pub fn identify(&self, dungeon: usize, dread: bool, cast: &std::collections::HashSet<String>) -> Identified {
        self.identify_as(dungeon, dread, cast, None)
    }

    /// As `identify`, when the kill's rank is known some other way (the pet XP it gave): only
    /// the dungeon's monsters of that rank are candidates, if it has any. That tells a boss
    /// from a Lieutenant that casts the same (Imperial Champion and Imperial Guard), and finds
    /// a boss that casts nothing the game files list (the Defector Mage).
    pub fn identify_as(&self, dungeon: usize, dread: bool, cast: &std::collections::HashSet<String>, rank: Option<&str>) -> Identified {
        let mut monsters = self.ranked_monsters(dungeon);
        let rank = rank.filter(|r| monsters.iter().any(|(_, mr)| mr == r));
        if let Some(r) = rank {
            monsters.retain(|(_, mr)| *mr == r);
        }
        // monster wiki name -> powers of its entity types in this mode
        let mut powers: Vec<(&str, std::collections::HashSet<&str>)> = Vec::new();
        for (name, _) in &monsters {
            let mut set = std::collections::HashSet::new();
            for (ent, info) in &self.ents {
                if info.n == *name && ent.ends_with("Hard") == dread {
                    set.extend(info.p.iter().map(String::as_str));
                }
            }
            powers.push((name, set));
        }
        let known: std::collections::HashSet<&str> = powers.iter().flat_map(|(_, s)| s.iter().copied()).collect();
        let seen: Vec<&str> = cast.iter().map(String::as_str).filter(|p| known.contains(p)).collect();
        if seen.is_empty() {
            let mut candidates: Vec<String> =
                monsters.iter().filter(|(_, r)| rank.is_some() || *r != "Boss").map(|(n, _)| n.to_string()).collect();
            candidates.sort();
            candidates.dedup();
            return Identified { candidates };
        }
        let score = |s: &std::collections::HashSet<&str>| seen.iter().filter(|p| s.contains(*p)).count();
        let best = powers.iter().map(|(_, s)| score(s)).max().unwrap_or(0);
        let tied: Vec<&(&str, std::collections::HashSet<&str>)> = powers.iter().filter(|(_, s)| score(s) == best).collect();
        // A boss that only cast what a tied Lieutenant also casts isn't a candidate: the Sand
        // Leviathan shoots like the Sand Worms, but only it bites with SandWormMeleeL.
        let is_boss = |m: &str| monsters.iter().any(|(n, r)| *n == m && *r == "Boss");
        let others: std::collections::HashSet<&str> =
            tied.iter().filter(|(m, _)| !is_boss(m)).flat_map(|(_, s)| s.iter().copied()).collect();
        let mut candidates: Vec<String> = tied
            .iter()
            .filter(|(m, s)| others.is_empty() || !is_boss(m) || seen.iter().any(|p| s.contains(p) && !others.contains(p)))
            .map(|(m, _)| m.to_string())
            .collect();
        candidates.sort();
        candidates.dedup();
        Identified { candidates }
    }

    pub fn gear(&self, r: GearRef) -> Option<&Gear> {
        self.gear_by_ref.get(&r).map(|&i| &self.equipment.gear[i])
    }

    pub fn gear_index(&self, r: GearRef) -> Option<usize> {
        self.gear_by_ref.get(&r).copied()
    }

    /// "SRN_Mission5Hard" -> Citadel of the Vizier, Dread. None for towns and zones.
    pub fn map_info(&self, map: &str) -> Option<MapInfo> {
        if let Some(&i) = self.dungeon_by_key.get(map) {
            return Some(MapInfo { dungeon: i, dread: false });
        }
        let base = map.strip_suffix("Hard")?;
        self.dungeon_by_key.get(base).map(|&i| MapInfo { dungeon: i, dread: true })
    }

    pub fn dungeon(&self, i: usize) -> &Dungeon {
        &self.world.dungeons[i]
    }

    /// Monsters that drop gear in a dungeon, with every piece they can drop (all classes).
    pub fn droppers(&self, dungeon: usize, dread: bool) -> &[Dropper] {
        let name = &self.world.dungeons[dungeon].n;
        self.droppers.get(&(name.clone(), dread)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The game's entity type name -> the monster's wiki name and rank, if it drops gear.
    pub fn ent(&self, ent_type: &str) -> Option<&EntInfo> {
        self.ents.get(ent_type)
    }

    pub fn monster_rank(&self, name: &str) -> Option<&str> {
        self.monster_rank.get(name).map(String::as_str)
    }

    /// Every place a piece drops: (dungeon index, dread, monster names).
    pub fn sources(&self, gear: usize) -> Vec<(usize, bool, Vec<String>)> {
        let g = &self.equipment.gear[gear];
        let mut out: Vec<(usize, bool, Vec<String>)> = Vec::new();
        for &di in &g.dr {
            let Some(d) = self.equipment.drops.get(di) else { continue };
            let Some(dungeon) = self.world.dungeons.iter().position(|x| x.n == d.d) else { continue };
            let monsters: Vec<String> = d.b.iter().chain(d.e.iter()).cloned().collect();
            match out.iter_mut().find(|x| x.0 == dungeon && x.1 == (d.h == 1)) {
                Some(x) => {
                    for m in monsters {
                        if !x.2.contains(&m) {
                            x.2.push(m)
                        }
                    }
                }
                None => out.push((dungeon, d.h == 1, monsters)),
            }
        }
        out
    }

    /// Gear Find and Gold Find of one charm slot (its 16 bits, see `protocol::Charm`): the
    /// charm's own, plus its secondary charm type ("Infinite Diamond of Wealth" is an Infinite
    /// Diamond with an Undead secondary). The client (class_64.method_115) gives a secondary the
    /// stats of the charm of that type and the same size, times 0.5 at Rare and 1 at Legendary
    /// (method_421; Entity adds them up): so Trog secondaries add Gear Find and Undead ones Gold
    /// Find, a CharmSize percent at Legendary; the other types add neither.
    pub fn charm_finds(&self, bits: u16) -> (f64, f64) {
        let c = crate::protocol::Charm::from_bits(bits);
        let Some(info) = self.charms.get(&c.id) else {
            if c.id != 0 {
                warn_once(format!("unknown charm id {} (slot bits {bits:#06x})", c.id));
            }
            return (0.0, 0.0);
        };
        let (mut gear, mut gold) = (info.gf, info.gold);
        if c.secondary != 0 {
            let mult = match c.secondary_rarity {
                1 => 0.5,
                2 => 1.0,
                _ => 0.0,
            };
            let ty = CHARM_TYPES.get(c.secondary as usize).copied().unwrap_or("");
            let base = self.charms.values().find(|o| !ty.is_empty() && o.t == ty && o.size == info.size);
            match base {
                Some(b) => {
                    gear += mult * b.gf;
                    gold += mult * b.gold;
                }
                None => warn_once(format!("charm {} has secondary type {} that matches no charm of size {}", c.id, c.secondary, info.size)),
            }
        }
        (gear, gold)
    }
    /// Gear Find from the charms socketed in worn gear and Gear Find bonus runes, as a fraction.
    pub fn gear_find_from_worn(&self, worn: &[Option<crate::protocol::WornGear>]) -> f64 {
        let gear_find_rune = self.equipment.runes.iter().position(|(n, _)| n == "Gear Find");
        let mut total = 0.0;
        for w in worn.iter().flatten() {
            for c in w.charms {
                total += self.charm_finds(c).0;
            }
            if let (Some(rune), Some(g)) = (gear_find_rune, self.gear(w.gear)) {
                // "+10% Gear Finding" per Gear Find bonus rune (wiki Statistics page)
                total += 0.10 * g.bo.iter().filter(|&&b| b == rune).count() as f64;
            }
        }
        total
    }

    /// Gold Find from the charms socketed in worn gear and Gold Find bonus runes (+10% each),
    /// as a fraction.
    pub fn gold_find_from_worn(&self, worn: &[Option<crate::protocol::WornGear>]) -> f64 {
        let rune = self.equipment.runes.iter().position(|(n, _)| n == "Gold Find");
        let mut total = 0.0;
        for w in worn.iter().flatten() {
            total += w.charms.iter().map(|&c| self.charm_finds(c).1).sum::<f64>();
            if let (Some(rune), Some(g)) = (rune, self.gear(w.gear)) {
                total += 0.10 * g.bo.iter().filter(|&&b| b == rune).count() as f64;
            }
        }
        total
    }

    /// Gear Find and Gold Find from pets (Entity.totalMods): each resting pet adds its bonus to
    /// what its type finds; the active pet too, and the two lockbox legendaries add their bonus
    /// to the other find as well while active.
    pub fn pet_finds(&self, active: Option<crate::protocol::Pet>, resting: &[Option<crate::protocol::Pet>]) -> (f64, f64) {
        let (mut gear, mut gold) = (0.0, 0.0);
        for (pet, is_active) in resting.iter().flatten().map(|p| (p, false)).chain(active.as_ref().map(|p| (p, true))) {
            let Some(info) = self.pets.get(&pet.kind) else { continue };
            let bonus = pet_bonus(pet.level);
            if info.gf || (is_active && info.cls == "SigilLegendary01") {
                gear += bonus;
            }
            if info.gold || (is_active && info.cls == "Lockbox01") {
                gold += bonus;
            }
        }
        (gear, gold)
    }
}

/// Default locations of the bundled data, next to the executable or in the source tree.
pub fn bundled_data_dir() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data"));
            candidates.push(dir.join("resources").join("data"));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("data"));
    candidates.into_iter().find(|p| p.join("ents.json").exists())
}

/// Logs a data surprise once per run (an unknown charm in a player's gear counts as nothing).
fn warn_once(msg: String) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&msg) {
        eprintln!("gear-tracker: {msg}");
        seen.push(msg);
    }
}
