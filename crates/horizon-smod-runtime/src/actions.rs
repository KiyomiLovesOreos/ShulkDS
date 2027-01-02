//! Snapshots of world/player state, events dispatched to `.smod` code, and
//! safe actions queued by scripts/Wasm for execution on the game thread.

use crate::ui::ModScreenDef;
use serde::{Deserialize, Serialize};

/// Read-only snapshot of the active player and world state passed into `.smod` callbacks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SmodContext {
    pub player_pos: [f64; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub player_health: f32,
    pub player_max_health: f32,
    pub player_food: i32,
    pub player_sneaking: bool,
    pub player_on_ground: bool,
    /// True while the player is elytra-flying (`fall_flying`).
    pub player_fall_flying: bool,
    pub creative: bool,
    pub held_item: Option<String>,
    pub offheld_item: Option<String>,
    pub held_enchantments: Vec<(String, u8)>,
    pub offheld_enchantments: Vec<(String, u8)>,
    pub held_count: u8,
    pub player_velocity: [f64; 3],
    pub player_jumping: bool,
    /// The acting player's input flags (forward 1, backward 2, left 4, right 8,
    /// jump 16, shift 32, sprint 64), as the server last heard from the client.
    pub player_input: u8,
    pub dimension: String,
    pub biome: String,
    pub world_name: String,
    pub world_time: i64,
    pub day_time: i64,
    pub tick_count: u64,
    /// What the player's crosshair is on (`shulk.player.target()`): `"block"` or `"entity"`.
    pub target_kind: Option<String>,
    /// The target's registry id (`minecraft:stone`, `minecraft:zombie`, ...).
    pub target_id: Option<String>,
    /// The target's translated display name (block name / entity name).
    pub target_name: Option<String>,
    /// The targeted block's position, when the target is a block.
    pub target_pos: Option<[i32; 3]>,
    /// Distance from the player's eyes to the target in blocks.
    pub target_distance: Option<f32>,
    /// A targeted entity's current health, when it is a living mob.
    pub target_health: Option<f32>,
    /// A targeted entity's maximum health, when it is a living mob.
    pub target_max_health: Option<f32>,
    /// The targeted block state's properties (`facing`, `lit`, `age`, ...).
    pub target_properties: Vec<(String, String)>,
    /// Ids of every `.smod` loaded for this client/world (`shulk.mods.has` / `shulk.mods.list`).
    #[serde(default)]
    pub loaded_mods: Vec<String>,
}

/// Optional read-only block lookup callback supplied while dispatching an event.
pub type BlockReader<'a> = &'a dyn Fn(i32, i32, i32) -> String;
/// Optional read-only block state property lookup (`lit` on a campfire, ...).
pub type BlockPropertyReader<'a> = &'a dyn Fn(i32, i32, i32, &str) -> Option<String>;

/// Events dispatched by the game to loaded `.smod` Lua scripts and Wasm modules.
#[derive(Clone, Debug)]
pub enum SmodEvent<'a> {
    Load,
    Tick {
        tick: u64,
    },
    BlockBreak {
        pos: [i32; 3],
        block: &'a str,
        tool: Option<&'a str>,
        sneaking: bool,
    },
    BlockPlace {
        pos: [i32; 3],
        block: &'a str,
    },
    ItemUse {
        item: &'a str,
        count: u8,
        sneaking: bool,
    },
    EntityHurt {
        entity: &'a str,
        amount: f32,
        source: &'a str,
    },
    Command {
        command: &'a str,
        args: &'a [String],
    },
    UiAction {
        mod_id: &'a str,
        action: &'a str,
        value: Option<String>,
    },
    ControllerAction {
        mod_id: &'a str,
        action: &'a str,
    },
}

/// Safe, validated game actions queued by `.smod` code and drained on the game thread.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SmodAction {
    ChatMessage {
        text: String,
    },
    ActionBar {
        text: String,
    },
    SetBlock {
        x: i32,
        y: i32,
        z: i32,
        block: String,
    },
    BreakBlock {
        x: i32,
        y: i32,
        z: i32,
        #[serde(default = "default_true")]
        drop_loot: bool,
    },
    GiveItem {
        item: String,
        #[serde(default = "default_one")]
        count: u8,
    },
    ConsumeHeld {
        #[serde(default = "default_one")]
        count: u8,
    },
    /// Wear the acting hand's stack through ordinary durability (`ItemStack.hurtAndBreak`:
    /// Unbreaking chances, break handling, Mending stays the engine's own repair).
    DamageHeld {
        #[serde(default = "default_one")]
        amount: u8,
        #[serde(default)]
        offhand: bool,
    },
    /// Clear the acting player's fall distance (`fallDistance = 0`), as landing softly would.
    ResetFallDistance,
    PlaySound {
        sound: String,
        #[serde(default = "default_f32_one")]
        volume: f32,
        #[serde(default = "default_f32_one")]
        pitch: f32,
    },
    SpawnParticle {
        particle: String,
        x: f64,
        y: f64,
        z: f64,
        #[serde(default = "default_u32_one")]
        count: u32,
    },
    TeleportPlayer {
        x: f64,
        y: f64,
        z: f64,
    },
    AddPlayerVelocity {
        vx: f64,
        vy: f64,
        vz: f64,
    },
    HealPlayer {
        amount: f32,
    },
    DamagePlayer {
        amount: f32,
    },
    GiveEffect {
        effect: String,
        ticks: u32,
        #[serde(default)]
        amplifier: u8,
    },
    RunCommand {
        command: String,
    },
    Rumble {
        low: f32,
        high: f32,
        duration_ms: u32,
    },
    OpenScreen {
        screen: ModScreenDef,
    },
    CloseScreen,
    /// Turn packs' connected textures (OptiFine CTM, Fusion) on or off for this client.
    SetConnectedTextures {
        enabled: bool,
    },
    /// Elytra Slot: the built-in extra inventory slot that holds a glider beside the chestplate.
    SetElytraSlot {
        enabled: bool,
    },
    /// Carry On: pick up block entities and mobs, carry them and set them back down intact.
    SetCarryOn(CarryOnOptions),
    /// The built-in first-person body (First Person Model): the own model in first person.
    SetFirstPersonBody(FirstPersonBodyOptions),
    /// Do a Barrel Roll flight controls: banked turns and the rolling camera while gliding.
    SetBarrelRoll(BarrelRollOptions),
    /// Elytra Contrails: ribbon trails from elytra wingtips and (cross-mod) paraglider tips.
    SetContrails(ContrailOptions),
    /// AppleSkin: saturation/exhaustion HUD overlay, held-food preview and food tooltips.
    SetAppleSkin(AppleSkinOptions),
    /// Detail Armor Bar Reconstructed: material-coloured armor bar with enchant overlays.
    SetDetailArmorBar(DetailArmorBarOptions),
    /// Yung's Compendium: which of YUNG's structure modules the world smod turns on.
    SetYungsCompendium(YungsCompendiumOptions),
}

/// Options for `shulk.render.set_yungs_compendium`: one switch per YUNG's module
/// carried in the compendium (all default off here; the smod sends its own defaults,
/// everything on but Better Caves).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct YungsCompendiumOptions {
    #[serde(default)]
    pub nether_fortresses: bool,
    #[serde(default)]
    pub dungeons: bool,
    #[serde(default)]
    pub ocean_monuments: bool,
    #[serde(default)]
    pub mineshafts: bool,
    #[serde(default)]
    pub jungle_temples: bool,
    #[serde(default)]
    pub end_island: bool,
    #[serde(default)]
    pub strongholds: bool,
    #[serde(default)]
    pub witch_huts: bool,
    #[serde(default)]
    pub desert_temples: bool,
    #[serde(default)]
    pub bridges: bool,
    #[serde(default)]
    pub extras: bool,
    #[serde(default)]
    pub better_caves: bool,
}

/// Options for `shulk.render.set_carry_on`.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CarryOnOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub blocks: bool,
    #[serde(default = "default_true")]
    pub mobs: bool,
    /// Fraction of the walk speed taken off while carrying (0.0 none .. 0.95).
    #[serde(default = "default_carry_slowdown")]
    pub slowdown: f32,
}

fn default_carry_slowdown() -> f32 {
    0.3
}

/// Options for `shulk.render.set_detail_armor_bar`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DetailArmorBarOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub armor_types: bool,
    #[serde(default = "default_true")]
    pub protection: bool,
    #[serde(default = "default_true")]
    pub thorns: bool,
    #[serde(default = "default_true")]
    pub mending: bool,
    #[serde(default = "default_true")]
    pub empty_bar: bool,
    #[serde(default = "default_true")]
    pub hide_without_armor: bool,
    #[serde(default = "default_true")]
    pub overflow: bool,
    #[serde(default = "default_true")]
    pub durability_alerts: bool,
    /// 0 none, 1 aura, 2 outline, 3 static.
    #[serde(default = "default_dabr_effect")]
    pub effect: u8,
}

fn default_dabr_effect() -> u8 {
    1
}

/// Options for `shulk.render.set_appleskin`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AppleSkinOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub saturation: bool,
    #[serde(default = "default_true")]
    pub tooltip: bool,
    #[serde(default = "default_true")]
    pub held_food: bool,
    #[serde(default = "default_true")]
    pub offhand: bool,
    #[serde(default = "default_true")]
    pub exhaustion: bool,
    #[serde(default = "default_true")]
    pub health: bool,
    #[serde(default = "default_true")]
    pub animations: bool,
    #[serde(default = "default_flash_alpha")]
    pub flash_alpha: f32,
    #[serde(default = "default_appleskin_color")]
    pub color: [f32; 3],
}

fn default_flash_alpha() -> f32 {
    0.65
}

fn default_appleskin_color() -> [f32; 3] {
    [1.0, 0.85, 0.0]
}

/// Options for `shulk.render.set_barrel_roll`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BarrelRollOptions {
    /// Enable the flight controls + camera bank while gliding.
    #[serde(default)]
    pub enabled: bool,
    /// Invert mouse Y in flight.
    #[serde(default)]
    pub invert_y: bool,
    /// Mouse sensitivity multiplier for flight turning (1 = vanilla look speed).
    #[serde(default = "default_turn_scale")]
    pub turn_scale: f32,
    /// How much the world banks per degree turned.
    #[serde(default = "default_bank_strength")]
    pub bank_strength: f32,
    /// Largest bank allowed, degrees.
    #[serde(default = "default_max_bank")]
    pub max_bank: f32,
}

/// Options for `shulk.render.set_contrails`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ContrailOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub elytra: bool,
    #[serde(default = "default_true")]
    pub paraglider: bool,
    #[serde(default = "default_contrail_width")]
    pub width: f32,
    #[serde(default = "default_contrail_lifetime")]
    pub lifetime: f32,
    #[serde(default = "default_contrail_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub glow: bool,
    #[serde(default)]
    pub rainbow: bool,
    #[serde(default = "default_contrail_color")]
    pub color: [f32; 3],
}

fn default_contrail_width() -> f32 {
    0.08
}
fn default_contrail_lifetime() -> f32 {
    2.5
}
fn default_contrail_opacity() -> f32 {
    0.85
}
fn default_contrail_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_turn_scale() -> f32 {
    0.5
}
fn default_bank_strength() -> f32 {
    1.0
}
fn default_max_bank() -> f32 {
    360.0
}

/// Options for `shulk.render.set_first_person_body`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FirstPersonBodyOptions {
    /// Draw the own player body in first person.
    #[serde(default)]
    pub enabled: bool,
    /// How far back the body stands, in blocks (0 = none, 0.15 small, 0.25 normal, 0.35 large).
    #[serde(default = "default_fpb_back")]
    pub back: f32,
    /// Show the body while riding.
    #[serde(default = "default_true")]
    pub riding: bool,
    /// Move further back when looking down.
    #[serde(default = "default_true")]
    pub lean_back: bool,
}

fn default_fpb_back() -> f32 {
    0.25
}

fn default_true() -> bool {
    true
}
fn default_one() -> u8 {
    1
}
fn default_u32_one() -> u32 {
    1
}
fn default_f32_one() -> f32 {
    1.0
}

/// Hard cap on actions a single mod event invocation can queue, preventing spam.
pub const MAX_ACTIONS_PER_CALL: usize = 256;
