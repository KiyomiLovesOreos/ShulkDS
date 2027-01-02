//! Carry On (port of Tschipp/CarryOn): pick up block entities and mobs, carry them in your
//! arms, and set them back down with their contents and state intact.
//!
//! The engine's own built-in feature, switched on by a per-world `.smod` through
//! `shulk.render.set_carry_on({ ... })` (same pattern as the Elytra Slot and Paraglider
//! engine features). The gameplay side lives in `game/carry_on.rs`; this shared module
//! holds the flag the LAN hub and the game loop both read, plus the carried payload and
//! its saved form (`player_extra` under [`SAVE_KEY`]).
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use horizon_core::nbt::{Compound, Tag};

static ENABLED: AtomicBool = AtomicBool::new(false);
static BLOCKS: AtomicBool = AtomicBool::new(true);
static MOBS: AtomicBool = AtomicBool::new(true);
static SLOWDOWN: AtomicU32 = AtomicU32::new(0);

/// The settings, as the world `.smod` sends them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Carry block entities (chests, furnaces, hoppers, ...).
    pub blocks: bool,
    /// Carry mobs.
    pub mobs: bool,
    /// Movement slowdown while carrying, as a fraction of the walk speed taken off
    /// (0.0 = none, 0.3 = 30% slower).
    pub slowdown: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            blocks: true,
            mobs: true,
            slowdown: 0.0,
        }
    }
}

pub fn set_settings(settings: Settings) {
    ENABLED.store(settings.enabled, Ordering::Relaxed);
    BLOCKS.store(settings.blocks, Ordering::Relaxed);
    MOBS.store(settings.mobs, Ordering::Relaxed);
    SLOWDOWN.store(settings.slowdown.max(0.0).to_bits(), Ordering::Relaxed);
}

/// Whether Carry On is on (`shulk.render.set_carry_on(true)`).
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Block entities may be picked up.
pub fn blocks() -> bool {
    enabled() && BLOCKS.load(Ordering::Relaxed)
}

/// Mobs may be picked up.
pub fn mobs() -> bool {
    enabled() && MOBS.load(Ordering::Relaxed)
}

/// The slowdown, in blocks per second, while carrying.
pub fn slowdown() -> f32 {
    f32::from_bits(SLOWDOWN.load(Ordering::Relaxed))
}

/// The player save key the carried payload lives under (`player_extra`).
pub const SAVE_KEY: &str = "ShulkDS:carry_on";

/// What a player is carrying in their arms.
#[derive(Clone, Debug, PartialEq)]
pub enum Carried {
    Block(Box<CarriedBlock>),
    Mob(Box<CarriedMob>),
}

/// A picked-up block: its state, its block entity compound (contents included) and the
/// block's custom name. `entity` is `save::block_entity_encode::encode` output, with the
/// `LootTable`/`LootTableSeed` of an unrolled container written into it when it had one.
#[derive(Clone, Debug, PartialEq)]
pub struct CarriedBlock {
    /// The block state as `entity_nbt::state_to_nbt` writes it: a name, or `{id, properties}`.
    pub state: Tag,
    /// The block entity saved compound, if the block had one.
    pub entity: Option<Tag>,
    /// The block's custom name tag (`World::block_names`).
    pub name: Option<Tag>,
}

/// A picked-up mob: its type id and saved entity compound (`entity_nbt::mob_to_nbt`).
#[derive(Clone, Debug, PartialEq)]
pub struct CarriedMob {
    pub kind: String,
    pub tag: Tag,
}

impl Carried {
    /// The carried state as the sync channel sends it to the owner's client, which draws
    /// the block's or the mob's model from it.
    pub fn to_sync(&self) -> horizon_protocol::carry_on_sync::Carried {
        use horizon_protocol::carry_on_sync as sync;
        match self {
            Carried::Block(b) => sync::Carried::Block {
                state: b.state.clone(),
            },
            Carried::Mob(m) => sync::Carried::Mob {
                kind: m.kind.clone(),
                data: m.tag.clone(),
            },
        }
    }

    /// The carried thing as saved NBT (`player_extra[SAVE_KEY]`).
    pub fn to_nbt(&self) -> Tag {
        let mut map = Compound::new();
        match self {
            Carried::Block(b) => {
                map.insert("carry_on".into(), Tag::String("block".into()));
                map.insert("state".into(), b.state.clone());
                if let Some(entity) = &b.entity {
                    map.insert("entity".into(), entity.clone());
                }
                if let Some(name) = &b.name {
                    map.insert("name".into(), name.clone());
                }
            }
            Carried::Mob(m) => {
                map.insert("carry_on".into(), Tag::String("mob".into()));
                map.insert("id".into(), Tag::String(m.kind.as_str().into()));
                map.insert("tag".into(), m.tag.clone());
            }
        }
        Tag::Compound(map)
    }

    /// Read [`Carried::to_nbt`] back. A payload naming a kind this build does not know is
    /// dropped rather than half-restored.
    pub fn from_nbt(tag: &Tag) -> Option<Self> {
        let kind = match tag.get("carry_on") {
            Some(Tag::String(kind)) => kind.to_string_lossy(),
            _ => return None,
        };
        match kind.as_str() {
            "block" => {
                let state = tag.get("state")?.clone();
                Some(Carried::Block(Box::new(CarriedBlock {
                    state,
                    entity: tag.get("entity").cloned(),
                    name: tag.get("name").cloned(),
                })))
            }
            "mob" => {
                let Tag::String(kind) = tag.get("id")? else {
                    return None;
                };
                let mob = tag.get("tag")?.clone();
                Some(Carried::Mob(Box::new(CarriedMob {
                    kind: kind.to_string_lossy(),
                    tag: mob,
                })))
            }
            _ => None,
        }
    }
}
