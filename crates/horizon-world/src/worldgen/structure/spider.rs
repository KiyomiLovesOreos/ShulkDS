//! Better Dungeons' spider dungeon: `SpiderDungeonStructure` and its
//! procedural pieces (big/small tunnels, nest and egg room).
use super::legacy::{self, LegacyPiece, PieceContext, Result, write_block};
use crate::{
    fluid::FluidKind,
    heightmap::HeightmapType,
    registry::BlockStateId,
    worldgen::structure::legacy::PieceFrame,
};
use horizon_core::{
    bounding_box::BoundingBox,
    nbt::{Compound, JavaString, Tag},
    random::{LegacyRandom, RandomSource, WorldgenRandom},
};
use std::collections::BTreeSet;

const LENGTH: usize = 30;
const BIG: (f32, f32) = (2.0, 2.5);
const SMALL_X: (f32, f32) = (1.0, 1.5);
const SMALL_Y: (f32, f32) = (2.0, 2.0);
const SMALL_Z: (f32, f32) = (1.0, 1.5);

const BLACKLIST: &[&str] = &[
    "minecraft:diamond_block",
    "minecraft:white_wool",
    "minecraft:spawner",
    "minecraft:chest",
    "minecraft:acacia_leaves",
    "minecraft:birch_leaves",
    "minecraft:oak_leaves",
    "minecraft:dark_oak_leaves",
    "minecraft:jungle_leaves",
    "minecraft:spruce_leaves",
    "minecraft:short_grass",
    "minecraft:tall_grass",
];

#[derive(Clone, Debug)]
pub enum SpiderPiece {
    BigTunnel {
        frame: PieceFrame,
        depth: i32,
        start: [i32; 3],
        end: [i32; 3],
        pitch: f32,
        yaws: [f32; LENGTH],
    },
    SmallTunnel {
        frame: PieceFrame,
        depth: i32,
        start: [i32; 3],
        end: [i32; 3],
        pitch: f32,
        yaws: [f32; LENGTH],
    },
    Nest {
        frame: PieceFrame,
        depth: i32,
        start: [i32; 3],
        x_radius: f32,
        y_radius: f32,
        z_radius: f32,
    },
    EggRoom {
        frame: PieceFrame,
        depth: i32,
        start: [i32; 3],
        x_radius: f32,
        y_radius: f32,
        z_radius: f32,
    },
}

fn initial_box(start: [i32; 3]) -> BoundingBox {
    BoundingBox::new(
        [start[0] - 64, start[1] - 64, start[2] - 64],
        [start[0] + 64, start[1] + 64, start[2] + 64],
    )
}

fn frame(bounds: BoundingBox) -> PieceFrame {
    let mut f = PieceFrame::new(bounds, None);
    f.keep = &[];
    f
}

impl SpiderPiece {
    fn frame(&self) -> &PieceFrame {
        match self {
            SpiderPiece::BigTunnel { frame, .. }
            | SpiderPiece::SmallTunnel { frame, .. }
            | SpiderPiece::Nest { frame, .. }
            | SpiderPiece::EggRoom { frame, .. } => frame,
        }
    }
    fn depth(&self) -> i32 {
        match self {
            SpiderPiece::BigTunnel { depth, .. }
            | SpiderPiece::SmallTunnel { depth, .. }
            | SpiderPiece::Nest { depth, .. }
            | SpiderPiece::EggRoom { depth, .. } => *depth,
        }
    }
}

/// `SpiderDungeonStructure.findGenerationPoint` pieces after the start piece.
pub fn generate(
    r: &mut impl RandomSource,
    chunk: [i32; 2],
    y: i32,
) -> ([i32; 3], Vec<SpiderPiece>) {
    let start = [chunk[0] * 16 + 8, y, chunk[1] * 16 + 8];
    let mut pieces = vec![SpiderPiece::BigTunnel {
        frame: frame(initial_box(start)),
        depth: 0,
        start,
        end: start,
        pitch: 0.0,
        yaws: [0.0; LENGTH],
    }];
    add_children(&mut pieces, 0, r);
    (start, pieces)
}

fn push_big(pieces: &mut Vec<SpiderPiece>, start: [i32; 3], depth: i32, pitch: f32, yaw: f32, r: &mut impl RandomSource) {
    let mut yaws = [0.0f32; LENGTH];
    yaws[0] = yaw;
    pieces.push(SpiderPiece::BigTunnel {
        frame: frame(initial_box(start)),
        depth,
        start,
        end: start,
        pitch,
        yaws,
    });
    add_children(pieces, pieces.len() - 1, r);
}
fn push_small(pieces: &mut Vec<SpiderPiece>, start: [i32; 3], depth: i32, yaw: f32, r: &mut impl RandomSource) {
    let mut yaws = [0.0f32; LENGTH];
    yaws[0] = yaw;
    pieces.push(SpiderPiece::SmallTunnel {
        frame: frame(initial_box(start)),
        depth,
        start,
        end: start,
        pitch: 0.0,
        yaws,
    });
    add_children(pieces, pieces.len() - 1, r);
}
fn push_egg(pieces: &mut Vec<SpiderPiece>, start: [i32; 3], depth: i32, r: &mut impl RandomSource) {
    pieces.push(SpiderPiece::EggRoom {
        frame: frame(initial_box(start)),
        depth,
        start,
        x_radius: 0.0,
        y_radius: 0.0,
        z_radius: 0.0,
    });
    add_children(pieces, pieces.len() - 1, r);
}
fn push_nest(pieces: &mut Vec<SpiderPiece>, start: [i32; 3], depth: i32, r: &mut impl RandomSource) {
    pieces.push(SpiderPiece::Nest {
        frame: frame(initial_box(start)),
        depth,
        start,
        x_radius: 0.0,
        y_radius: 0.0,
        z_radius: 0.0,
    });
    add_children(pieces, pieces.len() - 1, r);
}

fn add_children(pieces: &mut Vec<SpiderPiece>, index: usize, r: &mut impl RandomSource) {
    let piece = pieces[index].clone();
    match piece {
        SpiderPiece::BigTunnel { depth, start, .. } => {
            let (mut pitch, mut yaws) = match &pieces[index] {
                SpiderPiece::BigTunnel { pitch, yaws, .. } => (*pitch, *yaws),
                _ => unreachable!(),
            };
            if pitch == 0.0 {
                pitch = (r.next_float() * (-std::f32::consts::PI))
                    .clamp(-2.6, -0.6);
            }
            if pitch > -2.2 && pitch < -1.0 {
                pitch = -2.2;
            }
            let pitch_y = pitch.sin();
            let pitch_xz = pitch.cos();
            if yaws[0] == 0.0 {
                yaws[0] = r.next_float() * (std::f32::consts::PI * 2.0);
            }
            let (mut min_x, mut max_x) = (i32::MAX, i32::MIN);
            let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);
            let (mut min_z, mut max_z) = (i32::MAX, i32::MIN);
            let mut cave_x = start[0] as f32;
            let mut cave_y = start[1] as f32;
            let mut cave_z = start[2] as f32;
            cave_x += yaws[0].cos() * pitch_xz;
            cave_y += pitch_y.sin();
            cave_z += yaws[0].sin() * pitch_xz;
            let update = |min_x: &mut i32, max_x: &mut i32, min_y: &mut i32, max_y: &mut i32,
                          min_z: &mut i32, max_z: &mut i32, cx: f32, cy: f32, cz: f32| {
                let (mx, my, mz) = (BIG.1 as i32, BIG.1 as i32, BIG.1 as i32);
                let ix = cx as i32;
                let iy = cy as i32;
                let iz = cz as i32;
                *min_x = (*min_x).min(ix - mx - 4);
                *max_x = (*max_x).max(ix + mx + 4);
                *min_y = (*min_y).min(iy - my - 4);
                *max_y = (*max_y).max(iy + my + 4);
                *min_z = (*min_z).min(iz - mz - 4);
                *max_z = (*max_z).max(iz + mz + 4);
            };
            update(&mut min_x, &mut max_x, &mut min_y, &mut max_y, &mut min_z, &mut max_z, cave_x, cave_y, cave_z);
            let mut yaw_modifier = 0.0f32;
            for i in 1..LENGTH {
                yaw_modifier = yaw_modifier * 0.75;
                yaw_modifier += r.next_float() * r.next_float();
                yaws[i] = yaws[i - 1] + yaw_modifier * 0.01;
                cave_x += yaws[i].cos() * pitch_xz;
                cave_y += pitch_y.sin();
                cave_z += yaws[i].sin() * pitch_xz;
                update(&mut min_x, &mut max_x, &mut min_y, &mut max_y, &mut min_z, &mut max_z, cave_x, cave_y, cave_z);
            }
            let end = [cave_x as i32, cave_y as i32, cave_z as i32];
            if let SpiderPiece::BigTunnel { frame, pitch: p, yaws: y, end: e, .. } = &mut pieces[index] {
                frame.bounding_box = BoundingBox::new([min_x, min_y, min_z], [max_x, max_y, max_z]);
                *p = pitch;
                *y = yaws;
                *e = end;
            }
            if depth == 0 {
                push_big(pieces, end, depth + 1, 0.0, yaws[LENGTH - 1], r);
            }
            let mut angle = yaws[LENGTH - 1] + 0.3;
            angle += r.next_float() * 0.4 + 0.9;
            push_small(pieces, end, depth + 1, angle, r);
            angle += r.next_float() * 0.4 + 0.9;
            push_small(pieces, end, depth + 1, angle, r);
            angle += r.next_float() * 0.4 + 0.9;
            push_small(pieces, end, depth + 1, angle, r);
            angle += r.next_float() * 0.4 + 0.9;
            if r.next_float() < 0.5 {
                push_small(pieces, end, depth + 1, angle, r);
            } else if depth == 0 {
                let pitch = r.next_float() * std::f32::consts::PI / 6.0
                    - std::f32::consts::PI / 6.0;
                push_big(pieces, end, depth + 1, pitch, angle, r);
            }
            push_nest(pieces, end, depth + 1, r);
        }
        SpiderPiece::SmallTunnel { depth, start, .. } => {
            let pitch = r.next_float() * std::f32::consts::PI / 4.0
                - std::f32::consts::PI / 6.0;
            let pitch_y = pitch.sin();
            let pitch_xz = pitch.cos();
            let mut yaws = match &pieces[index] {
                SpiderPiece::SmallTunnel { yaws, .. } => *yaws,
                _ => unreachable!(),
            };
            let (mut min_x, mut max_x) = (i32::MAX, i32::MIN);
            let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);
            let (mut min_z, mut max_z) = (i32::MAX, i32::MIN);
            let mut cave_x = start[0] as f32;
            let mut cave_y = start[1] as f32;
            let mut cave_z = start[2] as f32;
            cave_x += yaws[0].cos() * pitch_xz;
            cave_y += pitch_y.sin();
            cave_z += yaws[0].sin() * pitch_xz;
            let update = |min_x: &mut i32, max_x: &mut i32, min_y: &mut i32, max_y: &mut i32,
                          min_z: &mut i32, max_z: &mut i32, cx: f32, cy: f32, cz: f32| {
                let ix = cx as i32;
                let iy = cy as i32;
                let iz = cz as i32;
                *min_x = (*min_x).min(ix - SMALL_X.1 as i32 - 4);
                *max_x = (*max_x).max(ix + SMALL_X.1 as i32 + 4);
                *min_y = (*min_y).min(iy - SMALL_Y.1 as i32 - 4);
                *max_y = (*max_y).max(iy + SMALL_Y.1 as i32 + 4);
                *min_z = (*min_z).min(iz - SMALL_Z.1 as i32 - 4);
                *max_z = (*max_z).max(iz + SMALL_Z.1 as i32 + 4);
            };
            update(&mut min_x, &mut max_x, &mut min_y, &mut max_y, &mut min_z, &mut max_z, cave_x, cave_y, cave_z);
            let mut yaw_modifier = 0.0f32;
            for i in 1..LENGTH {
                yaw_modifier = yaw_modifier * 0.75;
                yaw_modifier += r.next_float() * r.next_float();
                yaws[i] = yaws[i - 1] + yaw_modifier * 0.02;
                cave_x += yaws[i].cos() * pitch_xz;
                cave_y += pitch_y.sin();
                cave_z += yaws[i].sin() * pitch_xz;
                update(&mut min_x, &mut max_x, &mut min_y, &mut max_y, &mut min_z, &mut max_z, cave_x, cave_y, cave_z);
            }
            let end = [cave_x as i32, cave_y as i32, cave_z as i32];
            if let SpiderPiece::SmallTunnel { frame, pitch: p, yaws: y, end: e, .. } = &mut pieces[index] {
                frame.bounding_box = BoundingBox::new([min_x, min_y, min_z], [max_x, max_y, max_z]);
                *p = pitch;
                *y = yaws;
                *e = end;
            }
            if r.next_float() < 0.8 {
                push_egg(pieces, end, depth + 1, r);
            }
        }
        SpiderPiece::Nest { depth, start, .. } | SpiderPiece::EggRoom { depth, start, .. } => {
            let (x_min, x_max, y_min, y_max, z_min, z_max) = match piece {
                SpiderPiece::Nest { .. } => (6.0, 10.0, 4.0, 6.0, 6.0, 10.0),
                _ => (2.0, 3.0, 2.0, 3.0, 2.0, 3.0),
            };
            let rx = r.next_float() * (x_max - x_min) + x_min;
            let ry = r.next_float() * (y_max - y_min) + y_min;
            let rz = r.next_float() * (z_max - z_min) + z_min;
            let b = BoundingBox::new(
                [start[0] - rx as i32 - 4, start[1] - ry as i32 - 4, start[2] - rz as i32 - 4],
                [start[0] + rx as i32 + 4, start[1] + ry as i32 + 4, start[2] + rz as i32 + 4],
            );
            match &mut pieces[index] {
                SpiderPiece::Nest { frame, x_radius, y_radius, z_radius, .. } => {
                    frame.bounding_box = b;
                    *x_radius = rx;
                    *y_radius = ry;
                    *z_radius = rz;
                }
                SpiderPiece::EggRoom { frame, x_radius, y_radius, z_radius, .. } => {
                    frame.bounding_box = b;
                    *x_radius = rx;
                    *y_radius = ry;
                    *z_radius = rz;
                    let _ = depth;
                }
                _ => unreachable!(),
            }
        }
    }
}

fn get_block(c: &mut PieceContext<'_>, pos: [i32; 3]) -> Result<BlockStateId> {
    if c.chunk_box.is_inside(pos) {
        c.world.block(pos)
    } else {
        Ok(c.state("air"))
    }
}

fn place_block(c: &mut PieceContext<'_>, pos: [i32; 3], state: BlockStateId) -> Result<bool> {
    if !c.chunk_box.is_inside(pos) {
        return Ok(false);
    }
    write_block(c.world, c.resources, pos, state)
}

fn blacklisted(c: &PieceContext<'_>, state: BlockStateId) -> bool {
    BLACKLIST.contains(&c.name(state))
}

fn deco_random(c: &mut PieceContext<'_>, start: [i32; 3]) -> Result<WorldgenRandom<LegacyRandom>> {
    let seed = c.world.seed()?;
    let mut r = WorldgenRandom::new(LegacyRandom::new(0));
    r.set_large_feature_seed(seed, start[0], start[2]);
    Ok(r)
}

fn surface_for_chunk(c: &mut PieceContext<'_>) -> Result<[i32; 256]> {
    let mut surface = [0i32; 256];
    let x0 = c.chunk.x * 16;
    let z0 = c.chunk.z * 16;
    for x in 0..16 {
        for z in 0..16 {
            surface[(x * 16 + z) as usize] =
                c.world.height(HeightmapType::WorldSurfaceWg, x0 + x, z0 + z)?;
        }
    }
    Ok(surface)
}

fn fluid_nonempty(c: &mut PieceContext<'_>, pos: [i32; 3]) -> Result<bool> {
    Ok(!c
        .world
        .fluid(pos)?
        .kind()
        .same_family(FluidKind::Empty))
}

fn decorate_cave(
    c: &mut PieceContext<'_>,
    deco: &mut WorldgenRandom<LegacyRandom>,
    mask: &BTreeSet<i32>,
) -> Result<()> {
    let min_y = c.world.min_y()?;
    let cobweb = c.state("cobweb");
    for &bits in mask {
        if deco.next_float() < 0.15 {
            let x = bits & 0xF;
            let z = bits >> 4 & 0xF;
            let y = (bits >> 8) + min_y;
            let gx = x + c.chunk.x * 16;
            let gz = z + c.chunk.z * 16;
            let mut wall = false;
            for n in [
                [gx - 1, y, gz],
                [gx + 1, y, gz],
                [gx, y, gz - 1],
                [gx, y, gz + 1],
                [gx, y - 1, gz],
                [gx, y + 1, gz],
            ] {
                let state = get_block(c, n)?;
                if c.world.can_occlude(state)? {
                    wall = true;
                    break;
                }
            }
            if wall {
                let state = get_block(c, [gx, y, gz])?;
                if !blacklisted(c, state) {
                    place_block(c, [gx, y, gz], cobweb)?;
                }
            }
        }
    }
    Ok(())
}

fn sphere_randomized(
    c: &mut PieceContext<'_>,
    center: [i32; 3],
    radius: f32,
    deco: &mut WorldgenRandom<LegacyRandom>,
    chance: f32,
    block: BlockStateId,
    replace_only_air: bool,
) -> Result<()> {
    let mut x = -radius;
    while x <= radius {
        let mut z = -radius;
        while z <= radius {
            let mut y = -radius;
            while y <= radius {
                if x * x + y * y + z * z < radius * radius {
                    let pos = [x as i32 + center[0], y as i32 + center[1], z as i32 + center[2]];
                    let current = get_block(c, pos)?;
                    if !replace_only_air || c.is_air(current) {
                        if deco.next_float() < chance {
                            // BlockStateRandomizer.from(single): get() draws a float.
                            let _ = deco.next_float();
                            place_block(c, pos, block)?;
                        }
                    }
                }
                y += 1.0;
            }
            z += 1.0;
        }
        x += 1.0;
    }
    Ok(())
}

impl LegacyPiece for SpiderPiece {
    fn bounding_box(&self) -> BoundingBox {
        self.frame().bounding_box
    }
    fn type_name(&self) -> &'static str {
        match self {
            SpiderPiece::BigTunnel { .. } => "betterdungeons:spider_dungeon_big_tunnel_piece",
            SpiderPiece::SmallTunnel { .. } => "betterdungeons:spider_dungeon_small_tunnel_piece",
            SpiderPiece::Nest { .. } => "betterdungeons:spider_dungeon_nest_piece",
            SpiderPiece::EggRoom { .. } => "betterdungeons:spider_dungeon_egg_room_piece",
        }
    }
    fn save(&self) -> Option<Compound> {
        let b = self.frame().bounding_box;
        let mut tag = legacy::piece_tag(self.type_name(), b, None, self.depth());
        let comp = &mut tag;
        let put = |comp: &mut Compound, k: &str, v: Tag| {
            comp.insert(JavaString::from(k), v);
        };
        match self {
            SpiderPiece::BigTunnel { start, end, pitch, yaws, .. }
            | SpiderPiece::SmallTunnel { start, end, pitch, yaws, .. } => {
                put(comp, "startPos", Tag::IntArray(start.to_vec()));
                put(comp, "endPos", Tag::IntArray(end.to_vec()));
                put(comp, "pitch", Tag::Float(pitch.to_bits()));
                put(
                    comp,
                    "yawList",
                    Tag::List(yaws.iter().map(|y| Tag::Float(y.to_bits())).collect()),
                );
            }
            SpiderPiece::Nest { start, x_radius, y_radius, z_radius, .. }
            | SpiderPiece::EggRoom { start, x_radius, y_radius, z_radius, .. } => {
                put(comp, "startPos", Tag::IntArray(start.to_vec()));
                put(comp, "xRadius", Tag::Float(x_radius.to_bits()));
                put(comp, "yRadius", Tag::Float(y_radius.to_bits()));
                put(comp, "zRadius", Tag::Float(z_radius.to_bits()));
            }
        }
        Some(tag)
    }

    fn post_process(&self, c: &mut PieceContext<'_>) -> Result<()> {
        match self {
            SpiderPiece::BigTunnel { frame, start, pitch, yaws, .. } => {
                tunnel_post(c, frame, start, *pitch, yaws, BIG, BIG, BIG)
            }
            SpiderPiece::SmallTunnel { frame, start, pitch, yaws, .. } => {
                tunnel_post(c, frame, start, *pitch, yaws, SMALL_X, SMALL_Y, SMALL_Z)
            }
            SpiderPiece::Nest { frame, start, x_radius, y_radius, z_radius, .. } => {
                let _ = frame;
                nest_post(c, start, *x_radius, *y_radius, *z_radius)
            }
            SpiderPiece::EggRoom { frame, start, x_radius, y_radius, z_radius, .. } => {
                let _ = frame;
                egg_post(c, start, *x_radius, *y_radius, *z_radius)
            }
        }
    }
}

fn tunnel_post(
    c: &mut PieceContext<'_>,
    _frame: &PieceFrame,
    start: &[i32; 3],
    pitch: f32,
    yaws: &[f32; LENGTH],
    x_r: (f32, f32),
    y_r: (f32, f32),
    z_r: (f32, f32),
) -> Result<()> {
    let mut deco = deco_random(c, *start)?;
    let surface = surface_for_chunk(c)?;
    let min_y = c.world.min_y()?;
    let max_y = c.world.max_y()? + 1;
    let chunk_x = c.chunk.x;
    let chunk_z = c.chunk.z;
    let mut mask = BTreeSet::new();
    let mut cave_x = start[0] as f32;
    let mut cave_y = start[1] as f32;
    let mut cave_z = start[2] as f32;
    let air = c.state("cave_air");
    let cobble = c.state("cobblestone");
    for i in 0..LENGTH {
        let pitch_y = pitch.sin();
        let pitch_xz = pitch.cos();
        let yaw = yaws[i];
        cave_x += yaw.cos() * pitch_xz;
        cave_y += pitch_y.sin();
        cave_z += yaw.sin() * pitch_xz;
        let sin_i = (i as f32 * std::f32::consts::PI / LENGTH as f32).sin();
        let x_radius = x_r.0 + sin_i * (x_r.1 - x_r.0);
        let y_radius = y_r.0 + sin_i * (y_r.1 - y_r.0);
        let z_radius = z_r.0 + sin_i * (z_r.1 - z_r.0);
        let mut min_x = (cave_x - x_radius).floor() as i32 - chunk_x * 16 - 1;
        let mut max_x = (cave_x + x_radius).floor() as i32 - chunk_x * 16 + 1;
        let min_y2 = ((cave_y - y_radius).floor() as i32 - 1).clamp(min_y, max_y);
        let max_y2 = ((cave_y + y_radius).floor() as i32 + 1).clamp(min_y, max_y);
        let mut min_z = (cave_z - z_radius).floor() as i32 - chunk_z * 16 - 1;
        let mut max_z = (cave_z + z_radius).floor() as i32 - chunk_z * 16 + 1;
        min_x = min_x.clamp(0, 15);
        max_x = max_x.clamp(0, 15);
        min_z = min_z.clamp(0, 15);
        max_z = max_z.clamp(0, 15);
        for x in min_x..=max_x {
            let gx = x + chunk_x * 16;
            if gx < c.chunk_box.min[0] || gx > c.chunk_box.max[0] {
                continue;
            }
            let radial_x = (gx as f32 - cave_x + 0.5) / x_radius;
            for z in min_z..=max_z {
                let gz = z + chunk_z * 16;
                if gz < c.chunk_box.min[2] || gz > c.chunk_box.max[2] {
                    continue;
                }
                let radial_z = (gz as f32 - cave_z + 0.5) / z_radius;
                for y in min_y2..=max_y2 {
                    let gy = y;
                    if gy > surface[(x * 16 + z) as usize] {
                        break;
                    }
                    let radial_y = (y as f32 - cave_y - 0.5) / y_radius;
                    let bits = x | (z << 4) | ((y - min_y) << 8);
                    let dist = radial_x * radial_x + radial_y * radial_y + radial_z * radial_z;
                    if !mask.contains(&bits) && dist < 1.0 {
                        let state = get_block(c, [gx, gy, gz])?;
                        if !blacklisted(c, state) {
                            place_block(c, [gx, gy, gz], air)?;
                            mask.insert(bits);
                        }
                    } else {
                        let rx = (gx as f32 - cave_x + 0.5) / (x_radius + 1.2);
                        let ry = (y as f32 - cave_y - 0.5) / (y_radius + 1.2);
                        let rz = (gz as f32 - cave_z + 0.5) / (z_radius + 1.2);
                        let shell = rx * rx + ry * ry + rz * rz;
                        if !mask.contains(&bits) && shell < 1.0 {
                            let state = get_block(c, [gx, gy, gz])?;
                            if !blacklisted(c, state) {
                                let air_now = c.is_air(state);
                                let wet = if air_now { false } else { fluid_nonempty(c, [gx, gy, gz])? };
                                if air_now || wet || deco.next_float() < 0.2 {
                                    place_block(c, [gx, gy, gz], cobble)?;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    decorate_cave(c, &mut deco, &mask)
}

fn nest_post(
    c: &mut PieceContext<'_>,
    start: &[i32; 3],
    x_radius: f32,
    y_radius: f32,
    z_radius: f32,
) -> Result<()> {
    let mut deco = deco_random(c, *start)?;
    let surface = surface_for_chunk(c)?;
    let min_y = c.world.min_y()?;
    let max_y = c.world.max_y()? + 1;
    let chunk_x = c.chunk.x;
    let chunk_z = c.chunk.z;
    let mut mask = BTreeSet::new();
    let cave_x = start[0] as f32;
    let cave_y = start[1] as f32;
    let cave_z = start[2] as f32;
    let air = c.state("cave_air");
    let cobble = c.state("cobblestone");
    let wool = c.state("white_wool");
    let min_x = ((cave_x - x_radius).floor() as i32 - chunk_x * 16 - 1).clamp(0, 15);
    let max_x = ((cave_x + x_radius).floor() as i32 - chunk_x * 16 + 1).clamp(0, 15);
    let min_y2 = ((cave_y - y_radius).floor() as i32 - 1).clamp(min_y, max_y);
    let max_y2 = ((cave_y + y_radius).floor() as i32 + 1).clamp(min_y, max_y);
    let min_z = ((cave_z - z_radius).floor() as i32 - chunk_z * 16 - 1).clamp(0, 15);
    let max_z = ((cave_z + z_radius).floor() as i32 - chunk_z * 16 + 1).clamp(0, 15);
    for x in min_x..=max_x {
        let gx = x + chunk_x * 16;
        if gx < c.chunk_box.min[0] || gx > c.chunk_box.max[0] {
            continue;
        }
        let radial_x = (gx as f32 - cave_x + 0.5) / x_radius;
        for z in min_z..=max_z {
            let gz = z + chunk_z * 16;
            if gz < c.chunk_box.min[2] || gz > c.chunk_box.max[2] {
                continue;
            }
            let radial_z = (gz as f32 - cave_z + 0.5) / z_radius;
            for y in min_y2..=max_y2 {
                if y > surface[(x * 16 + z) as usize] {
                    break;
                }
                let radial_y = (y as f32 - cave_y - 0.5) / y_radius;
                let bits = x | (z << 4) | ((y - min_y) << 8);
                let dist = radial_x * radial_x + radial_y * radial_y + radial_z * radial_z;
                if dist < 1.0 {
                    if gx as f32 == cave_x && gz as f32 == cave_z && y as f32 > cave_y {
                        place_block(c, [gx, y, gz], wool)?;
                    } else if !mask.contains(&bits) {
                        let state = get_block(c, [gx, y, gz])?;
                        if !blacklisted(c, state) {
                            place_block(c, [gx, y, gz], air)?;
                            mask.insert(bits);
                        }
                    }
                } else {
                    let rx = (gx as f32 - cave_x + 0.5) / (x_radius + 1.2);
                    let ry = (y as f32 - cave_y - 0.5) / (y_radius + 1.2);
                    let rz = (gz as f32 - cave_z + 0.5) / (z_radius + 1.2);
                    let shell = rx * rx + ry * ry + rz * rz;
                    if shell < 1.0 {
                        if gx as f32 == cave_x && gz as f32 == cave_z && y as f32 > cave_y {
                            place_block(c, [gx, y, gz], wool)?;
                        } else if !mask.contains(&bits) {
                            let state = get_block(c, [gx, y, gz])?;
                            if !blacklisted(c, state) && c.is_air(state) {
                                if fluid_nonempty(c, [gx, y, gz])? || deco.next_float() < 0.8 {
                                    place_block(c, [gx, y, gz], cobble)?;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let center = [cave_x as i32, cave_y as i32, cave_z as i32];
    sphere_randomized(c, [center[0], center[1] + 1, center[2]], 2.0, &mut deco, 0.5, wool, true)?;
    for pos in [
        [center[0] + 1, center[1] + 1, center[2]],
        [center[0] - 1, center[1] + 1, center[2]],
        [center[0], center[1] + 1, center[2] + 1],
        [center[0], center[1] + 1, center[2] - 1],
        [center[0], center[1], center[2]],
    ] {
        place_block(c, pos, wool)?;
    }
    let cobweb = c.state("cobweb");
    sphere_randomized(c, [center[0], center[1] + 1, center[2]], 3.0, &mut deco, 0.5, cobweb, true)?;
    place_block(c, [center[0], center[1] + 1, center[2]], c.state("spawner"))?;
    if c.chunk_box.is_inside(*start) {
        c.spawner([start[0], start[1] + 1, start[2]], "minecraft:cave_spider")?;
    }
    decorate_cave(c, &mut deco, &mask)
}

fn egg_post(
    c: &mut PieceContext<'_>,
    start: &[i32; 3],
    x_radius: f32,
    y_radius: f32,
    z_radius: f32,
) -> Result<()> {
    let mut deco = deco_random(c, *start)?;
    let surface = surface_for_chunk(c)?;
    let min_y = c.world.min_y()?;
    let max_y = c.world.max_y()? + 1;
    let chunk_x = c.chunk.x;
    let chunk_z = c.chunk.z;
    let mut mask = BTreeSet::new();
    let cave_x = start[0] as f32;
    let cave_y = start[1] as f32;
    let cave_z = start[2] as f32;
    let air = c.state("cave_air");
    let cobble = c.state("cobblestone");
    let wool = c.state("white_wool");
    let min_x = ((cave_x - x_radius).floor() as i32 - chunk_x * 16 - 1).clamp(0, 15);
    let max_x = ((cave_x + x_radius).floor() as i32 - chunk_x * 16 + 1).clamp(0, 15);
    let min_y2 = ((cave_y - y_radius).floor() as i32 - 1).clamp(min_y, max_y);
    let max_y2 = ((cave_y + y_radius).floor() as i32 + 1).clamp(min_y, max_y);
    let min_z = ((cave_z - z_radius).floor() as i32 - chunk_z * 16 - 1).clamp(0, 15);
    let max_z = ((cave_z + z_radius).floor() as i32 - chunk_z * 16 + 1).clamp(0, 15);
    for x in min_x..=max_x {
        let gx = x + chunk_x * 16;
        if gx < c.chunk_box.min[0] || gx > c.chunk_box.max[0] {
            continue;
        }
        let radial_x = (gx as f32 - cave_x + 0.5) / x_radius;
        for z in min_z..=max_z {
            let gz = z + chunk_z * 16;
            if gz < c.chunk_box.min[2] || gz > c.chunk_box.max[2] {
                continue;
            }
            let radial_z = (gz as f32 - cave_z + 0.5) / z_radius;
            for y in min_y2..=max_y2 {
                if y > surface[(x * 16 + z) as usize] {
                    break;
                }
                let radial_y = (y as f32 - cave_y - 0.5) / y_radius;
                let bits = x | (z << 4) | ((y - min_y) << 8);
                let dist = radial_x * radial_x + radial_y * radial_y + radial_z * radial_z;
                if dist < 1.0 {
                    if !mask.contains(&bits) {
                        let state = get_block(c, [gx, y, gz])?;
                        if !blacklisted(c, state) {
                            place_block(c, [gx, y, gz], air)?;
                            mask.insert(bits);
                        }
                    }
                } else {
                    let rx = (gx as f32 - cave_x + 0.5) / (x_radius + 1.2);
                    let ry = (y as f32 - cave_y - 0.5) / (y_radius + 1.2);
                    let rz = (gz as f32 - cave_z + 0.5) / (z_radius + 1.2);
                    let shell = rx * rx + ry * ry + rz * rz;
                    if shell < 1.0 && !mask.contains(&bits) {
                        let state = get_block(c, [gx, y, gz])?;
                        if !blacklisted(c, state) && c.is_air(state) {
                            let wet = fluid_nonempty(c, [gx, y, gz])?;
                            if wet || deco.next_float() < 0.8 {
                                place_block(c, [gx, y, gz], cobble)?;
                            }
                        }
                    }
                }
            }
        }
    }
    let chest = [cave_x as i32, cave_y as i32 - y_radius as i32 + 1, cave_z as i32];
    sphere_randomized(c, chest, 2.0, &mut deco, 0.5, wool, false)?;
    for pos in [
        [chest[0] + 1, chest[1], chest[2]],
        [chest[0] - 1, chest[1], chest[2]],
        [chest[0], chest[1], chest[2] + 1],
        [chest[0], chest[1], chest[2] - 1],
        [chest[0], chest[1] - 1, chest[2]],
        [chest[0], chest[1] + 1, chest[2]],
    ] {
        place_block(c, pos, wool)?;
    }
    let cobweb = c.state("cobweb");
    sphere_randomized(c, chest, 2.0, &mut deco, 0.4, cobweb, true)?;
    if c.random.float() < 0.6 {
        legacy::create_chest(c, chest, "betterdungeons:spider_dungeon/chests/egg_room", None)?;
    } else if c.chunk_box.is_inside(chest) {
        c.spawner(chest, "minecraft:spider")?;
    }
    decorate_cave(c, &mut deco, &mask)
}

pub fn from_saved(
    id: &str,
    tag: &Tag,
    frame: PieceFrame,
    depth: i32,
) -> Option<SpiderPiece> {
    let ints = |key: &str| match tag.get(key) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    };
    let float = |key: &str| match tag.get(key) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits)),
        _ => None,
    };
    match id {
        "betterdungeons:spider_dungeon_big_tunnel_piece"
        | "betterdungeons:spider_dungeon_small_tunnel_piece" => {
            let start = ints("startPos")?;
            let end = ints("endPos")?;
            let pitch = float("pitch")?;
            let mut yaws = [0.0f32; LENGTH];
            if let Some(Tag::List(list)) = tag.get("yawList") {
                for (i, v) in list.iter().take(LENGTH).enumerate() {
                    if let Tag::Float(bits) = v {
                        yaws[i] = f32::from_bits(*bits);
                    }
                }
            }
            Some(if id.contains("big_tunnel") {
                SpiderPiece::BigTunnel { frame, depth, start, end, pitch, yaws }
            } else {
                SpiderPiece::SmallTunnel { frame, depth, start, end, pitch, yaws }
            })
        }
        "betterdungeons:spider_dungeon_nest_piece"
        | "betterdungeons:spider_dungeon_egg_room_piece" => {
            let start = ints("startPos")?;
            let x_radius = float("xRadius")?;
            let y_radius = float("yRadius")?;
            let z_radius = float("zRadius")?;
            Some(if id.contains("nest") {
                SpiderPiece::Nest { frame, depth, start, x_radius, y_radius, z_radius }
            } else {
                SpiderPiece::EggRoom { frame, depth, start, x_radius, y_radius, z_radius }
            })
        }
        _ => None,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn random(seed: i64) -> WorldgenRandom<LegacyRandom> {
        let mut r = WorldgenRandom::new(LegacyRandom::new(0));
        r.set_large_feature_seed(seed, 0, 0);
        r
    }

    #[test]
    fn generate_builds_a_connected_tree_of_pieces() {
        for seed in 0..64i64 {
            let mut r = random(seed);
            let (start, pieces) = generate(&mut r, [0, 0], 70);
            assert_eq!(start, [8, 70, 8]);
            assert!(matches!(pieces.first(), Some(SpiderPiece::BigTunnel { depth: 0, .. })));
            assert!(pieces.len() > 1, "seed {seed}: no children");
            let mut seen_nest = false;
            let mut seen_egg = false;
            for p in &pieces {
                let b = p.bounding_box();
                assert!(b.min[0] <= b.max[0] && b.min[1] <= b.max[1] && b.min[2] <= b.max[2]);
                assert!(p.depth() >= 0 && p.depth() <= 3, "deep piece {:?}", p.depth());
                match p {
                    SpiderPiece::Nest { x_radius, y_radius, z_radius, .. } => {
                        seen_nest = true;
                        assert!((6.0..=10.0).contains(x_radius));
                        assert!((4.0..=6.0).contains(y_radius));
                        assert!((9.0..=10.0).contains(z_radius) || (6.0..=10.0).contains(z_radius));
                    }
                    SpiderPiece::EggRoom { x_radius, y_radius, z_radius, .. } => {
                        seen_egg = true;
                        assert!((2.0..=3.0).contains(x_radius));
                        assert!((2.0..=3.0).contains(y_radius));
                        assert!((2.0..=3.0).contains(z_radius));
                    }
                    _ => {}
                }
            }
            assert!(seen_nest, "seed {seed}: no nest");
            let _ = seen_egg;
        }
    }

    #[test]
    fn pieces_round_trip_through_save_tags() {
        let mut r = random(7);
        let (_start, pieces) = generate(&mut r, [3, -5], 70);
        assert!(pieces.len() > 4);
        for piece in &pieces {
            let tag = piece.save().expect("saved");
            let wrapped = Tag::Compound(tag.clone());
            let (frame, depth) = (
                PieceFrame::new(piece.bounding_box(), None),
                piece.depth(),
            );
            let loaded = from_saved(piece.type_name(), &wrapped, frame, depth)
                .expect("piece id should decode");
            assert_eq!(loaded.type_name(), piece.type_name());
            assert_eq!(loaded.bounding_box(), piece.bounding_box());
            assert_eq!(loaded.depth(), piece.depth());
            let resaved = loaded.save().expect("resaved");
            assert_eq!(resaved, tag);
        }
    }

    #[test]
    fn generation_is_deterministic_for_a_seed() {
        let a = {
            let mut r = random(42);
            let (pos, pieces) = generate(&mut r, [1, 2], 71);
            (pos, pieces.iter().map(|p| (p.type_name(), p.bounding_box(), p.depth())).collect::<Vec<_>>())
        };
        let b = {
            let mut r = random(42);
            let (pos, pieces) = generate(&mut r, [1, 2], 71);
            (pos, pieces.iter().map(|p| (p.type_name(), p.bounding_box(), p.depth())).collect::<Vec<_>>())
        };
        assert_eq!(a, b);
    }
}
