//! What the tracker remembers between sessions, saved as JSON in the user's app data folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::changes::{GearChange, PieceFacts};
use crate::data::{GameData, Gear, TierWeight};
use crate::odds;
use crate::protocol::{GearRef, OwnedPet, Pet, Rift, WornGear};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub characters: BTreeMap<String, Character>,
    pub builds: Vec<Build>,
    pub settings: Settings,
    pub next_build_id: u64,
    /// Build pieces as they were at the last data check (changes.rs).
    pub known_gear: BTreeMap<GearRef, PieceFacts>,
    /// Changes to build pieces that the player hasn't dismissed yet.
    pub gear_changes: Vec<GearChange>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Character {
    pub name: String,
    pub class: String,
    pub level: u32,
    /// Everything in the inventory plus what is worn, as of the last full WELCOME.
    pub owned: BTreeSet<GearRef>,
    /// When the full inventory was last read (Unix seconds, 0 = never). The game only sends it
    /// right after logging in, so a tracker started later only sees worn gear and new pickups.
    pub inventory_synced: f64,
    /// Worn gear as the game shows it: with a Vanity Set on, these are the look's pieces
    /// (with the charms of the gear really worn).
    pub worn: Vec<Option<WornGear>>,
    /// GearID really worn per slot (SLOTS order; 0 = empty), learned when the player changes
    /// gear: None until then, and the look's piece counts.
    pub equipped: [Option<u16>; 6],
    /// The charm slots of each piece in `equipped` (16 bits each, see `protocol::Charm`), when
    /// the server said them (packet 0x1C0). The look's charms are used until then.
    pub equipped_charms: [Option<[u16; 3]>; 6],
    /// The charms last seen in each owned piece, by GearID: from the login inventory and every
    /// 0x1C0. A piece put on takes these until the server sends its charms.
    pub owned_charms: std::collections::BTreeMap<u16, [u16; 3]>,
    /// Gear Find worked out from worn charms and runes and pets (fraction, 0.21 = +21%).
    pub gear_find_auto: f64,
    /// Gold Find worked out the same way (the game reports no Gold Find to check it against).
    pub gold_find_auto: f64,
    /// Every pet owned, as of the last full WELCOME (login).
    pub owned_pets: Vec<OwnedPet>,
    /// The active pet and the three resting ones; None until the game has named them.
    pub active_pet: Option<Pet>,
    pub resting_pets: Option<[Option<Pet>; 3]>,
    /// The potion in effect (ConsumableID, 0 = none), as of the last map load.
    pub potion: u32,
    /// Gear Find as the game itself reported it on the last kill of a gear-dropping monster
    /// (pets, potions and everything else included).
    pub gear_find_observed: Option<f64>,
    pub stats: Stats,
    /// Unix seconds
    pub last_seen: f64,
}

impl Character {
    /// Owns this piece or a higher version of it (same gear id, higher rarity): once you have
    /// the Rare or Legendary, the game no longer drops the versions below it.
    pub fn has(&self, gear: GearRef) -> bool {
        self.owned.range(gear..=GearRef { id: gear.id, tier: u8::MAX }).next().is_some()
    }

    /// Owns a better version of this piece (same gear id, higher rarity): the game replaced
    /// it, so it can't drop for this character any more.
    pub fn outgrown(&self, gear: GearRef) -> bool {
        gear.tier < u8::MAX && self.owned.range(GearRef { id: gear.id, tier: gear.tier + 1 }..=GearRef { id: gear.id, tier: u8::MAX }).next().is_some()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// by map name (the Dread version has its own entry, "...Hard")
    pub dungeons: BTreeMap<String, DungeonStats>,
    /// per piece of gear, by "4L"
    pub items: BTreeMap<GearRef, ItemStats>,
    pub drops: Vec<DropLog>,
    /// Kills and drops during gear events, per piece: kept out of `items` (and the luck figures)
    /// because the event changes the odds. `expected` is at the normal odds, so got / expected
    /// says how much the event gave.
    pub event_items: BTreeMap<GearRef, ItemStats>,
    /// Boss drops by rarity, outside and during gear events, against what each way to
    /// count an event predicts (a Boss always rolls a rarity, so its drops are the clean signal).
    pub boss_normal: BossTally,
    pub boss_event: BossTally,
    /// Boss drops in Dungeon Rifts, outside gear events: tests what a Rift is taken to add.
    pub boss_rift: BossTally,
    /// Kills in Dungeon Rifts, with all it takes to work out their chances again: they are in
    /// neither `items` nor `event_items`.
    pub rift_kills: Vec<RiftKill>,
    /// What `rift_kills` and the Rift drops in `drops` add up to, with today's formula. Not
    /// saved: worked out again at every start, so a change to the formula covers past kills too.
    #[serde(skip)]
    pub rift_items: BTreeMap<GearRef, ItemStats>,
}

/// Kills in a Dungeon Rift that had the same chances (the first one adds an entry, the others
/// raise `count`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiftKill {
    /// when the first of them was, Unix seconds
    pub ts: f64,
    pub count: u32,
    pub map: String,
    /// as the kill statistics name it
    pub monster: String,
    pub rift: Rift,
    /// during a gear event
    pub event: bool,
    /// the player's own Gear Find, without the event and the Rift
    pub gear_find: f64,
    /// how many monsters it could have been: each counts for its share of the kill
    pub candidates: usize,
    /// those of them that still had something to drop
    pub droppers: Vec<RiftDropper>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiftDropper {
    pub rank: String,
    /// its Magic, Rare and Legendary odds at the time, without any Gear Find
    pub odds: [f64; 3],
    /// the pieces it could still drop
    pub gear: Vec<GearRef>,
}

impl RiftKill {
    /// Adds the kills and their expected drops to `items`: `expected` without the event, and the
    /// two ways to count one (all the same outside events).
    fn add_to(&self, items: &mut BTreeMap<GearRef, ItemStats>) {
        let rift = odds::rift_gear_find(&self.rift);
        let gf = self.gear_find;
        let finds = if self.event { [gf, 2.0 * gf, 1.0 + 2.0 * gf] } else { [gf; 3] };
        let n = self.count as f64 / self.candidates.max(1) as f64;
        let mut seen: BTreeMap<GearRef, usize> = BTreeMap::new();
        for d in &self.droppers {
            let tiers: Vec<TierWeight> = (0..3).map(|t| TierWeight { tier: t as u8, weight: d.odds[t] }).collect();
            let rolls = finds.map(|f| odds::gear_drop_odds(&tiers, &d.rank, f + rift));
            for g in d.gear.iter().filter(|g| g.tier <= 2) {
                let t = g.tier as usize;
                let left = d.gear.iter().filter(|x| x.tier == g.tier).count() as f64;
                let s = items.entry(*g).or_default();
                s.expected += n * rolls[0][t] / left;
                s.expected_double_gear_find += n * rolls[1][t] / left;
                s.expected_double_chance += n * rolls[2][t] / left;
                *seen.entry(*g).or_default() += 1;
            }
        }
        // a kill for a piece only when every monster it could have been drops it
        for (g, _) in seen.into_iter().filter(|x| x.1 == self.candidates) {
            items.entry(g).or_default().kills += self.count;
        }
    }
}

impl Stats {
    /// Saves a kill made in a Rift.
    pub fn add_rift_kill(&mut self, kill: RiftKill) {
        kill.add_to(&mut self.rift_items);
        let same = self.rift_kills.iter_mut().rev().find(|k| RiftKill { ts: kill.ts, count: kill.count, ..(*k).clone() } == kill);
        match same {
            Some(k) => k.count += kill.count,
            None => self.rift_kills.push(kill),
        }
    }

    /// Works out `rift_items` again from what is saved.
    pub fn recount_rifts(&mut self) {
        self.rift_items.clear();
        for k in &self.rift_kills {
            k.add_to(&mut self.rift_items);
        }
        for d in self.drops.iter().filter(|d| d.rift.is_some()) {
            self.rift_items.entry(d.gear).or_default().dropped += 1;
        }
    }
}

/// Boss drops by rarity (Magic, Rare, Legendary) and the rarity odds summed over the kills
/// counted three ways: normal odds, Gear Find doubled, and the drop odds doubled. Rarities the
/// boss had no pieces left of add nothing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BossTally {
    pub kills: u32,
    pub got: [u32; 3],
    pub normal: [f64; 3],
    pub double_gear_find: [f64; 3],
    pub double_chance: [f64; 3],
    /// with the Rift's bonus added to Gear Find, as the chances shown count it (see
    /// `odds::rift_gear_find`), and multiplied (`odds::rift_multiplier`); as `normal` outside Rifts
    pub rift_added: [f64; 3],
    #[serde(alias = "with_rift")]
    pub rift_multiplied: [f64; 3],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DungeonStats {
    pub clears: u32,
    /// kills by monster name
    pub kills: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemStats {
    /// Kills of monsters that could drop it.
    pub kills: u32,
    /// Sum of the per-kill chances: the number of drops to expect.
    pub expected: f64,
    pub dropped: u32,
    /// In `event_items` and `rift_items` only: the sum of the chances if the event doubles Gear Find, and if it
    /// doubles the drop odds (`expected` there is at the normal odds). With the drop log,
    /// enough to redo the luck sums.
    pub expected_double_gear_find: f64,
    pub expected_double_chance: f64,
}

impl Character {
    /// A piece's kills, expected drops and drops, event and Rift kills included, with the event counted
    /// as `assume` says.
    pub fn item_stats(&self, gear: GearRef, assume: EventAssumption) -> ItemStats {
        let mut s = self.stats.items.get(&gear).cloned().unwrap_or_default();
        for e in [&self.stats.event_items, &self.stats.rift_items].into_iter().filter_map(|m| m.get(&gear)) {
            s.kills += e.kills;
            s.dropped += e.dropped;
            s.expected += match assume {
                EventAssumption::GearFind => e.expected_double_gear_find,
                EventAssumption::Chance => e.expected_double_chance,
            };
        }
        s
    }

    /// Every piece with kills or drops: normal, during events or in Rifts.
    pub fn item_refs(&self) -> BTreeSet<GearRef> {
        self.stats.items.keys().chain(self.stats.event_items.keys()).chain(self.stats.rift_items.keys()).copied().collect()
    }
}

/// What a gear event doubles, for the drop chances and luck figures. The wiki says the drop odds,
/// on top of Gear Find; the other one is kept for the developer switch, to compare with the drops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventAssumption {
    /// Gear Find doubled (+350% plays as +700%)
    GearFind,
    /// the drop odds doubled (the whole multiplier, 1 + Gear Find): for a Boss, its Rare and
    /// Legendary odds
    #[default]
    Chance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DropLog {
    pub ts: f64,
    pub map: String,
    pub gear: GearRef,
    /// dropped during a gear event
    #[serde(default)]
    pub event: bool,
    /// the Dungeon Rift it dropped in
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rift: Option<Rift>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Build {
    pub id: u64,
    pub name: String,
    pub class: String,
    /// None = any character of the class
    pub character: Option<String>,
    pub items: Vec<GearRef>,
    /// "any piece like this": wanted until one is owned
    #[serde(default)]
    pub wishes: Vec<Wish>,
    /// The discipline the build is for (a DISCIPLINES key); None = not said, counted under each.
    #[serde(default)]
    pub discipline: Option<String>,
}

/// A build as a share code carries it: no id and no character (those are the sharer's own).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedBuild {
    pub name: String,
    pub class: String,
    pub discipline: Option<String>,
    pub items: Vec<GearRef>,
    pub wishes: Vec<Wish>,
}

/// The disciplines, as (class, key, name): the key is the game's name (16_NodeTypes.xml, the
/// Portrait-<key> art), the name the one Dungeon Blitz R shows (wiki data/character.json).
pub const DISCIPLINES: [(&str, &str, &str); 9] = [
    ("Paladin", "Justicar", "Justicar"),
    ("Paladin", "Sentinel", "Sentinel"),
    ("Paladin", "Templar", "Templar"),
    ("Mage", "Flameseer", "Flameseer"),
    ("Mage", "Frostwarden", "Frostbringer"),
    ("Mage", "Necromancer", "Necromancer"),
    ("Rogue", "Executioner", "Viperblade"),
    ("Rogue", "ShadowWalker", "Shadowstalker"),
    ("Rogue", "Soulthief", "Soulthief"),
];

/// A wish for any piece with these properties, for when no one piece matters. Empty = any.
/// The values are the ones the item browser filters by.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wish {
    pub slot: String,
    /// "M", "R" or "L"
    pub rarity: String,
    /// main statistic: Balanced, Attack, Expertise...
    pub stat: String,
    /// ability rune, or the second ability a Legendary's rune boosts
    pub ability: String,
    pub bonus: String,
    pub effect: String,
}

/// Longest build name, in characters.
pub const MAX_BUILD_NAME: usize = 40;
/// Most pieces and "any piece like this" wishes a build can have.
pub const MAX_BUILD_ITEMS: usize = 100;
pub const MAX_BUILD_WISHES: usize = 30;

/// A build name as typed or pasted, made safe to keep: no control characters (line breaks,
/// tabs...), spaces collapsed, trimmed, and at most `MAX_BUILD_NAME` characters.
pub fn clean_build_name(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    words.join(" ").chars().take(MAX_BUILD_NAME).collect::<String>().trim_end().to_string()
}

impl Wish {
    /// Every field cut to 60 characters: real values (a slot, a rune name) are far shorter.
    pub fn cleaned(mut self) -> Self {
        for f in [&mut self.slot, &mut self.rarity, &mut self.stat, &mut self.ability, &mut self.bonus, &mut self.effect] {
            *f = f.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string();
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        *self == Wish::default()
    }

    pub fn matches(&self, data: &GameData, g: &Gear) -> bool {
        let rune = |i: usize| data.equipment.runes.get(i).map(|r| r.0.as_str()).unwrap_or("");
        (self.slot.is_empty() || g.s == self.slot)
            && (self.rarity.is_empty() || g.r == self.rarity)
            && (self.stat.is_empty() || g.st == self.stat)
            && (self.ability.is_empty() || g.ab.map(rune) == Some(self.ability.as_str()) || g.a2 == self.ability)
            && (self.bonus.is_empty() || g.bo.iter().any(|&b| rune(b) == self.bonus))
            && (self.effect.is_empty() || g.ef.iter().any(|&e| rune(e) == self.effect))
    }

    /// The first owned piece of the class that fulfils it.
    pub fn fulfilled_by(&self, data: &GameData, c: &Character) -> Option<GearRef> {
        c.owned.iter().copied().find(|r| data.gear(*r).map_or(false, |g| g.c == c.class && self.matches(data, g)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Network adapter name; None = pick automatically.
    pub device: Option<String>,
    pub overlay_click_through: bool,
    pub overlay_opacity: f64,
    /// Show the overlay only while the game window is in front (else: over everything).
    pub overlay_with_game_only: bool,
    /// Rarities the luck and stats page counts: any of "M", "R", "L".
    pub stats_rarities: String,
    /// In dungeons, say when to wear the Gear Find set and when the Gold Find set.
    pub set_advice: bool,
    /// Show drop chances for a whole run (every one of a monster the dungeon has) instead of per kill.
    pub odds_per_run: bool,
    /// Which pieces the dungeon lists show (overlay and main window).
    pub dungeon_show: Show,
    /// Download the latest game data each time the app starts.
    pub update_data_at_start: bool,
    /// Look on GitHub for a newer version of the app each time it starts (never installs it).
    pub check_updates: bool,
    /// Collection mode: every Legendary of the character's class not owned yet is wanted (as
    /// if a build named `COLLECTION` wanted it), on top of what the builds want, while it's on.
    pub collection_mode: bool,
    /// The overlay lists only Legendary (and Mystic) pieces, so Magic and Rare don't crowd
    /// the "missing" and "all" lists.
    pub overlay_legendary_only: bool,
    /// Disciplines (DISCIPLINES keys) whose builds are switched off: their pieces aren't wanted
    /// while off. Builds with no discipline are always on.
    pub disciplines_off: BTreeSet<String>,
    /// Gear event: on, off, or by the weekly hours below (game time: Turkey, UTC+3, so the
    /// same moment for every player; the Settings page shows them in local time).
    pub gear_event: EventMode,
    pub gear_event_start: WeekTime,
    pub gear_event_end: WeekTime,
    /// How gear events count in the drop chances and luck figures (only with `developer` on).
    /// Saved as `event_assumption` while Gear Find x2 was the default. That name is no longer
    /// read, so older saves get the new default once, and what's picked after that stays.
    pub event_effect: EventAssumption,
    /// Developer switch, set by hand in store.json: shows the gear event study on the
    /// Luck & stats tab and the switch for what an event doubles. Off for players.
    pub developer: bool,
}

impl Settings {
    /// Values from the settings page kept in range, whatever was sent.
    pub fn cleaned(mut self) -> Self {
        if !self.overlay_opacity.is_finite() {
            self.overlay_opacity = Settings::default().overlay_opacity;
        }
        self.overlay_opacity = self.overlay_opacity.clamp(0.4, 1.0);
        self.stats_rarities.retain(|c| "MRL".contains(c));
        for t in [&mut self.gear_event_start, &mut self.gear_event_end] {
            t.day %= 7;
            t.minute = t.minute.min(1439);
        }
        self.disciplines_off.retain(|k| DISCIPLINES.iter().any(|d| d.1 == k));
        self
    }

    /// What a gear event doubles, in the drop chances and luck figures: for players always the
    /// drop odds.
    pub fn luck_assumption(&self) -> EventAssumption {
        if self.developer { self.event_effect } else { EventAssumption::Chance }
    }

    /// The Gear Find to work chances out with: during a gear event, what `gear_find` counts as
    /// (doubled odds are 2 x (1 + Gear Find), so as much as 1 + 2 x Gear Find of it).
    pub fn odds_gear_find(&self, gear_find: f64, event: bool) -> f64 {
        match (event, self.luck_assumption()) {
            (false, _) => gear_find,
            (true, EventAssumption::GearFind) => 2.0 * gear_find,
            (true, EventAssumption::Chance) => 1.0 + 2.0 * gear_find,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventMode {
    #[default]
    Auto,
    On,
    Off,
}

/// A time in the week: `day` 0 = Monday .. 6 = Sunday, `minute` of that day (game time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekTime {
    pub day: u32,
    pub minute: u32,
}

impl WeekTime {
    fn week_minute(self) -> u32 {
        (self.day % 7) * 1440 + self.minute.min(1439)
    }
}

impl Settings {
    /// Whether a gear event is on at `week_minute` (minutes since Monday 00:00, game time).
    pub fn gear_event_at(&self, week_minute: u32) -> bool {
        match self.gear_event {
            EventMode::On => true,
            EventMode::Off => false,
            EventMode::Auto => {
                let (s, e) = (self.gear_event_start.week_minute(), self.gear_event_end.week_minute());
                if s <= e {
                    (s..e).contains(&week_minute)
                } else {
                    week_minute >= s || week_minute < e
                }
            }
        }
    }
}

/// The game's time zone for event hours: Turkey, UTC+3 all year.
pub const GAME_UTC_OFFSET_MINUTES: i32 = 180;

/// Minutes since Monday 00:00 in game time, for a time in seconds since the epoch.
pub fn game_week_minute(ts: f64) -> u32 {
    use chrono::{Datelike, FixedOffset, TimeZone, Timelike};
    let tz = FixedOffset::east_opt(GAME_UTC_OFFSET_MINUTES * 60).unwrap();
    match tz.timestamp_opt(ts.floor() as i64, 0).single() {
        Some(t) => t.weekday().num_days_from_monday() * 1440 + t.hour() * 60 + t.minute(),
        None => 0,
    }
}

/// The name collection mode wants pieces under, where build names go.
pub const COLLECTION: &str = "Collection";

/// Which pieces a dungeon list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    /// pieces a build wants and you don't have yet (every missing piece when no build wants
    /// anything there)
    #[default]
    Wanted,
    /// every piece you don't have yet
    Missing,
    /// every piece of your class, owned or not
    All,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device: None,
            overlay_click_through: false,
            overlay_opacity: 0.92,
            overlay_with_game_only: true,
            stats_rarities: "MRL".to_string(),
            set_advice: true,
            odds_per_run: false,
            dungeon_show: Show::Wanted,
            update_data_at_start: true,
            check_updates: true,
            collection_mode: false,
            overlay_legendary_only: false,
            disciplines_off: BTreeSet::new(),
            gear_event: EventMode::Auto,
            // Saturday 00:00 to Monday 00:00 in Turkey (Friday 21:00 to Sunday 21:00 in
            // Portugal in winter)
            gear_event_start: WeekTime { day: 5, minute: 0 },
            gear_event_end: WeekTime { day: 0, minute: 0 },
            event_effect: EventAssumption::Chance,
            developer: false,
        }
    }
}

impl Store {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        base.join("dbt-gear-tracker").join("store.json")
    }

    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut store: Self = serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
                store.characters.values_mut().for_each(|c| c.stats.recount_rifts());
                Ok(store)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Kills saved before monsters sharing a name were told apart by rank (data.rs
    /// monster_key) get the new name: the one monster of that name in the dungeon, or "A or B"
    /// when there are several (the kill could have been either).
    pub fn rename_shared_monsters(&mut self, data: &GameData) {
        for c in self.characters.values_mut() {
            for (map, d) in c.stats.dungeons.iter_mut() {
                let Some(info) = data.map_info(map) else { continue };
                let here: Vec<&str> = data.ranked_monsters(info.dungeon).into_iter().map(|(n, _)| n).collect();
                let rename = |part: &str| -> Option<String> {
                    if here.contains(&part) {
                        return None;
                    }
                    let prefix = format!("{part} (");
                    let mut keys: Vec<&str> = here.iter().copied().filter(|k| k.starts_with(&prefix)).collect();
                    keys.sort();
                    keys.dedup();
                    (!keys.is_empty()).then(|| keys.join(" or "))
                };
                let old: Vec<String> = d.kills.keys().filter(|l| l.split(" or ").any(|p| rename(p).is_some())).cloned().collect();
                for label in old {
                    let n = d.kills.remove(&label).unwrap_or(0);
                    let new = label.split(" or ").map(|p| rename(p).unwrap_or_else(|| p.to_string())).collect::<Vec<_>>().join(" or ");
                    *d.kills.entry(new).or_default() += n;
                }
            }
        }
    }

    /// Writes to a temporary file first so a crash never leaves a half-written store.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// What the game last reported, else the estimate from worn gear.
    pub fn gear_find(&self, character: &Character) -> f64 {
        character.gear_find_observed.unwrap_or(character.gear_find_auto)
    }

    /// Where `gear_find` came from: "game" or "estimate".
    pub fn gear_find_source(&self, character: &Character) -> &'static str {
        if character.gear_find_observed.is_some() {
            "game"
        } else {
            "estimate"
        }
    }

    /// Builds that apply to a character, but those of a discipline switched off.
    pub fn builds_for<'a>(&'a self, character: &'a Character) -> impl Iterator<Item = &'a Build> + 'a {
        self.builds.iter().filter(move |b| {
            b.class == character.class
                && b.character.as_deref().map_or(true, |c| c == character.name)
                && b.discipline.as_ref().map_or(true, |d| !self.settings.disciplines_off.contains(d))
        })
    }

    /// Names of the builds (for this character) that want a piece: by name, or through a wish
    /// it matches that no owned piece fulfils yet.
    /// With collection mode on, a missing Legendary is wanted by `COLLECTION` too.
    pub fn wanted_by(&self, data: &GameData, character: &Character, gear: GearRef) -> Vec<String> {
        let g = data.gear(gear);
        let mut out: Vec<String> = self
            .builds_for(character)
            .filter(|b| {
                b.items.contains(&gear)
                    || g.map_or(false, |g| {
                        b.wishes.iter().any(|w| w.matches(data, g) && w.fulfilled_by(data, character).is_none())
                    })
            })
            .map(|b| b.name.clone())
            .collect();
        if g.map_or(false, |g| self.collecting(character, g)) && !character.has(gear) {
            out.push(COLLECTION.to_string());
        }
        out
    }

    /// Whether collection mode wants this kind of piece for the character (owned or not).
    pub fn collecting(&self, character: &Character, g: &Gear) -> bool {
        self.settings.collection_mode && g.r == "L" && g.c == character.class
    }

    /// Every piece a character's builds still want: named ones not owned yet, and every piece
    /// matching a wish nothing owned fulfils.
    pub fn wanted_pieces(&self, data: &GameData, character: &Character) -> Vec<GearRef> {
        let mut out: Vec<GearRef> = Vec::new();
        for b in self.builds_for(character) {
            out.extend(b.items.iter().copied().filter(|g| !character.has(*g)));
            for w in b.wishes.iter().filter(|w| w.fulfilled_by(data, character).is_none()) {
                out.extend(data.equipment.gear.iter().filter(|g| g.c == character.class && w.matches(data, g)).map(|g| g.gear_ref()).filter(|g| !character.has(*g)));
            }
        }
        out.extend(data.equipment.gear.iter().filter(|g| self.collecting(character, g)).map(|g| g.gear_ref()).filter(|g| !character.has(*g)));
        out.sort();
        out.dedup();
        out
    }

    pub fn add_build(&mut self, name: String, class: String, character: Option<String>) -> u64 {
        let name = match clean_build_name(&name) {
            n if n.is_empty() => "New build".to_string(),
            n => n,
        };
        self.next_build_id += 1;
        let id = self.next_build_id;
        self.builds.push(Build { id, name, class, character, items: Vec::new(), wishes: Vec::new(), discipline: None });
        id
    }

    /// Adds a build shared by someone else (decoded from its share code by the UI). Pieces
    /// that aren't gear of the class, and a discipline of another class, are left out; a name
    /// already taken gets " (2)", " (3)"... Returns the new build's id and how many pieces
    /// were left out.
    pub fn import_build(&mut self, data: &GameData, shared: SharedBuild) -> Result<(u64, usize)> {
        anyhow::ensure!(DISCIPLINES.iter().any(|d| d.0 == shared.class), "unknown class {:?}", shared.class);
        let base = match clean_build_name(&shared.name) {
            n if n.is_empty() => "Imported build".to_string(),
            n => n,
        };
        let mut name = base.clone();
        let mut n = 1;
        while self.builds.iter().any(|b| b.class == shared.class && b.name == name) {
            n += 1;
            // " (2)" stays inside the length limit
            let suffix = format!(" ({n})");
            let keep: String = base.chars().take(MAX_BUILD_NAME.saturating_sub(suffix.chars().count())).collect();
            name = format!("{}{suffix}", keep.trim_end());
        }
        let mut items: Vec<GearRef> = Vec::new();
        for g in &shared.items {
            if items.len() < MAX_BUILD_ITEMS && data.gear(*g).map_or(false, |x| x.c == shared.class) && !items.contains(g) {
                items.push(*g);
            }
        }
        let skipped = shared.items.len() - items.len();
        let mut wishes: Vec<Wish> = Vec::new();
        for w in shared.wishes.into_iter().map(Wish::cleaned) {
            if wishes.len() < MAX_BUILD_WISHES && !w.is_empty() && !wishes.contains(&w) {
                wishes.push(w);
            }
        }
        let discipline = shared.discipline.filter(|d| DISCIPLINES.iter().any(|x| x.0 == shared.class && x.1 == d));
        let id = self.add_build(name, shared.class, None);
        let b = self.builds.iter_mut().find(|b| b.id == id).unwrap();
        b.items = items;
        b.wishes = wishes;
        b.discipline = discipline;
        Ok((id, skipped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_names_cleaned() {
        assert_eq!(clean_build_name("  My\n\tbuild \u{7}  2 "), "My build 2");
        assert_eq!(clean_build_name(&"x".repeat(500)).chars().count(), MAX_BUILD_NAME);
        assert_eq!(clean_build_name(" \n "), "");
        let mut s = Store::default();
        let id = s.add_build("\n".into(), "Mage".into(), None);
        assert_eq!(s.builds.iter().find(|b| b.id == id).unwrap().name, "New build");
        let s2 = Settings { overlay_opacity: f64::NAN, stats_rarities: "LX<".into(), ..Settings::default() }.cleaned();
        assert_eq!((s2.overlay_opacity, s2.stats_rarities.as_str()), (0.92, "L"));
    }

    /// A store written before inventory_synced and stats_rarities existed still loads, kills and all.
    #[test]
    fn loads_older_saves() {
        let old = r#"{
            "characters": { "Haze": { "name": "Haze", "class": "Paladin", "level": 38, "owned": ["23M", "4L"],
                "gear_find_observed": 1.67,
                "stats": { "dungeons": { "OMM_Mission10": { "clears": 1, "kills": { "Gray Dragon": 1 } } },
                           "items": { "4L": { "kills": 3, "expected": 0.03, "dropped": 0 } }, "drops": [] } } },
            "builds": [ { "id": 1, "name": "Gear", "class": "Paladin", "character": null, "items": ["4L"] } ],
            "settings": { "gear_find_override": null, "gear_find_extra": 0.0, "device": null,
                          "overlay_click_through": false, "overlay_opacity": 0.92, "entrance_all_when_no_wishlist": true },
            "next_build_id": 1
        }"#;
        let s: Store = serde_json::from_str(old).unwrap();
        let c = &s.characters["Haze"];
        assert_eq!(c.stats.dungeons["OMM_Mission10"].clears, 1);
        assert_eq!(c.stats.dungeons["OMM_Mission10"].kills["Gray Dragon"], 1);
        assert_eq!(c.inventory_synced, 0.0, "never read");
        assert_eq!(s.settings.stats_rarities, "MRL", "new settings get their defaults");
        assert!(s.settings.set_advice);
        assert_eq!(s.builds[0].items, vec![GearRef { id: 4, tier: 2 }]);
        assert_eq!(s.builds[0].discipline, None, "builds from before disciplines have none");
        assert!(s.settings.disciplines_off.is_empty());
    }

    /// Saves from when events counted as Gear Find x2 get the drop odds x2 once; a developer can
    /// still switch back, and that stays.
    #[test]
    fn older_saves_get_the_new_event_default_once() {
        for developer in [false, true] {
            let old = format!(r#"{{ "settings": {{ "event_assumption": "gear_find", "developer": {developer} }} }}"#);
            let mut s: Store = serde_json::from_str(&old).unwrap();
            assert_eq!(s.settings.developer, developer);
            assert_eq!(s.settings.luck_assumption(), EventAssumption::Chance);
            s.settings.event_effect = EventAssumption::GearFind;
            let s: Store = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(s.settings.event_effect, EventAssumption::GearFind, "picked after the change: kept");
            assert_eq!(s.settings.luck_assumption(), if developer { EventAssumption::GearFind } else { EventAssumption::Chance });
        }
    }

    /// A discipline switched off hides its builds; builds with no discipline always count.
    #[test]
    fn discipline_switches() {
        let mut s = Store::default();
        let c = Character { name: "Haze".into(), class: "Paladin".into(), ..Default::default() };
        for (name, d) in [("Tank", Some("Sentinel")), ("Burst", Some("Justicar")), ("Farm", None)] {
            let id = s.add_build(name.into(), "Paladin".into(), None);
            s.builds.iter_mut().find(|b| b.id == id).unwrap().discipline = d.map(String::from);
        }
        let names = |s: &Store| s.builds_for(&c).map(|b| b.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&s), ["Tank", "Burst", "Farm"]);
        s.settings.disciplines_off.insert("Justicar".into());
        assert_eq!(names(&s), ["Tank", "Farm"]);
        // every key is a class's discipline, three per class
        for class in ["Paladin", "Mage", "Rogue"] {
            assert_eq!(DISCIPLINES.iter().filter(|d| d.0 == class).count(), 3);
        }
    }
}
