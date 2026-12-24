//! Turns decoded events into what the player sees: the current dungeon, kills, clears, drops,
//! owned gear, entrance warnings and wishlist alerts. Pure logic; the app saves the Store.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::data::{GameData, MapInfo};
use crate::odds;
use crate::protocol::{Event, GearRef, Pet, PetKey, Rift};
use crate::store::{game_week_minute, BossTally, Character, DropLog, RiftDropper, RiftKill, Show, Stats, Store};
use crate::TimedEvent;

/// Something the UI should react to.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind")]
pub enum Notice {
    /// Anything shown changed; views should be refreshed.
    Changed,
    CharacterLoaded { name: String, inventory_synced: bool },
    MapChanged { map: String, name: String, dungeon: Option<String>, dread: bool },
    Kill { monster: String, rank: String },
    /// A piece of gear dropped for the player.
    Drop { gear: GearRef, name: String, rarity: char, wanted_by: Vec<String>, owned: bool },
    Cleared { map: String, dungeon: String, dread: bool, clears: u32 },
    /// Time to change sets: the Gear Find set or the Gold Find set.
    SwapSet { advice: SetAdvice },
    /// The capture missed data; the next map load resynchronises.
    Gap,
}

impl Notice {
    /// Whether the main window's Recent list shows it: drops, and kills of a monster the
    /// tracker couldn't name (so the player can report it).
    pub fn for_recent(&self) -> bool {
        match self {
            Notice::Drop { .. } => true,
            Notice::Kill { monster, .. } => monster.starts_with("Unrecognised"),
            _ => false,
        }
    }
}

/// Which set to wear in a dungeon. Outside bosses a run gives at most
/// `maxGearDropsPerRun` (2) gear drops per player; a boss's drop comes on top.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SetAdvice {
    /// "gear" or "gold": what to wear now
    pub now: String,
    pub reason: String,
    /// what to wear for the boss
    pub boss: String,
    pub boss_reason: String,
    pub boss_reached: bool,
    /// gear drops this run before the boss, and the most there can be
    pub gear_drops: u32,
    pub max_gear_drops: u32,
}

/// The dungeon run in progress.
#[derive(Debug, Clone, Default)]
struct Run {
    map: String,
    gear_drops: u32,
    boss_reached: bool,
    /// the last set advised, so a change is announced once
    advised: Option<String>,
}

/// One piece that can drop in a dungeon.
#[derive(Debug, Clone, Serialize)]
pub struct PieceView {
    pub gear: GearRef,
    pub name: String,
    pub rarity: char,
    pub slot: String,
    /// estimated chance per kill of this monster, at the current Gear Find (0 once owned)
    pub chance: f64,
    /// chance from all of them in one full run (see `odds::run_chances`)
    pub chance_run: f64,
    pub owned: bool,
    pub wanted_by: Vec<String>,
    /// lifetime kills of monsters that drop it, expected drops and real drops
    pub kills: u32,
    pub expected: f64,
    pub dropped: u32,
    /// -1 unlucky .. +1 lucky
    pub luck: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonsterView {
    /// as the game names it there; several, comma-separated, when they drop the same pieces
    pub name: String,
    /// the wiki names of the monsters shown together
    pub members: Vec<String>,
    /// how many of them the dungeon has, all together (0 = unknown)
    pub count: u32,
    pub rank: String,
    /// kills in this dungeon mode
    pub kills: u32,
    pub pieces: Vec<PieceView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DungeonView {
    pub map: String,
    pub name: String,
    pub dread: bool,
    pub level: u32,
    pub clears: u32,
    pub gear_find: f64,
    /// the chances are those of a gear event
    pub event: bool,
    /// the Dungeon Rift of this run, counted in the chances
    pub rift: Option<RiftView>,
    /// which pieces are listed
    pub show: Show,
    pub monsters: Vec<MonsterView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RiftView {
    #[serde(flatten)]
    pub rift: Rift,
    /// the Gear Find it counts as (see `odds::rift_gear_find`)
    pub gear_find: f64,
}

/// How long a GearDropped waits for its GearReceived before they count as different drops.
const PICKUP_WINDOW_SECS: f64 = 600.0;

/// Powers remembered per monster, at most (so a long fight can't grow without bound).
const MAX_POWERS_PER_ENTITY: usize = 32;

#[derive(Default)]
pub struct Tracker {
    pub character: Option<String>,
    pub map: Option<String>,
    pub map_info: Option<MapInfo>,
    /// the player's entity id on this map
    player_id: Option<u32>,
    /// entity id -> names of the powers it cast, on this map
    casts: HashMap<u32, HashSet<String>>,
    killed: HashSet<u32>,
    /// monsters some kill report (GRANT_REWARD) named, for anyone
    rewarded: HashSet<u32>,
    seen_loot: HashSet<u32>,
    /// drops not yet matched by a pickup: (gear, time)
    unclaimed: Vec<(GearRef, f64)>,
    run: Option<Run>,
    /// kills on this map known to be of one monster: a monster the dungeon has n of can't die
    /// an n+1th time (kills that could have been several monsters don't count here)
    map_kills: HashMap<String, u32>,
    /// The pet XP a Lieutenant gave on this map: Mini Bosses give twice that, Bosses four times.
    lieutenant_xp: Option<u32>,
    /// a Boss just died (when, during a gear event, in a Rift): the next piece on the ground is its drop
    boss_drop: Option<(f64, bool, bool)>,
    /// When the last kill that could drop gear was, and what it could drop (indices into the
    /// equipment list) and no drop is matched to it yet.
    last_kill: Option<(f64, Vec<usize>)>,
    /// A drop no kill explains yet: its kill can be reported just after it.
    early_drop: Option<EarlyDrop>,
    /// the Dungeon Rift of the run on this map
    rift: Option<Rift>,
    /// the gear really worn, sent before the character is known (at login)
    pending_worn: Option<[crate::protocol::WornGear; 6]>,
}

/// How long after a Boss dies its drop can show up.
const BOSS_DROP_SECS: f64 = 10.0;
/// A kill and its drop come from two senders, in either order: within 0.1 s in every log so far.
const EARLY_DROP_SECS: f64 = 0.3;

/// A drop that came before its kill, and what it changed: undone while the kill is counted.
#[derive(Debug, Clone, Copy)]
struct EarlyDrop {
    ts: f64,
    gear: GearRef,
    /// the character didn't own the piece before
    new: bool,
    /// it counted toward the run's drop limit
    in_run: bool,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_character<'a>(&self, store: &'a Store) -> Option<&'a Character> {
        self.character.as_ref().and_then(|n| store.characters.get(n))
    }

    pub fn handle(&mut self, data: &GameData, store: &mut Store, ev: &TimedEvent) -> Vec<Notice> {
        let ts = ev.ts;
        let mut out = Vec::new();
        match &ev.event {
            Event::ConnectionOpened { .. } => {
                self.seen_loot.clear();
            }
            Event::CaptureGap { .. } => out.push(Notice::Gap),
            Event::CharacterSelected { name } => {
                self.character = Some(name.clone());
                // The game's Gear Find from the last session may be out of date (potion ran out,
                // gear changed while not tracked): show the worked-out one until the next kill.
                if let Some(c) = store.characters.get_mut(name) {
                    c.gear_find_observed = None;
                }
            }
            Event::MapEntered { map, ent_id, .. } => {
                self.map = Some(map.clone());
                self.map_info = data.map_info(map);
                self.player_id = Some(*ent_id);
                self.casts.clear();
                self.killed.clear();
                self.rewarded.clear();
                self.seen_loot.clear();
                self.map_kills.clear();
                self.lieutenant_xp = None;
                self.rift = None; // the banner comes after this, once the map loads
                let (dungeon, dread) = match &self.map_info {
                    Some(m) => (Some(data.dungeon(m.dungeon).n.clone()), m.dread),
                    None => (None, false),
                };
                out.push(Notice::MapChanged { map: map.clone(), name: data.map_name(map), dungeon, dread });
                self.run = self.map_info.as_ref().map(|_| Run { map: map.clone(), ..Default::default() });
                self.advise(data, store, &mut out);
            }
            Event::CharacterLoaded { ent_id, name, class, level, worn, inventory, charmed, pets } => {
                self.character = Some(name.clone());
                self.player_id = Some(*ent_id);
                let c = store.characters.entry(name.clone()).or_insert_with(|| Character { name: name.clone(), ..Default::default() });
                if let Some(class) = class {
                    c.class = class.clone();
                }
                c.level = *level;
                let before = (effective_worn(c), c.active_pet, c.resting_pets, c.potion);
                if let Some(p) = pets {
                    if let Some(owned) = &p.owned {
                        c.owned_pets = owned.clone();
                    }
                    let resolve = |k: &PetKey| {
                        let same = c.owned_pets.iter().filter(|o| o.kind == k.kind);
                        let o = c.owned_pets.iter().find(|o| o.kind == k.kind && o.copy == k.copy).or_else(|| same.max_by_key(|o| o.level));
                        Pet { kind: k.kind, level: o.map_or(0, |o| o.level) }
                    };
                    if let Some(r) = &p.resting {
                        c.resting_pets = Some(r.map(|k| k.map(|k| resolve(&k))));
                    }
                    c.potion = p.potion;
                    let active = p.active.map(|k| resolve(&k));
                    // a pet changed since login (PetsChanged) keeps its known level
                    c.active_pet = match (active, c.active_pet) {
                        (Some(a), Some(old)) if a.kind == old.kind && a.level == 0 => Some(old),
                        (a, _) => a,
                    };
                }
                if worn.iter().any(Option::is_some) {
                    // The login packet sends the worn gear with empty charm slots; the next map
                    // load has the charms. Keep the known charms while the gear is the same.
                    let no_charms = worn.iter().flatten().all(|w| w.charms == [0; 3]);
                    let same_gear = worn.len() == c.worn.len() && worn.iter().zip(&c.worn).all(|(a, b)| a.map(|w| w.gear) == b.map(|w| w.gear));
                    if !(no_charms && same_gear) {
                        c.worn = worn.clone();
                    }
                }
                update_finds(data, c, before);
                if let Some(inv) = inventory {
                    c.owned = inv.iter().copied().collect();
                    c.inventory_synced = ts;
                }
                c.owned.extend(worn.iter().flatten().map(|w| w.gear));
                if inventory.is_some() {
                    // the server's charms for the pieces worn (0x1C0 can come first) win
                    c.owned_charms = charmed.iter().map(|w| (w.gear.id, w.charms)).collect();
                    for (id, ch) in c.equipped.iter().zip(c.equipped_charms) {
                        if let (Some(id), Some(ch)) = (id, ch) {
                            c.owned_charms.insert(*id, ch);
                        }
                    }
                }
                if let Some(slots) = self.pending_worn.take() {
                    set_worn_gear(data, c, &slots);
                }
                c.last_seen = ts;
                out.push(Notice::CharacterLoaded { name: name.clone(), inventory_synced: inventory.is_some() });
                self.advise(data, store, &mut out);
            }
            Event::WornGearSent { slots } => {
                match self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                    Some(c) => {
                        set_worn_gear(data, c, slots);
                        out.push(Notice::Changed);
                    }
                    None => self.pending_worn = Some(*slots),
                }
            }
            Event::GearEquipped { ent_id, slots } => {
                if Some(*ent_id) == self.player_id {
                    if let Some(c) = self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                        let before = (effective_worn(c), c.active_pet, c.resting_pets, c.potion);
                        for (i, s) in slots.iter().enumerate() {
                            if s.is_some() {
                                c.equipped[i] = *s;
                                // the server's 0x1C0 follows with the charms; until then, those last seen in it
                                c.equipped_charms[i] = s.filter(|&id| id != 0).map(|id| c.owned_charms.get(&id).copied().unwrap_or([0; 3]));
                            }
                        }
                        update_finds(data, c, before);
                        out.push(Notice::Changed);
                    }
                }
            }
            Event::PetsChanged { ent_id, active, resting } => {
                if Some(*ent_id) == self.player_id {
                    if let Some(c) = self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                        let before = (effective_worn(c), c.active_pet, c.resting_pets, c.potion);
                        c.active_pet = *active;
                        c.resting_pets = Some(*resting);
                        update_finds(data, c, before);
                        out.push(Notice::Changed);
                    }
                }
            }
            Event::PowerCast { ent_id, power_id } => {
                if let (Some(info), true) = (self.map_info.clone(), Some(*ent_id) != self.player_id) {
                    if let Some(name) = data.powers.get(power_id) {
                        let set = self.casts.entry(*ent_id).or_default();
                        if set.len() < MAX_POWERS_PER_ENTITY {
                            set.insert(name.clone());
                        }
                        if data.is_boss_power(info.dungeon, info.dread, name) {
                            self.boss_reached(data, store, &mut out);
                        }
                    }
                }
            }
            Event::MonsterKilled { player_id, monster_id, gear_mult, pet_xp, .. } => {
                // The master client sends one per player who fought the monster: only ours counts.
                self.rewarded.insert(*monster_id);
                if Some(*player_id) == self.player_id && self.killed.insert(*monster_id) {
                    if let Some(n) = self.on_kill(data, store, *monster_id, *gear_mult as f64, *pet_xp, ts) {
                        // where no power gives the boss away, its death does
                        let boss = matches!(&n, Notice::Kill { rank, .. } if rank == "Boss");
                        out.push(n);
                        if boss {
                            self.boss_reached(data, store, &mut out);
                        }
                    }
                }
            }
            Event::EntityDestroyed { ent_id } => {
                // A monster another player's game ran: no kill report reaches us, but its
                // ENT_DESTROY does. It counts if it cast something only the dungeon's
                // Lieutenants, Mini Bosses and Bosses have (minions and players don't), and
                // wasn't one our own game reported, for us or (only) for others.
                if let Some(info) = self.map_info.clone() {
                    let ours = Some(*ent_id) == self.player_id;
                    let tell = self
                        .casts
                        .get(ent_id)
                        .map_or(false, |c| c.iter().any(|p| data.is_ranked_power(info.dungeon, info.dread, p)));
                    if !ours && tell && !self.rewarded.contains(ent_id) && self.killed.insert(*ent_id) {
                        if let Some(n) = self.count_kill(data, store, *ent_id, None, 0, ts) {
                            let boss = matches!(&n, Notice::Kill { rank, .. } if rank == "Boss");
                            out.push(n);
                            if boss {
                                self.boss_reached(data, store, &mut out);
                            }
                        }
                    }
                }
            }
            Event::GearDropped { loot_id, gear } => {
                if self.seen_loot.insert(*loot_id) {
                    if let Some((at, event, rift)) = self.boss_drop.take() {
                        if ts - at < BOSS_DROP_SECS && gear.tier < 3 {
                            if let Some(c) = self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                                if let Some(t) = boss_tally(&mut c.stats, event, rift) {
                                    t.got[gear.tier as usize] += 1;
                                }
                            }
                        }
                    }
                    self.unclaimed.retain(|(_, t)| ts - t < PICKUP_WINDOW_SECS);
                    self.unclaimed.push((*gear, ts));
                    let explained = self.last_kill.take_if(|(at, pieces)| {
                        ts - *at < EARLY_DROP_SECS && pieces.iter().any(|&i| data.equipment.gear[i].gear_ref() == *gear)
                    });
                    let new = self.current_character(store).is_some_and(|c| !c.owned.contains(gear));
                    let in_run = self.run.as_ref().is_some_and(|r| !r.boss_reached);
                    self.early_drop = explained.is_none().then_some(EarlyDrop { ts, gear: *gear, new, in_run });
                    out.extend(self.on_drop(data, store, *gear, ts));
                }
            }
            Event::GearReceived { gear } => {
                // A pickup of something seen dropping is the same drop; anything else (quest
                // rewards, chests that skip the ground) counts as a drop here.
                let matched = self.unclaimed.iter().position(|(g, _)| g == gear);
                let n = match matched {
                    Some(i) => {
                        self.unclaimed.remove(i);
                        Vec::new()
                    }
                    None => self.on_drop(data, store, *gear, ts),
                };
                if let Some(c) = self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                    c.owned.insert(*gear);
                }
                out.extend(n);
            }
            Event::LevelCompleted { .. } => {
                if let (Some(map), Some(info)) = (self.map.clone(), self.map_info.clone()) {
                    if let Some(c) = self.character.as_ref().and_then(|n| store.characters.get_mut(n)) {
                        let d = c.stats.dungeons.entry(map.clone()).or_default();
                        d.clears += 1;
                        let dungeon = data.dungeon(info.dungeon).n.clone();
                        out.push(Notice::Cleared { map, dungeon, dread: info.dread, clears: d.clears });
                    }
                }
                self.run = None;
            }
            Event::RiftSent { map, rift } => {
                if self.map.as_ref() == Some(map) {
                    self.rift = rift.clone();
                    out.push(Notice::Changed);
                }
            }
            _ => {}
        }
        if !out.is_empty() && !out.iter().any(|n| matches!(n, Notice::Changed)) {
            out.push(Notice::Changed);
        }
        out
    }

    /// A monster died. Only monsters that can drop gear matter: the game marks them by sending
    /// the player's Gear Find multiplier (exactly 1 for the rest).
    fn on_kill(&mut self, data: &GameData, store: &mut Store, monster_id: u32, gear_mult: f64, pet_xp: u32, ts: f64) -> Option<Notice> {
        if !(gear_mult > 1.0 + 1e-6) {
            return None;
        }
        self.count_kill(data, store, monster_id, Some(gear_mult - 1.0), pet_xp, ts)
    }

    /// The rank a kill's pet XP points to: a Mini Boss gives twice a Lieutenant's, a Boss four
    /// times (110, 220 and 440 at level 50). None when it can't tell.
    fn rank_from_pet_xp(&self, xp: u32) -> Option<&'static str> {
        if xp == 0 {
            return None;
        }
        let base = self.lieutenant_xp.unwrap_or(110) as f64;
        let ratio = xp as f64 / base;
        let near = |x: f64| (ratio - x).abs() <= x * 0.1;
        if near(4.0) {
            Some("Boss")
        } else if near(2.0) {
            Some("MiniBoss")
        } else if near(1.0) {
            Some("Lieutenant")
        } else {
            None
        }
    }

    /// Whether a gear event is on at `ts` (by the settings: on, off, or the weekly hours).
    pub fn gear_event_at(store: &Store, ts: f64) -> bool {
        store.settings.gear_event_at(game_week_minute(ts))
    }

    /// Counts a kill of a Lieutenant, Mini Boss or Boss, recognised by what it cast. `observed`
    /// is the Gear Find the game reported with it (None when another player's game ran it).
    fn count_kill(&mut self, data: &GameData, store: &mut Store, monster_id: u32, observed: Option<f64>, pet_xp: u32, ts: f64) -> Option<Notice> {
        let map = self.map.clone()?;
        let mi = self.map_info.clone()?;
        let name = self.character.clone()?;
        let gear_find = match observed {
            Some(g) => g,
            None => store.gear_find(store.characters.get(&name)?),
        };
        let event = Self::gear_event_at(store, ts);
        let cast = self.casts.remove(&monster_id).unwrap_or_default();
        let mut who = data.identify_as(mi.dungeon, mi.dread, &cast, self.rank_from_pet_xp(pet_xp));
        // Monsters already killed as often as the dungeon has them aren't candidates any more:
        // the Rock Hulks the boss leaves behind in Meylour's Embers cast what the boss casts,
        // but once the (one) boss is dead they can only be Rock Hulks.
        let used_up = |m: &String| {
            let n = data.monster_count(mi.dungeon, m);
            n > 0 && self.map_kills.get(m).copied().unwrap_or(0) >= n
        };
        if who.candidates.iter().any(|m| !used_up(m)) {
            who.candidates.retain(|m| !used_up(m));
        }
        if who.candidates.is_empty() {
            return None;
        }
        if let [m] = who.candidates.as_slice() {
            *self.map_kills.entry(m.clone()).or_default() += 1;
            if pet_xp > 0 && self.lieutenant_xp.is_none() && data.monster_rank(m) == Some("Lieutenant") {
                self.lieutenant_xp = Some(pet_xp);
            }
        }
        let share = 1.0 / who.candidates.len() as f64;
        let droppers = data.droppers(mi.dungeon, mi.dread);
        let could_drop: Vec<usize> = droppers.iter().filter(|d| who.candidates.contains(&d.monster)).flat_map(|d| d.gear.iter().copied()).collect();
        // Its own drop can have come just before: the kill counts as things were without it.
        let early = self.early_drop.take_if(|d| ts - d.ts < EARLY_DROP_SECS && could_drop.iter().any(|&i| data.equipment.gear[i].gear_ref() == d.gear));
        if early.is_none() {
            self.last_kill = Some((ts, could_drop));
        }
        // Once a run has given all its drops, only Bosses can still drop something.
        let drops_before = |r: &Run| r.gear_drops - early.is_some_and(|d| d.in_run) as u32;
        let used_up = self.run.as_ref().is_some_and(|r| drops_before(r) >= data.stats.max_gear_drops_per_run);
        let rank_of = |m: &str| data.monster_rank(m).unwrap_or("Lieutenant").to_string();
        let (label, rank) = if who.candidates.len() == 1 {
            (who.candidates[0].clone(), rank_of(&who.candidates[0]))
        } else {
            let ranks: HashSet<String> = who.candidates.iter().map(|m| rank_of(m)).collect();
            let rank = if ranks.len() == 1 { ranks.into_iter().next().unwrap() } else { "Lieutenant".to_string() };
            // "Dog Alpha or Jackal Alpha" when it's one of a few that cast the same
            let label = if who.candidates.len() <= 3 {
                who.candidates.join(" or ")
            } else {
                format!("Unrecognised {}", rank_label(&rank))
            };
            (label, rank)
        };

        let c = store.characters.get_mut(&name)?;
        if observed.is_some() {
            c.gear_find_observed = observed;
        }
        if let Some(d) = early.filter(|d| d.new) {
            c.owned.remove(&d.gear);
        }
        *c.stats.dungeons.entry(map).or_default().kills.entry(label.clone()).or_default() += 1;
        // A kill that could have been any of k monsters gives each of them 1/k of a chance. It
        // counts as a kill for a piece only when every one of them can drop it: once per kill,
        // and never for a piece that only some other candidate drops.
        // Per piece: chance at the normal odds, if Gear Find doubled, if the odds doubled; droppers.
        let mut pieces: HashMap<usize, ([f64; 3], usize)> = HashMap::new();
        for m in &who.candidates {
            let Some(dropper) = droppers.iter().find(|d| &d.monster == m) else { continue };
            if used_up && dropper.rank != "Boss" {
                continue;
            }
            for &gi in &dropper.gear {
                // Owned pieces no longer drop: 0, so no expected drops for them.
                let p = |gf: f64| odds::piece_chance(data, mi.dungeon, mi.dread, m, &c.class, gi, gf, Some(&*c)) * share;
                let p0 = p(gear_find);
                if p0 > 0.0 {
                    let e = pieces.entry(gi).or_default();
                    e.0[0] += p0;
                    if event {
                        e.0[1] += p(2.0 * gear_find);
                        e.0[2] += p(1.0 + 2.0 * gear_find);
                    }
                    e.1 += 1;
                }
            }
        }
        // For a Boss's rarity tally: which rarities it still has pieces of (a roll of another
        // drops nothing).
        let left = who.candidates.iter().fold([0; 3], |mut sum, m| {
            let n = odds::pieces_left(data, mi.dungeon, mi.dread, m, &c.class, Some(&*c));
            (0..3).for_each(|i| sum[i] += n[i]);
            sum
        });
        // How a Rift changes the odds is a guess: those kills are kept apart, with what it takes
        // to work them out again.
        if let Some(rift) = self.rift.as_ref().filter(|_| !pieces.is_empty()) {
            let from = |m: &String| {
                let d = droppers.iter().find(|d| &d.monster == m).filter(|d| !used_up || d.rank == "Boss")?;
                let gear: Vec<GearRef> = d.gear.iter().filter(|gi| pieces.contains_key(gi)).map(|&gi| data.equipment.gear[gi].gear_ref()).collect();
                (!gear.is_empty()).then(|| RiftDropper { rank: d.rank.clone(), odds: odds::rank_weights(data, &d.rank, mi.dread), gear })
            };
            let kill = RiftKill {
                ts,
                count: 1,
                map: self.map.clone().unwrap_or_default(),
                monster: label.clone(),
                rift: rift.clone(),
                event,
                gear_find,
                candidates: who.candidates.len(),
                droppers: who.candidates.iter().filter_map(from).collect(),
            };
            c.stats.add_rift_kill(kill);
            pieces.clear();
        }
        // During a gear event the odds aren't the normal ones: those kills are kept apart, with
        // the chances for each way to count an event.
        let items = if event { &mut c.stats.event_items } else { &mut c.stats.items };
        for (gi, (p, droppers)) in pieces {
            let s = items.entry(data.equipment.gear[gi].gear_ref()).or_default();
            if droppers == who.candidates.len() {
                s.kills += 1;
            }
            s.expected += p[0];
            s.expected_double_gear_find += p[1];
            s.expected_double_chance += p[2];
        }
        if rank == "Boss" {
            let rift = self.rift.as_ref();
            if let Some(t) = boss_tally(&mut c.stats, event, rift.is_some()) {
                tally_boss(t, data, mi.dread, gear_find, rift, left);
                if let Some(d) = early.filter(|d| d.gear.tier < 3) {
                    t.got[d.gear.tier as usize] += 1;
                }
            }
            self.boss_drop = early.is_none().then_some((ts, event, rift.is_some()));
        }
        if let Some(d) = early {
            c.owned.insert(d.gear);
        }
        Some(Notice::Kill { monster: data.monster_label(mi.dungeon, &label), rank })
    }

    fn on_drop(&mut self, data: &GameData, store: &mut Store, gear: GearRef, ts: f64) -> Vec<Notice> {
        let Some(name) = self.character.clone() else { return Vec::new() };
        let Some(g) = data.gear(gear) else { return Vec::new() };
        let wanted_by = store.characters.get(&name).map(|c| store.wanted_by(data, c, gear)).unwrap_or_default();
        let event = Self::gear_event_at(store, ts);
        let Some(c) = store.characters.get_mut(&name) else { return Vec::new() };
        let owned = c.owned.contains(&gear);
        let items = match (&self.rift, event) {
            (Some(_), _) => &mut c.stats.rift_items,
            (None, true) => &mut c.stats.event_items,
            (None, false) => &mut c.stats.items,
        };
        items.entry(gear).or_default().dropped += 1;
        c.stats.drops.push(DropLog { ts, map: self.map.clone().unwrap_or_default(), gear, event, rift: self.rift.clone() });
        let mut out = vec![Notice::Drop { gear, name: g.n.clone(), rarity: gear.rarity(), wanted_by, owned }];
        if let Some(run) = self.run.as_mut().filter(|r| !r.boss_reached) {
            run.gear_drops += 1;
        }
        // the piece is owned now, and the run may have used up its drops
        store.characters.get_mut(&name).map(|c| c.owned.insert(gear));
        self.advise(data, store, &mut out);
        out
    }

    fn boss_reached(&mut self, data: &GameData, store: &Store, out: &mut Vec<Notice>) {
        if let Some(run) = self.run.as_mut().filter(|r| !r.boss_reached) {
            run.boss_reached = true;
            self.advise(data, store, out);
        }
    }

    /// Announces the set to wear when it changes (if enabled).
    fn advise(&mut self, data: &GameData, store: &Store, out: &mut Vec<Notice>) {
        let Some(advice) = self.set_advice(data, store) else { return };
        let run = self.run.as_mut().expect("advice needs a run");
        if run.advised.as_deref() != Some(advice.now.as_str()) {
            run.advised = Some(advice.now.clone());
            out.push(Notice::SwapSet { advice });
        }
    }

    /// Which set to wear in the current dungeon run: the Gear Find set while something you're
    /// after can still drop, the Gold Find set otherwise. None outside dungeons or when turned off.
    pub fn set_advice(&self, data: &GameData, store: &Store) -> Option<SetAdvice> {
        if !store.settings.set_advice {
            return None;
        }
        let run = self.run.as_ref()?;
        let info = self.map_info.as_ref()?;
        let c = self.current_character(store)?;
        let view = build_dungeon_view(data, store, c, &run.map, info, Show::Wanted, false, self.rift.as_ref())?;
        let count = |boss: bool| -> usize {
            let pieces: HashSet<GearRef> =
                view.monsters.iter().filter(|m| (m.rank == "Boss") == boss).flat_map(|m| m.pieces.iter().filter(|p| p.chance > 0.0).map(|p| p.gear)).collect();
            pieces.len()
        };
        let (before, at_boss) = (count(false), count(true));
        let what = "your builds want";
        let pieces = |n: usize| if n == 1 { "1 piece".to_string() } else { format!("{n} pieces") };
        let max = data.stats.max_gear_drops_per_run;
        let (boss, boss_reason) = if at_boss > 0 {
            ("gear", format!("the boss can drop {} {what}", pieces(at_boss)))
        } else {
            ("gold", "the boss has nothing left for you".to_string())
        };
        let (now, reason) = if run.boss_reached {
            (boss, boss_reason.clone())
        } else if run.gear_drops >= max {
            ("gold", format!("{max} gear drops this run: no more before the boss"))
        } else if before > 0 {
            ("gear", format!("{} {what} can drop before the boss ({} of {max} drops so far)", pieces(before), run.gear_drops))
        } else {
            ("gold", "nothing to get before the boss".to_string())
        };
        Some(SetAdvice {
            now: now.to_string(),
            reason,
            boss: boss.to_string(),
            boss_reason,
            boss_reached: run.boss_reached,
            gear_drops: run.gear_drops,
            max_gear_drops: max,
        })
    }

    /// The pieces the playing character can get in a dungeon, by monster (see `Show`), with the
    /// chances of a gear event or the normal ones, and of the run's Rift when it's the current map.
    pub fn dungeon_view(&self, data: &GameData, store: &Store, map: &str, info: &MapInfo, show: Show, event: bool) -> Option<DungeonView> {
        let c = self.current_character(store)?;
        let rift = self.rift.as_ref().filter(|_| self.map.as_deref() == Some(map));
        build_dungeon_view(data, store, c, map, info, show, event, rift)
    }
}

/// What the worn gear, the active pet, the resting pets and the potion were before a change.
type FindSources = (Vec<Option<crate::protocol::WornGear>>, Option<Pet>, Option<[Option<Pet>; 3]>, u32);

/// Works out Gear Find and Gold Find from worn gear and pets. The game's Gear Find (from the
/// last kill) is out of date when these changed since `before`: it moves by what the change is
/// worth, until the next kill. Pets seen for the first time count as unchanged: the game's
/// figure already had them.
fn update_finds(data: &GameData, c: &mut Character, before: FindSources) {
    let potion = |id: u32| data.potions.get(&id).map_or((0.0, 0.0), |p| (p.gf, p.gold));
    let gear_of = |worn: &[Option<crate::protocol::WornGear>], active: Option<Pet>, resting: Option<[Option<Pet>; 3]>, pot: u32| {
        data.gear_find_from_worn(worn) + data.pet_finds(active, &resting.unwrap_or_default()).0 + potion(pot).0
    };
    let worn = effective_worn(c);
    let auto = gear_of(&worn, c.active_pet, c.resting_pets, c.potion);
    let (old_worn, old_active, old_resting, old_potion) = before;
    if let (Some(o), false) = (c.gear_find_observed.as_mut(), old_worn.iter().all(Option::is_none)) {
        let (old_active, old_resting) = if old_resting.is_some() { (old_active, old_resting) } else { (c.active_pet, c.resting_pets) };
        *o += auto - gear_of(&old_worn, old_active, old_resting, old_potion);
    }
    c.gear_find_auto = auto;
    let resting = c.resting_pets.unwrap_or_default();
    c.gold_find_auto = data.gold_find_from_worn(&worn) + data.pet_finds(c.active_pet, &resting).1 + potion(c.potion).1;
}

/// The server named the gear really worn, with its charms. Ignored unless the character owns
/// every piece (the packet's start isn't decoded, so this guards against a layout it doesn't
/// expect).
fn set_worn_gear(data: &GameData, c: &mut Character, slots: &[crate::protocol::WornGear; 6]) {
    let owns = |id: u16| c.owned.is_empty() || c.owned.iter().any(|g| g.id == id);
    if !slots.iter().all(|w| w.gear.id == 0 || owns(w.gear.id)) || slots.iter().all(|w| w.gear.id == 0) {
        return;
    }
    let before = (effective_worn(c), c.active_pet, c.resting_pets, c.potion);
    for (i, w) in slots.iter().enumerate() {
        c.equipped[i] = Some(w.gear.id);
        c.equipped_charms[i] = (w.gear.id != 0).then_some(w.charms);
        if w.gear.id != 0 {
            c.owned_charms.insert(w.gear.id, w.charms);
        }
    }
    update_finds(data, c, before);
}

/// The gear really worn: the pieces seen being put on, else what the game shows (the look).
/// Charms are the server's for the piece (0x1C0), else the look's. A piece's rarity is the best
/// one owned.
fn effective_worn(c: &Character) -> Vec<Option<crate::protocol::WornGear>> {
    (0..6)
        .map(|i| {
            let shown = c.worn.get(i).copied().flatten();
            match c.equipped[i] {
                None => shown,
                Some(0) => None,
                Some(id) => {
                    let tier = c.owned.iter().filter(|g| g.id == id).map(|g| g.tier).max().unwrap_or(0);
                    let charms = c.equipped_charms[i].unwrap_or_else(|| shown.map_or([0; 3], |w| w.charms));
                    Some(crate::protocol::WornGear { gear: GearRef { id, tier }, charms })
                }
            }
        })
        .collect()
}

/// Where a Boss kill's rarity counts. Rift kills are kept apart, so that a wrong guess about a
/// Rift's bonus can't skew the gear event comparison (or the other way round: with both on, a kill
/// counts for neither).
fn boss_tally(stats: &mut Stats, event: bool, rift: bool) -> Option<&mut BossTally> {
    match (event, rift) {
        (false, false) => Some(&mut stats.boss_normal),
        (true, false) => Some(&mut stats.boss_event),
        (false, true) => Some(&mut stats.boss_rift),
        (true, true) => None,
    }
}

/// One Boss kill at `gear_find`: its rarity odds now, if the event doubled Gear Find, and if
/// it doubled the drop odds (the whole multiplier, 1 + Gear Find). A rarity with no pieces
/// `left` to drop is left out: that roll gives nothing. In a Rift, also with
/// its bonus at its lowest and highest.
fn tally_boss(t: &mut BossTally, data: &GameData, dread: bool, gear_find: f64, rift: Option<&Rift>, left: [usize; 3]) {
    t.kills += 1;
    for (sum, gf) in [
        (&mut t.normal, gear_find),
        (&mut t.double_gear_find, 2.0 * gear_find),
        (&mut t.double_chance, 1.0 + 2.0 * gear_find),
        (&mut t.rift_added, gear_find + rift.map_or(0.0, odds::rift_gear_find)),
        (&mut t.rift_multiplied, odds::boosted_gear_find(gear_find, rift.map_or(1.0, odds::rift_multiplier))),
    ] {
        let p = odds::rank_odds(data, "Boss", dread, gf);
        for i in (0..3).filter(|&i| left[i] > 0) {
            sum[i] += p[i];
        }
    }
}

fn rank_label(rank: &str) -> &str {
    match rank {
        "MiniBoss" => "Mini Boss",
        "Boss" => "Boss",
        _ => "Lieutenant",
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_dungeon_view(data: &GameData, store: &Store, c: &Character, map: &str, info: &MapInfo, show: Show, event: bool, rift: Option<&Rift>) -> Option<DungeonView> {
    let d = data.dungeon(info.dungeon);
    let gear_find = store.gear_find(c);
    let rift = rift.map(|r| RiftView { rift: r.clone(), gear_find: odds::rift_gear_find(r) });
    let odds_gear_find = store.settings.odds_gear_find(gear_find, event) + rift.as_ref().map_or(0.0, |r| r.gear_find);
    let run = odds::run_chances(data, info.dungeon, info.dread, &c.class, odds_gear_find, Some(c), |_| false);
    let stats = c.stats.dungeons.get(map);
    let mut monsters = Vec::new();
    for dropper in data.droppers(info.dungeon, info.dread) {
        let mut pieces = Vec::new();
        for &gi in &dropper.gear {
            let g = &data.equipment.gear[gi];
            if g.c != c.class {
                continue;
            }
            let gref = g.gear_ref();
            // At no Gear Find: enough of it takes a Boss's Magic chance to 0, but it's still listed.
            if odds::rarity_roll(data, info.dungeon, info.dread, &dropper.monster, &c.class, gi, 0.0) <= 0.0 {
                continue;
            }
            let chance = odds::piece_chance(data, info.dungeon, info.dread, &dropper.monster, &c.class, gi, odds_gear_find, Some(c));
            let s = c.item_stats(gref, store.settings.luck_assumption());
            let wanted_by = store.wanted_by(data, c, gref);
            let owned = c.has(gref);
            pieces.push(PieceView {
                gear: gref,
                name: g.n.clone(),
                rarity: gref.rarity(),
                slot: g.s.clone(),
                chance,
                chance_run: run.pieces.get(&(dropper.monster.clone(), gi)).copied().unwrap_or(0.0),
                owned,
                wanted_by,
                kills: s.kills,
                expected: s.expected,
                dropped: s.dropped,
                luck: odds::luck(s.dropped, s.expected),
            });
        }
        monsters.push(MonsterView {
            name: data.monster_name(info.dungeon, &dropper.monster),
            members: vec![dropper.monster.clone()],
            count: 0,
            rank: dropper.rank.clone(),
            kills: 0,
            pieces,
        });
    }
    for m in &mut monsters {
        m.pieces.retain(|p| match show {
            Show::All => true,
            Show::Missing => !p.owned,
            // only what a build (or Collection) wants, even when that leaves nothing here
            Show::Wanted => !p.wanted_by.is_empty() && !p.owned,
        });
        // Best rarity first (Legendary, Rare, Magic), then the likeliest.
        m.pieces.sort_by(|a, b| b.gear.tier.cmp(&a.gear.tier).then(b.chance.total_cmp(&a.chance)));
    }
    // Monsters of one rank that can drop the same pieces at the same odds are shown as one.
    let mut grouped: Vec<MonsterView> = Vec::new();
    let same = |a: &MonsterView, b: &MonsterView| {
        a.rank == b.rank
            && a.pieces.len() == b.pieces.len()
            && a.pieces.iter().zip(&b.pieces).all(|(x, y)| x.gear == y.gear && (x.chance - y.chance).abs() < 1e-12)
    };
    for m in monsters {
        match grouped.iter_mut().find(|g| same(g, &m)) {
            Some(g) => {
                g.name = format!("{}, {}", g.name, m.name);
                g.members.extend(m.members);
                for (p, q) in g.pieces.iter_mut().zip(&m.pieces) {
                    p.chance_run += q.chance_run;
                }
            }
            None => grouped.push(m),
        }
    }
    let mut monsters = grouped;
    // Kills are saved by monster, or "A or B" when the kill could have been either.
    for m in &mut monsters {
        m.count = m.members.iter().map(|x| data.monster_count(info.dungeon, x)).sum();
        m.kills = stats
            .map(|s| {
                s.kills
                    .iter()
                    .filter(|(label, _)| label.split(" or ").all(|x| m.members.iter().any(|y| y == x)))
                    .map(|(_, n)| n)
                    .sum()
            })
            .unwrap_or(0);
    }
    let rank_order = |r: &str| match r {
        "Boss" => 0,
        "MiniBoss" => 1,
        _ => 2,
    };
    monsters.sort_by(|a, b| rank_order(&a.rank).cmp(&rank_order(&b.rank)).then(a.name.cmp(&b.name)));
    Some(DungeonView {
        map: map.to_string(),
        name: d.n.clone(),
        dread: info.dread,
        level: if info.dread { d.hlv } else { d.lv },
        clears: stats.map(|s| s.clears).unwrap_or(0),
        gear_find,
        event,
        rift,
        show,
        monsters,
    })
}
