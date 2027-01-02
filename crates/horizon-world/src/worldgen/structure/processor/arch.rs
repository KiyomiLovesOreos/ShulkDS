//! `horizon:yung_bridge_arch`: Better Fortresses' BridgeArchProcessor.
//!
//! Prismarine stairs (a junction) and prismarine brick stairs in a bridge
//! template become nether bricks and grow a nether-brick arch (pillars, walls
//! and stairs) in the rotated facing direction, unless the block three above
//! the stair is air.

use {
    super::*,
    super::pillars::{Blocks, outside_chunk},
    horizon_core::geometry::Direction,
    serde_json::json,
};

const PRISMARINE: [&str; 2] = [
    "minecraft:prismarine_stairs",
    "minecraft:prismarine_brick_stairs",
];

#[derive(Clone, Debug)]
pub struct BridgeArch {
    bricks: BlockStateId,
    /// `nether_brick_stairs[half=top, shape=straight]` by facing: north,
    /// south, west, east.
    stairs: [BlockStateId; 4],
    /// `nether_brick_wall[up=true]` by the four low sides: north, east, south
    /// and west bits.
    walls: [BlockStateId; 16],
    blocks: Blocks,
}

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn facing_index(d: Direction) -> usize {
    match d {
        Direction::North => 0,
        Direction::South => 1,
        Direction::West => 2,
        Direction::East => 3,
        _ => 0,
    }
}

fn facing_named(name: &str) -> Option<Direction> {
    Some(match name {
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        _ => return None,
    })
}

fn add(pos: [i32; 3], d: Direction) -> [i32; 3] {
    let n = d.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

fn read<W: PlacementContext>(
    world: &mut W,
    blocks: &Blocks,
    pos: [i32; 3],
) -> Result<BlockStateId, PlacementQueryError> {
    Ok(world.section_block(pos)?.unwrap_or_else(|| blocks.default_air()))
}

fn put<W: PlacementContext>(
    world: &mut W,
    settings: &PlaceSettings<'_>,
    pos: [i32; 3],
    state: BlockStateId,
) -> Result<(), PlacementQueryError> {
    if !outside_chunk(settings, pos) {
        world.set_chunk_block(pos, state)?;
    }
    Ok(())
}

impl BridgeArch {
    pub(super) fn decode(
        bindings: &FeatureBlockBindings<'_>,
        state: impl Fn(&Value) -> Result<BlockStateId, DecodeError>,
    ) -> Result<Self, DecodeError> {
        let named = |name: &str, props: Value| -> Result<BlockStateId, DecodeError> {
            state(&json!({"id": name, "properties": props}))
        };
        let bricks = named("minecraft:nether_bricks", json!({}))?;
        let mut stairs = [BlockStateId(0); 4];
        for (i, d) in ["north", "south", "west", "east"].into_iter().enumerate() {
            stairs[i] = named(
                "minecraft:nether_brick_stairs",
                json!({"half": "top", "facing": d, "shape": "straight", "waterlogged": "false"}),
            )?;
        }
        let mut walls = [BlockStateId(0); 16];
        for (bits, wall) in walls.iter_mut().enumerate() {
            let side = |b: usize| if bits & b != 0 { "low" } else { "none" };
            *wall = named(
                "minecraft:nether_brick_wall",
                json!({
                    "up": "true",
                    "north": side(1), "east": side(2), "south": side(4), "west": side(8),
                    "waterlogged": "false",
                }),
            )?;
        }
        Ok(Self {
            bricks,
            stairs,
            walls,
            blocks: Blocks::decode(bindings)?,
        })
    }

    /// placeWallBlock: the wall's given low sides, plus every neighbour it
    /// faces sturdily (a block that is neither air nor a fluid).
    fn wall<W: PlacementContext>(
        &self,
        world: &mut W,
        settings: &PlaceSettings<'_>,
        pos: [i32; 3],
        sides: [bool; 4],
    ) -> Result<(), PlacementQueryError> {
        if outside_chunk(settings, pos) {
            return Ok(());
        }
        let mut bits = 0usize;
        for (i, d) in SIDES.into_iter().enumerate() {
            let neighbour = read(world, &self.blocks, add(pos, d))?;
            let sturdy = !(self.blocks.air(neighbour) || self.blocks.fluid(neighbour));
            if sides[i] || sturdy {
                bits |= 1 << i;
            }
        }
        world
            .set_chunk_block(pos, self.walls[bits])
            .map_err(PlacementQueryError::from)
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(old) = resources.registry.state(info.state) else {
            return Ok(Some(info));
        };
        let Some(kind) = PRISMARINE.iter().position(|n| *n == old.name) else {
            return Ok(Some(info));
        };
        let junction = kind == 0;
        let Some(facing) = old.properties.get("facing").and_then(|f| facing_named(f)) else {
            return Ok(Some(info));
        };
        let facing = settings.rotation.rotate_direction(facing);
        // The stair becomes nether bricks without its block entity data.
        let info = BlockInfo {
            state: self.bricks,
            ..info
        };
        let info = BlockInfo {
            nbt: None,
            ..info
        };
        let above3 = [info.pos[0], info.pos[1] + 3, info.pos[2]];
        if self.blocks.air(read(world, &self.blocks, above3)?) {
            return Ok(Some(info));
        }
        let pos = info.pos;
        // First pillar
        let p = add(pos, Direction::Up);
        put(world, settings, p, self.bricks)?;
        let p = add(p, Direction::Up);
        self.wall(
            world,
            settings,
            p,
            [
                facing == Direction::North || (junction && facing == Direction::West),
                facing == Direction::East || (junction && facing == Direction::North),
                facing == Direction::South || (junction && facing == Direction::East),
                facing == Direction::West || (junction && facing == Direction::South),
            ],
        )?;
        // Second pillar
        let p = add(p, facing);
        put(
            world,
            settings,
            p,
            self.stairs[facing_index(facing.opposite())],
        )?;
        let p = add(p, Direction::Up);
        self.wall(
            world,
            settings,
            p,
            [
                facing == Direction::North,
                facing == Direction::East,
                facing == Direction::South,
                facing == Direction::West,
            ],
        )?;
        // Middle
        let p = add(p, facing);
        put(world, settings, p, self.bricks)?;
        let p = add(p, Direction::Up);
        self.wall(world, settings, p, [false; 4])?;
        // Fourth pillar
        let p = add(add(p, facing), Direction::Down);
        self.wall(
            world,
            settings,
            p,
            [
                facing == Direction::South,
                facing == Direction::West,
                facing == Direction::North,
                facing == Direction::East,
            ],
        )?;
        let p = add(p, Direction::Down);
        put(world, settings, p, self.stairs[facing_index(facing)])?;
        // Fifth pillar
        let p = add(p, facing);
        self.wall(
            world,
            settings,
            p,
            [
                facing == Direction::South || (junction && facing == Direction::West),
                facing == Direction::West || (junction && facing == Direction::North),
                facing == Direction::North || (junction && facing == Direction::East),
                facing == Direction::East || (junction && facing == Direction::South),
            ],
        )?;
        let p = add(p, Direction::Down);
        put(world, settings, p, self.bricks)?;
        let p = add(p, Direction::Down);
        put(world, settings, p, self.bricks)?;
        Ok(Some(info))
    }
}
