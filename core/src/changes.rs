//! Telling players when a game data update changed a piece in one of their builds.
//!
//! The store keeps what each build piece looked like the last time the app checked
//! (`Store::known_gear`). After the data is loaded or downloaded, `Store::check_gear_changes`
//! compares every build piece with that and lists the differences in `Store::gear_changes` until
//! the player dismisses them. So someone who hasn't opened the app in months still sees every
//! change to their pieces the first time it gets new data.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::data::GameData;
use crate::protocol::GearRef;
use crate::store::Store;

/// What a player would notice about a piece: its name, stats, runes and where it drops.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PieceFacts {
    pub name: String,
    pub slot: String,
    pub level: u32,
    pub stat: String,
    pub ability: String,
    pub second_ability: String,
    pub bonus: Vec<String>,
    pub effect: Vec<String>,
    /// "Dungeon (Dread): Monster, Monster", sorted
    pub drops: Vec<String>,
}

impl PieceFacts {
    pub fn of(data: &GameData, gear: GearRef) -> Option<Self> {
        let g = data.gear(gear)?;
        let rune = |i: usize| data.equipment.runes.get(i).map(|r| r.0.clone()).unwrap_or_default();
        let mut drops: Vec<String> = g
            .dr
            .iter()
            .filter_map(|&i| data.equipment.drops.get(i))
            .map(|d| {
                let mode = if d.h == 1 { " (Dread)" } else { "" };
                let mut monsters: Vec<&str> = d.b.iter().chain(&d.e).map(String::as_str).collect();
                monsters.sort();
                format!("{}{mode}: {}", d.d, monsters.join(", "))
            })
            .collect();
        drops.sort();
        drops.dedup();
        Some(Self {
            name: g.n.clone(),
            slot: g.s.clone(),
            level: g.lv,
            stat: g.st.clone(),
            ability: g.ab.map(rune).unwrap_or_default(),
            second_ability: g.a2.clone(),
            bonus: g.bo.iter().map(|&i| rune(i)).collect(),
            effect: g.ef.iter().map(|&i| rune(i)).collect(),
            drops,
        })
    }

    /// One line per difference, as players would say it: "Level: 30 → 32".
    pub fn differences(&self, new: &PieceFacts) -> Vec<String> {
        let mut out = Vec::new();
        let mut text = |label: &str, a: &str, b: &str| {
            if a != b {
                let show = |s: &str| if s.is_empty() { "none".to_string() } else { s.to_string() };
                out.push(format!("{label}: {} → {}", show(a), show(b)));
            }
        };
        text("Name", &self.name, &new.name);
        text("Slot", &self.slot, &new.slot);
        text("Level", &self.level.to_string(), &new.level.to_string());
        text("Main stat", &self.stat, &new.stat);
        text("Ability rune", &self.ability, &new.ability);
        text("Second ability", &self.second_ability, &new.second_ability);
        text("Bonus runes", &self.bonus.join(", "), &new.bonus.join(", "));
        text("Effect runes", &self.effect.join(", "), &new.effect.join(", "));
        let (old_drops, new_drops): (BTreeSet<&String>, BTreeSet<&String>) = (self.drops.iter().collect(), new.drops.iter().collect());
        for d in new_drops.difference(&old_drops) {
            out.push(format!("Now drops in {d}"));
        }
        for d in old_drops.difference(&new_drops) {
            out.push(format!("No longer drops in {d}"));
        }
        out
    }
}

/// A build piece that a data update changed, waiting for the player to see it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GearChange {
    pub gear: Option<GearRef>,
    /// the name before the change (it may be one of the things that changed)
    pub name: String,
    pub rarity: String,
    /// builds it's in, by name
    pub builds: Vec<String>,
    pub changes: Vec<String>,
    /// Unix seconds, when the change was found
    pub ts: f64,
}

impl Store {
    /// Compares every build piece with what it looked like at the last check, adds what changed
    /// to `gear_changes`, and remembers the pieces as they are now. Returns how many pieces
    /// changed. A piece seen for the first time (just added to a build, or the first run of a
    /// version with this check) is only remembered.
    pub fn check_gear_changes(&mut self, data: &GameData, now: f64) -> usize {
        let in_builds: BTreeSet<GearRef> = self.builds.iter().flat_map(|b| b.items.iter().copied()).collect();
        let mut found = 0;
        for gear in &in_builds {
            let new = PieceFacts::of(data, *gear);
            let Some(old) = self.known_gear.get(gear) else {
                if let Some(new) = new {
                    self.known_gear.insert(*gear, new);
                }
                continue;
            };
            let changes = match &new {
                Some(new) => old.differences(new),
                None => vec!["No longer in the wiki's gear list".to_string()],
            };
            if changes.is_empty() {
                continue;
            }
            found += 1;
            let builds = self.builds.iter().filter(|b| b.items.contains(gear)).map(|b| b.name.clone()).collect();
            // Two updates before the player looked: one entry, with both sets of lines.
            if let Some(c) = self.gear_changes.iter_mut().find(|c| c.gear == Some(*gear)) {
                c.changes.extend(changes);
                c.builds = builds;
                c.ts = now;
            } else {
                self.gear_changes.push(GearChange { gear: Some(*gear), name: old.name.clone(), rarity: gear.rarity().to_string(), builds, changes, ts: now });
            }
            match new {
                Some(new) => {
                    self.known_gear.insert(*gear, new);
                }
                // Forgotten, so it isn't reported again; if it comes back it's remembered anew.
                None => {
                    self.known_gear.remove(gear);
                }
            }
        }
        // Pieces taken out of every build aren't followed any more.
        self.known_gear.retain(|g, _| in_builds.contains(g));
        found
    }
}
