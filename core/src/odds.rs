//! Drop chances, ported from the wiki's `gearDropOdds` (wiki.js), and luck maths.
//!
//! A kill rolls once. Lieutenants and Mini Bosses roll a chance to drop gear at all, multiplied
//! by (1 + Gear Find) and capped at 100%; the split between rarities stays the same. A Boss
//! always rolls a rarity; Gear Find multiplies its Rare and Legendary odds, taken out of the
//! Magic share, and once those two reach 100% together a Boss never rolls Magic.
//!
//! The roll then picks one piece of that rarity from those the monster still has to drop for
//! you. A piece you own (or own a better version of) is out of the pool, so the rest get
//! likelier; with none left, that roll drops nothing. The wiki doesn't say this. It comes from
//! play: by 2026-12-22 none of 158 logged drops was a piece already owned, there were as many
//! drops as full rates for the missing pieces predict (too many for owned picks to be wasted),
//! and Bosses with no Magic pieces left often dropped nothing. That every piece left is equally
//! likely is still an assumption.
//!
//! A whole run (`run_chances`) is worked out kill by kill, because each drop changes the next
//! ones: outside Bosses a run gives at most `maxGearDropsPerRun` (2) drops of any rarity, and a
//! drop takes its piece out of the pool, along with lower versions of it (but not higher ones: a
//! Magic piece and then its Rare version can use up both drops).

use std::collections::{BTreeMap, HashMap};

use crate::data::{GameData, TierWeight};
use crate::protocol::Rift;
use crate::store::Character;

/// Chances of a Magic, Rare and Legendary drop from one kill. `gear_find` 1.0 = +100%.
pub fn gear_drop_odds(tiers: &[TierWeight], rank: &str, gear_find: f64) -> [f64; 3] {
    let multiplier = 1.0 + gear_find.max(0.0);
    let weight = |t: u8| tiers.iter().find(|x| x.tier == t).map(|x| x.weight).unwrap_or(0.0);
    let w = [weight(0), weight(1), weight(2)];
    let total: f64 = w.iter().sum();
    if total <= 0.0 {
        return [0.0; 3];
    }
    if rank != "Boss" {
        let drop = (total * multiplier).min(1.0);
        return [drop * w[0] / total, drop * w[1] / total, drop * w[2] / total];
    }
    let rare = w[1] / total * multiplier;
    let legendary = w[2] / total * multiplier;
    if rare + legendary >= 1.0 {
        return [0.0, rare / (rare + legendary), legendary / (rare + legendary)];
    }
    [1.0 - rare - legendary, rare, legendary]
}

/// What Bountiful adds ("enemies drop materials and gear 25% more often").
const BOUNTIFUL: f64 = 0.25;
/// The most a Rift's reward bonus can be (the wiki's `rewardCap`).
const RIFT_CAP: f64 = 0.5;

fn bountiful(rift: &Rift) -> f64 {
    if rift.affixes.iter().any(|a| a == "Bountiful") { BOUNTIFUL } else { 0.0 }
}

/// The Gear Find a Dungeon Rift counts as: its reward bonus plus Bountiful, both under the cap,
/// added to the player's Gear Find (after a gear event's doubling).
///
/// The wiki doesn't say how they combine. This is the way that gives the lowest chances, picked
/// so the tracker never promises too much; `rift_multiplier` is the other end.
pub fn rift_gear_find(rift: &Rift) -> f64 {
    (rift.rewards.unwrap_or(0.0) + bountiful(rift)).min(RIFT_CAP)
}

/// The way of combining them that gives the highest chances: the reward bonus and Bountiful
/// each multiply the drop chances. Only for the Boss tally, to compare with the real drops.
pub fn rift_multiplier(rift: &Rift) -> f64 {
    (1.0 + rift.rewards.unwrap_or(0.0)) * (1.0 + bountiful(rift))
}

/// The Gear Find that gives `factor` times the drop chances of `gear_find` (for a Boss, its Rare
/// and Legendary chances): Gear Find multiplies them by 1 + itself.
pub fn boosted_gear_find(gear_find: f64, factor: f64) -> f64 {
    (1.0 + gear_find.max(0.0)) * factor - 1.0
}

/// The Magic, Rare and Legendary weights behind `rank_odds`.
pub fn rank_weights(data: &GameData, rank: &str, dread: bool) -> [f64; 3] {
    let table = if dread { &data.stats.gear_chance.dread } else { &data.stats.gear_chance.normal };
    let weight = |t: u8| table.get(rank).and_then(|w| w.iter().find(|x| x.tier == t)).map_or(0.0, |x| x.weight);
    [weight(0), weight(1), weight(2)]
}

/// Rarity odds for one kill of a monster of `rank` in a normal or Dread dungeon.
pub fn rank_odds(data: &GameData, rank: &str, dread: bool, gear_find: f64) -> [f64; 3] {
    let table = if dread { &data.stats.gear_chance.dread } else { &data.stats.gear_chance.normal };
    table.get(rank).map(|t| gear_drop_odds(t, rank, gear_find)).unwrap_or([0.0; 3])
}

/// The chance that one kill of `monster` in `dungeon` (normal or Dread) rolls the rarity of
/// `gear` (an index into the equipment list), or 0 when it never drops that piece for `class`.
pub fn rarity_roll(data: &GameData, dungeon: usize, dread: bool, monster: &str, class: &str, gear: usize, gear_find: f64) -> f64 {
    let g = &data.equipment.gear[gear];
    let tier = g.tier();
    if tier > 2 || g.c != class {
        return 0.0;
    }
    match data.droppers(dungeon, dread).iter().find(|d| d.monster == monster) {
        Some(d) if d.gear.contains(&gear) => rank_odds(data, &d.rank, dread, gear_find)[tier as usize],
        _ => 0.0,
    }
}

/// How many Magic, Rare and Legendary pieces `monster` still has to drop for a character of
/// `class`: the pool a drop is picked from. Without a character nothing counts as owned.
pub fn pieces_left(data: &GameData, dungeon: usize, dread: bool, monster: &str, class: &str, character: Option<&Character>) -> [usize; 3] {
    let mut left = [0; 3];
    if let Some(dropper) = data.droppers(dungeon, dread).iter().find(|d| d.monster == monster) {
        for g in dropper.gear.iter().map(|&i| &data.equipment.gear[i]) {
            if g.tier() <= 2 && g.c == class && !character.is_some_and(|c| c.has(g.gear_ref())) {
                left[g.tier() as usize] += 1;
            }
        }
    }
    left
}

/// The estimated chance that one kill of `monster` drops the piece `gear`: the chance to roll
/// its rarity, shared by the pieces of that rarity left to drop. 0 for a piece already owned.
///
/// The pieces of one monster exclude each other (a kill drops one piece at most), so the chance
/// of any of them is the sum.
#[allow(clippy::too_many_arguments)]
pub fn piece_chance(data: &GameData, dungeon: usize, dread: bool, monster: &str, class: &str, gear: usize, gear_find: f64, character: Option<&Character>) -> f64 {
    let g = &data.equipment.gear[gear];
    let roll = rarity_roll(data, dungeon, dread, monster, class, gear, gear_find);
    if roll <= 0.0 || character.is_some_and(|c| c.has(g.gear_ref())) {
        return 0.0;
    }
    roll / pieces_left(data, dungeon, dread, monster, class, character)[g.tier() as usize] as f64
}

/// What one full run of a dungeon gives.
#[derive(Debug, Clone, Default)]
pub struct RunChances {
    /// (monster, index into the equipment list) -> the chance that this monster's kills drop the
    /// piece. A piece drops once at most, so a piece's chances from several monsters add up.
    pub pieces: HashMap<(String, usize), f64>,
    /// the chance of at least one of the wanted pieces
    pub any_wanted: f64,
}

/// The chances of one full run: every monster that drops gear is killed, as often as the dungeon
/// has it (once when that isn't known), Bosses last and the others evenly mixed. `wanted` picks
/// the pieces `any_wanted` is about.
///
/// It follows every way the run can go (which pieces have dropped so far, and how likely that
/// is) through each kill, so nothing here is simulated or rounded.
pub fn run_chances(data: &GameData, dungeon: usize, dread: bool, class: &str, gear_find: f64, character: Option<&Character>, wanted: impl Fn(usize) -> bool) -> RunChances {
    struct Mob<'a> {
        name: &'a str,
        odds: [f64; 3],
        /// what it can still drop when the run starts, by rarity
        left: [Vec<usize>; 3],
    }
    /// The pieces dropped so far (sorted) -> how likely that is, without and with a wanted one.
    type States = BTreeMap<Vec<usize>, [f64; 2]>;

    let gear = &data.equipment.gear;
    let max = data.stats.max_gear_drops_per_run as usize;
    let mut mobs = Vec::new();
    // (Boss, when in the run, which mob)
    let mut kills: Vec<(bool, f64, usize)> = Vec::new();
    for d in data.droppers(dungeon, dread) {
        let odds = rank_odds(data, &d.rank, dread, gear_find);
        let mut left: [Vec<usize>; 3] = Default::default();
        for &i in &d.gear {
            let g = &gear[i];
            if g.tier() <= 2 && g.c == class && odds[g.tier() as usize] > 0.0 && !character.is_some_and(|c| c.has(g.gear_ref())) {
                left[g.tier() as usize].push(i);
            }
        }
        if left.iter().all(Vec::is_empty) {
            continue;
        }
        let n = data.monster_count(dungeon, &d.monster).max(1);
        kills.extend((0..n).map(|k| (d.rank == "Boss", (k as f64 + 0.5) / n as f64, mobs.len())));
        mobs.push(Mob { name: &d.monster, odds, left });
    }
    kills.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));

    let mut chance = vec![HashMap::<usize, f64>::new(); mobs.len()];
    // One kill, from every state in `from`: states where something drops go to `dropped`, the
    // rest of each stays.
    let mut kill = |m: usize, from: &mut States, dropped: &mut Vec<(Vec<usize>, [f64; 2])>| {
        let mob = &mobs[m];
        for (state, p) in from.iter_mut() {
            let mut none = 1.0;
            for (tier, left) in mob.left.iter().enumerate() {
                let gone = |i: usize| state.iter().any(|&d| gear[d].id == gear[i].id && gear[d].tier() >= gear[i].tier());
                let pool: Vec<usize> = left.iter().copied().filter(|&i| !gone(i)).collect();
                if pool.is_empty() {
                    continue;
                }
                none -= mob.odds[tier];
                let each = mob.odds[tier] / pool.len() as f64;
                for i in pool {
                    *chance[m].entry(i).or_default() += each * (p[0] + p[1]);
                    let mut next = state.clone();
                    next.insert(next.partition_point(|&x| x < i), i);
                    dropped.push((next, if wanted(i) { [0.0, each * (p[0] + p[1])] } else { [each * p[0], each * p[1]] }));
                }
            }
            let none = none.max(0.0);
            *p = [p[0] * none, p[1] * none];
        }
    };
    let add = |to: &mut States, state: Vec<usize>, p: [f64; 2]| {
        let e = to.entry(state).or_default();
        e[0] += p[0];
        e[1] += p[1];
    };

    // Up to the Bosses. States with every drop used up are set aside: nothing more happens there.
    let mut open = States::from([(Vec::new(), [1.0, 0.0])]);
    let mut full = States::new();
    let bosses = kills.partition_point(|k| !k.0);
    if max > 0 {
        for &(_, _, m) in &kills[..bosses] {
            let mut dropped = Vec::new();
            kill(m, &mut open, &mut dropped);
            for (state, p) in dropped {
                add(if state.len() >= max { &mut full } else { &mut open }, state, p);
            }
        }
    }
    // The Bosses' own drops come on top. Of what dropped before, only what's in the pools of the
    // Bosses still to come matters, so states that differ in the rest are taken together.
    let mut states: States = full;
    for (state, p) in open {
        add(&mut states, state, p);
    }
    for (k, &(_, _, m)) in kills[bosses..].iter().enumerate() {
        let ahead: Vec<u16> = kills[bosses + k..].iter().flat_map(|x| mobs[x.2].left.iter().flatten()).map(|&i| gear[i].id).collect();
        let mut now = States::new();
        for (mut state, p) in std::mem::take(&mut states) {
            state.retain(|&i| ahead.contains(&gear[i].id));
            add(&mut now, state, p);
        }
        let mut dropped = Vec::new();
        kill(m, &mut now, &mut dropped);
        for (state, p) in dropped {
            add(&mut now, state, p);
        }
        states = now;
    }

    RunChances {
        any_wanted: states.values().map(|p| p[1]).sum::<f64>().min(1.0),
        pieces: chance.into_iter().enumerate().flat_map(|(m, c)| c.into_iter().map(move |(i, p)| (m, i, p))).map(|(m, i, p)| ((mobs[m].name.to_string(), i), p)).collect(),
    }
}

/// Expected number of kills for a first drop at chance `p` per kill (1/p), None if p = 0.
pub fn expected_kills(p: f64) -> Option<f64> {
    (p > 0.0).then(|| 1.0 / p)
}

/// P(X <= k) for X ~ Poisson(lambda): how likely it is to get this few drops or fewer.
/// With per-kill chances that differ (Gear Find changes) the count is Poisson-binomial; for
/// small chances the Poisson distribution with the same mean is a close match.
pub fn poisson_cdf(k: u32, lambda: f64) -> f64 {
    if lambda <= 0.0 {
        return 1.0;
    }
    let mut term = (-lambda).exp();
    let mut sum = term;
    for i in 1..=k {
        term *= lambda / i as f64;
        sum += term;
    }
    sum.min(1.0)
}

/// How lucky a result is, from -1 (very unlucky) through 0 (as expected) to +1 (very lucky):
/// the share of players with the same expected drops who would have done worse, minus the
/// share who would have done better.
pub fn luck(got: u32, expected: f64) -> f64 {
    if expected <= 0.0 {
        return 0.0;
    }
    let worse = if got == 0 { 0.0 } else { poisson_cdf(got - 1, expected) };
    let better = 1.0 - poisson_cdf(got, expected);
    worse - better
}


/// The chance of at least one drop from `kills` kills at `p` each.
pub fn chance_in(p: f64, kills: u32) -> f64 {
    1.0 - (1.0 - p).powi(kills as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tw(w: [f64; 3]) -> Vec<TierWeight> {
        (0..3).map(|t| TierWeight { tier: t as u8, weight: w[t] }).collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn matches_wiki_dread_boss() {
        // statistics.json gearChance.dread.Boss
        let t = tw([0.904, 0.083, 0.013]);
        let o = gear_drop_odds(&t, "Boss", 0.0);
        assert!(close(o[1], 0.083) && close(o[2], 0.013) && close(o[0], 0.904));
        let o = gear_drop_odds(&t, "Boss", 1.0);
        assert!(close(o[1], 0.166) && close(o[2], 0.026) && close(o[0], 0.808));
    }

    #[test]
    fn boss_never_drops_magic_once_capped() {
        let t = tw([0.904, 0.083, 0.013]);
        let o = gear_drop_odds(&t, "Boss", 20.0);
        assert!(close(o[0], 0.0) && close(o[1] + o[2], 1.0));
    }

    #[test]
    fn matches_wiki_dread_lieutenant() {
        let t = tw([0.016996996996996992, 0.01, 0.003003003003003003]);
        let o = gear_drop_odds(&t, "Lieutenant", 0.0);
        assert!(close(o[0] + o[1] + o[2], 0.03));
        let o = gear_drop_odds(&t, "Lieutenant", 1.0);
        assert!(close(o[1], 0.02) && close(o[0] + o[1] + o[2], 0.06));
        // capped at 100%
        let o = gear_drop_odds(&t, "Lieutenant", 100.0);
        assert!(close(o[0] + o[1] + o[2], 1.0));
    }

    #[test]
    fn rift_bonus() {
        let rift = |affixes: &[&str], rewards| Rift { affixes: affixes.iter().map(|a| a.to_string()).collect(), rewards };
        for (r, added, multiplied) in [
            (rift(&["Tithed", "Unforgiving"], Some(0.4)), 0.4, 1.4),
            (rift(&["Starved", "Bountiful"], Some(0.3)), 0.5, 1.3 * 1.25), // 55%, capped
            (rift(&["Bountiful"], None), 0.25, 1.25),
        ] {
            assert!(close(rift_gear_find(&r), added) && close(rift_multiplier(&r), multiplied), "{r:?}");
            // the lowest of the two at any Gear Find
            for gf in [0.0, 1.0, 4.0] {
                assert!(gf + rift_gear_find(&r) <= boosted_gear_find(gf, rift_multiplier(&r)) + 1e-12);
            }
        }

        let (lieutenant, boss) = (tw([0.017, 0.01, 0.003]), tw([0.904, 0.083, 0.013]));
        for (t, rank) in [(&lieutenant, "Lieutenant"), (&boss, "Boss")] {
            let (a, b) = (gear_drop_odds(t, rank, 3.0), gear_drop_odds(t, rank, boosted_gear_find(3.0, 1.4)));
            assert!(close(b[1], a[1] * 1.4) && close(b[2], a[2] * 1.4), "{rank}");
        }
    }

    #[test]
    fn luck_is_centered() {
        assert!(luck(0, 3.0) < -0.9);
        assert!(luck(8, 1.0) > 0.99);
        assert!(luck(1, 1.0).abs() < 0.4);
        assert!(close(poisson_cdf(0, 1.0), (-1f64).exp()));
    }
}
