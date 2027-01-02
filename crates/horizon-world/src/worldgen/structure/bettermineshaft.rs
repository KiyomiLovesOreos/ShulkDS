//! YUNG's Better Mineshafts: the `bettermineshafts:mineshaft` structure's
//! procedural pieces (`BetterMineshaftStructure`, `BetterMineshaftGenerator`,
//! `BetterMineshaftPiece` and its eleven subclasses).
//!
//! The generator builds the same piece graph from the same draws as the mod's
//! `addChildren`: collision checks over the pieces added so far, depth-first
//! `addChildren` on every piece as soon as it is added. Each piece's
//! `postProcess` runs the same fills, decorations and draws in the same order.
//! Everything the engine cannot reproduce exactly is commented `Approximation`.
use super::{
    legacy::{self, LegacyPiece, PieceContext, PieceFrame, Result},
    StructureResources,
};
use crate::{
    fluid::FluidKind,
    heightmap::HeightmapType,
    registry::{BlockStateId, BlockStateJsonCodec},
    worldgen::DecodeError,
};
use horizon_core::{
    bounding_box::BoundingBox,
    geometry::{Axis, Direction},
    nbt::{Compound, Tag},
    random::{LegacyRandom, RandomSource, WorldgenRandom},
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// `ConfigModule.minY` / `maxY` (the mod's global config defaults).
pub const MIN_Y: i32 = -55;
pub const MAX_Y: i32 = 30;

/// `ConfigModule.SpawnRates` defaults. The `f64` ones are the mod's `double`
/// fields, compared against a promoted `nextFloat()`; `COBWEB` is cast to
/// `float` where the mod does `(float) CONFIG.spawnRates.cobwebSpawnRate`.
mod rates {
    pub const LANTERN: f64 = 0.0067;
    pub const TORCH: f64 = 0.02;
    pub const WORKSTATION: f64 = 0.025;
    pub const WORKSTATION_DUNGEON: f64 = 0.25;
    pub const SMALL_SHAFT: f64 = 0.07;
    pub const COBWEB_F32: f32 = 0.15;
    pub const SMALL_SHAFT_CHEST_CART: f64 = 0.00125;
    pub const SMALL_SHAFT_TNT_CART: f64 = 0.0025;
    pub const MAIN_SHAFT_CHEST_CART: f64 = 0.01;
    pub const MAIN_SHAFT_TNT_CART: f64 = 0.0025;
    pub const ZOMBIE_VILLAGER_ROOM: i32 = 2;
    pub const SMALL_SHAFT_CHAIN_LENGTH: i32 = 9;
}

/// `OreDeposit.OreType` thresholds with `ConfigModule.Ores` defaults
/// (cobble 50, coal 20, iron 9, redstone 7, gold 7, lapis 3, emerald 3,
/// diamond 1; cumulative for every ore after cobblestone).
mod ores {
    pub const THRESHOLDS: [i32; 8] = [50, 70, 79, 86, 93, 96, 99, 100];
}

/// The loot table every chest, barrel and chest minecart uses.
const ABANDONED_MINESHAFT: &str = "minecraft:chests/abandoned_mineshaft";

/// `BetterMineshaftConfiguration.LegVariant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegVariant {
    Edge,
    Inner,
}

/// `MineshaftDecorationChances`.
#[derive(Clone, Copy, Debug)]
pub struct DecorationChances {
    pub vine_chance: f32,
    pub snow_chance: f32,
    pub cactus_chance: f32,
    pub dead_bush_chance: f32,
    pub mushroom_chance: f32,
    pub gravel_pile_chance: f32,
    pub lush_decorations: bool,
    pub dripstone_decorations: bool,
}

/// `MineshaftBlockStates`.
#[derive(Clone, Copy, Debug)]
pub struct BlockStates {
    pub main: BlockStateId,
    pub support: BlockStateId,
    pub slab: BlockStateId,
    pub gravel: BlockStateId,
    pub stone_wall: BlockStateId,
    pub stone_slab: BlockStateId,
    pub trapdoor: BlockStateId,
    pub small_leg: BlockStateId,
}

/// YUNG's API `BlockStateRandomizer`: a default state and ordered
/// `(state, probability)` entries.
#[derive(Clone, Debug)]
pub struct Randomizer {
    default: BlockStateId,
    entries: Vec<(BlockStateId, f32)>,
}
impl Randomizer {
    /// `BlockStateRandomizer.get(RandomSource)`: one `nextFloat()`, then the
    /// entries in order, the first whose `[bottom, bottom + p)` holds the target;
    /// the default state otherwise. Float arithmetic is `f32` as in Java.
    pub fn get(&self, random: &mut dyn legacy::PieceRandom) -> BlockStateId {
        let target = random.float();
        let mut bottom = 0.0f32;
        for &(state, probability) in &self.entries {
            if bottom <= target && target < bottom + probability {
                return state;
            }
            bottom += probability;
        }
        self.default
    }
}

/// `MineshaftBlockstateRandomizers`.
#[derive(Clone, Debug)]
pub struct Randomizers {
    pub main: Randomizer,
    pub floor: Randomizer,
    pub brick: Randomizer,
    pub leg: Randomizer,
}

/// `BetterMineshaftConfiguration`: the structure JSON's `config` object.
#[derive(Clone, Debug)]
pub struct MineshaftConfig {
    pub replacement_rate: f32,
    pub leg_variant: LegVariant,
    pub decoration_chances: DecorationChances,
    pub block_states: BlockStates,
    pub block_state_randomizers: Randomizers,
}

fn decode_state(
    v: &Value,
    codec: &BlockStateJsonCodec<'_>,
    what: &str,
) -> std::result::Result<BlockStateId, DecodeError> {
    codec
        .decode(&v.to_string(), false)
        .map_err(|error| DecodeError::Registry(format!("bettermineshafts {what}: {error}")))
}

fn field<'a>(v: &'a Value, key: &'static str) -> std::result::Result<&'a Value, DecodeError> {
    v.get(key).ok_or(DecodeError::Field(key))
}

fn decode_randomizer(
    v: &Value,
    codec: &BlockStateJsonCodec<'_>,
    what: &str,
) -> std::result::Result<Randomizer, DecodeError> {
    let default = decode_state(
        v.get("defaultBlockState")
            .ok_or(DecodeError::Field("defaultBlockState"))?,
        codec,
        what,
    )?;
    let list = v
        .get("entries")
        .and_then(Value::as_array)
        .ok_or(DecodeError::Field("entries"))?;
    let mut entries = Vec::with_capacity(list.len());
    for entry in list {
        let state = decode_state(
            entry.get("blockState").ok_or(DecodeError::Field("blockState"))?,
            codec,
            what,
        )?;
        let probability = entry
            .get("probability")
            .and_then(Value::as_f64)
            .ok_or(DecodeError::Field("probability"))? as f32;
        entries.push((state, probability));
    }
    Ok(Randomizer { default, entries })
}

impl MineshaftConfig {
    /// `BetterMineshaftConfiguration.CODEC`: parse the structure JSON's
    /// `config` object (the value of the `"config"` key).
    pub fn decode(
        value: &Value,
        resources: &StructureResources,
    ) -> std::result::Result<Self, DecodeError> {
        let codec = BlockStateJsonCodec::new(resources.registry, Default::default())
            .map_err(|error| DecodeError::Registry(format!("bettermineshafts config: {error}")))?;
        let float = |v: &Value, key: &'static str| -> std::result::Result<f32, DecodeError> {
            v.get(key)
                .and_then(Value::as_f64)
                .map(|value| value as f32)
                .ok_or(DecodeError::Field(key))
        };
        let flag = |v: &Value, key: &'static str| -> std::result::Result<bool, DecodeError> {
            v.get(key).and_then(Value::as_bool).ok_or(DecodeError::Field(key))
        };
        let replacement_rate = float(value, "replacementRate")?;
        let leg_variant = match value.get("legVariant").and_then(Value::as_str) {
            Some("edge") => LegVariant::Edge,
            Some("inner") => LegVariant::Inner,
            _ => return Err(DecodeError::Field("legVariant")),
        };
        let chances = field(value, "decorationChances")?;
        let decoration_chances = DecorationChances {
            vine_chance: float(chances, "vineChance")?,
            snow_chance: float(chances, "snowChance")?,
            cactus_chance: float(chances, "cactusChance")?,
            dead_bush_chance: float(chances, "deadBushChance")?,
            mushroom_chance: float(chances, "mushroomChance")?,
            gravel_pile_chance: float(chances, "gravelPileChance")?,
            lush_decorations: flag(chances, "lushDecorations")?,
            dripstone_decorations: flag(chances, "dripstoneDecorations")?,
        };
        let states = field(value, "blockStates")?;
        let state = |key: &'static str| -> std::result::Result<BlockStateId, DecodeError> {
            decode_state(field(states, key)?, &codec, key)
        };
        let block_states = BlockStates {
            main: state("mainBlockState")?,
            support: state("supportBlockState")?,
            slab: state("slabBlockState")?,
            gravel: state("gravelBlockState")?,
            stone_wall: state("stoneWallBlockState")?,
            stone_slab: state("stoneSlabBlockState")?,
            trapdoor: state("trapdoorBlockState")?,
            small_leg: state("smallLegBlockState")?,
        };
        let rands = field(value, "blockStateRandomizers")?;
        let randomizer = |key: &'static str| -> std::result::Result<Randomizer, DecodeError> {
            decode_randomizer(field(rands, key)?, &codec, key)
        };
        let block_state_randomizers = Randomizers {
            main: randomizer("mainRandomizer")?,
            floor: randomizer("floorRandomizer")?,
            brick: randomizer("brickRandomizer")?,
            leg: randomizer("legRandomizer")?,
        };
        Ok(Self {
            replacement_rate,
            leg_variant,
            decoration_chances,
            block_states,
            block_state_randomizers,
        })
    }
}

/// `SmallTunnelTurn.TurnDirection`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnDirection {
    Left,
    Right,
}

/// `OreDeposit.OreType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OreType {
    Cobble,
    Coal,
    Iron,
    Redstone,
    Gold,
    Lapis,
    Emerald,
    Diamond,
}
impl OreType {
    pub const ALL: [Self; 8] = [
        Self::Cobble,
        Self::Coal,
        Self::Iron,
        Self::Redstone,
        Self::Gold,
        Self::Lapis,
        Self::Emerald,
        Self::Diamond,
    ];
    fn by_id(id: i32) -> Self {
        usize::try_from(id)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or(Self::Cobble)
    }
    fn value(self) -> i32 {
        Self::ALL.iter().position(|&o| o == self).unwrap_or(0) as i32
    }
    fn block_name(self) -> &'static str {
        match self {
            Self::Cobble => "cobblestone",
            Self::Coal => "coal_ore",
            Self::Iron => "iron_ore",
            Self::Redstone => "redstone_ore",
            Self::Gold => "gold_ore",
            Self::Lapis => "lapis_ore",
            Self::Emerald => "emerald_ore",
            Self::Diamond => "diamond_ore",
        }
    }
    fn threshold(self) -> i32 {
        ores::THRESHOLDS[self.value() as usize]
    }
}

/// `VerticalEntrance`'s own fields (`centerPos`, `yAxisLen`, `localYEnd`,
/// `tunnelLen`, `floorAltitude`, `tunnelDir`, `hasTunnel`).
#[derive(Clone, Debug)]
pub struct VerticalEntranceState {
    pub center_pos: [i32; 3],
    pub y_axis_len: i32,
    pub local_y_end: i32,
    pub tunnel_length: i32,
    pub tunnel_floor_altitude: i32,
    pub tunnel_direction: Option<Direction>,
    pub has_tunnel: bool,
}

/// What each piece carries beyond its frame, depth and config.
#[derive(Clone, Debug)]
pub enum Kind {
    /// `VerticalEntrance` resolves its shaft height and surface tunnel in its
    /// first `postProcess` and keeps them on the piece (Java mutates the piece
    /// object); the shared state is saved like the mod's fields.
    VerticalEntrance(Arc<Mutex<VerticalEntranceState>>),
    BigTunnel {
        small_shaft_left_entrances: Vec<[i32; 3]>,
        small_shaft_right_entrances: Vec<[i32; 3]>,
        side_room_entrances: Vec<BoundingBox>,
        big_supports: Vec<i32>,
        small_supports: Vec<i32>,
        gravel_deposits: Vec<(i32, i32)>,
    },
    SmallTunnel {
        supports: Vec<i32>,
    },
    SmallTunnelStairs,
    SmallTunnelTurn {
        turn_direction: TurnDirection,
    },
    LayeredIntersection4,
    LayeredIntersection5,
    SideRoom {
        has_downstairs: bool,
    },
    SideRoomDungeon,
    ZombieVillagerRoom,
    OreDeposit {
        ore_type: OreType,
    },
}

/// A Better Mineshafts `StructurePiece`. The config travels with every piece
/// (`BetterMineshaftPiece.config`); it is the structure's once decoded config.
#[derive(Clone, Debug)]
pub struct BetterMineshaftPiece {
    pub frame: PieceFrame,
    pub depth: i32,
    pub config: Arc<MineshaftConfig>,
    pub kind: Kind,
}

fn int(r: &mut impl RandomSource, bound: i32) -> i32 {
    r.next_int_bound(bound).unwrap_or(0)
}

/// `ConfigModule`'s `double` spawn rates compared to a promoted `nextFloat()`.
fn chance(r: &mut impl RandomSource, probability: f64) -> bool {
    f64::from(r.next_float()) < probability
}

/// `YungsApi`'s `BoundingBoxHelper.boxFromCoordsWithRotation`.
fn box_with_rotation(
    x: i32,
    y: i32,
    z: i32,
    secondary: i32,
    height: i32,
    main: i32,
    direction: Direction,
) -> BoundingBox {
    let max_y = y + height - 1;
    match direction {
        Direction::South => BoundingBox::new(
            [x - (secondary - 1), y, z],
            [x, max_y, z + (main - 1)],
        ),
        Direction::West => BoundingBox::new(
            [x - (main - 1), y, z - (secondary - 1)],
            [x, max_y, z],
        ),
        Direction::East => BoundingBox::new(
            [x, y, z],
            [x + (main - 1), max_y, z + (secondary - 1)],
        ),
        _ => BoundingBox::new(
            [x, y, z - (main - 1)],
            [x + (secondary - 1), max_y, z],
        ),
    }
}

/// `BigTunnel.determineBoxPosition` (9 x 8 x 24).
fn big_tunnel_box(x: i32, y: i32, z: i32, direction: Direction) -> BoundingBox {
    box_with_rotation(x, y, z, 9, 8, 24, direction)
}

/// `LayeredIntersection4.determineBoxPosition` (7 x 9 x 7, starting 3 below).
fn layered_intersection4_box(x: i32, y: i32, z: i32, direction: Direction) -> BoundingBox {
    let (min_y, max_y) = (y - 3, (y - 3) + 8);
    match direction {
        Direction::South => BoundingBox::new([x - 5, min_y, z], [x + 1, max_y, z + 6]),
        Direction::West => BoundingBox::new([x - 6, min_y, z - 5], [x, max_y, z]),
        Direction::East => BoundingBox::new([x, min_y, z - 1], [x + 6, max_y, z + 4]),
        _ => BoundingBox::new([x - 1, min_y, z - 6], [x + 5, max_y, z]),
    }
}

/// `LayeredIntersection5.determineBoxPosition` (5 x 10 x 5).
fn layered_intersection5_box(x: i32, y: i32, z: i32, direction: Direction) -> BoundingBox {
    match direction {
        Direction::South => BoundingBox::new([x - 4, y, z], [x, y + 9, z + 4]),
        Direction::West => BoundingBox::new([x - 4, y, z - 4], [x, y + 9, z]),
        Direction::East => BoundingBox::new([x, y, z], [x + 4, y + 9, z + 4]),
        _ => BoundingBox::new([x, y, z - 4], [x + 4, y + 9, z]),
    }
}

/// `SideRoomDungeon.determineBoxPosition` (9 x 4 x 9).
fn side_room_dungeon_box(x: i32, y: i32, z: i32, direction: Direction) -> BoundingBox {
    match direction {
        Direction::South => BoundingBox::new([x - 4, y, z], [x + 4, y + 3, z + 8]),
        Direction::West => BoundingBox::new([x - 8, y, z - 4], [x, y + 3, z + 4]),
        Direction::East => BoundingBox::new([x, y, z - 4], [x + 8, y + 3, z + 4]),
        _ => BoundingBox::new([x - 4, y, z - 8], [x + 4, y + 3, z]),
    }
}

/// `BetterMineshaftGenerator.generateAndAdd*Piece`: the piece list doubles as
/// the `StructurePieceAccessor` (its `findCollisionPiece` is the first piece
/// whose box intersects the candidate).
struct Builder {
    pieces: Vec<BetterMineshaftPiece>,
}

impl Builder {
    fn collides(&self, b: &BoundingBox) -> bool {
        self.pieces
            .iter()
            .any(|p| p.frame.bounding_box.intersects(b))
    }
    fn add_piece(
        &mut self,
        kind: Kind,
        b: BoundingBox,
        direction: Direction,
        depth: i32,
        config: &Arc<MineshaftConfig>,
        r: &mut impl RandomSource,
    ) {
        self.pieces.push(BetterMineshaftPiece {
            frame: PieceFrame::new(b, Some(direction)),
            depth,
            config: config.clone(),
            kind,
        });
        let index = self.pieces.len() - 1;
        self.add_children(index, r);
    }
    /// `BetterMineshaftGenerator.generateAndAddBigTunnelPiece`. Note the box
    /// is not collision checked.
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add_big_tunnel(
        &mut self,
        config: &Arc<MineshaftConfig>,
        r: &mut impl RandomSource,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        chain_length: i32,
    ) {
        if chain_length > 3 {
            return;
        }
        let rand = int(r, 100);
        if rand >= 10 || chain_length < 2 {
            let b = big_tunnel_box(x, y, z, direction);
            self.add_piece(
                Kind::BigTunnel {
                    small_shaft_left_entrances: Vec::new(),
                    small_shaft_right_entrances: Vec::new(),
                    side_room_entrances: Vec::new(),
                    big_supports: Vec::new(),
                    small_supports: Vec::new(),
                    gravel_deposits: Vec::new(),
                },
                b,
                direction,
                chain_length + 1,
                config,
                r,
            );
        }
    }
    /// `BetterMineshaftGenerator.generateAndAddSmallTunnelPiece`. True when a
    /// piece was added (the mod's non-null return).
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add_small_tunnel(
        &mut self,
        config: &Arc<MineshaftConfig>,
        r: &mut impl RandomSource,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        chain_length: i32,
    ) -> bool {
        let (mut x, mut z) = (x, z);
        let rand = int(r, 100);
        let chain_limit = rates::SMALL_SHAFT_CHAIN_LENGTH;
        if chain_length > chain_limit - 2 {
            if rand < rates::ZOMBIE_VILLAGER_ROOM {
                // Need to offset by 1 since room is wider than tunnel.
                match direction {
                    Direction::North => x -= 1,
                    Direction::East => z -= 1,
                    Direction::South => x += 1,
                    Direction::West => z += 1,
                    _ => {}
                }
                let b = box_with_rotation(x, y, z, 7, 5, 7, direction);
                if !self.collides(&b) {
                    self.add_piece(
                        Kind::ZombieVillagerRoom,
                        b,
                        direction,
                        chain_length + 1,
                        config,
                        r,
                    );
                    return true;
                }
            } else {
                // `if (!CONFIG.ores.enabled) return null`: the default is true.
                let b = box_with_rotation(x, y, z, 5, 5, 4, direction);
                if !self.collides(&b) {
                    self.add_piece(
                        Kind::OreDeposit {
                            ore_type: OreType::Cobble,
                        },
                        b,
                        direction,
                        chain_length + 1,
                        config,
                        r,
                    );
                    return true;
                }
            }
            return false;
        }
        if rand >= 90 && chain_length > 2 && chain_length < chain_limit - 2 {
            let b = layered_intersection4_box(x, y, z, direction);
            if !self.collides(&b) {
                self.add_piece(
                    Kind::LayeredIntersection4,
                    b,
                    direction,
                    chain_length + 1,
                    config,
                    r,
                );
                return true;
            }
        } else if rand >= 80 && chain_length < chain_limit - 2 {
            let b = box_with_rotation(x, y, z, 5, 9, 5, direction);
            if !self.collides(&b) {
                self.add_piece(
                    Kind::SmallTunnelStairs,
                    b,
                    direction,
                    chain_length + 1,
                    config,
                    r,
                );
                return true;
            }
        } else if rand >= 70 && chain_length > 2 {
            let b = box_with_rotation(x, y, z, 5, 5, 5, direction);
            if !self.collides(&b) {
                // `new SmallTunnelTurn(chainLength + 1, randomSource, ...)`
                let turn_direction = if r.next_boolean() {
                    TurnDirection::Left
                } else {
                    TurnDirection::Right
                };
                self.add_piece(
                    Kind::SmallTunnelTurn { turn_direction },
                    b,
                    direction,
                    chain_length + 1,
                    config,
                    r,
                );
                return true;
            }
        } else if rand >= 60 && chain_length > 2 && chain_length < chain_limit - 2 {
            let b = layered_intersection5_box(x, y, z, direction);
            if !self.collides(&b) {
                self.add_piece(
                    Kind::LayeredIntersection5,
                    b,
                    direction,
                    chain_length + 1,
                    config,
                    r,
                );
                return true;
            }
        } else {
            let b = box_with_rotation(x, y, z, 5, 5, 8, direction);
            if !self.collides(&b) {
                self.add_piece(
                    Kind::SmallTunnel {
                        supports: Vec::new(),
                    },
                    b,
                    direction,
                    chain_length + 1,
                    config,
                    r,
                );
                return true;
            }
        }
        false
    }
    /// `BetterMineshaftGenerator.generateAndAddSideRoomPiece`.
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add_side_room(
        &mut self,
        config: &Arc<MineshaftConfig>,
        r: &mut impl RandomSource,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        chain_length: i32,
    ) -> bool {
        let b = box_with_rotation(x, y, z, 10, 5, 5, direction);
        if self.collides(&b) {
            return false;
        }
        self.add_piece(
            Kind::SideRoom {
                has_downstairs: false,
            },
            b,
            direction,
            chain_length + 1,
            config,
            r,
        );
        true
    }
    /// `BetterMineshaftGenerator.generateAndAddSideRoomDungeonPiece`.
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add_side_room_dungeon(
        &mut self,
        config: &Arc<MineshaftConfig>,
        r: &mut impl RandomSource,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        chain_length: i32,
    ) -> bool {
        let b = side_room_dungeon_box(x, y, z, direction);
        if self.collides(&b) {
            return false;
        }
        self.add_piece(
            Kind::SideRoomDungeon,
            b,
            direction,
            chain_length + 1,
            config,
            r,
        );
        true
    }

    /// Every piece's `addChildren`, in the mod's draw order.
    fn add_children(&mut self, index: usize, r: &mut impl RandomSource) {
        let (frame, depth, config, kind) = {
            let p = &self.pieces[index];
            (p.frame, p.depth, p.config.clone(), p.kind.clone())
        };
        let b = frame.bounding_box;
        let orientation = frame.orientation;
        match kind {
            Kind::VerticalEntrance(state) => {
                let Some(direction) = orientation else {
                    return;
                };
                let c = state.lock().unwrap_or_else(|error| error.into_inner()).center_pos;
                match direction {
                    Direction::South => self.generate_and_add_big_tunnel(
                        &config, r, c[0] + 4, c[1], c[2] + 3, direction, depth,
                    ),
                    Direction::West => self.generate_and_add_big_tunnel(
                        &config, r, c[0] - 3, c[1], c[2] + 4, direction, depth,
                    ),
                    Direction::East => self.generate_and_add_big_tunnel(
                        &config, r, c[0] + 3, c[1], c[2] - 4, direction, depth,
                    ),
                    _ => self.generate_and_add_big_tunnel(
                        &config, r, c[0] - 4, c[1], c[2] - 3, direction, depth,
                    ),
                }
            }
            Kind::BigTunnel {
                mut small_shaft_left_entrances,
                mut small_shaft_right_entrances,
                mut side_room_entrances,
                mut big_supports,
                mut small_supports,
                mut gravel_deposits,
            } => {
                let Some(direction) = orientation else {
                    return;
                };
                // Extend big tunnel in same direction.
                match direction {
                    Direction::South => self.generate_and_add_big_tunnel(
                        &config,
                        r,
                        b.max[0],
                        b.min[1],
                        b.max[2] + 1,
                        direction,
                        depth,
                    ),
                    Direction::West => self.generate_and_add_big_tunnel(
                        &config,
                        r,
                        b.min[0] - 1,
                        b.min[1],
                        b.max[2],
                        direction,
                        depth,
                    ),
                    Direction::East => self.generate_and_add_big_tunnel(
                        &config,
                        r,
                        b.max[0] + 1,
                        b.min[1],
                        b.min[2],
                        direction,
                        depth,
                    ),
                    _ => self.generate_and_add_big_tunnel(
                        &config,
                        r,
                        b.min[0],
                        b.min[1],
                        b.min[2] - 1,
                        direction,
                        depth,
                    ),
                }
                let span = b.span();
                let piece_len = if matches!(direction, Direction::North | Direction::South) {
                    span[2]
                } else {
                    span[0]
                };
                let (min_x, min_y, min_z) = (b.min[0], b.min[1], b.min[2]);
                let (max_x, max_z) = (b.max[0], b.max[2]);

                // buildSideRoomsLeft
                let mut n = 0;
                while n < (piece_len - 1) - 10 {
                    if chance(r, rates::WORKSTATION) {
                        match direction {
                            Direction::South => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    max_x + 5,
                                    min_y,
                                    min_z + n + 9,
                                    Direction::West,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [8, 1, n],
                                        [8, 3, n + 9],
                                    ));
                                }
                            }
                            Direction::West => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    max_x - n - 9,
                                    min_y,
                                    max_z + 5,
                                    Direction::North,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [8, 1, n],
                                        [8, 3, n + 9],
                                    ));
                                }
                            }
                            Direction::East => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    min_x + n + 9,
                                    min_y,
                                    min_z - 5,
                                    Direction::South,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [0, 1, n],
                                        [0, 3, n + 9],
                                    ));
                                }
                            }
                            _ => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    min_x - 5,
                                    min_y,
                                    max_z - n - 9,
                                    Direction::East,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [0, 1, n],
                                        [0, 3, n + 9],
                                    ));
                                }
                            }
                        }
                        n += 10;
                    }
                    n += 1;
                }
                // buildSideRoomsRight
                let mut n = 0;
                while n < (piece_len - 1) - 10 {
                    if chance(r, rates::WORKSTATION) {
                        match direction {
                            Direction::South => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    min_x - 5,
                                    min_y,
                                    min_z + n,
                                    Direction::East,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [0, 1, n],
                                        [0, 3, n + 9],
                                    ));
                                }
                            }
                            Direction::West => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    max_x - n,
                                    min_y,
                                    min_z - 5,
                                    Direction::South,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [0, 1, n],
                                        [0, 3, n + 9],
                                    ));
                                }
                            }
                            Direction::East => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    min_x + n,
                                    min_y,
                                    max_z + 5,
                                    Direction::North,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [8, 1, n],
                                        [8, 3, n + 9],
                                    ));
                                }
                            }
                            _ => {
                                if self.generate_and_add_side_room(
                                    &config,
                                    r,
                                    max_x + 5,
                                    min_y,
                                    max_z - n,
                                    Direction::West,
                                    depth,
                                ) {
                                    side_room_entrances.push(BoundingBox::new(
                                        [8, 1, n],
                                        [8, 3, n + 9],
                                    ));
                                }
                            }
                        }
                        n += 10;
                    }
                    n += 1;
                }
                // buildSmallShaftsLeft
                let mut n = 0;
                while n < (piece_len - 1) - 4 {
                    if chance(r, rates::SMALL_SHAFT) {
                        match direction {
                            Direction::South => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    max_x + 1,
                                    min_y,
                                    min_z + n,
                                    Direction::East,
                                    0,
                                ) {
                                    small_shaft_right_entrances.push([7, 1, n + 1]);
                                }
                            }
                            Direction::West => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    max_x - n,
                                    min_y,
                                    max_z + 1,
                                    Direction::South,
                                    0,
                                ) {
                                    small_shaft_right_entrances.push([7, 1, n + 1]);
                                }
                            }
                            Direction::East => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    min_x + n,
                                    min_y,
                                    min_z - 1,
                                    Direction::North,
                                    0,
                                ) {
                                    small_shaft_left_entrances.push([0, 1, n + 1]);
                                }
                            }
                            _ => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    min_x - 1,
                                    min_y,
                                    max_z - n,
                                    Direction::West,
                                    0,
                                ) {
                                    small_shaft_left_entrances.push([0, 1, n + 1]);
                                }
                            }
                        }
                        n += int(r, 7) + 5;
                    }
                    n += 1;
                }
                // buildSmallShaftsRight
                let mut n = 5;
                while n < piece_len {
                    if chance(r, rates::SMALL_SHAFT) {
                        match direction {
                            Direction::South => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    min_x - 1,
                                    min_y,
                                    min_z + n,
                                    Direction::West,
                                    0,
                                ) {
                                    small_shaft_left_entrances.push([0, 1, n - 3]);
                                }
                            }
                            Direction::West => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    max_x - n,
                                    min_y,
                                    min_z - 1,
                                    Direction::North,
                                    0,
                                ) {
                                    small_shaft_left_entrances.push([0, 1, n - 3]);
                                }
                            }
                            Direction::East => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    min_x + n,
                                    min_y,
                                    max_z + 1,
                                    Direction::South,
                                    0,
                                ) {
                                    small_shaft_right_entrances.push([7, 1, n - 3]);
                                }
                            }
                            _ => {
                                if self.generate_and_add_small_tunnel(
                                    &config,
                                    r,
                                    max_x + 1,
                                    min_y,
                                    max_z - n,
                                    Direction::East,
                                    0,
                                ) {
                                    small_shaft_right_entrances.push([7, 1, n - 3]);
                                }
                            }
                        }
                        n += int(r, 7) + 5;
                    }
                    n += 1;
                }
                // buildSupports
                let mut counter = 0;
                let mut z = 0;
                while z <= 23 - 2 {
                    counter += 1;
                    let mut blocking_entrance = false;
                    for e in small_shaft_left_entrances.iter().chain(&small_shaft_right_entrances) {
                        if e[2] <= z + 2 && z <= e[2] + 2 {
                            blocking_entrance = true;
                            break;
                        }
                    }
                    if !blocking_entrance {
                        let rv = int(r, 8);
                        if rv == 0 || counter >= 10 {
                            big_supports.push(z);
                            counter = 0;
                            z += 3;
                        } else if rv == 1 {
                            small_supports.push(z);
                            counter = 0;
                            z += 3;
                        }
                    }
                    z += 1;
                }
                // buildGravelDeposits
                let gravel_chance = config.decoration_chances.gravel_pile_chance;
                let mut z = 0;
                while z <= 23 - 2 {
                    let rv = r.next_float();
                    if rv < gravel_chance / 2.0 {
                        gravel_deposits.push((z, 0));
                        z += 2;
                    } else if rv < gravel_chance {
                        gravel_deposits.push((z, 1));
                        z += 2;
                    }
                    z += 1;
                }
                if let Kind::BigTunnel {
                    small_shaft_left_entrances: l,
                    small_shaft_right_entrances: rr,
                    side_room_entrances: sr,
                    big_supports: bs,
                    small_supports: ss,
                    gravel_deposits: gd,
                } = &mut self.pieces[index].kind
                {
                    *l = small_shaft_left_entrances;
                    *rr = small_shaft_right_entrances;
                    *sr = side_room_entrances;
                    *bs = big_supports;
                    *ss = small_supports;
                    *gd = gravel_deposits;
                }
            }
            Kind::SmallTunnel { .. } => {
                let Some(direction) = orientation else {
                    return;
                };
                match direction {
                    Direction::South => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0],
                            b.min[1],
                            b.max[2] + 1,
                            direction,
                            depth,
                        );
                    }
                    Direction::West => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0] - 1,
                            b.min[1],
                            b.max[2],
                            direction,
                            depth,
                        );
                    }
                    Direction::East => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0] + 1,
                            b.min[1],
                            b.min[2],
                            direction,
                            depth,
                        );
                    }
                    _ => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0],
                            b.min[1],
                            b.min[2] - 1,
                            direction,
                            depth,
                        );
                    }
                }
                // SmallTunnel.buildSupports
                let mut supports = Vec::new();
                let mut z = 0;
                while z <= 7 {
                    if int(r, 7) == 0 {
                        supports.push(z);
                        z += 5;
                    }
                    z += 1;
                }
                if let Kind::SmallTunnel { supports: s } = &mut self.pieces[index].kind {
                    s.extend(supports);
                }
            }
            Kind::SmallTunnelStairs => {
                let Some(direction) = orientation else {
                    return;
                };
                let y = b.min[1] + 4;
                match direction {
                    Direction::South => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0],
                            y,
                            b.max[2] + 1,
                            direction,
                            depth,
                        );
                    }
                    Direction::West => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0] - 1,
                            y,
                            b.max[2],
                            direction,
                            depth,
                        );
                    }
                    Direction::East => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0] + 1,
                            y,
                            b.min[2],
                            direction,
                            depth,
                        );
                    }
                    _ => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0],
                            y,
                            b.min[2] - 1,
                            direction,
                            depth,
                        );
                    }
                }
            }
            Kind::SmallTunnelTurn { turn_direction } => {
                let Some(direction) = orientation else {
                    return;
                };
                let next_direction = match turn_direction {
                    TurnDirection::Left => legacy::counter_clockwise(direction),
                    TurnDirection::Right => legacy::clockwise(direction),
                };
                match next_direction {
                    Direction::South => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0],
                            b.min[1],
                            b.max[2] + 1,
                            next_direction,
                            depth,
                        );
                    }
                    Direction::West => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0] - 1,
                            b.min[1],
                            b.max[2],
                            next_direction,
                            depth,
                        );
                    }
                    Direction::East => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.max[0] + 1,
                            b.min[1],
                            b.min[2],
                            next_direction,
                            depth,
                        );
                    }
                    _ => {
                        self.generate_and_add_small_tunnel(
                            &config,
                            r,
                            b.min[0],
                            b.min[1],
                            b.min[2] - 1,
                            next_direction,
                            depth,
                        );
                    }
                }
            }
            Kind::LayeredIntersection4 => {
                let Some(direction) = orientation else {
                    return;
                };
                let (x0, x1, y, z0, z1) =
                    (b.min[0], b.max[0], b.min[1] + 3, b.min[2], b.max[2]);
                let children: [([i32; 3], Direction); 3] = match direction {
                    Direction::South => [
                        ([x1 - 1, y, z1 + 1], Direction::South),
                        ([x1 + 1, y, z0 + 1], Direction::East),
                        ([x0 - 1, y, z0 + 5], Direction::West),
                    ],
                    Direction::West => [
                        ([x0 - 1, y, z1], Direction::West),
                        ([x1 - 5, y, z0 - 1], Direction::North),
                        ([x1 - 1, y, z1 + 1], Direction::South),
                    ],
                    Direction::East => [
                        ([x1 + 1, y, z0 + 1], Direction::East),
                        ([x0 + 5, y, z1 + 1], Direction::South),
                        ([x0 + 1, y, z0 - 1], Direction::North),
                    ],
                    _ => [
                        ([x0 + 1, y, z0 - 1], Direction::North),
                        ([x1 + 1, y, z1 - 5], Direction::East),
                        ([x0 - 1, y, z1 - 1], Direction::West),
                    ],
                };
                for ([x, cy, z], d) in children {
                    self.generate_and_add_small_tunnel(&config, r, x, cy, z, d, depth);
                }
            }
            Kind::LayeredIntersection5 => {
                let Some(direction) = orientation else {
                    return;
                };
                let (x0, x1, y, z0, z1) = (b.min[0], b.max[0], b.min[1], b.min[2], b.max[2]);
                let children: [([i32; 3], Direction); 4] = match direction {
                    Direction::East | Direction::West => [
                        ([x1, y, z1 + 1], Direction::South),
                        ([x0, y, z0 - 1], Direction::North),
                        ([x1, y + 5, z1 + 1], Direction::South),
                        ([x0, y + 5, z0 - 1], Direction::North),
                    ],
                    _ => [
                        ([x1 + 1, y, z0], Direction::East),
                        ([x0 - 1, y, z1], Direction::West),
                        ([x1 + 1, y + 5, z0], Direction::East),
                        ([x0 - 1, y + 5, z1], Direction::West),
                    ],
                };
                for ([x, cy, z], d) in children {
                    self.generate_and_add_small_tunnel(&config, r, x, cy, z, d, depth);
                }
            }
            Kind::SideRoom { .. } => {
                if chance(r, rates::WORKSTATION_DUNGEON) {
                    let Some(direction) = orientation else {
                        return;
                    };
                    let y = b.min[1] - 4;
                    let added = match direction {
                        Direction::South => self.generate_and_add_side_room_dungeon(
                            &config,
                            r,
                            b.min[0] + 6,
                            y,
                            b.min[2],
                            direction,
                            depth,
                        ),
                        Direction::West => self.generate_and_add_side_room_dungeon(
                            &config,
                            r,
                            b.max[0],
                            y,
                            b.min[2] + 6,
                            direction,
                            depth,
                        ),
                        Direction::East => self.generate_and_add_side_room_dungeon(
                            &config,
                            r,
                            b.min[0],
                            y,
                            b.min[2] + 6,
                            direction,
                            depth,
                        ),
                        _ => self.generate_and_add_side_room_dungeon(
                            &config,
                            r,
                            b.min[0] + 6,
                            y,
                            b.max[2],
                            direction,
                            depth,
                        ),
                    };
                    if added {
                        if let Kind::SideRoom { has_downstairs } = &mut self.pieces[index].kind {
                            *has_downstairs = true;
                        }
                    }
                }
            }
            Kind::SideRoomDungeon | Kind::ZombieVillagerRoom => {}
            Kind::OreDeposit { .. } => {
                let rv = int(r, 100);
                let ore_type = OreType::ALL
                    .into_iter()
                    .find(|ore| rv < ore.threshold())
                    .unwrap_or(OreType::Cobble);
                self.pieces[index].kind = Kind::OreDeposit { ore_type };
            }
        }
    }
}

/// `BetterMineshaftStructure.findGenerationPoint` / `generatePieces`: the
/// entrance at `[chunk.x*16+3, y, chunk.z*16+3]` and the whole piece graph.
///
/// `seed` is the structure seed (`setLargeFeatureSeed(seed, chunkX, chunkZ)`);
/// `random` is the context random `addChildren` draws from; `y` is the
/// entrance's y (the mod computes `nextInt(maxY - minY + 1) + minY` on the
/// context random); `max_y` is the height the entrance box reaches
/// (`heightAccessor().getMaxY()`, e.g. world `max_y() + 1`).
pub fn generate(
    seed: i64,
    random: &mut impl RandomSource,
    chunk: [i32; 2],
    y: i32,
    max_y: i32,
    config: Arc<MineshaftConfig>,
) -> ([i32; 3], Vec<BetterMineshaftPiece>) {
    let mut direction_random = WorldgenRandom::new(LegacyRandom::new(0));
    direction_random.set_large_feature_seed(seed, chunk[0], chunk[1]);
    let direction = legacy::random_horizontal(&mut direction_random);
    let start = [chunk[0] * 16 + 3, y, chunk[1] * 16 + 3];
    let initial_box = BoundingBox::new(
        [start[0] - 24, start[1], start[2] - 24],
        [start[0] + 24, max_y, start[2] + 24],
    );
    let mut builder = Builder {
        pieces: vec![BetterMineshaftPiece {
            frame: PieceFrame::new(initial_box, Some(direction)),
            depth: -1,
            config,
            kind: Kind::VerticalEntrance(Arc::new(Mutex::new(VerticalEntranceState {
                center_pos: start,
                y_axis_len: 0,
                local_y_end: 0,
                tunnel_length: 0,
                tunnel_floor_altitude: 0,
                tunnel_direction: Some(Direction::North),
                has_tunnel: false,
            }))),
        }],
    };
    builder.add_children(0, random);
    (start, builder.pieces)
}

/// `Direction.toYRot` (SOUTH 0, WEST 90, NORTH 180, EAST 270).
fn y_rot(d: Direction) -> f32 {
    match d {
        Direction::South => 0.0,
        Direction::West => 90.0,
        Direction::North => 180.0,
        Direction::East => 270.0,
        _ => 0.0,
    }
}

/// `Direction.fromYRot`.
fn from_y_rot(rot: f32) -> Direction {
    match ((rot / 90.0 + 0.5).floor() as i32) & 3 {
        0 => Direction::South,
        1 => Direction::West,
        2 => Direction::North,
        _ => Direction::East,
    }
}

fn axis_of(d: Direction) -> Axis {
    match d {
        Direction::East | Direction::West => Axis::X,
        Direction::Up | Direction::Down => Axis::Y,
        _ => Axis::Z,
    }
}

fn falling(name: &str) -> bool {
    matches!(
        name,
        "minecraft:sand"
            | "minecraft:red_sand"
            | "minecraft:gravel"
            | "minecraft:anvil"
            | "minecraft:chipped_anvil"
            | "minecraft:damaged_anvil"
            | "minecraft:dragon_egg"
    ) || name.ends_with("_concrete_powder")
}

/// `SurfaceHelper.getSurfaceHeight`: the y of the topmost non-air block in the
/// column (1 if none). Columns outside the loaded decoration region answer
/// `None`, as the mod's `getChunk` throws and its catch skips the column —
/// never an error that aborts the whole piece's placement.
fn surface_height(c: &mut PieceContext<'_>, x: i32, z: i32) -> Option<i32> {
    let min_y = c.world.min_y().ok()?;
    let max_y = c.world.max_y().ok()?;
    if let Ok(height) = c.world.height(HeightmapType::WorldSurfaceWg, x, z) {
        if height > min_y {
            return Some(height - 1);
        }
    }
    for y in (min_y..=max_y).rev() {
        let state = c.world.block([x, y, z]).ok()?;
        if !c.is_air(state) {
            return Some(y);
        }
    }
    Some(1)
}

/// `BetterMineshaftPiece`'s post-process helpers, the piece frame's local
/// coordinate mapping, and the config's block states and randomizers.
struct Ctx<'a, 'b, 'c> {
    c: &'a mut PieceContext<'b>,
    f: PieceFrame,
    cfg: &'c MineshaftConfig,
    air: BlockStateId,
    cave_air: BlockStateId,
    chain: BlockStateId,
}

impl<'a, 'b, 'c> Ctx<'a, 'b, 'c> {
    fn new(c: &'a mut PieceContext<'b>, f: PieceFrame, cfg: &'c MineshaftConfig) -> Self {
        let air = c.state("air");
        let cave_air = c.state("cave_air");
        let chain = c.state("iron_chain");
        Self {
            c,
            f,
            cfg,
            air,
            cave_air,
            chain,
        }
    }

    /// `StructurePiece.getBlock`: air outside the post-process box (the
    /// engine's chunk box).
    fn get(&mut self, x: i32, y: i32, z: i32) -> Result<BlockStateId> {
        let pos = self.f.world_pos(x, y, z);
        if self.c.chunk_box.is_inside(pos) {
            self.c.world.block(pos)
        } else {
            Ok(self.air)
        }
    }

    /// `BetterMineshaftPiece.getBlockAtFixed`: None outside the box.
    fn get_fixed(&mut self, x: i32, y: i32, z: i32) -> Result<Option<BlockStateId>> {
        let pos = self.f.world_pos(x, y, z);
        if self.c.chunk_box.is_inside(pos) {
            Ok(Some(self.c.world.block(pos)?))
        } else {
            Ok(None)
        }
    }

    /// `StructurePiece.placeBlock` (mirror/rotation and the chunk-box clip).
    fn place(&mut self, state: BlockStateId, x: i32, y: i32, z: i32) -> Result<bool> {
        let f = self.f;
        f.place_block(self.c, state, x, y, z)
    }

    /// `WorldGenLevel.setBlock(pos, state, 2)` at an absolute position.
    fn set(&mut self, pos: [i32; 3], state: BlockStateId) -> Result<()> {
        self.c.world.set(pos, state, 2)?;
        Ok(())
    }

    fn name(&self, state: BlockStateId) -> &str {
        self.c.name(state)
    }

    fn is_liquid(&self, state: BlockStateId) -> bool {
        self.c.is_liquid(state)
    }

    /// Approximation of `BlockState.isSolid` (`hasCollision`): non-air and
    /// `isSolidRender` — same for the terrain, planks, stone and liquids the
    /// mineshaft meets.
    fn is_solid(&self, state: BlockStateId) -> bool {
        !self.c.is_air(state) && self.c.blocks.solid_render(state)
    }

    /// `BetterMineshaftPiece.isReplaceableByStructures`.
    fn replaceable(&self, state: BlockStateId) -> bool {
        self.c.is_air(state)
            || self.c.is_liquid(state)
            || matches!(
                self.name(state),
                "minecraft:glow_lichen"
                    | "minecraft:seagrass"
                    | "minecraft:tall_seagrass"
                    | "minecraft:pointed_dripstone"
                    | "minecraft:cave_vines"
                    | "minecraft:cave_vines_plant"
                    | "minecraft:moss_carpet"
                    | "minecraft:snow"
            )
    }

    /// `BlockState.canSurvive` approximation for the blocks the fills place
    /// (`Approximation`: the engine's `PlacementContext` survival tables are not
    /// reachable from a piece; these follow the vanilla rules with
    /// `face_sturdy`/`center_sturdy` and block names). Every other block is
    /// accepted, as `BlockBehaviour.canSurvive`'s default answers true.
    fn can_survive(&mut self, state: BlockStateId, pos: [i32; 3]) -> Result<bool> {
        // Queries outside the loaded decoration region cannot answer; the
        // placement is clipped to the chunk box anyway. Never let that abort
        // the rest of the piece's placement.
        Ok(self.can_survive_inner(state, pos).unwrap_or(false))
    }

    fn can_survive_inner(&mut self, state: BlockStateId, pos: [i32; 3]) -> Result<bool> {
        let name = self.c.name(state).to_owned();
        let below = [pos[0], pos[1] - 1, pos[2]];
        match name.as_str() {
            "minecraft:rail" | "minecraft:powered_rail" | "minecraft:detector_rail"
            | "minecraft:activator_rail" => Ok(self.c.world.face_sturdy(below, Direction::Up)?),
            "minecraft:snow" => self.snow_can_survive(below),
            "minecraft:ladder" => {
                let facing = facing_of(self.c, state);
                let behind = legacy::offset(pos, facing.opposite(), 1);
                Ok(self.c.world.face_sturdy(behind, facing)?)
            }
            "minecraft:wall_torch" | "minecraft:redstone_wall_torch" | "minecraft:soul_wall_torch" => {
                let facing = facing_of(self.c, state);
                let behind = legacy::offset(pos, facing.opposite(), 1);
                Ok(self.c.world.face_sturdy(behind, facing)?)
            }
            "minecraft:torch" | "minecraft:redstone_torch" | "minecraft:soul_torch" => {
                Ok(self.c.world.center_sturdy(below, Direction::Up)?)
            }
            "minecraft:red_mushroom" | "minecraft:brown_mushroom" => {
                Ok(self.c.world.center_sturdy(below, Direction::Up)?)
            }
            "minecraft:cactus" => self.cactus_can_survive(pos),
            "minecraft:lantern" | "minecraft:soul_lantern" => {
                let hanging = self.c.property(state, "hanging") == Some("true");
                if hanging {
                    let above = [pos[0], pos[1] + 1, pos[2]];
                    Ok(self.c.world.center_sturdy(above, Direction::Down)?)
                } else {
                    Ok(self.c.world.center_sturdy(below, Direction::Up)?)
                }
            }
            "minecraft:vine" => {
                for d in [
                    Direction::North,
                    Direction::East,
                    Direction::South,
                    Direction::West,
                ] {
                    let n = legacy::offset(pos, d, 1);
                    if self.c.world.face_sturdy(n, d.opposite())? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            "minecraft:dead_bush" => {
                let ground = self.c.world.block(below)?;
                Ok(matches!(
                    self.c.name(ground),
                    "minecraft:sand"
                        | "minecraft:red_sand"
                        | "minecraft:terracotta"
                        | "minecraft:white_terracotta"
                        | "minecraft:orange_terracotta"
                        | "minecraft:yellow_terracotta"
                        | "minecraft:brown_terracotta"
                        | "minecraft:dirt"
                        | "minecraft:coarse_dirt"
                        | "minecraft:grass_block"
                        | "minecraft:podzol"
                        | "minecraft:mycelium"
                ))
            }
            _ => Ok(true),
        }
    }

    /// Snow layer survival (`SnowLayerBlock.canSurvive` with the AIR state the
    /// mod's accessor passes): the below block must not be one that forbids
    /// snow layers and must have a full up face (or be snow itself).
    fn snow_can_survive(&mut self, below: [i32; 3]) -> Result<bool> {
        let state = self.c.world.block(below)?;
        if matches!(
            self.c.name(state),
            "minecraft:ice"
                | "minecraft:packed_ice"
                | "minecraft:blue_ice"
                | "minecraft:frosted_ice"
                | "minecraft:barrier"
        ) {
            return Ok(false);
        }
        if self.c.name(state) == "minecraft:snow" {
            return Ok(true);
        }
        Ok(self.c.world.face_sturdy(below, Direction::Up)?)
    }

    /// `CactusBlock.canSurvive`: no solid or lava horizontal neighbour, ground
    /// is cactus or sand, and no liquid above.
    fn cactus_can_survive(&mut self, pos: [i32; 3]) -> Result<bool> {
        for d in [
            Direction::North,
            Direction::East,
            Direction::South,
            Direction::West,
        ] {
            let n = legacy::offset(pos, d, 1);
            let s = self.c.world.block(n)?;
            let lava = self.c.world.fluid(n)?.kind().same_family(FluidKind::Lava);
            if self.is_solid(s) || lava {
                return Ok(false);
            }
        }
        let below = [pos[0], pos[1] - 1, pos[2]];
        let ground = self.c.world.block(below)?;
        let ground_ok = matches!(
            self.c.name(ground),
            "minecraft:cactus" | "minecraft:sand" | "minecraft:red_sand"
        );
        let above = self.c.world.block([pos[0], pos[1] + 1, pos[2]])?;
        Ok(ground_ok && !self.is_liquid(above))
    }

    /// `BetterMineshaftPiece.fill(WorldGenLevel, BoundingBox, ..., BlockState)`.
    fn fill_state(&mut self, min: [i32; 3], max: [i32; 3], state: BlockStateId) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    // Don't allow overwriting placed chains.
                    if self.get(x, y, z)? == chain {
                        continue;
                    }
                    let pos = self.f.world_pos(x, y, z);
                    if self.can_survive(state, pos)? {
                        self.place(state, x, y, z)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `fill(..., BlockStateRandomizer)`.
    fn fill_selector(
        &mut self,
        min: [i32; 3],
        max: [i32; 3],
        selector: &Randomizer,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if self.get(x, y, z)? == chain {
                        continue;
                    }
                    let state = selector.get(self.c.random);
                    let pos = self.f.world_pos(x, y, z);
                    if self.can_survive(state, pos)? {
                        self.place(state, x, y, z)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `replaceAirOrChains(..., BlockState)`.
    fn replace_air_or_chains_state(
        &mut self,
        min: [i32; 3],
        max: [i32; 3],
        state: BlockStateId,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if let Some(curr) = self.get_fixed(x, y, z)? {
                        if self.c.is_air(curr) || curr == chain {
                            let pos = self.f.world_pos(x, y, z);
                            if self.can_survive(state, pos)? {
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `replaceAirOrChains(..., BlockStateRandomizer)`.
    fn replace_air_or_chains_selector(
        &mut self,
        min: [i32; 3],
        max: [i32; 3],
        selector: &Randomizer,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if let Some(curr) = self.get_fixed(x, y, z)? {
                        if self.c.is_air(curr) || curr == chain {
                            let state = selector.get(self.c.random);
                            let pos = self.f.world_pos(x, y, z);
                            if self.can_survive(state, pos)? {
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceFill(..., BlockState)`.
    fn chance_fill_state(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
        state: BlockStateId,
    ) -> Result<()> {
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if self.c.random.float() < probability {
                        let pos = self.f.world_pos(x, y, z);
                        if self.can_survive(state, pos)? {
                            self.place(state, x, y, z)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceReplaceAir(WorldGenLevel, BoundingBox, ..., chance, min..max, BlockState)`.
    fn chance_replace_air_volume(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
        state: BlockStateId,
    ) -> Result<()> {
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if self.c.random.float() < probability {
                        if let Some(curr) = self.get_fixed(x, y, z)? {
                            if self.c.is_air(curr) {
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceReplaceNonAir(..., BlockState)`: guaranteed to replace liquid.
    fn chance_replace_non_air_state(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
        state: BlockStateId,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if let Some(curr) = self.get_fixed(x, y, z)? {
                        if curr != chain {
                            let liquid = self.c.is_liquid(curr);
                            if liquid || (self.c.random.float() < probability && !self.c.is_air(curr))
                            {
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceReplaceNonAir(..., BlockStateRandomizer)`: liquid retries up to
    /// ten draws to avoid placing air where liquid was.
    fn chance_replace_non_air_selector(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
        selector: &Randomizer,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if let Some(curr) = self.get_fixed(x, y, z)? {
                        if curr != chain {
                            let liquid = self.c.is_liquid(curr);
                            if liquid || (self.c.random.float() < probability && !self.c.is_air(curr))
                            {
                                let mut state = selector.get(self.c.random);
                                if liquid {
                                    let mut attempts = 0;
                                    while (state == self.air || state == self.cave_air)
                                        && attempts < 10
                                    {
                                        state = selector.get(self.c.random);
                                        attempts += 1;
                                    }
                                }
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceReplaceSolid`.
    fn chance_replace_solid(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
        state: BlockStateId,
    ) -> Result<()> {
        let chain = self.chain;
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    if self.c.random.float() < probability {
                        if let Some(curr) = self.get_fixed(x, y, z)? {
                            if curr != chain && self.is_solid(curr) {
                                self.place(state, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `chanceAddBlock`: one draw, then `canSurvive`.
    fn chance_add_block(
        &mut self,
        probability: f32,
        state: BlockStateId,
        x: i32,
        y: i32,
        z: i32,
    ) -> Result<()> {
        if self.c.random.float() < probability {
            let pos = self.f.world_pos(x, y, z);
            if self.can_survive(state, pos)? {
                self.place(state, x, y, z)?;
            }
        }
        Ok(())
    }

    /// The mod's single-block `chanceReplaceAir(world, random, chance, block,
    /// x, y, z, box)`. Its Java condition is
    /// `nextFloat() < chance && block.canSurvive(...) && block.is(AIR) ||
    /// block.is(CAVE_AIR)` on the *placed* state, so for every non-air state
    /// (the rails it is called with) it only draws the float and places
    /// nothing. Kept literally: the draw is part of the stream.
    fn chance_replace_air_single(
        &mut self,
        probability: f32,
        state: BlockStateId,
        x: i32,
        y: i32,
        z: i32,
    ) -> Result<()> {
        let draw = self.c.random.float();
        let mut cond = false;
        if draw < probability {
            if self.can_survive(state, self.f.world_pos(x, y, z))?
                && self.name(state) == "minecraft:air"
            {
                cond = true;
            }
        }
        if !cond && self.name(state) == "minecraft:cave_air" {
            cond = true;
        }
        if cond {
            self.place(state, x, y, z)?;
        }
        Ok(())
    }

    /// `fillColumnBetween(world, state, mutable, minY, maxY)` (direct sets, no
    /// piece transform or box clip).
    fn fill_column(
        &mut self,
        state: BlockStateId,
        x: i32,
        z: i32,
        min_y: i32,
        max_y: i32,
    ) -> Result<()> {
        for y in min_y..max_y {
            self.c.world.set([x, y, z], state, 2)?;
        }
        Ok(())
    }

    /// `generateLeg`: a support column down through replaceable blocks.
    fn generate_leg(&mut self, x: i32, z: i32, selector: &Randomizer) -> Result<()> {
        let min_y = self.c.world.min_y()?;
        let mut y = -1;
        let mut state = self.get(x, y, z)?;
        while self.f.world_y(y) > min_y + 1 && self.replaceable(state) {
            let chosen = selector.get(self.c.random);
            self.place(chosen, x, y, z)?;
            y -= 1;
            state = self.get(x, y, z)?;
        }
        Ok(())
    }

    /// `canHangChainBelow`: `Block.canSupportCenter(level, pos, DOWN)` and not
    /// a falling block.
    fn can_hang_chain_below(&mut self, pos: [i32; 3], state: BlockStateId) -> Result<bool> {
        Ok(self.c.world.center_sturdy(pos, Direction::Down)? && !falling(self.name(state)))
    }

    /// `canPlaceColumnOnTopOf`: not a rail and not lava.
    fn can_place_column_on_top_of(&self, state: BlockStateId) -> bool {
        !matches!(self.name(state), "minecraft:rail" | "minecraft:lava")
    }

    /// `generateLegOrChain`: a leg, or a chain up to the ceiling when lava is
    /// below. True when a leg was generated.
    fn generate_leg_or_chain(
        &mut self,
        x: i32,
        z: i32,
        selector: &Randomizer,
    ) -> Result<bool> {
        let min_y = self.c.world.min_y()?;
        let max_y = self.c.world.max_y()?;
        let mut y = -1;
        let mut state = self.get(x, y, z)?;
        let mut lava_below = false;
        while self.f.world_y(y) > min_y + 1 && self.replaceable(state) {
            if self.name(state) == "minecraft:lava" {
                lava_below = true;
                break;
            }
            y -= 1;
            state = self.get(x, y, z)?;
        }
        if lava_below {
            let base = self.f.world_pos(x, 0, z);
            if !self.c.chunk_box.is_inside(base) {
                return Ok(false);
            }
            let real_chain_y = self.f.world_y(0);
            let chain = self.chain;
            let mut length = 1;
            let mut can_generate_chain = true;
            while can_generate_chain {
                let at = [base[0], real_chain_y + length, base[2]];
                let curr = self.c.world.block(at)?;
                let curr_replaceable = self.replaceable(curr);
                if !curr_replaceable && self.can_hang_chain_below(at, curr)? {
                    let support = self.cfg.block_states.support;
                    self.c
                        .world
                        .set([base[0], real_chain_y + 1, base[2]], support, 2)?;
                    self.fill_column(chain, base[0], base[2], real_chain_y + 2, real_chain_y + length)?;
                    return Ok(false);
                }
                can_generate_chain =
                    length <= 50 && curr_replaceable && at[1] < max_y - 1;
                length += 1;
            }
        } else {
            self.generate_leg(x, z, selector)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// `generatePillarDownOrChainUp(world, random, box, x, z, pillarStartY,
    /// chainStartY, chainBlock)`.
    #[allow(clippy::too_many_arguments)]
    fn generate_pillar_down_or_chain_up(
        &mut self,
        x: i32,
        z: i32,
        pillar_start_y: i32,
        chain_start_y: i32,
        chain_state: BlockStateId,
    ) -> Result<()> {
        let start = self.f.world_pos(x, pillar_start_y, z);
        if !self.c.chunk_box.is_inside(start) {
            return Ok(());
        }
        let real_pillar_y = self.f.world_y(pillar_start_y);
        let real_chain_y = self.f.world_y(chain_start_y);
        let min_y = self.c.world.min_y()?;
        let max_y = self.c.world.max_y()?;
        let chain = self.chain;
        let small_leg = self.cfg.block_states.small_leg;
        let mut length = 1;
        let mut can_generate_leg = true;
        let mut can_generate_chain = true;
        while can_generate_leg || can_generate_chain {
            if can_generate_leg {
                let at = [start[0], real_pillar_y - length, start[2]];
                let curr = self.c.world.block(at)?;
                let replaceable =
                    self.replaceable(curr) && self.name(curr) != "minecraft:lava";
                if !replaceable && self.can_place_column_on_top_of(curr) {
                    self.fill_column(
                        small_leg,
                        start[0],
                        start[2],
                        real_pillar_y - length + 1,
                        real_pillar_y,
                    )?;
                    return Ok(());
                }
                can_generate_leg =
                    length <= 20 && replaceable && at[1] > min_y + 1;
            }
            if can_generate_chain {
                let at = [start[0], real_chain_y + length, start[2]];
                let curr = self.c.world.block(at)?;
                let replaceable = self.replaceable(curr);
                if !replaceable && self.can_hang_chain_below(at, curr)? {
                    self.set([start[0], real_chain_y + 1, start[2]], chain_state)?;
                    self.fill_column(chain, start[0], start[2], real_chain_y + 2, real_chain_y + length)?;
                    return Ok(());
                }
                can_generate_chain =
                    length <= 50 && replaceable && at[1] < max_y - 1;
            }
            length += 1;
        }
        Ok(())
    }

    /// The `(x, y, z)` overload: pillar and chain both start at `y`, the chain
    /// head is the support block state.
    fn generate_pillar_or_chain(&mut self, x: i32, y: i32, z: i32) -> Result<()> {
        let support = self.cfg.block_states.support;
        self.generate_pillar_down_or_chain_up(x, z, y, y, support)
    }

    /// `addBarrel`: a barrel facing up with the loot table, unless the block
    /// there is already a barrel. Draws the loot seed (`nextLong`).
    fn add_barrel(&mut self, x: i32, y: i32, z: i32, table: &str) -> Result<bool> {
        let pos = self.f.world_pos(x, y, z);
        if !self.c.chunk_box.is_inside(pos) {
            return Ok(false);
        }
        let current = self.c.world.block(pos)?;
        if self.name(current) == "minecraft:barrel" {
            return Ok(false);
        }
        let state = self.c.state_with("barrel", &[("facing", "up")]);
        self.c.world.set(pos, state, 2)?;
        self.c.loot_table(pos, "minecraft:barrel", table)?;
        Ok(true)
    }

    /// `addVines(world, box, facing, random, chance, min..max)`.
    fn add_vines(
        &mut self,
        facing: Direction,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
    ) -> Result<()> {
        let step = facing.normal();
        let opposite = facing.opposite();
        let face = if axis_of(facing) == Axis::X {
            facing
        } else {
            opposite
        };
        let vine = self
            .c
            .state_with("vine", &[(legacy::direction_name(face), "true")]);
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let (nx, ny, nz) = (x + step[0], y + step[1], z + step[2]);
                    let here = self.get(x, y, z)?;
                    if !self.c.is_air(here) {
                        continue;
                    }
                    let next = self.get(nx, ny, nz)?;
                    if self.name(next) == "minecraft:ladder" {
                        continue;
                    }
                    // Approximation: the mod asks Block.isFaceFull of the
                    // neighbour's collision shape, positioned at the moved
                    // local position; this asks the neighbour cell's face
                    // sturdiness toward the vine instead.
                    let neighbor_pos = self.f.world_pos(nx, ny, nz);
                    let face_full = !self.c.is_air(next)
                        && self.c.chunk_box.is_inside(neighbor_pos)
                        && self.c.world.face_sturdy(neighbor_pos, opposite)?;
                    if face_full && self.c.random.float() < probability {
                        self.place(vine, x, y, z)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `addVines` for all four horizontal faces, in the mod's order
    /// EAST, WEST, NORTH, SOUTH.
    fn add_vines_all(
        &mut self,
        probability: f32,
        min: [i32; 3],
        max: [i32; 3],
    ) -> Result<()> {
        for facing in [
            Direction::East,
            Direction::West,
            Direction::North,
            Direction::South,
        ] {
            self.add_vines(facing, probability, min, max)?;
        }
        Ok(())
    }

    /// `supportBlockState` with its north/south connections made: wall sides
    /// TALL, fence/gate booleans true, and `up` cleared if present (legs
    /// variant 1).
    fn support_ns_variant(&self, state: BlockStateId) -> BlockStateId {
        let mut s = state;
        if self.c.property(s, "north_wall").is_some()
            && self.c.property(s, "south_wall").is_some()
        {
            s = self.c.with_property(s, "north_wall", "tall");
            s = self.c.with_property(s, "south_wall", "tall");
        } else if self.c.property(s, "north").is_some() && self.c.property(s, "south").is_some() {
            s = self.c.with_property(s, "north", "true");
            s = self.c.with_property(s, "south", "true");
        }
        if self.c.property(s, "up").is_some() {
            s = self.c.with_property(s, "up", "false");
        }
        s
    }

    /// `supportBlockState` with its east/west connections made (big and small
    /// supports).
    fn support_ew_variant(&self, state: BlockStateId) -> BlockStateId {
        let mut s = state;
        if self.c.property(s, "east_wall").is_some() && self.c.property(s, "west_wall").is_some() {
            s = self.c.with_property(s, "east_wall", "tall");
            s = self.c.with_property(s, "west_wall", "tall");
        } else if self.c.property(s, "east").is_some() && self.c.property(s, "west").is_some() {
            s = self.c.with_property(s, "east", "true");
            s = self.c.with_property(s, "west", "true");
        }
        s
    }

    /// `BetterMineshaftPiece.addBiomeDecorations`. `Approximation`: the lush
    /// and dripstone configured features (`MOSS_PATCH`, `LUSH_CAVES_CLAY`,
    /// `MOSS_PATCH_CEILING`, `DRIPSTONE_CLUSTER`, `POINTED_DRIPSTONE`) cannot
    /// run inside a piece, so single stand-in blocks are placed and **no**
    /// random values are drawn for them (Java's features draw a variable
    /// number, so a lush/dripstone variant's stream diverges from this point
    /// on). Every other decoration's draws and order are exact.
    fn add_biome_decorations(&mut self, min: [i32; 3], max: [i32; 3]) -> Result<()> {
        let cfg = self.cfg;
        let dc = cfg.decoration_chances;
        let main_name = self.c.name(cfg.block_states.main).to_owned();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let pos = self.f.world_pos(x, y, z);
                    let state = self.get(x, y, z)?;
                    let state_below = self.get(x, y - 1, z)?;

                    // Snow layers
                    if dc.snow_chance > 0.0 {
                        if self.c.random.float() < dc.snow_chance
                            && self.c.is_air(state)
                            && self
                                .snow_can_survive([pos[0], pos[1] - 1, pos[2]])
                                .unwrap_or(false)
                        {
                            let layers = (self.c.random.int(2) + 1).to_string();
                            let snow = self.c.state_with("snow", &[("layers", &layers)]);
                            self.place(snow, x, y, z)?;
                        }
                    }

                    if dc.lush_decorations {
                        // Moss & ground plants
                        if self.c.chunk_box.is_inside(pos) && self.c.random.float() < 0.005 {
                            self.lush_moss(pos)?;
                        }
                        // Clay, water, dripleaf
                        if self.c.chunk_box.is_inside(pos) && self.c.random.float() < 0.005 {
                            self.lush_clay(pos)?;
                        }
                        // Moss ceiling & cave vines
                        if self.c.chunk_box.is_inside(pos) && self.c.random.float() < 0.005 {
                            self.lush_moss_ceiling(pos)?;
                        }
                        // Moss layers
                        let below_main = self.c.name(state_below) == main_name;
                        if below_main && self.c.is_air(state) {
                            let below_pos = [pos[0], pos[1] - 1, pos[2]];
                            if self
                                .c
                                .world
                                .face_sturdy(below_pos, Direction::Up)
                                .unwrap_or(false)
                            {
                                let carpet = self.c.state("moss_carpet");
                                self.place(carpet, x, y, z)?;
                            }
                        }
                    }

                    if dc.dripstone_decorations {
                        if self.c.chunk_box.is_inside(pos) && self.c.random.float() < 0.02 {
                            self.dripstone_cluster(pos)?;
                        }
                        if self.c.chunk_box.is_inside(pos) && self.c.random.float() < 0.02 {
                            self.pointed_dripstone(pos)?;
                        }
                    }

                    // Cacti
                    if dc.cactus_chance > 0.0 && self.c.random.float() < dc.cactus_chance {
                        if self.c.is_air(state)
                            && self.cactus_can_survive(pos).unwrap_or(false)
                        {
                            let cactus = self.c.state_with("cactus", &[("age", "0")]);
                            self.place(cactus, x, y, z)?;
                            let above = self.get(x, y + 1, z)?;
                            if self.c.random.float() < 0.5 && self.name(above) == "minecraft:air" {
                                self.place(cactus, x, y + 1, z)?;
                            }
                        }
                    }

                    // Dead bushes
                    if dc.dead_bush_chance > 0.0 && self.c.random.float() < dc.dead_bush_chance {
                        let ground = matches!(
                            self.name(state_below),
                            "minecraft:sand"
                                | "minecraft:red_sand"
                                | "minecraft:terracotta"
                                | "minecraft:white_terracotta"
                                | "minecraft:orange_terracotta"
                                | "minecraft:yellow_terracotta"
                                | "minecraft:brown_terracotta"
                                | "minecraft:dirt"
                        );
                        if self.c.is_air(state) && ground {
                            let bush = self.c.state("dead_bush");
                            self.place(bush, x, y, z)?;
                        }
                    }

                    // Mushrooms
                    if dc.mushroom_chance > 0.0 {
                        if self.c.is_air(state)
                            && self
                                .c
                                .world
                                .center_sturdy([pos[0], pos[1] - 1, pos[2]], Direction::Up)
                                .unwrap_or(false)
                        {
                            let r = self.c.random.float();
                            if r < dc.mushroom_chance / 2.0 {
                                let red = self.c.state("red_mushroom");
                                self.place(red, x, y, z)?;
                            } else if r < dc.mushroom_chance {
                                let brown = self.c.state("brown_mushroom");
                                self.place(brown, x, y, z)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Stand-in for `CaveFeatures.MOSS_PATCH`.
    fn lush_moss(&mut self, pos: [i32; 3]) -> Result<()> {
        let state = self.c.world.block(pos)?;
        if !self.c.is_air(state) {
            return Ok(());
        }
        let below = [pos[0], pos[1] - 1, pos[2]];
        let above = [pos[0], pos[1] + 1, pos[2]];
        let supported =
            self.c.world.face_sturdy(below, Direction::Up)?
                || self.c.world.face_sturdy(above, Direction::Down)?;
        if supported {
            let moss = self.c.state("moss_block");
            self.c.world.set(pos, moss, 2)?;
        }
        Ok(())
    }

    /// Stand-in for `CaveFeatures.LUSH_CAVES_CLAY`.
    fn lush_clay(&mut self, pos: [i32; 3]) -> Result<()> {
        let state = self.c.world.block(pos)?;
        if !self.c.is_air(state) && !self.c.is_liquid(state) {
            return Ok(());
        }
        let below = [pos[0], pos[1] - 1, pos[2]];
        if self.c.world.face_sturdy(below, Direction::Up)? {
            let clay = self.c.state("clay");
            self.c.world.set(pos, clay, 2)?;
        }
        Ok(())
    }

    /// Stand-in for `CaveFeatures.MOSS_PATCH_CEILING`.
    fn lush_moss_ceiling(&mut self, pos: [i32; 3]) -> Result<()> {
        let state = self.c.world.block(pos)?;
        if !self.c.is_air(state) {
            return Ok(());
        }
        let above = [pos[0], pos[1] + 1, pos[2]];
        if self.c.world.face_sturdy(above, Direction::Down)? {
            let moss = self.c.state("moss_block");
            self.c.world.set(pos, moss, 2)?;
        }
        Ok(())
    }

    /// Stand-in for `CaveFeatures.DRIPSTONE_CLUSTER`.
    fn dripstone_cluster(&mut self, pos: [i32; 3]) -> Result<()> {
        self.place_dripstone(pos, "frustum")
    }

    /// Stand-in for `CaveFeatures.POINTED_DRIPSTONE`.
    fn pointed_dripstone(&mut self, pos: [i32; 3]) -> Result<()> {
        self.place_dripstone(pos, "tip")
    }

    fn place_dripstone(&mut self, pos: [i32; 3], thickness: &str) -> Result<()> {
        let state = self.c.world.block(pos)?;
        if !self.c.is_air(state) {
            return Ok(());
        }
        let above = [pos[0], pos[1] + 1, pos[2]];
        let below = [pos[0], pos[1] - 1, pos[2]];
        let pointed = if self.c.world.face_sturdy(above, Direction::Down)? {
            self.c.state_with(
                "pointed_dripstone",
                &[("vertical_direction", "down"), ("thickness", thickness)],
            )
        } else if self.c.world.face_sturdy(below, Direction::Up)? {
            self.c.state_with(
                "pointed_dripstone",
                &[("vertical_direction", "up"), ("thickness", thickness)],
            )
        } else {
            return Ok(());
        };
        self.c.world.set(pos, pointed, 2)?;
        Ok(())
    }

    /// A chest minecart or TNT minecart at the block's centre
    /// (`setInitialPos(pos + 0.5)`); a chest cart sets the abandoned mineshaft
    /// loot table with `nextLong()`.
    fn add_minecart(&mut self, pos: [i32; 3], kind: &str, loot: bool) -> Result<()> {
        let mut nbt = legacy::spawn_nbt(kind, pos, false, false);
        let p = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 0.5,
            f64::from(pos[2]) + 0.5,
        ];
        nbt.insert(
            "Pos".into(),
            Tag::List(p.iter().map(|v| Tag::Double(v.to_bits())).collect()),
        );
        // As the proto chunk saves a fresh cart (see mineshaft.rs).
        nbt.insert("HasTicked".into(), Tag::Byte(1));
        nbt.insert("Fire".into(), Tag::Short(0));
        if loot {
            let seed = self.c.random.long();
            nbt.insert(
                "LootTable".into(),
                Tag::String(ABANDONED_MINESHAFT.into()),
            );
            nbt.insert("LootTableSeed".into(), Tag::Long(seed));
        }
        self.c.world.entity(nbt)?;
        Ok(())
    }
}

/// `BlockStateProperties.HORIZONTAL_FACING` of a state, defaulting to north.
fn facing_of(c: &PieceContext<'_>, state: BlockStateId) -> Direction {
    match c.property(state, "facing") {
        Some("south") => Direction::South,
        Some("east") => Direction::East,
        Some("west") => Direction::West,
        _ => Direction::North,
    }
}

impl Ctx<'_, '_, '_> {
    /// `nextFloat() < probability` against a `double` rate (ConfigModule).
    fn chance(&mut self, probability: f64) -> bool {
        f64::from(self.c.random.float()) < probability
    }

    /// `VerticalEntrance.postProcess`.
    fn post_vertical_entrance(&mut self, st: &mut VerticalEntranceState) -> Result<()> {
        let air = self.air;
        let mut local_y_end = st.local_y_end;
        if !st.has_tunnel {
            // VerticalEntrance.determineDirection
            let max_y = self.c.world.max_y()?;
            let mut min_surface_height = max_y;
            for x_offset in -2..=2 {
                for z_offset in -2..=2 {
                    let real_x = st.center_pos[0] + x_offset;
                    let real_z = st.center_pos[2] + z_offset;
                    if let Some(surface) = surface_height(self.c, real_x, real_z) {
                        if surface > 1 {
                            min_surface_height = min_surface_height.min(surface);
                        }
                    }
                }
            }
            // Require surface opening to be above sea level.
            if min_surface_height < 60 || min_surface_height == max_y {
                return Ok(());
            }
            let ceiling_height = min_surface_height - 2;
            let floor_height = ceiling_height - 4;
            let y_axis_len = ceiling_height - st.center_pos[1] + 1;
            st.y_axis_len = y_axis_len;
            local_y_end = y_axis_len - 1;
            st.local_y_end = local_y_end;
            let radius = 8;
            let max_radial_dist = 3;
            'outer: for radial in 0..max_radial_dist {
                // Direction.values() without UP/DOWN: NORTH, SOUTH, WEST, EAST.
                for direction in [
                    Direction::North,
                    Direction::South,
                    Direction::West,
                    Direction::East,
                ] {
                    let step = direction.normal();
                    let offset = radius * radial + 2;
                    let mut pos = [
                        st.center_pos[0] + step[0] * offset,
                        st.center_pos[1] + step[1] * offset,
                        st.center_pos[2] + step[2] * offset,
                    ];
                    for i in (radial * radius)..(radial * radius + radius) {
                        if let Some(surface) = surface_height(self.c, pos[0], pos[2]) {
                            if surface <= floor_height && surface > 1 {
                                st.has_tunnel = true;
                                st.tunnel_direction = Some(direction);
                                st.tunnel_floor_altitude =
                                    ceiling_height - 4 - self.f.bounding_box.min[1];
                                st.tunnel_length = i;
                                break 'outer;
                            }
                        }
                        pos[0] += step[0];
                        pos[1] += step[1];
                        pos[2] += step[2];
                    }
                }
            }
        }
        if !st.has_tunnel {
            return Ok(());
        }
        let tunnel_floor_altitude = st.tunnel_floor_altitude;
        let tunnel_direction = st.tunnel_direction;
        let tunnel_length = st.tunnel_length;
        let cfg = self.cfg;
        // generateVerticalShaft. `SHAFT_LOCAL_XZ_START` = 22, `..._END` = 26.
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [22, 0, 22],
            [26, local_y_end, 26],
            &cfg.block_state_randomizers.main,
        )?;
        self.replace_air_or_chains_state([22, 0, 22], [26, local_y_end, 26], cfg.block_states.main)?;
        self.fill_state([23, 1, 23], [25, local_y_end - 1, 25], air)?;
        self.replace_air_or_chains_state([23, 0, 23], [25, 0, 25], cfg.block_states.main)?;
        self.replace_air_or_chains_state([24, 1, 22], [24, local_y_end - 4, 22], cfg.block_states.main)?;
        let ladder = self.c.state("ladder");
        self.fill_state([24, 1, 23], [24, local_y_end - 4, 23], ladder)?;
        // Doorway
        self.fill_state([23, 1, 26], [25, 2, 26], cfg.block_states.stone_wall)?;
        self.fill_state([24, 3, 26], [24, 3, 26], cfg.block_states.stone_slab)?;
        self.fill_state([24, 1, 26], [24, 2, 26], air)?;
        // Decorations
        self.add_biome_decorations([23, 0, 23], [25, 1, 25])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [23, 0, 23],
            [25, local_y_end - 4, 25],
        )?;
        // Leg supports underneath to prevent floating.
        self.generate_leg(22, 22, &cfg.block_state_randomizers.leg)?;
        self.generate_leg(22, 26, &cfg.block_state_randomizers.leg)?;
        self.generate_leg(26, 22, &cfg.block_state_randomizers.leg)?;
        self.generate_leg(26, 26, &cfg.block_state_randomizers.leg)?;

        // generateSurfaceTunnel
        let Some(facing) = self.f.orientation else {
            return Ok(());
        };
        let Some(tunnel_dir) = tunnel_direction else {
            return Ok(());
        };
        let rotation_difference = y_rot(facing) - y_rot(tunnel_dir);
        let relative = from_y_rot(180.0 - rotation_difference);
        let (mut start_x, mut start_z, mut end_x, mut end_z) = (0, 0, 0, 0);
        if relative == Direction::North {
            start_x = 22;
            start_z = 26;
            end_x = 26;
            end_z = 26 + tunnel_length;
        } else if (relative == Direction::West
            && !matches!(facing, Direction::South | Direction::West))
            || (relative == Direction::East && matches!(facing, Direction::South | Direction::West))
        {
            start_x = 22 - tunnel_length;
            start_z = 22;
            end_x = 22;
            end_z = 26;
        } else if relative == Direction::South {
            start_x = 22;
            start_z = 22 - tunnel_length;
            end_x = 26;
            end_z = 22;
        } else if matches!(relative, Direction::East | Direction::West) {
            start_x = 26;
            start_z = 22;
            end_x = 26 + tunnel_length;
            end_z = 26;
        }
        let floor_altitude = tunnel_floor_altitude;
        self.chance_replace_non_air_selector(
            0.6,
            [start_x, floor_altitude, start_z],
            [end_x, floor_altitude + 4, end_z],
            &cfg.block_state_randomizers.main,
        )?;
        let same_axis = axis_of(facing) == axis_of(tunnel_dir);
        if same_axis {
            self.replace_air_or_chains_state(
                [start_x + 1, floor_altitude, start_z],
                [end_x - 1, floor_altitude, end_z],
                cfg.block_states.main,
            )?;
            self.fill_state(
                [start_x + 1, floor_altitude + 1, start_z],
                [end_x - 1, floor_altitude + 3, end_z],
                air,
            )?;
        } else {
            self.replace_air_or_chains_state(
                [start_x, floor_altitude, start_z + 1],
                [end_x, floor_altitude, end_z - 1],
                cfg.block_states.main,
            )?;
            self.fill_state(
                [start_x, floor_altitude + 1, start_z + 1],
                [end_x, floor_altitude + 3, end_z - 1],
                air,
            )?;
        }
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [start_x + 1, floor_altitude, start_z + 1],
            [end_x - 1, floor_altitude + 4, end_z - 1],
        )?;
        // Supports: mark positions where the centre floor block is solid.
        let mut valid: Vec<bool>;
        if same_axis {
            let len = (end_z - start_z + 1).max(0) as usize;
            valid = vec![false; len];
            for z in 0..len as i32 {
                let state = self.get(start_x + 2, floor_altitude, start_z + z)?;
                if self.is_solid(state) {
                    valid[z as usize] = true;
                }
            }
        } else {
            let len = (end_x - start_x + 1).max(0) as usize;
            valid = vec![false; len];
            for x in 0..len as i32 {
                let state = self.get(start_x + x, floor_altitude, start_z + 2)?;
                if self.is_solid(state) {
                    valid[x as usize] = true;
                }
            }
        }
        let cobweb = self.c.state("cobweb");
        let support = cfg.block_states.support;
        let main = cfg.block_states.main;
        if same_axis {
            let mut z = start_z;
            while z <= end_z {
                let r = self.c.random.int(4);
                let covered = valid[(z - start_z) as usize];
                if r == 0 && covered {
                    self.fill_state(
                        [start_x + 1, floor_altitude + 1, z],
                        [start_x + 1, floor_altitude + 2, z],
                        support,
                    )?;
                    self.fill_state(
                        [start_x + 3, floor_altitude + 1, z],
                        [start_x + 3, floor_altitude + 2, z],
                        support,
                    )?;
                    self.fill_state(
                        [start_x + 1, floor_altitude + 3, z],
                        [start_x + 3, floor_altitude + 3, z],
                        main,
                    )?;
                    self.chance_replace_non_air_state(
                        0.25,
                        [start_x + 1, floor_altitude + 3, z],
                        [start_x + 3, floor_altitude + 3, z],
                        support,
                    )?;
                    self.chance_replace_air_volume(
                        0.15,
                        [start_x + 1, floor_altitude + 3, z - 1],
                        [start_x + 1, floor_altitude + 3, z + 1],
                        cobweb,
                    )?;
                    self.chance_replace_air_volume(
                        0.15,
                        [start_x + 3, floor_altitude + 3, z - 1],
                        [start_x + 3, floor_altitude + 3, z + 1],
                        cobweb,
                    )?;
                    z += 3;
                }
                z += 1;
            }
        } else {
            let mut x = start_x;
            while x <= end_x {
                let r = self.c.random.int(4);
                let covered = valid[(x - start_x) as usize];
                if r == 0 && covered {
                    self.fill_state(
                        [x, floor_altitude + 1, start_z + 1],
                        [x, floor_altitude + 2, start_z + 1],
                        support,
                    )?;
                    self.fill_state(
                        [x, floor_altitude + 1, start_z + 3],
                        [x, floor_altitude + 2, start_z + 3],
                        support,
                    )?;
                    self.fill_state(
                        [x, floor_altitude + 3, start_z + 1],
                        [x, floor_altitude + 3, start_z + 3],
                        main,
                    )?;
                    self.chance_replace_non_air_state(
                        0.25,
                        [x, floor_altitude + 3, start_z + 1],
                        [x, floor_altitude + 3, start_z + 3],
                        support,
                    )?;
                    self.chance_replace_air_volume(
                        0.15,
                        [x - 1, floor_altitude + 3, start_z + 1],
                        [x + 1, floor_altitude + 3, start_z + 1],
                        cobweb,
                    )?;
                    self.chance_replace_air_volume(
                        0.15,
                        [x - 1, floor_altitude + 3, start_z + 3],
                        [x + 1, floor_altitude + 3, start_z + 3],
                        cobweb,
                    )?;
                    x += 3;
                }
                x += 1;
            }
        }
        Ok(())
    }

    /// `BigTunnel.postProcess`.
    fn post_big_tunnel(
        &mut self,
        small_shaft_left_entrances: &[[i32; 3]],
        small_shaft_right_entrances: &[[i32; 3]],
        side_room_entrances: &[BoundingBox],
        big_supports: &[i32],
        small_supports: &[i32],
        gravel_deposits: &[(i32, i32)],
    ) -> Result<()> {
        const X_END: i32 = 8;
        const Y_END: i32 = 7;
        const Z_END: i32 = 23;
        let air = self.air;
        let cfg = self.cfg;
        // Randomize blocks and floor.
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        // Fill with air.
        self.fill_state([1, 1, 0], [X_END - 1, Y_END - 3, Z_END], air)?;
        self.fill_state([2, Y_END - 3, 0], [X_END - 2, Y_END - 2, Z_END], air)?;
        self.fill_state([3, Y_END - 1, 0], [X_END - 3, Y_END - 1, Z_END], air)?;
        let main = cfg.block_states.main;
        self.replace_air_or_chains_state([1, 0, 0], [X_END - 1, 0, Z_END], main)?;

        // generateSmallShaftEntrances
        for (entrances, right) in [
            (small_shaft_left_entrances, false),
            (small_shaft_right_entrances, true),
        ] {
            for entrance in entrances {
                let (x, y, z) = (entrance[0], entrance[1], entrance[2]);
                let mut num_covered = 0;
                for i in z..=z + 2 {
                    for j in x..=x + 1 {
                        let bs = self.get(j, y + 3, i)?;
                        if !self.c.is_air(bs) && self.name(bs) != "minecraft:iron_chain" {
                            num_covered += 1;
                        }
                    }
                }
                self.fill_state([x, y, z], [x + 1, y + 2, z + 2], air)?;
                self.replace_air_or_chains_state([x, y - 1, z], [x + 1, y - 1, z + 2], main)?;
                if num_covered < 2 {
                    continue;
                }
                let support = cfg.block_states.support;
                if !right {
                    self.place(support, x, y + 1, z)?;
                    self.place(support, x, y + 1, z + 2)?;
                    self.fill_state([x + 1, y, z], [x + 1, y + 1, z], support)?;
                    self.fill_state([x + 1, y, z + 2], [x + 1, y + 1, z + 2], support)?;
                } else {
                    self.place(support, x + 1, y + 1, z)?;
                    self.place(support, x + 1, y + 1, z + 2)?;
                    self.fill_state([x, y, z], [x, y + 1, z], support)?;
                    self.fill_state([x, y, z + 2], [x, y + 1, z + 2], support)?;
                }
                self.chance_fill_state(0.75, [x, y + 2, z], [x + 1, y + 2, z + 2], main)?;
                self.fill_state([x, y + 1, z + 1], [x + 1, y + 1, z + 1], air)?;
            }
        }

        // generateSideRoomOpenings
        for entrance in side_room_entrances {
            self.replace_air_or_chains_selector(
                [entrance.min[0], 0, entrance.min[2]],
                [entrance.max[0], 0, entrance.max[2]],
                &cfg.block_state_randomizers.brick,
            )?;
            match self.c.random.int(3) {
                0 => {
                    self.fill_state(
                        [entrance.min[0], entrance.min[1], entrance.min[2] + 2],
                        [entrance.max[0], entrance.max[1], entrance.max[2] - 2],
                        air,
                    )?;
                }
                1 => {
                    self.fill_state(
                        [entrance.min[0], entrance.min[1], entrance.min[2] + 2],
                        [entrance.max[0], entrance.max[1] - 1, entrance.min[2] + 2],
                        air,
                    )?;
                    self.fill_state(
                        [entrance.min[0], entrance.min[1], entrance.min[2] + 4],
                        [entrance.max[0], entrance.max[1] - 1, entrance.min[2] + 5],
                        air,
                    )?;
                    self.fill_state(
                        [entrance.min[0], entrance.min[1], entrance.min[2] + 7],
                        [entrance.max[0], entrance.max[1] - 1, entrance.min[2] + 7],
                        air,
                    )?;
                }
                _ => {}
            }
        }

        // generateLegs
        let leg_selector = &cfg.block_state_randomizers.leg;
        match cfg.leg_variant {
            LegVariant::Edge => {
                let support = self.support_ns_variant(cfg.block_states.support);
                for x in [1, X_END - 1] {
                    if self.generate_leg_or_chain(x, 0, leg_selector)? {
                        self.replace_air_or_chains_state([x, -1, 1], [x, -1, 5], support)?;
                        self.replace_air_or_chains_state([x, -2, 1], [x, -2, 3], support)?;
                        self.replace_air_or_chains_state([x, -3, 1], [x, -3, 2], support)?;
                        self.replace_air_or_chains_state([x, -5, 1], [x, -4, 1], support)?;
                    }
                    if self.generate_leg_or_chain(x, 11, leg_selector)? {
                        self.replace_air_or_chains_state([x, -1, 6], [x, -1, 10], support)?;
                        self.replace_air_or_chains_state([x, -2, 8], [x, -2, 10], support)?;
                        self.replace_air_or_chains_state([x, -3, 9], [x, -3, 10], support)?;
                        self.replace_air_or_chains_state([x, -5, 10], [x, -4, 10], support)?;
                    }
                    if self.generate_leg_or_chain(x, 12, leg_selector)? {
                        self.replace_air_or_chains_state([x, -1, 13], [x, -1, 17], support)?;
                        self.replace_air_or_chains_state([x, -2, 13], [x, -2, 15], support)?;
                        self.replace_air_or_chains_state([x, -3, 13], [x, -3, 14], support)?;
                        self.replace_air_or_chains_state([x, -5, 13], [x, -4, 13], support)?;
                    }
                    if self.generate_leg_or_chain(x, Z_END, leg_selector)? {
                        self.replace_air_or_chains_state([x, -1, 18], [x, -1, 22], support)?;
                        self.replace_air_or_chains_state([x, -2, 20], [x, -2, 22], support)?;
                        self.replace_air_or_chains_state([x, -3, 21], [x, -3, 22], support)?;
                        self.replace_air_or_chains_state([x, -5, 22], [x, -4, 22], support)?;
                    }
                }
            }
            LegVariant::Inner => {
                for z in [0, 7, 14, 21] {
                    self.generate_leg(2, z + 1, leg_selector)?;
                    self.generate_leg(X_END - 2, z + 1, leg_selector)?;
                    self.replace_air_or_chains_selector(
                        [1, -1, z],
                        [X_END - 1, -1, z + 2],
                        leg_selector,
                    )?;
                    self.replace_air_or_chains_selector(
                        [2, -1, z + 3],
                        [2, -1, z + 3],
                        leg_selector,
                    )?;
                    self.replace_air_or_chains_selector(
                        [X_END - 2, -1, z + 3],
                        [X_END - 2, -1, z + 3],
                        leg_selector,
                    )?;
                    self.replace_air_or_chains_selector(
                        [3, -1, z + 3],
                        [X_END - 3, -1, z + 6],
                        leg_selector,
                    )?;
                    self.replace_air_or_chains_selector(
                        [2, -1, z + 6],
                        [2, -1, z + 6],
                        leg_selector,
                    )?;
                    self.replace_air_or_chains_selector(
                        [X_END - 2, -1, z + 6],
                        [X_END - 2, -1, z + 6],
                        leg_selector,
                    )?;
                    for (x, dz) in [
                        (2, 0),
                        (X_END - 2, 0),
                        (2, 2),
                        (X_END - 2, 2),
                    ] {
                        self.replace_air_or_chains_selector(
                            [x, -2, z + dz],
                            [x, -2, z + dz],
                            leg_selector,
                        )?;
                    }
                    for x in [1, X_END - 1, 3, X_END - 3] {
                        self.replace_air_or_chains_selector(
                            [x, -2, z + 1],
                            [x, -2, z + 1],
                            leg_selector,
                        )?;
                    }
                }
            }
        }

        // generateBigSupports
        let cobweb = self.c.state("cobweb");
        let web_chance = rates::COBWEB_F32;
        let support_base = cfg.block_states.support;
        let support_ew = self.support_ew_variant(support_base);
        for &z in big_supports {
            let mut num_covered = 0;
            for x in 2..=X_END - 2 {
                let bs = self.get(x, 7, z)?;
                if !self.c.is_air(bs) && self.name(bs) != "minecraft:iron_chain" {
                    num_covered += 1;
                }
            }
            if num_covered < 2 {
                continue;
            }
            let slab = cfg.block_states.slab;
            self.chance_fill_state(0.6, [1, 1, z], [2, 1, z + 2], slab)?;
            self.chance_fill_state(0.6, [X_END - 2, 1, z], [X_END - 1, 1, z + 2], slab)?;
            self.place(main, 1, 1, z + 1)?;
            self.place(main, X_END - 1, 1, z + 1)?;
            self.place(main, 1, 4, z + 1)?;
            self.place(main, X_END - 1, 4, z + 1)?;
            self.fill_state([2, 5, z + 1], [X_END - 2, 5, z + 1], main)?;
            self.fill_state([1, 2, z + 1], [1, 3, z + 1], support_base)?;
            self.fill_state([X_END - 1, 2, z + 1], [X_END - 1, 3, z + 1], support_base)?;
            self.chance_replace_non_air_state(
                0.4,
                [2, 5, z + 1],
                [X_END - 2, 5, z + 1],
                support_ew,
            )?;
            self.chance_replace_air_volume(web_chance, [1, 1, z], [1, 4, z + 2], cobweb)?;
            self.chance_replace_air_volume(
                web_chance,
                [X_END - 1, 1, z],
                [X_END - 1, 4, z + 2],
                cobweb,
            )?;
            self.chance_replace_air_volume(
                web_chance,
                [2, 5, z],
                [X_END - 2, 5, z + 2],
                cobweb,
            )?;
            self.chance_replace_air_volume(
                web_chance,
                [2, 4, z + 1],
                [X_END - 2, 4, z + 1],
                cobweb,
            )?;
            self.chance_replace_air_volume(
                web_chance,
                [3, 6, z + 1],
                [X_END - 3, 6, z + 1],
                cobweb,
            )?;
        }

        // generateSmallSupports
        for &z in small_supports {
            let mut num_covered = 0;
            for x in 2..=X_END - 2 {
                let bs = self.get(x, 7, z)?;
                if !self.c.is_air(bs) && self.name(bs) != "minecraft:iron_chain" {
                    num_covered += 1;
                }
            }
            if num_covered < 2 {
                continue;
            }
            self.place(main, 2, 1, z)?;
            self.place(main, X_END - 2, 1, z)?;
            self.place(support_base, 2, 2, z)?;
            self.place(support_base, X_END - 2, 2, z)?;
            self.place(main, 2, 3, z)?;
            self.place(main, X_END - 2, 3, z)?;
            self.fill_state([3, 4, z], [X_END - 3, 4, z], main)?;
            self.chance_replace_non_air_state(
                0.5,
                [3, 4, z],
                [X_END - 3, 4, z],
                support_ew,
            )?;
            self.chance_fill_state(0.4, [2, 3, z], [X_END - 2, 3, z], support_ew)?;
            self.place(support_ew, 3, 3, z)?;
            self.place(support_ew, X_END - 3, 3, z)?;
            self.chance_replace_air_volume(
                web_chance,
                [2, 3, z - 1],
                [X_END - 2, 4, z + 1],
                cobweb,
            )?;
            self.chance_replace_air_volume(
                web_chance,
                [3, 5, z],
                [X_END - 3, 5, z],
                cobweb,
            )?;
        }

        // generateChestCarts
        for z in 0..=Z_END {
            if self.chance(rates::MAIN_SHAFT_CHEST_CART) {
                let pos = self.f.world_pos(X_END / 2, 1, z);
                if self.c.chunk_box.is_inside(pos) {
                    let below = self.c.world.block([pos[0], pos[1] - 1, pos[2]])?;
                    if !self.c.is_air(below) {
                        self.add_minecart(pos, "minecraft:chest_minecart", true)?;
                    }
                }
            }
        }
        // generateTntCarts
        for z in 0..=Z_END {
            if self.chance(rates::MAIN_SHAFT_TNT_CART) {
                let pos = self.f.world_pos(X_END / 2, 1, z);
                if self.c.chunk_box.is_inside(pos) {
                    let below = self.c.world.block([pos[0], pos[1] - 1, pos[2]])?;
                    if !self.c.is_air(below) {
                        self.add_minecart(pos, "minecraft:tnt_minecart", false)?;
                    }
                }
            }
        }

        // generateGravelDeposits
        let gravel = cfg.block_states.gravel;
        for &(z, side) in gravel_deposits {
            let (wall_x, mid_x, inner_x) = if side == 0 {
                (1, 2, 3)
            } else {
                (X_END - 1, X_END - 2, X_END - 3)
            };
            self.replace_air_or_chains_state([wall_x, 1, z], [wall_x, 2, z + 2], gravel)?;
            let top = 3 + self.c.random.int(2);
            self.replace_air_or_chains_state([wall_x, 3, z + 1], [wall_x, top, z + 1], gravel)?;
            self.chance_replace_air_volume(0.5, [wall_x, 3, z], [wall_x, 3, z + 2], gravel)?;
            let mid_top = 2 + self.c.random.int(2);
            self.replace_air_or_chains_state([mid_x, 1, z + 1], [mid_x, mid_top, z + 1], gravel)?;
            let mid2_top = 1 + self.c.random.int(2);
            self.replace_air_or_chains_state([mid_x, 1, z], [mid_x, mid2_top, z + 2], gravel)?;
            self.chance_replace_air_volume(0.5, [inner_x, 1, z], [inner_x, 1, z + 2], gravel)?;
        }

        // Decorations
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;

        // generateLanterns
        let lantern = self.c.state_with("lantern", &[("hanging", "true")]);
        let mut z = 0;
        while z <= Z_END {
            let mut x = 3;
            while x <= X_END - 3 {
                if self.chance(rates::LANTERN) {
                    let pos = self.f.world_pos(x, Y_END - 1, z);
                    if self
                        .c
                        .world
                        .center_sturdy([pos[0], pos[1] + 1, pos[2]], Direction::Down)?
                    {
                        self.place(lantern, x, Y_END - 1, z)?;
                        z += 20;
                    }
                }
                x += 1;
            }
            z += 1;
        }

        // generateRails
        let rail = self.c.state("rail");
        for z in 0..=Z_END {
            let draw = self.c.random.float();
            if draw < 0.5 {
                let here = self.get(X_END / 2, 1, z)?;
                let airlike = self.name(here) == "minecraft:air"
                    || self.name(here) == "minecraft:cave_air";
                if airlike {
                    let pos = self.f.world_pos(X_END / 2, 1, z);
                    if self
                        .c
                        .world
                        .face_sturdy([pos[0], pos[1] - 1, pos[2]], Direction::Up)?
                    {
                        self.place(rail, X_END / 2, 1, z)?;
                    }
                }
            }
        }
        let powered = self
            .c
            .state_with("powered_rail", &[("powered", "true")]);
        let mut blocks_since_last_rail = 0;
        for n in 0..=Z_END {
            blocks_since_last_rail += 1;
            let roll = self.c.random.int(20) == 0;
            let here = self.get(X_END / 2, 1, n)?;
            if (roll || blocks_since_last_rail > 25) && self.name(here) == "minecraft:rail" {
                self.place(powered, X_END / 2, 1, n)?;
                blocks_since_last_rail = 0;
            }
        }
        Ok(())
    }
}

impl Ctx<'_, '_, '_> {
    fn place_furnace_with_coal(&mut self, x: i32, y: i32, z: i32) -> Result<()> {
        let furnace = self.c.state_with("furnace", &[("facing", "north")]);
        if !self.place(furnace, x, y, z)? {
            return Ok(());
        }
        let count = self.c.random.int(33);
        let pos = self.f.world_pos(x, y, z);
        let mut nbt = Compound::new();
        nbt.insert("id".into(), Tag::String("minecraft:furnace".into()));
        if count > 0 {
            let mut stack = Compound::new();
            stack.insert("Slot".into(), Tag::Byte(1));
            stack.insert("id".into(), Tag::String("minecraft:coal".into()));
            stack.insert("count".into(), Tag::Int(count));
            nbt.insert("Items".into(), Tag::List(vec![Tag::Compound(stack)]));
        }
        self.c.world.block_entity(pos, nbt)?;
        Ok(())
    }

    /// `SmallTunnel.postProcess`.
    fn post_small_tunnel(&mut self, supports: &[i32]) -> Result<()> {
        const X_END: i32 = 4;
        const Y_END: i32 = 4;
        const Z_END: i32 = 7;
        let air = self.air;
        let cfg = self.cfg;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 1, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        self.fill_state([1, 1, 0], [X_END - 1, Y_END - 1, Z_END], air)?;
        let main = cfg.block_states.main;
        self.replace_air_or_chains_state([1, 0, 0], [X_END - 1, 0, Z_END], main)?;

        // generateSupports
        let support_base = cfg.block_states.support;
        let support_ew = self.support_ew_variant(support_base);
        let cobweb = self.c.state("cobweb");
        for &z in supports {
            let mut num_covered = 0;
            for x in 1..=3 {
                let bs = self.get(x, 4, z)?;
                if !self.c.is_air(bs) && self.name(bs) != "minecraft:iron_chain" {
                    num_covered += 1;
                }
            }
            if num_covered < 2 {
                continue;
            }
            self.fill_state([1, 1, z], [1, 2, z], support_base)?;
            self.fill_state([3, 1, z], [3, 2, z], support_base)?;
            self.fill_state([1, 3, z], [3, 3, z], main)?;
            self.chance_replace_non_air_state(0.25, [1, 3, z], [3, 3, z], support_ew)?;
            self.chance_replace_air_volume(
                rates::COBWEB_F32,
                [1, 3, z - 1],
                [1, 3, z + 1],
                cobweb,
            )?;
            self.chance_replace_air_volume(
                rates::COBWEB_F32,
                [3, 3, z - 1],
                [3, 3, z + 1],
                cobweb,
            )?;
        }

        // generateRails
        let rail = self.c.state("rail");
        for z in 0..=Z_END {
            let draw = self.c.random.float();
            if draw < 0.5 {
                let here = self.get(2, 1, z)?;
                let airlike = matches!(self.name(here), "minecraft:air" | "minecraft:cave_air");
                if airlike {
                    let pos = self.f.world_pos(2, 1, z);
                    if self
                        .c
                        .world
                        .face_sturdy([pos[0], pos[1] - 1, pos[2]], Direction::Up)?
                    {
                        self.place(rail, 2, 1, z)?;
                    }
                }
            }
        }
        // Place powered rails: the mod's single-block chanceReplaceAir (see
        // its note); it draws and places nothing for a rail state.
        let powered = self
            .c
            .state_with("powered_rail", &[("powered", "true")]);
        for n in 0..=Z_END {
            self.chance_replace_air_single(0.07, powered, 2, 1, n)?;
        }

        // generateChestCarts
        for z in 0..=Z_END {
            if self.chance(rates::SMALL_SHAFT_CHEST_CART) {
                let pos = self.f.world_pos(2, 1, z);
                if self.c.chunk_box.is_inside(pos) {
                    let below = self.c.world.block([pos[0], pos[1] - 1, pos[2]])?;
                    if !self.c.is_air(below) {
                        self.add_minecart(pos, "minecraft:chest_minecart", true)?;
                    }
                }
            }
        }
        // generateTntCarts
        for z in 0..=Z_END {
            if self.chance(rates::SMALL_SHAFT_TNT_CART) {
                let pos = self.f.world_pos(2, 1, z);
                if self.c.chunk_box.is_inside(pos) {
                    let below = self.c.world.block([pos[0], pos[1] - 1, pos[2]])?;
                    if !self.c.is_air(below) {
                        self.add_minecart(pos, "minecraft:tnt_minecart", false)?;
                    }
                }
            }
        }

        // Decorations
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        self.add_biome_decorations([1, 0, 0], [X_END - 1, Y_END - 1, Z_END - 1])?;

        // generateTorches
        let torch_east = self.c.state_with("wall_torch", &[("facing", "east")]);
        let torch_west = self.c.state_with("wall_torch", &[("facing", "west")]);
        let air_default = self.air;
        for z in 0..=Z_END {
            if supports.contains(&z) {
                continue;
            }
            let r = f64::from(self.c.random.float());
            if r < rates::TORCH / 2.0 {
                let pos = self.f.world_pos(1, 2, z);
                let adj = self.f.world_pos(0, 2, z);
                let pos_state = self.c.world.block(pos)?;
                let adj_state = self.c.world.block(adj)?;
                if self.c.is_air(pos_state) && adj_state != air_default {
                    self.replace_air_or_chains_state([1, 2, z], [1, 2, z], torch_east)?;
                }
            } else if r < rates::TORCH {
                let pos = self.f.world_pos(X_END - 1, 2, z);
                let adj = self.f.world_pos(X_END, 2, z);
                let pos_state = self.c.world.block(pos)?;
                let adj_state = self.c.world.block(adj)?;
                if self.c.is_air(pos_state) && adj_state != air_default {
                    self.replace_air_or_chains_state(
                        [X_END - 1, 2, z],
                        [X_END - 1, 2, z],
                        torch_west,
                    )?;
                }
            }
        }

        // generatePillarsOrChains
        self.generate_pillar_or_chain(1, 0, 1)?;
        self.generate_pillar_or_chain(X_END - 1, 0, 1)?;
        self.generate_pillar_or_chain(1, 0, Z_END - 1)?;
        self.generate_pillar_or_chain(X_END - 1, 0, Z_END - 1)?;

        // replaceExistingChainsWithChainBlock
        for x in 0..=X_END {
            for z in 0..=Z_END {
                let state = self.get(x, 1, z)?;
                if self.name(state) == "minecraft:iron_chain" {
                    self.place(support_base, x, 1, z)?;
                }
            }
        }
        Ok(())
    }

    /// `SmallTunnelStairs.postProcess`.
    fn post_small_tunnel_stairs(&mut self) -> Result<()> {
        const X_END: i32 = 4;
        const Y_END: i32 = 8;
        const Z_END: i32 = 4;
        let air = self.air;
        let cfg = self.cfg;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 1, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        let main = cfg.block_states.main;
        let powered_asc = self
            .c
            .state_with("powered_rail", &[("powered", "true"), ("shape", "ascending_north")]);
        let rail_ns = self.c.state_with("rail", &[("shape", "north_south")]);
        let rail_asc = self.c.state_with("rail", &[("shape", "ascending_north")]);
        for i in 0..5 {
            self.fill_state([1, i + 1, i], [X_END - 1, i + 4, i], air)?;
            self.chance_replace_non_air_selector(
                0.5,
                [1, i, i],
                [X_END - 1, i, i],
                &cfg.block_state_randomizers.main,
            )?;
            self.replace_air_or_chains_state([1, i, i], [X_END - 1, i, i], main)?;
            let rail = if i == 0 {
                powered_asc
            } else if i == 4 {
                rail_ns
            } else {
                rail_asc
            };
            // The mod's single-block chanceReplaceAir: draws only.
            self.chance_replace_air_single(0.5, rail, 2, i + 1, i)?;
        }
        // Decorations
        self.add_biome_decorations([1, 0, 0], [X_END - 1, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        Ok(())
    }

    /// `SmallTunnelTurn.postProcess`.
    fn post_small_tunnel_turn(&mut self, turn_direction: TurnDirection) -> Result<()> {
        const X_END: i32 = 4;
        const Y_END: i32 = 4;
        const Z_END: i32 = 4;
        let air = self.air;
        let cfg = self.cfg;
        let direction = self.f.orientation.unwrap_or(Direction::North);
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 1, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        self.fill_state([1, 1, 0], [X_END - 1, Y_END - 1, Z_END - 1], air)?;
        let main = cfg.block_states.main;
        self.replace_air_or_chains_state([1, 0, 0], [3, 0, 3], main)?;
        let rail = self.c.state("rail");
        self.fill_state([2, 1, 0], [2, 1, 1], rail)?;
        let left = match (turn_direction, direction) {
            (TurnDirection::Left, Direction::North | Direction::East) => true,
            (TurnDirection::Right, Direction::South | Direction::West) => true,
            _ => false,
        };
        let sw = self.c.state_with("rail", &[("shape", "south_west")]);
        let se = self.c.state_with("rail", &[("shape", "south_east")]);
        let ew = self.c.state_with("rail", &[("shape", "east_west")]);
        if left {
            self.fill_state([0, 1, 1], [0, Y_END - 1, Z_END - 1], air)?;
            self.replace_air_or_chains_state([0, 0, 1], [0, 0, 3], main)?;
            self.fill_state([2, 1, 2], [2, 1, 2], sw)?;
            self.fill_state([0, 1, 2], [1, 1, 2], ew)?;
        } else {
            self.fill_state([X_END, 1, 1], [X_END, Y_END - 1, Z_END - 1], air)?;
            self.replace_air_or_chains_state([4, 0, 1], [4, 0, 3], main)?;
            self.fill_state([2, 1, 2], [2, 1, 2], se)?;
            self.fill_state([X_END - 1, 1, 2], [X_END, 1, 2], ew)?;
        }
        // Decorations
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        self.generate_pillar_or_chain(1, 0, 1)?;
        self.generate_pillar_or_chain(X_END - 1, 0, 1)?;
        self.generate_pillar_or_chain(1, 0, Z_END - 1)?;
        self.generate_pillar_or_chain(X_END - 1, 0, Z_END - 1)?;
        Ok(())
    }

    /// `LayeredIntersection4.postProcess`.
    fn post_layered_intersection4(&mut self) -> Result<()> {
        const X_END: i32 = 6;
        const Y_END: i32 = 8;
        const Z_END: i32 = 6;
        let air = self.air;
        let cfg = self.cfg;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 1, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        self.fill_state([2, 1, 2], [4, 1, 4], air)?;
        self.fill_state([2, 2, 1], [4, 2, 5], air)?;
        self.fill_state([2, 3, 0], [4, 6, 6], air)?;
        self.fill_state([0, 3, 2], [6, 6, 4], air)?;
        let main = cfg.block_states.main;
        let brick = &cfg.block_state_randomizers.brick;
        for (min, max) in [
            ([2, 2, 0], [2, 3, 1]),
            ([4, 2, 0], [4, 3, 1]),
            ([2, 2, 5], [2, 3, 6]),
            ([4, 2, 5], [4, 3, 6]),
        ] {
            self.fill_state(min, max, main)?;
            self.chance_replace_non_air_selector(0.1, min, max, brick)?;
        }
        for (x, y, z) in [
            (3, 2, 0),
            (3, 1, 1),
            (3, 0, 2),
            (3, 0, 3),
            (3, 0, 4),
            (3, 1, 5),
            (3, 2, 6),
        ] {
            self.place(main, x, y, z)?;
        }
        // Bottom rails (single-block chanceReplaceAir: draws only).
        let rail_asc_south = self.c.state_with("rail", &[("shape", "ascending_south")]);
        let rail_asc_north = self.c.state_with("rail", &[("shape", "ascending_north")]);
        let powered_ns = self
            .c
            .state_with("powered_rail", &[("shape", "north_south"), ("powered", "true")]);
        self.chance_replace_air_single(0.5, rail_asc_south, 3, 3, 0)?;
        self.chance_replace_air_single(0.5, rail_asc_south, 3, 2, 1)?;
        self.chance_replace_air_single(0.5, rail_asc_south, 3, 1, 2)?;
        self.chance_replace_air_single(0.5, powered_ns, 3, 1, 3)?;
        self.chance_replace_air_single(0.5, rail_asc_north, 3, 1, 4)?;
        self.chance_replace_air_single(0.5, rail_asc_north, 3, 2, 5)?;
        self.chance_replace_air_single(0.5, rail_asc_north, 3, 3, 6)?;
        // Top wood
        self.fill_state([0, 3, 2], [1, 3, 4], main)?;
        self.fill_state([2, 4, 2], [4, 4, 4], main)?;
        self.fill_state([5, 3, 2], [6, 3, 4], main)?;
        // Top rails
        let powered_ew = self
            .c
            .state_with("powered_rail", &[("shape", "east_west"), ("powered", "true")]);
        let rail_asc_east = self.c.state_with("rail", &[("shape", "ascending_east")]);
        let rail_asc_west = self.c.state_with("rail", &[("shape", "ascending_west")]);
        let rail_ew = self.c.state_with("rail", &[("shape", "east_west")]);
        self.chance_replace_air_single(0.5, powered_ew, 0, 4, 3)?;
        self.chance_replace_air_single(0.5, rail_asc_east, 1, 4, 3)?;
        self.chance_fill_state(0.5, [2, 5, 3], [4, 5, 3], rail_ew)?;
        self.chance_replace_air_single(0.5, rail_asc_west, 5, 4, 3)?;
        self.chance_replace_air_single(0.5, powered_ew, 6, 4, 3)?;
        // Decorations
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        Ok(())
    }

    /// `LayeredIntersection5.postProcess`.
    fn post_layered_intersection5(&mut self) -> Result<()> {
        const X_END: i32 = 4;
        const Y_END: i32 = 9;
        const Z_END: i32 = 4;
        let air = self.air;
        let cfg = self.cfg;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 1, 0],
            [X_END, Y_END, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.chance_replace_non_air_selector(
            cfg.replacement_rate,
            [0, 0, 0],
            [X_END, 0, Z_END],
            &cfg.block_state_randomizers.floor,
        )?;
        self.fill_state([0, 1, 0], [X_END, Y_END - 1, Z_END - 1], air)?;
        self.fill_state([0, 5, Z_END], [X_END, Y_END - 1, Z_END], air)?;
        let main = cfg.block_states.main;
        self.replace_air_or_chains_state([0, 0, 0], [X_END, 0, Z_END - 1], main)?;
        let rail_ns = self.c.state_with("rail", &[("shape", "north_south")]);
        let rail_ew = self.c.state_with("rail", &[("shape", "east_west")]);
        for (x, y, z, state) in [
            (2, 1, 0, rail_ns),
            (2, 1, 1, rail_ns),
            (0, 1, 2, rail_ew),
            (1, 1, 2, rail_ew),
            (3, 1, 2, rail_ew),
            (4, 1, 2, rail_ew),
        ] {
            self.chance_replace_air_single(0.5, state, x, y, z)?;
        }
        // Second floor bottom
        self.fill_state([0, 5, 0], [X_END, 5, Z_END], main)?;
        self.chance_replace_non_air_selector(
            0.5,
            [0, 5, 0],
            [X_END, 5, Z_END],
            &cfg.block_state_randomizers.main,
        )?;
        self.fill_state([1, 5, 1], [X_END - 1, 5, Z_END - 1], air)?;
        // Pillars
        let leg = &cfg.block_state_randomizers.leg;
        for (x, z) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
            self.fill_selector([x, 1, z], [x, Y_END - 1, z], leg)?;
        }
        // Ladders
        let ladder = self.c.state_with("ladder", &[("facing", "south")]);
        self.fill_state([2, 1, 3], [2, 5, 3], ladder)?;
        // Decorations
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        let small_leg = cfg.block_states.small_leg;
        for (x, z) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
            self.generate_pillar_down_or_chain_up(x, z, 0, Y_END - 1, small_leg)?;
        }
        Ok(())
    }

    /// `SideRoom.postProcess`.
    fn post_side_room(&mut self, has_downstairs: bool) -> Result<()> {
        const X_END: i32 = 9;
        const Y_END: i32 = 4;
        const Z_END: i32 = 4;
        let air = self.air;
        let cfg = self.cfg;
        // Fill with stone then clean out with air.
        self.fill_selector(
            [0, 0, 0],
            [X_END, 1, Z_END],
            &cfg.block_state_randomizers.brick,
        )?;
        self.chance_replace_non_air_selector(
            1.0,
            [0, 2, 0],
            [X_END, Y_END - 1, Z_END],
            &cfg.block_state_randomizers.brick,
        )?;
        self.fill_state([1, 1, 1], [X_END - 1, Y_END - 1, Z_END], air)?;
        // Ceiling positions for the iron bars.
        let mut ceiling = [[false; 5]; 10];
        for x in 0..=X_END {
            for z in 0..=Z_END {
                if let Some(curr) = self.get_fixed(x, Y_END, z)? {
                    if curr != self.air {
                        let state = cfg.block_state_randomizers.brick.get(self.c.random);
                        self.place(state, x, Y_END, z)?;
                        ceiling[x as usize][z as usize] = true;
                    }
                }
            }
        }
        if !has_downstairs {
            for (x, z) in [(1, 1), (1, Z_END - 1), (X_END - 1, 1), (X_END - 1, Z_END - 1)] {
                self.generate_leg(x, z, &cfg.block_state_randomizers.brick)?;
            }
        }
        // Furnaces
        if self.c.random.int(2) == 0 {
            self.place_furnace_with_coal(2, 1, 1)?;
        }
        if self.c.random.int(2) == 0 {
            self.place_furnace_with_coal(1, 1, 1)?;
        }
        // Crafting table
        let crafting = self.c.state("crafting_table");
        self.chance_add_block(0.5, crafting, 3, 1, 1)?;
        // Barrel with loot
        if self.c.random.int(4) == 0 {
            self.add_barrel(X_END - 1, 1, 1, ABANDONED_MINESHAFT)?;
        }
        // Entrance to spider lair
        if has_downstairs {
            let ladder = self.c.state_with("ladder", &[("facing", "north")]);
            self.place(ladder, 6, 0, 1)?;
            let mut trapdoor = cfg.block_states.trapdoor;
            if self.c.property(trapdoor, "facing").is_some() {
                trapdoor = self.c.with_property(trapdoor, "facing", "north");
            }
            self.place(trapdoor, 6, 1, 1)?;
        }
        // Decorations: generateIronBarSupports
        let bars = self.c.state("iron_bars");
        let mut invalid_xs: Vec<i32> = Vec::new();
        let mut z = 2;
        while z <= 3 {
            let mut x = 2;
            while x <= 7 {
                if invalid_xs.contains(&x) || !ceiling[x as usize][z as usize] {
                    x += 1;
                    continue;
                }
                if self.c.random.int(5) == 0 {
                    self.fill_state([x, 1, z], [x, 3, z], bars)?;
                    invalid_xs.push(x);
                    x += 1;
                }
                x += 1;
            }
            z += 1;
        }
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        self.add_vines_all(
            cfg.decoration_chances.vine_chance,
            [1, 0, 1],
            [X_END - 1, Y_END, Z_END - 1],
        )?;
        Ok(())
    }

    /// `SideRoomDungeon.postProcess`.
    fn post_side_room_dungeon(&mut self) -> Result<()> {
        const X_END: i32 = 8;
        const Y_END: i32 = 3;
        const Z_END: i32 = 8;
        let air = self.air;
        let cfg = self.cfg;
        let brick = &cfg.block_state_randomizers.brick;
        self.fill_selector([0, 0, 0], [X_END, Y_END, Z_END], brick)?;
        self.fill_state([1, 1, 1], [X_END - 1, Y_END - 1, Z_END - 1], air)?;
        for (x, z) in [(1, 1), (1, Z_END - 1), (X_END - 1, 1), (X_END - 1, Z_END - 1)] {
            self.generate_leg(x, z, brick)?;
        }
        // Ladders
        let ladder = self.c.state_with("ladder", &[("facing", "north")]);
        self.fill_state([4, 1, 1], [4, 3, 1], ladder)?;
        // Spawner
        let spawner_pos = self.f.world_pos(4, 1, 5);
        self.c.spawner(spawner_pos, "minecraft:cave_spider")?;
        // Cobwebs
        let cobweb = self.c.state("cobweb");
        self.chance_replace_air_volume(0.9, [3, 1, 4], [5, 2, 6], cobweb)?;
        self.chance_replace_air_volume(0.1, [1, 1, 1], [X_END - 1, 2, Z_END], cobweb)?;
        // Chests
        let f = self.f;
        f.create_chest(self.c, 1, 1, Z_END - 1, ABANDONED_MINESHAFT)?;
        if self.c.random.int(2) == 0 {
            f.create_chest(self.c, X_END - 1, 1, Z_END - 1, ABANDONED_MINESHAFT)?;
        }
        // Decorations
        self.add_biome_decorations([0, 0, 0], [X_END, Y_END - 1, Z_END])?;
        Ok(())
    }

    /// `ZombieVillagerRoom.postProcess`.
    fn post_zombie_villager_room(&mut self) -> Result<()> {
        const X_END: i32 = 6;
        const Z_END: i32 = 6;
        let air = self.air;
        let stone = self.c.state("stone");
        let cobble = self.c.state("cobblestone");
        let bricks = self.c.state("stone_bricks");
        let slab = self.c.state("stone_slab");
        let cobble_slab = self.c.state("cobblestone_slab");
        // Outermost walls
        let walls = [
            ([1, 0, 0], [5, 2, 0]),
            ([0, 0, 1], [0, 2, 5]),
            ([X_END, 0, 1], [X_END, 2, 5]),
            ([1, 0, Z_END], [5, 2, Z_END]),
        ];
        for (min, max) in walls {
            self.fill_state(min, max, stone)?;
        }
        // Cobble
        for (min, max) in walls {
            self.chance_replace_non_air_state(0.4, min, max, cobble)?;
        }
        // Stone brick
        for (min, max) in walls {
            self.chance_replace_non_air_state(0.1, min, max, bricks)?;
        }
        // Slabs on top of outermost walls
        let tops = [
            ([2, 3, 0], [4, 3, 0]),
            ([0, 3, 2], [0, 3, 4]),
            ([X_END, 3, 2], [X_END, 3, 4]),
            ([2, 3, Z_END], [4, 3, Z_END]),
        ];
        for (min, max) in tops {
            self.fill_state(min, max, slab)?;
        }
        for (min, max) in tops {
            self.chance_fill_state(0.5, min, max, cobble_slab)?;
        }
        // Second wall/ceiling layer, upside-down stairs
        let stair = |c: &PieceContext<'_>, facing: &str, half: &str, shape: Option<&str>| {
            let mut props = vec![("facing", facing), ("half", half)];
            if let Some(shape) = shape {
                props.push(("shape", shape));
            }
            c.state_with("cobblestone_stairs", &props)
        };
        let s = stair(self.c, "south", "top", None);
        self.fill_state([2, 3, 1], [4, 3, 1], s)?;
        let s = stair(self.c, "west", "top", None);
        self.fill_state([1, 3, 2], [1, 3, 4], s)?;
        let s = stair(self.c, "north", "top", None);
        self.fill_state([2, 3, 5], [4, 3, 5], s)?;
        let s = stair(self.c, "east", "top", None);
        self.fill_state([5, 3, 2], [5, 3, 4], s)?;
        // Corners
        let s = stair(self.c, "south", "top", Some("inner_right"));
        self.place(s, 1, 3, 1)?;
        let s = stair(self.c, "north", "top", Some("inner_left"));
        self.place(s, 1, 3, 5)?;
        let s = stair(self.c, "south", "top", Some("inner_left"));
        self.place(s, 5, 3, 1)?;
        let s = stair(self.c, "north", "top", Some("inner_right"));
        self.place(s, 5, 3, 5)?;
        // Third ceiling layer, formed with bottom-half slabs
        self.fill_state([2, 4, 2], [4, 4, 4], slab)?;
        self.chance_fill_state(0.5, [2, 4, 2], [4, 4, 4], cobble_slab)?;
        self.place(air, 3, 4, 3)?;
        let top_slab = self.c.state_with("stone_slab", &[("type", "top")]);
        self.place(top_slab, 3, 4, 3)?;
        // Floor
        self.fill_state([1, 0, 1], [5, 0, 5], stone)?;
        self.chance_fill_state(0.4, [1, 0, 1], [5, 0, 5], cobble)?;
        self.chance_fill_state(0.1, [1, 0, 1], [5, 0, 5], bricks)?;
        // Fill with air
        self.fill_state([1, 1, 1], [5, 2, 5], air)?;
        self.fill_state([2, 3, 2], [4, 3, 4], air)?;
        // Place door
        self.fill_state([3, 1, 0], [3, 2, 0], air)?;
        let door_lower = self
            .c
            .state_with("iron_door", &[("facing", "north"), ("half", "lower")]);
        let door_upper = self
            .c
            .state_with("iron_door", &[("facing", "north"), ("half", "upper")]);
        self.place(door_lower, 3, 1, 0)?;
        self.place(door_upper, 3, 2, 0)?;
        // Window
        let bars = self.c.state("iron_bars");
        self.fill_state([6, 2, 2], [6, 2, 4], bars)?;
        // Beds
        let bed_foot = self
            .c
            .state_with("black_bed", &[("facing", "north"), ("part", "foot")]);
        let bed_head = self
            .c
            .state_with("black_bed", &[("facing", "north"), ("part", "head")]);
        self.place(bed_foot, 1, 1, 4)?;
        self.place(bed_head, 1, 1, 5)?;
        self.place(bed_foot, 5, 1, 4)?;
        self.place(bed_head, 5, 1, 5)?;
        // Mob spawner
        let spawner_pos = self.f.world_pos(3, 0, 3);
        self.c.spawner(spawner_pos, "minecraft:zombie_villager")?;
        // Wall with redstone torch in corner
        let wall = self.c.state("cobblestone_wall");
        self.place(wall, 1, 1, 1)?;
        let torch = self.c.state("redstone_torch");
        self.place(torch, 1, 2, 1)?;
        // Barrel
        self.add_barrel(5, 1, 1, ABANDONED_MINESHAFT)?;
        // Button for door (inside)
        let button = self.c.state("stone_button");
        self.place(button, 2, 2, 1)?;
        // Anvil
        let anvil = self.c.state("anvil");
        self.place(anvil, 5, 1, 2)?;
        // Decoration block (smithing table, crafting table, blast furnace)
        if self.c.random.float() < 0.33 {
            let s = self.c.state("smithing_table");
            self.place(s, 2, 1, 5)?;
        } else if self.c.random.float() < 0.67 {
            let s = self.c.state("crafting_table");
            self.place(s, 2, 1, 5)?;
        } else {
            let s = self.c.state("blast_furnace");
            self.place(s, 2, 1, 5)?;
        }
        // Cobwebs
        let cobweb = self.c.state("cobweb");
        self.chance_fill_state(0.3, [2, 3, 2], [4, 3, 4], cobweb)?;
        Ok(())
    }

    /// `OreDeposit.postProcess`.
    fn post_ore_deposit(&mut self, ore_type: OreType) -> Result<()> {
        const X_END: i32 = 4;
        const Y_END: i32 = 4;
        const Z_END: i32 = 3;
        let cobble = self.c.state("cobblestone");
        let ore = self.c.state(ore_type.block_name());
        // Fill with cobble
        self.chance_replace_solid(0.9, [0, 0, 0], [X_END, Y_END, Z_END], cobble)?;
        // Ore deposit. Ore is more dense in center than edges.
        self.chance_replace_solid(0.65, [1, 1, 1], [X_END - 1, Y_END - 1, Z_END - 1], ore)?;
        self.chance_replace_solid(0.15, [0, 0, 0], [X_END, Y_END, Z_END], ore)?;
        Ok(())
    }
}

impl LegacyPiece for BetterMineshaftPiece {
    fn bounding_box(&self) -> BoundingBox {
        self.frame.bounding_box
    }

    fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::VerticalEntrance(_) => "bettermineshafts:bmsverticalentrance",
            Kind::BigTunnel { .. } => "bettermineshafts:bmsbigtunnel",
            Kind::SmallTunnel { .. } => "bettermineshafts:bmssmalltunnel",
            Kind::SmallTunnelStairs => "bettermineshafts:bmssmalltunnelstairs",
            Kind::SmallTunnelTurn { .. } => "bettermineshafts:bmssmalltunnelturn",
            Kind::LayeredIntersection4 => "bettermineshafts:bmslayeredintersection4",
            Kind::LayeredIntersection5 => "bettermineshafts:bmslayeredintersection5",
            Kind::SideRoom { .. } => "bettermineshafts:bmssideroom",
            Kind::SideRoomDungeon => "bettermineshafts:bmssideroomdungeon",
            Kind::ZombieVillagerRoom => "bettermineshafts:bmszombievillagerroom",
            Kind::OreDeposit { .. } => "bettermineshafts:bmsoredeposit",
        }
    }

    /// `BetterMineshaftPiece.addAdditionalSaveData` + each subclass's, with the
    /// repo's ids. The config itself is not saved: the mod stores registry
    /// state ids that do not translate, so the structure's decoded config is
    /// handed to [`from_saved`] instead.
    fn save(&self) -> Option<Compound> {
        let mut tag = legacy::piece_tag(
            self.type_name(),
            self.frame.bounding_box,
            self.frame.orientation,
            self.depth,
        );
        let int_list = |values: &[i32]| {
            Tag::List(values.iter().map(|&value| Tag::Int(value)).collect())
        };
        match &self.kind {
            Kind::VerticalEntrance(st) => {
                let state = st.lock().unwrap_or_else(|error| error.into_inner());
                tag.insert("centerPos".into(), Tag::IntArray(state.center_pos.to_vec()));
                tag.insert("yAxisLen".into(), Tag::Int(state.y_axis_len));
                tag.insert("tunnelLen".into(), Tag::Int(state.tunnel_length));
                tag.insert(
                    "floorAltitude".into(),
                    Tag::Int(state.tunnel_floor_altitude),
                );
                let dir = state
                    .tunnel_direction
                    .map_or(-1, |direction| crate::level::data_2d(direction));
                tag.insert("tunnelDir".into(), Tag::Int(dir));
                tag.insert("hasTunnel".into(), Tag::Byte(i8::from(state.has_tunnel)));
            }
            Kind::BigTunnel {
                small_shaft_left_entrances,
                small_shaft_right_entrances,
                side_room_entrances,
                big_supports,
                small_supports,
                gravel_deposits,
            } => {
                tag.insert(
                    "SmallShaftLeftEntrances".into(),
                    Tag::List(
                        small_shaft_left_entrances
                            .iter()
                            .map(|pos| Tag::IntArray(pos.to_vec()))
                            .collect(),
                    ),
                );
                tag.insert(
                    "SmallShaftRightEntrances".into(),
                    Tag::List(
                        small_shaft_right_entrances
                            .iter()
                            .map(|pos| Tag::IntArray(pos.to_vec()))
                            .collect(),
                    ),
                );
                tag.insert(
                    "SideRoomEntrances".into(),
                    Tag::List(
                        side_room_entrances
                            .iter()
                            .map(|b| {
                                Tag::IntArray(vec![
                                    b.min[0], b.min[1], b.min[2], b.max[0], b.max[1], b.max[2],
                                ])
                            })
                            .collect(),
                    ),
                );
                tag.insert("BigSupports".into(), int_list(big_supports));
                tag.insert("SmallSupports".into(), int_list(small_supports));
                tag.insert(
                    "GravelDeposits".into(),
                    Tag::List(
                        gravel_deposits
                            .iter()
                            .map(|&(z, side)| Tag::IntArray(vec![z, side]))
                            .collect(),
                    ),
                );
            }
            Kind::SmallTunnel { supports } => {
                tag.insert("Supports".into(), int_list(supports));
            }
            Kind::SmallTunnelTurn { turn_direction } => {
                let value = match turn_direction {
                    TurnDirection::Left => 0,
                    TurnDirection::Right => 1,
                };
                tag.insert("TurnDirection".into(), Tag::Int(value));
            }
            Kind::SideRoom { has_downstairs } => {
                tag.insert("hasDownstairs".into(), Tag::Byte(i8::from(*has_downstairs)));
            }
            Kind::OreDeposit { ore_type } => {
                tag.insert("OreType".into(), Tag::Int(ore_type.value()));
            }
            Kind::SmallTunnelStairs | Kind::LayeredIntersection4 | Kind::LayeredIntersection5
            | Kind::SideRoomDungeon | Kind::ZombieVillagerRoom => {}
        }
        Some(tag)
    }

    fn post_process(&self, c: &mut PieceContext<'_>) -> Result<()> {
        let mut ctx = Ctx::new(c, self.frame, &self.config);
        match &self.kind {
            Kind::VerticalEntrance(st) => {
                let mut state = st.lock().unwrap_or_else(|error| error.into_inner());
                ctx.post_vertical_entrance(&mut state)
            }
            Kind::BigTunnel {
                small_shaft_left_entrances,
                small_shaft_right_entrances,
                side_room_entrances,
                big_supports,
                small_supports,
                gravel_deposits,
            } => ctx.post_big_tunnel(
                small_shaft_left_entrances,
                small_shaft_right_entrances,
                side_room_entrances,
                big_supports,
                small_supports,
                gravel_deposits,
            ),
            Kind::SmallTunnel { supports } => ctx.post_small_tunnel(supports),
            Kind::SmallTunnelStairs => ctx.post_small_tunnel_stairs(),
            Kind::SmallTunnelTurn { turn_direction } => {
                ctx.post_small_tunnel_turn(*turn_direction)
            }
            Kind::LayeredIntersection4 => ctx.post_layered_intersection4(),
            Kind::LayeredIntersection5 => ctx.post_layered_intersection5(),
            Kind::SideRoom { has_downstairs } => ctx.post_side_room(*has_downstairs),
            Kind::SideRoomDungeon => ctx.post_side_room_dungeon(),
            Kind::ZombieVillagerRoom => ctx.post_zombie_villager_room(),
            Kind::OreDeposit { ore_type } => ctx.post_ore_deposit(*ore_type),
        }
    }
}

/// The tag of a saved `BlockPos` (`BlockPos.CODEC` over an int list/array).
fn read_block_pos(tag: &Tag) -> [i32; 3] {
    match tag {
        Tag::IntArray(v) if v.len() == 3 => [v[0], v[1], v[2]],
        Tag::List(items) if items.len() == 3 => [
            super::saved_legacy::int_value(items.first()),
            super::saved_legacy::int_value(items.get(1)),
            super::saved_legacy::int_value(items.get(2)),
        ],
        _ => [0, 0, 0],
    }
}

/// The tag of a saved `BoundingBox` (`BoundingBox.CODEC`: min xyz, max xyz).
fn read_bbox(tag: &Tag) -> BoundingBox {
    match tag {
        Tag::IntArray(v) if v.len() == 6 => {
            BoundingBox::from_corners([v[0], v[1], v[2]], [v[3], v[4], v[5]])
        }
        _ => BoundingBox::from_corners([0, 0, 0], [0, 0, 0]),
    }
}

fn list_items<'a>(tag: &'a Tag, key: &str) -> &'a [Tag] {
    match tag.get(key) {
        Some(Tag::List(items)) => items.as_slice(),
        _ => &[],
    }
}

/// Every Better Mineshafts piece's tag constructor. `id` is the mod's saved
/// piece id (`StructurePieceTypeModule`'s `bettermineshafts:bms...` names);
/// `config` is the owning structure's decoded config (the tag's numeric state
/// ids cannot be translated here).
pub fn from_saved(
    id: &str,
    tag: &Tag,
    frame: PieceFrame,
    depth: i32,
    config: Arc<MineshaftConfig>,
) -> Option<BetterMineshaftPiece> {
    let int = |key: &str| super::saved_legacy::int(tag, key);
    let flag = |key: &str| super::saved_legacy::flag(tag, key);
    let kind = match id {
        "bettermineshafts:bmsverticalentrance" => {
            let y_axis_len = int("yAxisLen");
            let tunnel_dir = int("tunnelDir");
            Kind::VerticalEntrance(Arc::new(Mutex::new(VerticalEntranceState {
                center_pos: tag.get("centerPos").map(read_block_pos).unwrap_or([0, 0, 0]),
                y_axis_len,
                local_y_end: y_axis_len - 1,
                tunnel_length: int("tunnelLen"),
                tunnel_floor_altitude: int("floorAltitude"),
                tunnel_direction: if tunnel_dir == -1 {
                    None
                } else {
                    Some(super::saved_legacy::direction_2d(tunnel_dir))
                },
                has_tunnel: flag("hasTunnel"),
            })))
        }
        "bettermineshafts:bmsbigtunnel" => {
            let pos_list = |key: &str| -> Vec<[i32; 3]> {
                list_items(tag, key).iter().map(read_block_pos).collect()
            };
            let side_room_entrances = list_items(tag, "SideRoomEntrances")
                .iter()
                .map(read_bbox)
                .collect();
            let big_supports = list_items(tag, "BigSupports")
                .iter()
                .map(|item| super::saved_legacy::int_value(Some(item)))
                .collect();
            let small_supports = list_items(tag, "SmallSupports")
                .iter()
                .map(|item| super::saved_legacy::int_value(Some(item)))
                .collect();
            let gravel_deposits = list_items(tag, "GravelDeposits")
                .iter()
                .map(|item| match item {
                    Tag::IntArray(v) if v.len() >= 2 => (v[0], v[1]),
                    _ => (0, 0),
                })
                .collect();
            Kind::BigTunnel {
                small_shaft_left_entrances: pos_list("SmallShaftLeftEntrances"),
                small_shaft_right_entrances: pos_list("SmallShaftRightEntrances"),
                side_room_entrances,
                big_supports,
                small_supports,
                gravel_deposits,
            }
        }
        "bettermineshafts:bmssmalltunnel" => Kind::SmallTunnel {
            supports: list_items(tag, "Supports")
                .iter()
                .map(|item| super::saved_legacy::int_value(Some(item)))
                .collect(),
        },
        "bettermineshafts:bmssmalltunnelstairs" => Kind::SmallTunnelStairs,
        "bettermineshafts:bmssmalltunnelturn" => Kind::SmallTunnelTurn {
            turn_direction: if int("TurnDirection") == 1 {
                TurnDirection::Right
            } else {
                TurnDirection::Left
            },
        },
        "bettermineshafts:bmslayeredintersection4" => Kind::LayeredIntersection4,
        "bettermineshafts:bmslayeredintersection5" => Kind::LayeredIntersection5,
        "bettermineshafts:bmssideroom" => Kind::SideRoom {
            has_downstairs: flag("hasDownstairs"),
        },
        "bettermineshafts:bmssideroomdungeon" => Kind::SideRoomDungeon,
        "bettermineshafts:bmszombievillagerroom" => Kind::ZombieVillagerRoom,
        "bettermineshafts:bmsoredeposit" => Kind::OreDeposit {
            ore_type: OreType::by_id(int("OreType")),
        },
        _ => return None,
    };
    Some(BetterMineshaftPiece {
        frame,
        depth,
        config,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worldgen::structure::processor::ProcessorRandom;

    /// A PieceRandom handing back a fixed float sequence, the rest unused.
    struct Fixed(RandomSourceCursor);
    struct RandomSourceCursor {
        floats: Vec<f32>,
        next: usize,
    }
    impl ProcessorRandom for Fixed {
        fn float(&mut self) -> f32 {
            let value = self.0.floats[self.0.next.min(self.0.floats.len() - 1)];
            self.0.next += 1;
            value
        }
        fn int(&mut self, _: i32) -> i32 {
            0
        }
        fn long(&mut self) -> i64 {
            0
        }
        fn next_boolean(&mut self) -> bool {
            false
        }
    }
    impl legacy::PieceRandom for Fixed {
        fn boolean(&mut self) -> bool {
            false
        }
        fn double(&mut self) -> f64 {
            0.0
        }
        fn as_any(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    #[test]
    fn randomizer_draws_once_and_walks_entries_in_order() {
        let randomizer = Randomizer {
            default: BlockStateId(9),
            entries: vec![(BlockStateId(1), 0.25), (BlockStateId(2), 0.25)],
        };
        for (target, expected) in [
            (0.0, 1u32),
            (0.249, 1),
            (0.25, 2),
            (0.49, 2),
            (0.5, 9),
            (0.99, 9),
        ] {
            let mut r = Fixed(RandomSourceCursor {
                floats: vec![target],
                next: 0,
            });
            assert_eq!(randomizer.get(&mut r).0, expected, "target {target}");
            assert_eq!(r.0.next, 1, "one draw per get");
        }
    }

    #[test]
    fn boxes_follow_box_from_coords_with_rotation() {
        // 9 x 8 x 24 at (10, 0, 10): north starts at max z, south at min z.
        assert_eq!(
            big_tunnel_box(10, 0, 10, Direction::North),
            BoundingBox::new([10, 0, -13], [18, 7, 10])
        );
        assert_eq!(
            big_tunnel_box(10, 0, 10, Direction::South),
            BoundingBox::new([2, 0, 10], [10, 7, 33])
        );
        assert_eq!(
            big_tunnel_box(10, 0, 10, Direction::West),
            BoundingBox::new([-13, 0, 2], [10, 7, 10])
        );
        assert_eq!(
            big_tunnel_box(10, 0, 10, Direction::East),
            BoundingBox::new([10, 0, 10], [33, 7, 18])
        );
        // LayeredIntersection4 starts 3 below.
        assert_eq!(
            layered_intersection4_box(0, 10, 0, Direction::North),
            BoundingBox::new([-1, 7, -6], [5, 15, 0])
        );
        // SideRoomDungeon (9 x 4 x 9).
        assert_eq!(
            side_room_dungeon_box(0, 10, 0, Direction::East),
            BoundingBox::new([0, 10, -4], [8, 13, 4])
        );
    }

    fn dummy_config() -> Arc<MineshaftConfig> {
        let randomizer = || Randomizer {
            default: BlockStateId(0),
            entries: vec![],
        };
        Arc::new(MineshaftConfig {
            replacement_rate: 0.6,
            leg_variant: LegVariant::Edge,
            decoration_chances: DecorationChances {
                vine_chance: 0.1,
                snow_chance: 0.0,
                cactus_chance: 0.0,
                dead_bush_chance: 0.0,
                mushroom_chance: 0.0,
                gravel_pile_chance: 0.1,
                lush_decorations: false,
                dripstone_decorations: false,
            },
            block_states: BlockStates {
                main: BlockStateId(0),
                support: BlockStateId(0),
                slab: BlockStateId(0),
                gravel: BlockStateId(0),
                stone_wall: BlockStateId(0),
                stone_slab: BlockStateId(0),
                trapdoor: BlockStateId(0),
                small_leg: BlockStateId(0),
            },
            block_state_randomizers: Randomizers {
                main: randomizer(),
                floor: randomizer(),
                brick: randomizer(),
                leg: randomizer(),
            },
        })
    }

    #[test]
    fn generate_builds_a_mineshaft_piece_graph() {
        for seed in 0..24i64 {
            let mut random = WorldgenRandom::new(LegacyRandom::new(0));
            random.set_large_feature_seed(seed, 0, 0);
            let (start, pieces) = generate(seed, &mut random, [0, 0], 0, 320, dummy_config());
            assert_eq!(start, [3, 0, 3]);
            assert!(matches!(pieces.first().unwrap().kind, Kind::VerticalEntrance(_)));
            assert!(pieces.len() > 2, "seed {seed}: only {} pieces", pieces.len());
            assert!(
                pieces
                    .iter()
                    .any(|p| p.type_name() == "bettermineshafts:bmsbigtunnel"),
                "seed {seed}: no big tunnel"
            );
            for p in &pieces {
                let b = p.bounding_box();
                assert!(b.min[0] <= b.max[0] && b.min[1] <= b.max[1] && b.min[2] <= b.max[2]);
                let loaded = from_saved(
                    p.type_name(),
                    &Tag::Compound(p.save().unwrap()),
                    PieceFrame::new(b, p.frame.orientation),
                    p.depth,
                    dummy_config(),
                )
                .expect("saved piece reads back");
                assert_eq!(loaded.type_name(), p.type_name());
                assert_eq!(loaded.bounding_box(), b);
            }
        }
    }

    #[test]
    fn y_rot_round_trips_like_direction() {
        for direction in [
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
        ] {
            assert_eq!(from_y_rot(y_rot(direction)), direction);
        }
        // fromYRot wraps: 180 - (facing - tunnel) lands on the relative side.
        let relative = from_y_rot(180.0 - (y_rot(Direction::North) - y_rot(Direction::North)));
        assert_eq!(relative, Direction::North);
        let relative = from_y_rot(180.0 - (y_rot(Direction::North) - y_rot(Direction::East)));
        assert_eq!(relative, Direction::East);
    }
}
