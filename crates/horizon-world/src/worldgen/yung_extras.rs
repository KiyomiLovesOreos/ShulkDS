//! YUNG's Extras configured features: surface decorations built from templates.
use crate::{
    registry::{BlockRegistry, BlockStateId},
    worldgen::{
        DecodeError,
        block_feature::FeatureBlockBindings,
        feature::FeatureWorld,
        placement::{PlacementContext, PlacementQueryError},
        structure::{
            Rotation, StructureResources, StructureTemplate,
            processor::{PlaceSettings, place_in_world},
        },
    },
};
use horizon_core::{nbt::{Compound, Tag}, position::BlockPos, random::RandomSource};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtrasKind {
    DesertWell,
    DesertObelisk,
    DesertChillzone,
    DesertGiantTorch,
    DesertSmallRuins,
    SwampArch,
    SwampDoubleArch,
    SwampPillar,
    SwampCubby,
    SwampChurch,
    SwampOgre,
}

#[derive(Clone, Debug)]
pub struct ExtrasFeature {
    pub kind: ExtrasKind,
    pub radius: i32,
    pub template: Arc<StructureTemplate>,
    pub resources: Arc<StructureResources>,
}

impl ExtrasFeature {
    pub fn decode(json: &str, bindings: &FeatureBlockBindings<'_>) -> Result<Self, DecodeError> {
        let value: Value = serde_json::from_str(json)?;
        let type_name = value["type"].as_str().ok_or(DecodeError::Field("feature type"))?;
        let kind = match type_name {
            "yungsextras:desert_well" => ExtrasKind::DesertWell,
            "yungsextras:desert_obelisk" => ExtrasKind::DesertObelisk,
            "yungsextras:desert_chillzone" => ExtrasKind::DesertChillzone,
            "yungsextras:desert_giant_torch" => ExtrasKind::DesertGiantTorch,
            "yungsextras:desert_ruins_0" => ExtrasKind::DesertSmallRuins,
            "yungsextras:swamp_arch" => ExtrasKind::SwampArch,
            "yungsextras:swamp_double_arch" => ExtrasKind::SwampDoubleArch,
            "yungsextras:swamp_pillar" => ExtrasKind::SwampPillar,
            "yungsextras:swamp_cubby" => ExtrasKind::SwampCubby,
            "yungsextras:swamp_church" => ExtrasKind::SwampChurch,
            "yungsextras:swamp_ogre" => ExtrasKind::SwampOgre,
            _ => return Err(DecodeError::Field("extras feature type")),
        };
        let default_location = match kind {
            ExtrasKind::DesertChillzone => "yungsextras:desert/misc/chillzone",
            ExtrasKind::DesertGiantTorch => "yungsextras:desert/misc/giant_torch",
            ExtrasKind::DesertSmallRuins => "yungsextras:desert/misc/ruins_0",
            _ => "",
        };
        let location = match value.get("location").and_then(Value::as_str) {
            Some(location) => location.to_owned(),
            None if !default_location.is_empty() => default_location.to_owned(),
            None => return Err(DecodeError::Field("extras feature location")),
        };
        let radius = value.get("radius").and_then(Value::as_i64).unwrap_or(0) as i32;
        let resources = bindings
            .structures
            .clone()
            .ok_or(DecodeError::Field("structure template bindings"))?;
        let template = resources
            .template(&location)
            .ok_or_else(|| DecodeError::Registry(format!("missing structure template {location}")))?;
        Ok(Self {
            kind,
            radius,
            template,
            resources,
        })
    }

    pub fn place<W: FeatureWorld + PlacementContext>(
        &self,
        world: &mut W,
        random: &mut impl RandomSource,
        origin: [i32; 3],
    ) -> Result<bool, PlacementQueryError> {
        let registry = self.resources.registry;
        let name = |state: BlockStateId| -> String {
            registry.state(state).map(|s| s.name.clone()).unwrap_or_default()
        };
        let is_air = |state: BlockStateId| -> bool {
            matches!(name(state).as_str(), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
        };
        let is_liquid = |state: BlockStateId| -> bool {
            matches!(name(state).as_str(), "minecraft:water" | "minecraft:lava")
        };
        let is_sand = |state: BlockStateId| -> bool {
            let n = name(state);
            self.resources
                .block_tags
                .get("minecraft:sand")
                .is_some_and(|tag| tag.contains(&n))
                || matches!(n.as_str(), "minecraft:sand" | "minecraft:red_sand" | "minecraft:suspicious_sand")
        };
        let state_at = |world: &mut W, pos: [i32; 3]| -> Result<BlockStateId, PlacementQueryError> {
            world.block_state(pos).map_err(|e| PlacementQueryError::Failed(e.to_string()))
        };
        let solid_at = |world: &mut W, pos: [i32; 3]| -> Result<bool, PlacementQueryError> {
            let state = state_at(world, pos)?;
            if is_air(state) || is_liquid(state) {
                return Ok(false);
            }
            match world.collision_full_block(state, pos) {
                Ok(value) => Ok(value),
                Err(PlacementQueryError::Unavailable) => Ok(true),
                Err(e) => Err(e),
            }
        };

        let mut surface = origin;
        let floor_limit = if self.kind == ExtrasKind::DesertWell { 7 } else { 2 };
        loop {
            if surface[1] <= floor_limit || !is_air(state_at(world, surface)?) {
                break;
            }
            surface[1] = surface[1].saturating_sub(1);
        }
        let surface_state = state_at(world, surface)?;

        let center: [i32; 3] = match self.kind {
            ExtrasKind::DesertWell => {
                if !is_sand(surface_state) { return Ok(false); }
                for i in 1..=7 {
                    let mut p = surface;
                    p[1] = p[1].saturating_sub(i);
                    if is_air(state_at(world, p)?) { return Ok(false); }
                    let r = self.radius;
                    for (dx, dz) in [(r, -r), (r, r), (-r, r), (-r, -r)] {
                        let q = [surface[0].wrapping_add(dx), surface[1].saturating_sub(i), surface[2].wrapping_add(dz)];
                        if is_air(state_at(world, q)?) { return Ok(false); }
                    }
                }
                [surface[0], surface[1].saturating_sub(6), surface[2]]
            }
            ExtrasKind::DesertObelisk => {
                if !is_sand(surface_state) { return Ok(false); }
                let corner = [surface[0] - 2, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 0), (0, 3), (3, 0), (3, 3)] {
                    if !solid_at(world, [corner[0] + dx, corner[1], corner[2] + dz])? { return Ok(false); }
                }
                [surface[0], surface[1].saturating_add(1), surface[2]]
            }
            ExtrasKind::DesertChillzone => {
                if !is_sand(surface_state) { return Ok(false); }
                let corner = [surface[0] - 1, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 2), (2, 3), (1, 1), (2, 2)] {
                    if !solid_at(world, [corner[0] + dx, corner[1], corner[2] + dz])? { return Ok(false); }
                }
                [surface[0], surface[1].saturating_add(1), surface[2]]
            }
            ExtrasKind::DesertGiantTorch => {
                if !is_sand(surface_state) { return Ok(false); }
                let corner = [surface[0] - 2, surface[1], surface[2] - 2];
                for (dx, dz) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
                    if !solid_at(world, [corner[0] + dx, corner[1], corner[2] + dz])? { return Ok(false); }
                }
                [surface[0], surface[1].saturating_add(1), surface[2]]
            }
            ExtrasKind::DesertSmallRuins => {
                if !is_sand(surface_state) { return Ok(false); }
                let corner = [surface[0] - 2, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 0), (0, 3), (3, 0), (3, 3)] {
                    if !solid_at(world, [corner[0] + dx, corner[1], corner[2] + dz])? { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampArch => {
                let corner = [surface[0] - 2, surface[1], surface[2]];
                for (dx, dz) in [(0, 0), (4, 0)] {
                    let p = [corner[0] + dx, corner[1].saturating_sub(4), corner[2] + dz];
                    if is_air(state_at(world, p)?) { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampDoubleArch => {
                let corner = [surface[0] - 4, surface[1], surface[2]];
                for (dx, dz) in [(0, 0), (8, 0)] {
                    let p = [corner[0] + dx, corner[1].saturating_sub(4), corner[2] + dz];
                    if is_air(state_at(world, p)?) { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampPillar => {
                let corner = [surface[0] - 2, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 0), (0, 3), (3, 0), (3, 3)] {
                    let p = [corner[0] + dx, corner[1].saturating_sub(4), corner[2] + dz];
                    if is_air(state_at(world, p)?) { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampCubby => {
                let corner = [surface[0] - 2, surface[1], surface[2] - 1];
                for (dx, dz) in [(0, 0), (0, 3), (3, 0), (3, 3)] {
                    let p = [corner[0] + dx, corner[1].saturating_sub(4), corner[2] + dz];
                    if is_air(state_at(world, p)?) { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampChurch => {
                let corner = [surface[0] - 6, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 0), (0, 4), (12, 0), (12, 4)] {
                    let p = [corner[0] + dx, corner[1].saturating_sub(4), corner[2] + dz];
                    if is_air(state_at(world, p)?) { return Ok(false); }
                }
                surface
            }
            ExtrasKind::SwampOgre => {
                let corner = [surface[0] - 2, surface[1], surface[2] - 2];
                for (dx, dz) in [(0, 0), (0, 3), (3, 0), (3, 3)] {
                    if is_air(state_at(world, [corner[0] + dx, corner[1], corner[2] + dz])?) {
                        return Ok(false);
                    }
                }
                surface
            }
        };

        let corner = [
            center[0] - self.template.size[0] / 2,
            center[1],
            center[2] - self.template.size[2] / 2,
        ];
        let mut settings = PlaceSettings::new(Rotation::None);
        let placed = place_in_world(
            world,
            &self.resources,
            &self.template,
            corner,
            center,
            &mut settings,
            None,
            2,
        )?;
        if !placed {
            return Ok(true);
        }

        match self.kind {
            ExtrasKind::DesertWell => self.process_well(world, random, corner)?,
            ExtrasKind::SwampArch
            | ExtrasKind::SwampDoubleArch
            | ExtrasKind::SwampPillar
            | ExtrasKind::SwampCubby
            | ExtrasKind::SwampChurch
            | ExtrasKind::SwampOgre => self.process_swamp(world, random, corner)?,
            _ => {}
        }
        Ok(true)
    }

    fn palette_blocks(&self) -> impl Iterator<Item = ([i32; 3], BlockStateId)> + '_ {
        self.template
            .palettes()
            .first()
            .into_iter()
            .flat_map(|p| p.blocks())
            .map(|b| (b.pos, b.state))
    }

    fn process_well<W: FeatureWorld + PlacementContext>(
        &self,
        world: &mut W,
        random: &mut impl RandomSource,
        corner: [i32; 3],
    ) -> Result<(), PlacementQueryError> {
        let reg = self.resources.registry;
        let block_name = |state: BlockStateId| reg.state(state).map(|s| s.name.clone()).unwrap_or_default();
        let sand = reg.default_state("minecraft:sand").ok_or(PlacementQueryError::Unavailable)?;
        let err = |_| PlacementQueryError::Failed("extras well write".into());

        let max_sus_sand = random.next_int_bound(3).map_err(|_| PlacementQueryError::Unavailable)? + 2;
        let mut sus_sand_placed = 0;
        let mut changed_positions = Vec::new();
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:brown_stained_glass" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            if sus_sand_placed < max_sus_sand && random.next_float() < 0.1 {
                self.place_suspicious_sand(world, p, "minecraft:archaeology/desert_well")?;
                sus_sand_placed += 1;
            } else {
                world.set_block(p, sand, 2).map_err(err)?;
                changed_positions.push(p);
            }
        }
        if sus_sand_placed < 2 {
            for p in changed_positions {
                if sus_sand_placed >= 2 { break; }
                self.place_suspicious_sand(world, p, "minecraft:archaeology/desert_well")?;
                sus_sand_placed += 1;
            }
        }
        let mut extra_sus_sand = random.next_int_bound(3).map_err(|_| PlacementQueryError::Unavailable)? + 2;
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:yellow_stained_glass" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            if extra_sus_sand > 0 && random.next_float() < 0.4 {
                self.place_suspicious_sand(world, p, "yungsextras:desert/extra_archeology")?;
                extra_sus_sand -= 1;
            } else {
                world.set_block(p, sand, 2).map_err(err)?;
            }
        }
        Ok(())
    }

    fn place_suspicious_sand<W: FeatureWorld + PlacementContext>(
        &self,
        world: &mut W,
        pos: [i32; 3],
        table: &str,
    ) -> Result<(), PlacementQueryError> {
        let reg = self.resources.registry;
        let state = reg.default_state("minecraft:suspicious_sand").ok_or(PlacementQueryError::Unavailable)?;
        world.set_block(pos, state, 3).map_err(|_| PlacementQueryError::Failed("extras suspicious sand".into()))?;
        let mut nbt = Compound::new();
        nbt.insert("id".into(), Tag::String("minecraft:brushable_block".into()));
        nbt.insert("LootTable".into(), Tag::String(table.into()));
        nbt.insert("LootTableSeed".into(), Tag::Long(BlockPos::new(pos[0], pos[1], pos[2]).pack()));
        world.set_block_entity(pos, nbt)
    }

    fn process_swamp<W: FeatureWorld + PlacementContext>(
        &self,
        world: &mut W,
        random: &mut impl RandomSource,
        corner: [i32; 3],
    ) -> Result<(), PlacementQueryError> {
        let reg = self.resources.registry;
        let block_name = |state: BlockStateId| reg.state(state).map(|s| s.name.clone()).unwrap_or_default();
        let state_props = |name: &str, props: &[(&str, &str)]| -> BlockStateId {
            reg.id_by_properties(name, props)
                .or_else(|| reg.default_state(name))
                .unwrap_or(BlockStateId(0))
        };
        let err = |_| PlacementQueryError::Failed("extras swamp write".into());

        // Fill below the pillar.
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:gray_stained_glass" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            world.set_block(p, swamp_stone_brick(reg, random), 2).map_err(err)?;
            let mut y = p[1].saturating_sub(1);
            let min_y = world.min_y().unwrap_or(i32::MIN);
            while y >= min_y {
                let below = [p[0], y, p[2]];
                let bs = world.block_state(below).map_err(|e| PlacementQueryError::Failed(e.to_string()))?;
                let bn = block_name(bs);
                let replaceable = matches!(bn.as_str(), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" | "minecraft:water" | "minecraft:lava");
                if !replaceable { break; }
                world.set_block(below, swamp_stone_brick(reg, random), 2).map_err(err)?;
                y = y.saturating_sub(1);
                if y == i32::MIN { break; }
            }
        }
        // Ruined stairs.
        let dirs = ["north", "east", "south", "west"];
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:light_gray_stained_glass" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            let f = random.next_float();
            let name = if f < 0.6 { "minecraft:mossy_stone_brick_stairs" } else { "minecraft:stone_brick_stairs" };
            let dir = random.next_int_bound(4).map_err(|_| PlacementQueryError::Unavailable)? as usize;
            let st = state_props(name, &[("facing", dirs[dir]), ("half", "bottom"), ("shape", "straight"), ("waterlogged", "false")]);
            world.set_block(p, st, 2).map_err(err)?;
        }
        // Stone bricks.
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:stone_bricks" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            world.set_block(p, swamp_stone_brick(reg, random), 2).map_err(err)?;
        }
        // Stone brick stairs preserving shape properties.
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:stone_brick_stairs" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            let st = swamp_stairs(reg, random, Some(state));
            world.set_block(p, st, 2).map_err(err)?;
        }
        // Candles.
        let candles = [
            "minecraft:candle", "minecraft:white_candle", "minecraft:gray_candle",
            "minecraft:light_gray_candle", "minecraft:brown_candle", "minecraft:green_candle",
            "minecraft:purple_candle", "minecraft:black_candle",
        ];
        for (pos, state) in self.palette_blocks() {
            if block_name(state) != "minecraft:green_candle" { continue; }
            let p = [corner[0] + pos[0], corner[1] + pos[1], corner[2] + pos[2]];
            let num = random.next_int_bound(4).map_err(|_| PlacementQueryError::Unavailable)? + 1;
            let lit = if random.next_float() < 0.1 { "true" } else { "false" };
            let choice = random.next_int_bound(8).map_err(|_| PlacementQueryError::Unavailable)? as usize;
            let st = state_props(
                candles[choice],
                &[("candles", &num.to_string()), ("lit", lit), ("waterlogged", "false")],
            );
            world.set_block(p, st, 2).map_err(err)?;
        }
        Ok(())
    }
}

fn swamp_stone_brick(reg: &BlockRegistry, random: &mut impl RandomSource) -> BlockStateId {
    let f = random.next_float();
    let name = if f < 0.45 {
        "minecraft:mossy_stone_bricks"
    } else if f < 0.90 {
        "minecraft:cracked_stone_bricks"
    } else {
        "minecraft:stone_bricks"
    };
    reg.default_state(name).unwrap_or(BlockStateId(0))
}

fn swamp_stairs(
    reg: &BlockRegistry,
    random: &mut impl RandomSource,
    from: Option<BlockStateId>,
) -> BlockStateId {
    let f = random.next_float();
    let name = if f < 0.6 {
        "minecraft:mossy_stone_brick_stairs"
    } else {
        "minecraft:stone_brick_stairs"
    };
    let mut props: Vec<(&str, String)> = vec![
        ("facing", "north".to_owned()),
        ("half", "bottom".to_owned()),
        ("shape", "straight".to_owned()),
        ("waterlogged", "false".to_owned()),
    ];
    if let Some(from) = from
        && let Some(s) = reg.state(from)
    {
        for (key, value) in &s.properties {
            if let Some(slot) = props.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = value.clone();
            }
        }
    }
    let borrowed: Vec<(&str, &str)> = props.iter().map(|(k, v)| (*k, v.as_str())).collect();
    reg.id_by_properties(name, &borrowed)
        .or_else(|| reg.default_state(name))
        .unwrap_or(BlockStateId(0))
}
