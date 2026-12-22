//! Drop chances, ported from the wiki's `gearDropOdds` (wiki.js), and luck maths.
//!
//! Lieutenants and Mini Bosses roll a chance to drop gear at all, multiplied by (1 + Gear Find)
//! and capped at 100%; the split between rarities stays the same. A Boss always drops gear;
//! Gear Find multiplies its Rare and Legendary odds, taken out of the Magic share, and once
//! those two reach 100% together a Boss never drops Magic.
//!
//! Which piece of a rarity drops is decided by the server and isn't published: the chance for
//! one piece assumes every piece of that rarity the monster drops for your class is equally
//! likely. It is an estimate, and the drop log can show whether it holds.

use crate::data::{GameData, TierWeight};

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

/// Rarity odds for one kill of a monster of `rank` in a normal or Dread dungeon.
pub fn rank_odds(data: &GameData, rank: &str, dread: bool, gear_find: f64) -> [f64; 3] {
    let table = if dread { &data.stats.gear_chance.dread } else { &data.stats.gear_chance.normal };
    table.get(rank).map(|t| gear_drop_odds(t, rank, gear_find)).unwrap_or([0.0; 3])
}

/// The estimated chance that one kill of `monster` drops the piece `gear` (an index into the
/// equipment list) for a character of `class`, in `dungeon` (normal or Dread).
pub fn piece_chance(data: &GameData, dungeon: usize, dread: bool, monster: &str, class: &str, gear: usize, gear_find: f64) -> f64 {
    let g = &data.equipment.gear[gear];
    let tier = g.tier();
    if tier > 2 || g.c != class {
        return 0.0;
    }
    let Some(dropper) = data.droppers(dungeon, dread).iter().find(|d| d.monster == monster) else {
        return 0.0;
    };
    if !dropper.gear.contains(&gear) {
        return 0.0;
    }
    let pool = dropper
        .gear
        .iter()
        .filter(|&&i| {
            let o = &data.equipment.gear[i];
            o.c == class && o.tier() == tier
        })
        .count();
    if pool == 0 {
        return 0.0;
    }
    rank_odds(data, &dropper.rank, dread, gear_find)[tier as usize] / pool as f64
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
    fn luck_is_centered() {
        assert!(luck(0, 3.0) < -0.9);
        assert!(luck(8, 1.0) > 0.99);
        assert!(luck(1, 1.0).abs() < 0.4);
        assert!(close(poisson_cdf(0, 1.0), (-1f64).exp()));
    }
}
