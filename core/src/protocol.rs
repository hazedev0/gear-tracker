//! Turns game packets into the events the tracker cares about.
//!
//! Field orders come from a readable FFDec export of the client's LinkUpdater class
//! (`-config autoDeobfuscate=1 -selectclass LinkUpdater`); the handler method is noted on each
//! decoder. Packet ids: ENT_INCREMENTAL_UPDATE = 7, then +1 per `TYPE_ITERATOR++` constant.
//! The login packet (0x14, email + token) is never decoded.

use serde::{Deserialize, Serialize};

use crate::bits::{BitReader, Result};
use crate::net::{ConnId, StreamEvent};

pub mod ids {
    pub const ENT_POWER_CAST: u16 = 0x09;
    pub const ENT_DESTROY: u16 = 0x0D;
    pub const NEWLY_RELEVANT_ENTITY: u16 = 0x0F;
    pub const WELCOME: u16 = 0x10;
    pub const LOGIN_CHARACTER_SELECT: u16 = 0x16;
    pub const ENTER_WORLD: u16 = 0x21;
    pub const GRANT_REWARD: u16 = 0x2A;
    pub const RECEIVE_LOOTDROP: u16 = 0x32;
    pub const RECEIVE_GEAR: u16 = 0x33;
    pub const REQUEST_DOOR_STATE: u16 = 0x41;
    pub const DOOR_STATE: u16 = 0x42;
    /// PKTTYPE_CHAT_STATUS (method_1844): a line of status text. The server also uses it to hand
    /// the client data, marked with a prefix like `RIFT_BANNER`.
    pub const CHAT_STATUS: u16 = 0x44;
    pub const RECV_LEVEL_COMPLETE: u16 = 0x87;
    /// Client: PKTTYPE_UPDATE_EQUIPMENT (WriteUpdateEquipment), a whole gear set put on.
    pub const UPDATE_EQUIPMENT: u16 = 0x30;
    /// Client: const_1029 (WriteUpdateSingleGear), one piece put on or taken off.
    pub const UPDATE_SINGLE_GEAR: u16 = 0x31;
    /// Server (Dungeon Blitz R, not in the original client): the gear the player really wears,
    /// sent with every WELCOME. The WELCOME itself shows the Vanity Set look instead.
    pub const WORN_GEAR: u16 = 0x1C0;
    /// LinkUpdater const_928 (method_1217): an entity's four pets changed.
    pub const PETS_CHANGED: u16 = 0xF1;
}

/// Bit widths from the client (GearType, EntType, Entity, class_64, class_21).
const GEAR_ID_BITS: u32 = 11;
const GEAR_TIER_BITS: u32 = 2;
const CHARM_BITS: u32 = 16;
const DYE_BITS: u32 = 8;
const CHAR_LEVEL_BITS: u32 = 6;
const CHAR_COLOR_BITS: u32 = 24;
const TEAM_BITS: u32 = 2;
/// Entity.BADGUY
pub const TEAM_BAD: u32 = 2;

/// A gear piece: the GearID shared by its Magic/Rare/Legendary versions, plus the tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GearRef {
    pub id: u16,
    /// 0 Magic, 1 Rare, 2 Legendary, 3 Mystic (Game.method_110).
    pub tier: u8,
}

impl GearRef {
    pub fn rarity(&self) -> char {
        ['M', 'R', 'L', 'Y'].get(self.tier as usize).copied().unwrap_or('?')
    }

    /// "4L" -> GearRef { id: 4, tier: 2 }
    pub fn parse(s: &str) -> Option<Self> {
        let (num, r) = s.split_at(s.len().checked_sub(1)?);
        let tier = ['M', 'R', 'L', 'Y'].iter().position(|&c| r.starts_with(c))? as u8;
        Some(Self { id: num.parse().ok()?, tier })
    }
}

/// Written as "4L" (id + rarity letter), which also makes it usable as a JSON map key.
impl std::fmt::Display for GearRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.id, self.rarity())
    }
}

impl Serialize for GearRef {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for GearRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        GearRef::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("bad gear reference {s:?}")))
    }
}

/// Equipment slots in packet order (EntType ARMOR_SLOT = 1 ... SHIELD_SLOT = 6).
pub const SLOTS: [&str; 6] = ["Armor", "Gloves", "Boots", "Hat", "Sword", "Shield"];

/// A worn gear piece and the charms socketed in it (CharmID, 0 = empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct WornGear {
    pub gear: GearRef,
    pub charms: [u16; 3],
}

/// Marks the status text that names a run's Dungeon Rift: this, the map, "|", then the text the
/// client puts on the entry banner. Every player in the run gets it as the map loads, and only in
/// a real Rift. The similar `[[RiftMode]]` is only the player's own switch (the party leader's
/// decides), and `[[RiftRules]]` also comes in Dread runs without a Rift.
const RIFT_BANNER: &str = "[[RiftBanner]]";

/// The Dungeon Rift of a run, as its entry banner names it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rift {
    /// e.g. "Starved", "Bountiful"
    pub affixes: Vec<String>,
    /// the total reward bonus (0.3 = +30%); None when the banner's text doesn't say
    pub rewards: Option<f64>,
}

impl Rift {
    /// "Rift: HP +30%, DMG +20%, Starved, Bountiful - Rewards +30%" (recorded 2026-12-23).
    fn parse(text: &str) -> Self {
        let (list, rewards) = match text.rsplit_once("Rewards") {
            Some((list, r)) => (list.trim_end().trim_end_matches('-'), r.trim().trim_start_matches('+').trim_end_matches('%').parse::<f64>().ok()),
            None => (text, None),
        };
        let affixes = list.trim().trim_start_matches("Rift:").split(',').map(str::trim);
        Self {
            // "HP +30%" and "DMG +20%" are what every Rift does to the monsters
            affixes: affixes.filter(|a| !a.is_empty() && !a.contains('%')).map(str::to_string).collect(),
            rewards: rewards.filter(|r| r.is_finite() && *r >= 0.0).map(|r| r / 100.0),
        }
    }
}

/// PetID bits (class_7.const_19) and pet level bits (class_7.const_75).
const PET_ID_BITS: u32 = 7;
const PET_LEVEL_BITS: u32 = 6;

/// A pet with its level (PetID as in 17_PetTypes.xml).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Pet {
    pub kind: u16,
    pub level: u32,
}

/// A pet the player owns. `copy` tells apart two pets of the same kind (class_87.var_670).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct OwnedPet {
    pub kind: u16,
    pub level: u32,
    pub copy: u32,
}

/// A pet named by kind and copy, as WELCOME names the pets in the slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PetKey {
    pub kind: u16,
    pub copy: u32,
}

/// The pets in WELCOME. The game adds pet bonuses (Gear / Gold Find) from the active pet and
/// the three resting pets (Entity.totalMods).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WelcomePets {
    /// Every pet owned; only with the full data block (login).
    pub owned: Option<Vec<OwnedPet>>,
    /// The three resting slots; only with the full data block.
    pub resting: Option<[Option<PetKey>; 3]>,
    /// The active pet (None: no pet out).
    pub active: Option<PetKey>,
    /// The potion in effect (ConsumableID, 0 = none).
    #[serde(default)]
    pub potion: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum Event {
    /// The client opened a new connection to the game server (login or a map load).
    ConnectionOpened { conn: ConnId },
    /// Part of a connection was not captured; events from it stop until the next one.
    CaptureGap { conn: ConnId },
    /// The game talks to a server address the capture didn't know: followed from now on.
    ServerFound { ip: String, host: String },
    CharacterSelected { name: String },
    /// ENTER_WORLD: the map that is loading. Dread versions end in "Hard".
    /// The server moved us to `map`; the game connects to `host`:`port` for it.
    MapEntered { ent_id: u32, map: String, host: String, port: u32 },
    /// WELCOME: the player's character. `inventory` is only sent with the full data block.
    CharacterLoaded {
        ent_id: u32,
        name: String,
        class: Option<String>,
        level: u32,
        /// One entry per slot in `SLOTS` order.
        worn: Vec<Option<WornGear>>,
        inventory: Option<Vec<GearRef>>,
        /// The inventory's pieces that have charms, with them (charm slots as `Charm` bits).
        #[serde(skip_serializing_if = "Vec::is_empty")]
        charmed: Vec<WornGear>,
        /// None when the end of the packet didn't decode.
        pets: Option<WelcomePets>,
    },
    /// An entity's pets changed (0xF1): the active pet and the three resting ones.
    PetsChanged { ent_id: u32, active: Option<Pet>, resting: [Option<Pet>; 3] },
    EntitySpawned { ent_id: u32, ent_type: String, team: u32, player: bool },
    /// The player changed worn gear (sent by the game client). The game's own packets show the
    /// Vanity Set look as the worn gear; these name the gear really worn. One entry per slot in
    /// `SLOTS` order: None = this slot didn't change, Some(0) = emptied, Some(id) = GearID put on.
    GearEquipped { ent_id: u32, slots: [Option<u16>; 6] },
    /// The gear the player really wears, sent by the server with every map load (packet 0x1C0):
    /// one piece per slot in `SLOTS` order, GearID 0 = empty, with its charms. The `tier` is the
    /// packet's 2-bit field before the charms, which is not the rarity (pieces owned Legendary
    /// came as 1 and 0): use the rarity owned.
    WornGearSent { slots: [WornGear; 6] },
    /// An entity used a power. In dungeons the monsters are run by one player's game (the
    /// "master client"), which sends their casts up; casts are how a dead monster is recognised.
    PowerCast { ent_id: u32, power_id: u32 },
    /// An entity is gone (ENT_DESTROY 0x0D). For a monster: it died. The game running it sends
    /// this up; the server passes it on to the rest of the party, so it also tells us about
    /// monsters another player's game was running.
    EntityDestroyed { ent_id: u32 },
    /// GRANT_REWARD, sent by the master client when a monster dies, once per player who fought
    /// it. The client rolls the drop chance itself and sends the player's find multipliers.
    MonsterKilled {
        player_id: u32,
        monster_id: u32,
        /// the client's own "item drop" roll
        gear_roll: bool,
        /// 1 + the player's Gear Find for monsters that can drop gear; exactly 1 for those that can't
        gear_mult: f32,
        /// ExpMult x a pet-level factor (0 without a pet)
        pet_xp: u32,
        /// gold for the player: ceil(base x (1 + Gold Find)), base random per kill
        #[serde(default)]
        gold: u32,
    },
    /// Gear lying on the ground for this player.
    GearDropped { loot_id: u32, gear: GearRef },
    /// Gear added to the inventory.
    GearReceived { gear: GearRef },
    /// The client asked about a door (sent for doors in range when a map loads or the player nears them).
    DoorRequested { door_id: u32 },
    /// Where a door leads, e.g. "SRN_Mission5Hard".
    DoorState { door_id: u32, state: u32, target_map: Option<String> },
    LevelCompleted { rank: u32 },
    /// The Dungeon Rift of the run on `map` (None: the server cleared the banner).
    RiftSent { map: String, rift: Option<Rift> },
    /// A packet that should have decoded but did not (layout drift after a game update).
    DecodeError { id: u16, from_server: bool, error: String },
}

pub fn decode(ev: &StreamEvent) -> Option<Event> {
    match ev {
        StreamEvent::Opened { conn } => Some(Event::ConnectionOpened { conn: *conn }),
        StreamEvent::Lost { conn } => Some(Event::CaptureGap { conn: *conn }),
        StreamEvent::Closed { .. } => None,
        StreamEvent::Packet { from_server, id, payload, .. } => {
            let mut r = BitReader::new(payload);
            let result = if *from_server { decode_down(*id, &mut r) } else { decode_up(*id, &mut r) };
            match result {
                Ok(e) => e,
                Err(err) => Some(Event::DecodeError { id: *id, from_server: *from_server, error: err.to_string() }),
            }
        }
    }
}

fn decode_up(id: u16, r: &mut BitReader) -> Result<Option<Event>> {
    Ok(match id {
        ids::LOGIN_CHARACTER_SELECT => Some(Event::CharacterSelected { name: r.string()? }),
        ids::REQUEST_DOOR_STATE => Some(Event::DoorRequested { door_id: r.uint()? }),
        ids::ENT_POWER_CAST => Some(decode_power_cast(r)?),
        ids::ENT_DESTROY => Some(Event::EntityDestroyed { ent_id: r.uint()? }),
        ids::GRANT_REWARD => Some(decode_grant_reward(r)?),
        ids::UPDATE_SINGLE_GEAR => {
            let ent_id = r.uint()?;
            let slot = r.small_uint()? as usize; // EntType ARMOR_SLOT = 1 ... SHIELD_SLOT = 6
            let gear = r.bits(GEAR_ID_BITS)? as u16;
            let mut slots = [None; 6];
            if (1..=6).contains(&slot) {
                slots[slot - 1] = Some(gear);
            }
            Some(Event::GearEquipped { ent_id, slots })
        }
        ids::UPDATE_EQUIPMENT => {
            let ent_id = r.uint()?;
            let mut slots = [None; 6];
            for s in slots.iter_mut() {
                if r.bool()? {
                    *s = Some(r.bits(GEAR_ID_BITS)? as u16);
                }
            }
            Some(Event::GearEquipped { ent_id, slots })
        }
        _ => None,
    })
}

fn decode_down(id: u16, r: &mut BitReader) -> Result<Option<Event>> {
    Ok(match id {
        // casts of monsters run by another player's game, relayed by the server
        ids::ENT_POWER_CAST => Some(decode_power_cast(r)?),
        // LinkUpdater.method_1018: entity id, then a flag
        ids::ENT_DESTROY => Some(Event::EntityDestroyed { ent_id: r.uint()? }),
        ids::NEWLY_RELEVANT_ENTITY => Some(decode_newly_relevant_entity(r)?),
        ids::WELCOME => Some(decode_welcome(r)?),
        ids::ENTER_WORLD => Some(decode_enter_world(r)?),
        ids::RECEIVE_LOOTDROP => decode_lootdrop(r)?,
        ids::RECEIVE_GEAR => {
            // method_1612 -> GainNewGear
            let gear = GearRef { id: r.bits(GEAR_ID_BITS)? as u16, tier: r.bits(GEAR_TIER_BITS)? as u8 };
            Some(Event::GearReceived { gear })
        }
        ids::DOOR_STATE => Some(decode_door_state(r)?),
        // Other status text isn't ours to read (some of it is chat), so it's not an error either.
        ids::CHAT_STATUS => r.string().ok().and_then(|s| {
            let (map, text) = s.strip_prefix(RIFT_BANNER)?.split_once('|')?;
            Some(Event::RiftSent { map: map.to_string(), rift: (!text.trim().is_empty()).then(|| Rift::parse(text)) })
        }),
        // method_1145: rank (class_119.const_228 = 4 bits), then seven counters
        ids::RECV_LEVEL_COMPLETE => Some(Event::LevelCompleted { rank: r.bits(4)? }),
        ids::WORN_GEAR => Some(decode_worn_gear(r)?),
        ids::PETS_CHANGED => {
            let ent_id = r.uint()?;
            let mut pets = [None; 4];
            for p in pets.iter_mut() {
                let kind = r.bits(PET_ID_BITS)? as u16;
                let level = r.bits(PET_LEVEL_BITS)?;
                *p = (kind != 0).then_some(Pet { kind, level });
            }
            Some(Event::PetsChanged { ent_id, active: pets[0], resting: [pets[1], pets[2], pets[3]] })
        }
        _ => None,
    })
}

/// Packet 0x1C0: 68 bits not decoded yet (the same in every copy for one character), the six
/// GearIDs, then per slot a 2-bit field (not the rarity), three 16-bit charm slots and two
/// dyes. Recorded 2026-12-20: 458, 284, 1087, 918, 90, 453 with fields 2, 1, 1, 0, 2, 0.
fn decode_worn_gear(r: &mut BitReader) -> Result<Event> {
    r.skip(68)?;
    let mut slots = [WornGear { gear: GearRef { id: 0, tier: 0 }, charms: [0; 3] }; 6];
    for s in slots.iter_mut() {
        s.gear.id = r.bits(GEAR_ID_BITS)? as u16;
    }
    for s in slots.iter_mut() {
        s.gear.tier = r.bits(GEAR_TIER_BITS)? as u8;
        for c in s.charms.iter_mut() {
            *c = r.bits(CHARM_BITS)? as u16;
        }
        r.skip((2 * DYE_BITS) as usize)?;
    }
    Ok(Event::WornGearSent { slots })
}

/// A charm slot's 16 bits (class_64): the CharmID in the low 9 bits, then a secondary charm
/// type (5 bits, an index into Trog, Infernal, Undead, ...) and its rarity (2 bits: none, R, L).
/// "Infinite Diamond of Wealth" is 0x8637: Infinite Diamond (55) with Undead at Legendary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charm {
    pub id: u16,
    pub secondary: u8,
    pub secondary_rarity: u8,
}

impl Charm {
    pub fn from_bits(v: u16) -> Charm {
        Charm { id: v & 0x1FF, secondary: ((v >> 9) & 0x1F) as u8, secondary_rarity: (v >> 14) as u8 }
    }
}

/// method_672: a worn gear piece with its three charms and two dyes.
fn read_worn_gear(r: &mut BitReader) -> Result<WornGear> {
    let gear = GearRef { id: r.bits(GEAR_ID_BITS)? as u16, tier: r.bits(GEAR_TIER_BITS)? as u8 };
    let charms = [r.bits(CHARM_BITS)? as u16, r.bits(CHARM_BITS)? as u16, r.bits(CHARM_BITS)? as u16];
    r.skip((2 * DYE_BITS) as usize)?;
    Ok(WornGear { gear, charms })
}

/// WELCOME 0x10 (method_1379). Only the start is decoded: the character, its look and worn
/// gear (method_870) and, with the full data flag, the gear inventory.
fn decode_welcome(r: &mut BitReader) -> Result<Event> {
    let ent_id = r.uint()?;
    r.uint()?;
    r.bits(2)?;
    r.uint()?;
    let name = r.string()?;
    let mut class = None;
    let mut worn = vec![None; SLOTS.len()];
    if r.bits(1)? == 1 {
        class = Some(r.string()?);
        for _ in 0..5 {
            r.string()?;
        }
        r.skip(4 * CHAR_COLOR_BITS as usize)?;
        for slot in worn.iter_mut() {
            if r.bool()? {
                *slot = Some(read_worn_gear(r)?);
            }
        }
    }
    let level = r.bits(CHAR_LEVEL_BITS)?;
    for _ in 0..5 {
        r.uint()?;
    }
    r.bool()?;
    if r.bool()? {
        r.uint()?;
    }
    if r.bool()? {
        r.sint()?;
        r.sint()?;
    }
    let mut inventory = None;
    let mut charmed = Vec::new();
    if r.bool()? {
        let count = r.bits(GEAR_ID_BITS)?;
        let mut items = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let gear = GearRef { id: r.bits(GEAR_ID_BITS)? as u16, tier: r.bits(GEAR_TIER_BITS)? as u8 };
            if r.bool()? {
                let mut charms = [0u16; 3];
                for c in charms.iter_mut() {
                    if r.bool()? {
                        *c = r.bits(CHARM_BITS)? as u16;
                    }
                }
                if charms != [0; 3] {
                    charmed.push(WornGear { gear, charms });
                }
                for _ in 0..2 {
                    if r.bool()? {
                        r.bits(DYE_BITS)?;
                    }
                }
            }
            items.push(gear);
        }
        inventory = Some(items);
    }
    let pets = if inventory.is_some() {
        read_full_block_pets(r, &worn)
    } else {
        read_tail(r, &worn).map(|(active, potion)| WelcomePets { owned: None, resting: None, active, potion })
    };
    Ok(Event::CharacterLoaded { ent_id, name, class, level, worn, inventory, charmed, pets })
}

/// Ability nodes (class_118.const_43); each sent is a 6-bit node id and its points in 3 bits
/// (class_118.method_277, whose decompiled form reads as 1-3 bits by node size, but real
/// packets use 3 for every node).
const ABILITY_NODES: usize = 27;

/// The part of WELCOME after the full data block (method_1379, sent on every map load):
/// class, ability nodes, worn gear ids, then mount, active pet kind and copy (method_1829), and
/// the potion in effect (mCurrPotion). Checks the gear ids against `worn`, so a wrong start
/// position is caught.
fn read_tail(r: &mut BitReader, worn: &[Option<WornGear>]) -> Option<(Option<PetKey>, u32)> {
    let class = r.bits(4).ok()?; // Game.const_209
    if r.bool().ok()? && class != 0 {
        for _ in 0..ABILITY_NODES {
            if r.bool().ok()? {
                r.bits(6 + 3).ok()?; // class_118.const_127 + points
            }
        }
    }
    for w in worn {
        let id = if r.bool().ok()? { Some(r.bits(GEAR_ID_BITS).ok()? as u16) } else { None };
        if id != w.map(|w| w.gear.id) {
            return None;
        }
    }
    r.uint().ok()?; // mount
    let kind = r.uint().ok()?;
    let copy = r.uint().ok()?;
    let potion = r.uint().ok()?;
    if kind >= 1 << PET_ID_BITS || potion > 1000 {
        return None;
    }
    Some(((kind != 0).then_some(PetKey { kind: kind as u16, copy }), potion))
}

/// The pets in the full data block, after the gear inventory: gear sets, key binds, mounts and
/// the owned pets decode in order. The resting slots come after missions, friends and other
/// records that need more game data to walk, so they're found by trying each bit position:
/// three slots naming owned pets, then what follows them up to the tail, whose worn gear ids
/// must match.
fn read_full_block_pets(r: &mut BitReader, worn: &[Option<WornGear>]) -> Option<WelcomePets> {
    // The count of gear sets: 5 bits in real packets (GearType.const_348 reads as 3 or 4 in
    // the decompiled client); the others are kept as fallbacks.
    for set_bits in [5, 4, 3] {
        let mut r = r.clone();
        let Some(owned) = read_owned_pets(&mut r, set_bits) else { continue };
        if let Some(found) = find_pet_slots(&r, worn, &owned) {
            return Some(WelcomePets { owned: Some(owned), resting: Some(found.0), active: found.1, potion: found.2 });
        }
    }
    None
}

fn read_owned_pets(r: &mut BitReader, set_bits: u32) -> Option<Vec<OwnedPet>> {
    let sets = r.bits(set_bits).ok()?;
    for _ in 0..sets {
        r.string().ok()?;
        r.skip(6 * GEAR_ID_BITS as usize).ok()?;
    }
    if r.bool().ok()? {
        for _ in 0..26 {
            // Game.const_79 key binds, BitStream.method_1414
            if r.bool().ok()? {
                r.bits(8).ok()?;
            }
        }
    }
    let mounts = r.uint().ok()?;
    if mounts > 1000 {
        return None;
    }
    for _ in 0..mounts {
        r.uint().ok()?;
    }
    let count = r.uint().ok()?;
    if count > 1000 {
        return None;
    }
    let mut owned = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let kind = r.bits(PET_ID_BITS).ok()? as u16;
        let level = r.bits(PET_LEVEL_BITS).ok()?;
        r.uint().ok()?; // xp
        let copy = r.uint().ok()?;
        if kind == 0 || level == 0 {
            return None;
        }
        owned.push(OwnedPet { kind, level, copy });
    }
    Some(owned)
}

type PetSlots = ([Option<PetKey>; 3], Option<PetKey>, u32);

fn find_pet_slots(from: &BitReader, worn: &[Option<WornGear>], owned: &[OwnedPet]) -> Option<PetSlots> {
    let is_owned = |k: &PetKey| owned.iter().any(|o| o.kind == k.kind && o.copy == k.copy);
    let total = from.remaining();
    for skip in 0..total {
        let mut r = from.clone();
        if r.skip(skip).is_err() {
            break;
        }
        let Some(found) = try_pet_slots(&mut r, worn, &is_owned, !owned.is_empty()) else { continue };
        return Some(found);
    }
    None
}

fn try_pet_slots(r: &mut BitReader, worn: &[Option<WornGear>], is_owned: &dyn Fn(&PetKey) -> bool, has_pets: bool) -> Option<PetSlots> {
    let mut resting = [None; 3];
    for slot in resting.iter_mut() {
        if r.bool().ok()? {
            let k = PetKey { kind: r.bits(PET_ID_BITS).ok()? as u16, copy: r.uint().ok()? };
            if !is_owned(&k) {
                return None;
            }
            *slot = Some(k);
        }
    }
    if resting.iter().all(|s| s.is_none()) && has_pets {
        // three empty slots are three zero bits: too easy to find by chance
        return None;
    }
    if r.bool().ok()? {
        // the pet in training (method_1548): kind, copy, end time
        let k = PetKey { kind: r.bits(PET_ID_BITS).ok()? as u16, copy: r.uint().ok()? };
        r.uint().ok()?;
        if !is_owned(&k) {
            return None;
        }
    }
    for _ in 0..4 {
        r.string().ok()?; // news (mNewsData)
    }
    r.uint().ok()?;
    let (active, potion) = read_tail(r, worn)?;
    if active.is_some_and(|k| !is_owned(&k)) {
        return None;
    }
    Some((resting, active, potion))
}

/// ENTER_WORLD 0x21 (method_1602): the game server to join and the map to load.
fn decode_enter_world(r: &mut BitReader) -> Result<Event> {
    let ent_id = r.uint()?;
    r.uint()?;
    r.string()?; // door map
    if r.bool()? {
        r.uint()?;
        r.uint()?;
    }
    let host = r.string()?;
    let port = r.uint()?;
    r.string()?; // level swf
    r.bits(CHAR_LEVEL_BITS)?;
    r.bits(CHAR_LEVEL_BITS)?;
    let map = r.string()?;
    Ok(Event::MapEntered { ent_id, map, host, port })
}

/// NEWLY_RELEVANT_ENTITY 0x0F (method_1615).
fn decode_newly_relevant_entity(r: &mut BitReader) -> Result<Event> {
    let ent_id = r.uint()?;
    let ent_type = r.string()?;
    r.sint()?;
    r.sint()?;
    r.sint()?;
    let team = r.bits(TEAM_BITS)?;
    let player = r.bool()?;
    Ok(Event::EntitySpawned { ent_id, ent_type, team, player })
}

/// ENT_POWER_CAST 0x09 (written in LinkUpdater near `new Packet(PKTTYPE_ENT_POWER_CAST)`,
/// read by method_1180): caster id, power id, then targeting details.
fn decode_power_cast(r: &mut BitReader) -> Result<Event> {
    Ok(Event::PowerCast { ent_id: r.uint()?, power_id: r.uint()? })
}

/// GRANT_REWARD 0x2A (Entity.method_1944, called from Entity.method_1727 when a monster dies).
fn decode_grant_reward(r: &mut BitReader) -> Result<Event> {
    let player_id = r.uint()?;
    let monster_id = r.uint()?;
    let gear_roll = r.bool()?;
    let gear_mult = f32::from_bits(r.bits(32)?); // BitStream.method_1214: ByteArray.writeFloat
    r.bool()?; // material roll
    r.bits(32)?; // 1 + Material Find
    r.bool()?;
    r.bool()?;
    r.uint()?; // xp
    let pet_xp = r.uint()?;
    r.uint()?;
    // Entity.method_1727: ceil((base + random up to 2 x base) x (1 + Gold Find))
    let gold = r.uint().unwrap_or(0);
    Ok(Event::MonsterKilled { player_id, monster_id, gear_roll, gear_mult, pet_xp, gold })
}

/// RECEIVE_LOOTDROP 0x32 (method_1191): only the gear branch matters here.
fn decode_lootdrop(r: &mut BitReader) -> Result<Option<Event>> {
    let loot_id = r.uint()?;
    r.sint()?;
    r.sint()?;
    if !r.bool()? {
        return Ok(None);
    }
    let id = r.bits(GEAR_ID_BITS)? as u16;
    // The client's code reads the tier with the gear id width (11 bits), but the server sends 2:
    // seen on a real drop (session2: "260M" in a 10-byte packet, no room for 11).
    let tier = r.bits(GEAR_TIER_BITS)? as u8;
    Ok(Some(Event::GearDropped { loot_id, gear: GearRef { id, tier } }))
}

/// DOOR_STATE 0x42 (method_1635): the answer to REQUEST_DOOR_STATE.
fn decode_door_state(r: &mut BitReader) -> Result<Event> {
    let door_id = r.uint()?;
    let state = r.small_uint()?;
    // Door.DOORSTATE_CLOSED (0) carries nothing else.
    let target_map = if state != 0 { Some(r.string()?) } else { None };
    Ok(Event::DoorState { door_id, state, target_map })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes bits the way the client's Packet class does (MSB first).
    #[derive(Default)]
    struct W {
        bits: Vec<bool>,
    }

    impl W {
        fn bits(&mut self, v: u32, n: u32) -> &mut Self {
            for i in (0..n).rev() {
                self.bits.push(i < 32 && (v >> i) & 1 == 1);
            }
            self
        }
        fn bool(&mut self, b: bool) -> &mut Self {
            self.bits(b as u32, 1)
        }
        fn uint(&mut self, v: u32) -> &mut Self {
            let mut p = 0;
            while p < 15 && ((v as u64) >> ((p + 1) * 2)) != 0 {
                p += 1;
            }
            self.bits(p, 4).bits(v, (p + 1) * 2)
        }
        fn string(&mut self, s: &str) -> &mut Self {
            self.bits(s.len() as u32, 16);
            for b in s.bytes() {
                self.bits(b as u32, 8);
            }
            self
        }
        fn bytes(&self) -> Vec<u8> {
            let mut out = vec![0u8; self.bits.len().div_ceil(8)];
            for (i, b) in self.bits.iter().enumerate() {
                if *b {
                    out[i / 8] |= 0x80 >> (i % 8);
                }
            }
            out
        }
    }

    fn welcome_start(w: &mut W, worn: &[Option<u16>; 6]) {
        w.uint(7).uint(1).bits(0, 2).uint(0).string("Haze");
        w.bool(true).string("Paladin");
        for _ in 0..5 {
            w.string("");
        }
        w.bits(0, 4 * CHAR_COLOR_BITS);
        for g in worn {
            w.bool(g.is_some());
            if let Some(id) = g {
                w.bits(*id as u32, GEAR_ID_BITS).bits(2, GEAR_TIER_BITS).bits(93, 16).bits(93, 16).bits(93, 16).bits(0, 16);
            }
        }
        w.bits(49, CHAR_LEVEL_BITS);
        for _ in 0..5 {
            w.uint(0);
        }
        w.bool(false).bool(false).bool(false);
    }

    fn tail(w: &mut W, worn: &[Option<u16>; 6], pet: (u32, u32)) {
        w.bits(2, 4).bool(true);
        for i in 0..ABILITY_NODES {
            w.bool(i % 4 == 0);
            if i % 4 == 0 {
                w.bits(5, 6).bits(1, 3);
            }
        }
        for g in worn {
            w.bool(g.is_some());
            if let Some(id) = g {
                w.bits(*id as u32, GEAR_ID_BITS);
            }
        }
        w.uint(3).uint(pet.0).uint(pet.1).uint(13).uint(0).uint(0);
    }

    fn decode_welcome_bytes(payload: Vec<u8>) -> Event {
        decode(&StreamEvent::Packet { conn: 1, from_server: true, ts: 0.0, id: ids::WELCOME, payload }).unwrap()
    }

    const WORN: [Option<u16>; 6] = [Some(1180), Some(1181), Some(1182), Some(1179), Some(625), None];

    #[test]
    fn welcome_map_load_names_active_pet() {
        let mut w = W::default();
        welcome_start(&mut w, &WORN);
        w.bool(false); // no full data block
        tail(&mut w, &WORN, (65, 2));
        let Event::CharacterLoaded { pets, .. } = decode_welcome_bytes(w.bytes()) else { panic!() };
        assert_eq!(pets, Some(WelcomePets { owned: None, resting: None, active: Some(PetKey { kind: 65, copy: 2 }), potion: 13 }));
    }

    #[test]
    fn welcome_with_other_gear_has_no_pets() {
        let mut w = W::default();
        welcome_start(&mut w, &WORN);
        w.bool(false);
        let other = [Some(1), Some(1181), Some(1182), Some(1179), Some(625), None];
        tail(&mut w, &other, (65, 2));
        let Event::CharacterLoaded { pets, .. } = decode_welcome_bytes(w.bytes()) else { panic!() };
        assert_eq!(pets, None);
    }

    #[test]
    fn welcome_login_finds_resting_pets() {
        let mut w = W::default();
        welcome_start(&mut w, &WORN);
        w.bool(true);
        w.bits(1, GEAR_ID_BITS).bits(1180, GEAR_ID_BITS).bits(2, GEAR_TIER_BITS).bool(false); // inventory
        w.bits(1, 4).string("Set 1");
        for _ in 0..6 {
            w.bits(1180, GEAR_ID_BITS);
        }
        w.bool(true);
        for i in 0..26 {
            w.bool(i < 3);
            if i < 3 {
                w.bits(65 + i, 8);
            }
        }
        w.uint(1).uint(4); // mounts
        let owned = [(65, 20, 1), (66, 19, 1), (1, 12, 1), (15, 20, 1), (15, 5, 2)];
        w.uint(owned.len() as u32);
        for (k, l, c) in owned {
            w.bits(k, PET_ID_BITS).bits(l, PET_LEVEL_BITS).uint(1234).uint(c);
        }
        // charms, materials, lockboxes ... missions, friends: stand-in noise the scan must skip
        for i in 0..300u32 {
            w.bits(i.wrapping_mul(2654435761) >> 7, 13);
        }
        w.bool(true).bits(1, 3).uint(5); // egg
        w.bits(0, 3).uint(0);
        for (k, c) in [(66, 1), (1, 1), (15, 1)] {
            w.bool(true).bits(k, PET_ID_BITS).uint(c);
        }
        w.bool(false);
        for s in ["news", "", "x", "y"] {
            w.string(s);
        }
        w.uint(9);
        tail(&mut w, &WORN, (65, 1));
        let Event::CharacterLoaded { pets, .. } = decode_welcome_bytes(w.bytes()) else { panic!() };
        let pets = pets.expect("pets");
        assert_eq!(pets.owned.as_ref().map(Vec::len), Some(5));
        assert_eq!(pets.resting, Some([Some(PetKey { kind: 66, copy: 1 }), Some(PetKey { kind: 1, copy: 1 }), Some(PetKey { kind: 15, copy: 1 })]));
        assert_eq!(pets.active, Some(PetKey { kind: 65, copy: 1 }));
        assert_eq!(pets.potion, 13);
    }

    #[test]
    fn shield_put_on() {
        // recorded: Meylour's Haven (GearID 453) into the shield slot
        let payload = vec![0x75, 0x90, 0xa2, 0xc7, 0x14];
        let e = decode(&StreamEvent::Packet { conn: 1, from_server: false, ts: 0.0, id: ids::UPDATE_SINGLE_GEAR, payload }).unwrap();
        let Event::GearEquipped { slots, .. } = e else { panic!("{e:?}") };
        assert_eq!(slots, [None, None, None, None, None, Some(453)]);
    }

    fn status(text: &str) -> Option<Event> {
        let mut w = W::default();
        w.string(text);
        decode(&StreamEvent::Packet { conn: 1, from_server: true, ts: 0.0, id: ids::CHAT_STATUS, payload: w.bytes() })
    }

    #[test]
    fn rift_banner() {
        // recorded 2026-12-23
        for (text, affixes, rewards) in [
            ("[[RiftBanner]]OMM_Mission2Hard|Rift: HP +30%, DMG +20%, Starved, Bountiful - Rewards +30%", ["Starved", "Bountiful"], 0.3),
            ("[[RiftBanner]]OMM_Mission2Hard|Rift: HP +30%, DMG +20%, Tithed, Unforgiving - Rewards +40%", ["Tithed", "Unforgiving"], 0.4),
        ] {
            let Some(Event::RiftSent { map, rift: Some(rift) }) = status(text) else { panic!("{text}") };
            assert_eq!(map, "OMM_Mission2Hard");
            assert_eq!(rift.affixes, affixes);
            assert!((rift.rewards.unwrap() - rewards).abs() < 1e-9);
        }
        // a text that changed: the affixes still count, the bonus is unknown rather than wrong
        let Some(Event::RiftSent { rift: Some(rift), .. }) = status("[[RiftBanner]]M|Rift: Bountiful") else { panic!() };
        assert_eq!(rift, Rift { affixes: vec!["Bountiful".into()], rewards: None });
        assert!(matches!(status("[[RiftBanner]]M|"), Some(Event::RiftSent { rift: None, .. })));
    }

    #[test]
    fn other_status_text_is_no_rift() {
        // recorded in runs without a Rift
        for text in ["[[RiftMode]]on|locked", "[[RiftRules]]OMM_Mission2Hard|", "Rift mode off."] {
            assert!(status(text).is_none(), "{text}");
        }
    }

    #[test]
    fn worn_gear_sent() {
        // recorded at login (2026-12-20); the gear really worn under a Vanity Set look
        let payload = hex("64e49d93d26d3885b3944721fb960b4716005d005d005d000040174017218dc0001005d005d005d000000174017401740002005d005d005d0000000000000000000000");
        let e = decode(&StreamEvent::Packet { conn: 1, from_server: true, ts: 0.0, id: ids::WORN_GEAR, payload }).unwrap();
        let Event::WornGearSent { slots } = e else { panic!("{e:?}") };
        let got: Vec<(u16, u8)> = slots.iter().map(|g| (g.gear.id, g.gear.tier)).collect();
        assert_eq!(got, [(458, 2), (284, 1), (1087, 1), (918, 0), (90, 2), (453, 0)]);
        let charms: Vec<[u16; 3]> = slots.iter().map(|g| g.charms).collect();
        assert_eq!(charms, [[93, 93, 93], [93, 92, 0x8637], [93, 93, 93], [93, 93, 93], [93, 93, 93], [0, 0, 0]]);
        assert_eq!(Charm::from_bits(0x8637), Charm { id: 55, secondary: 3, secondary_rarity: 2 });
        assert_eq!(Charm::from_bits(93), Charm { id: 93, secondary: 0, secondary_rarity: 0 });
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn pets_changed() {
        let mut w = W::default();
        w.uint(7);
        for (k, l) in [(65, 20), (0, 0), (15, 3), (1, 20)] {
            w.bits(k, PET_ID_BITS).bits(l, PET_LEVEL_BITS);
        }
        let e = decode(&StreamEvent::Packet { conn: 1, from_server: true, ts: 0.0, id: ids::PETS_CHANGED, payload: w.bytes() }).unwrap();
        let Event::PetsChanged { ent_id, active, resting } = e else { panic!("{e:?}") };
        assert_eq!(ent_id, 7);
        assert_eq!(active, Some(Pet { kind: 65, level: 20 }));
        assert_eq!(resting, [None, Some(Pet { kind: 15, level: 3 }), Some(Pet { kind: 1, level: 20 })]);
    }
}
