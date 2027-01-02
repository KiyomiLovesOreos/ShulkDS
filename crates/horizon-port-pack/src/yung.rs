//! YUNG's API's worldgen, carried as the mods write it (clean room:
//! `cleanroom/structures/spec-yungsapi.md`).
//!
//! The game reads `yungsapi:yung_jigsaw` structures and
//! `yungsapi:yung_single_element` pool elements as they ship
//! (`horizon_world::worldgen::structure::jigsaw::Draws::Yung`), so their files
//! pass through unchanged. What the game does not run yet is counted by name
//! in the carry report: the fields whose behaviour the specification leaves
//! open. YUNG's other structure, placement and processor types are left to the
//! general code, which lists them as unsupported or drops them.
use serde_json::{Value, json};
use std::collections::BTreeMap;

const JIGSAW: &str = "yungsapi:yung_jigsaw";
const ELEMENT: &str = "yungsapi:yung_single_element";
/// A terrain adaptation that adapts nothing.
const NO_ADAPTATION: &str = "yungsapi:none";

fn count(lost: &mut BTreeMap<String, usize>, rule: String) {
    *lost.entry(rule).or_default() += 1;
}

/// Whether a field changes generation in a way the game does not run yet:
/// present, and not the value that changes nothing.
fn active(v: &Value, field: &str) -> bool {
    match &v[field] {
        Value::Null | Value::Bool(false) => false,
        Value::Object(o) => o.get("type").and_then(Value::as_str) != Some(NO_ADAPTATION),
        _ => true,
    }
}

/// YUNG's structure-set placements: `Some(true)` when rewritten, else `None`.
///
/// - Better Desert and Jungle Temples' placements: vanilla's random spread that
///   starts nothing where an ocean or river biome is near the chunk's middle
///   block (`horizon:avoid_biomes`).
/// - YUNG's `enhanced_random_spread` and the jungle temple's
///   `enhanced_exclusion_zone`: vanilla's random spread that starts nothing
///   within `chunk_count` chunks of the sets the zone names
///   (`horizon:exclusion_zone`), the zone's tag expanded here.
/// - Better Strongholds' placement: vanilla's random spread restricted to the
///   odd rings of chunks around the origin (`horizon:ring_sections`).
fn upgrade_placement(
    v: &mut Value,
    kind: &str,
    lost: &mut BTreeMap<String, usize>,
    set_tags: &BTreeMap<String, Vec<String>>,
) -> Option<()> {
    let mut p = v.get("placement")?.clone();
    let o = p.as_object_mut()?;
    match kind {
        "betterdeserttemples:desert_temple"
        | "betterjungletemples:jungle_temple"
        | "yungsapi:enhanced_random_spread"
        | "betterstrongholds:stronghold" => {}
        _ => return None,
    }
    o.insert("type".into(), "minecraft:random_spread".into());
    if matches!(
        kind,
        "betterdeserttemples:desert_temple" | "betterjungletemples:jungle_temple"
    ) {
        o.insert(
            "horizon:avoid_biomes".into(),
            json!({
                "biomes": ["#minecraft:is_river", "#minecraft:is_ocean"],
                "radius": 48,
                "step": 2,
                "y": 120,
            }),
        );
    }
    if let Some(zone) = o.remove("enhanced_exclusion_zone") {
        let mut sets = Vec::new();
        match &zone["other_set"] {
            Value::Array(list) => {
                for e in list {
                    push_other_set(e, set_tags, &mut sets);
                }
            }
            other => push_other_set(other, set_tags, &mut sets),
        }
        if sets.is_empty() {
            count(lost, format!("{kind} enhanced_exclusion_zone"));
        } else {
            o.insert(
                "horizon:exclusion_zone".into(),
                json!({"other_sets": sets, "chunk_count": zone["chunk_count"]}),
            );
        }
    }
    if kind == "betterstrongholds:stronghold" {
        let first = o
            .remove("chunk_distance_to_first_ring")
            .unwrap_or(json!(0));
        let thickness = o.remove("ring_chunk_thickness").unwrap_or(json!(1));
        let mut rings = json!({"distance_to_first_ring": first, "thickness": thickness});
        if let Some(max) = o.remove("max_ring_section") {
            rings["max_section"] = max;
        }
        o.insert("horizon:ring_sections".into(), rings);
    }
    v["placement"] = p;
    Some(())
}

/// One entry of a structure set holder list: a set id, or a `#tag` expanded
/// with the jar's own structure set tags.
fn push_other_set(e: &Value, set_tags: &BTreeMap<String, Vec<String>>, out: &mut Vec<String>) {
    let Some(s) = e.as_str().or_else(|| e["id"].as_str()) else {
        return;
    };
    match s.strip_prefix('#') {
        Some(tag) => out.extend(set_tags.get(tag).cloned().unwrap_or_default()),
        None if !out.iter().any(|o| o == s) => out.push(s.to_owned()),
        None => {}
    }
}

/// A `yung_jigsaw` structure's placement, or a `yung_jigsaw` structure:
/// `Some(false)` (carried as it is), else `None`.
pub(crate) fn upgrade(
    kind: &str,
    v: &mut Value,
    lost: &mut BTreeMap<String, usize>,
    set_tags: &BTreeMap<String, Vec<String>>,
) -> Option<bool> {
    if kind == "structure_set" {
        let placement_kind = v["placement"]["type"].as_str()?.to_owned();
        upgrade_placement(v, &placement_kind, lost, set_tags)?;
        return Some(true);
    }
    if kind == "template_pool" {
        // Pool entries gated on another mod being loaded (`yungsapi:mod_loaded`,
        // e.g. Better Fortresses' Create integration keep) are dropped: none
        // of those mods are loaded here, and the game does not run the test.
        let mut dropped = false;
        if let Some(elements) = v["elements"].as_array_mut() {
            elements.retain(|e| {
                let gated = e["element"]["condition"]["type"].as_str()
                    == Some("yungsapi:mod_loaded")
                    && e["element"]["condition"]["modid"].as_str() != Some("minecraft");
                dropped |= gated;
                !gated
            });
        }
        return dropped.then_some(true);
    }
    if kind == "structure" {
        match v["type"].as_str() {
            // Better Dungeons' small nether dungeons are a YUNG jigsaw gated by
            // the mod config's `smallNetherDungeons.enabled`, default false.
            Some("betterdungeons:small_nether_dungeon") => {
                v["type"] = json!(JIGSAW);
                v["horizon:start_checks"] = json!({"disabled": true});
                return Some(true);
            }
            Some("betterdungeons:spider_dungeon") => {
                v["type"] = json!("horizon:spider_dungeon");
                return Some(true);
            }
            Some("bettermineshafts:mineshaft") => {
                v["type"] = json!("horizon:bettermineshaft");
                return Some(true);
            }
            _ => {}
        }
    }
    if kind != "structure" || v["type"] != JIGSAW {
        return None;
    }
    // The game's own enhanced terrain adaptation: a custom adaptation's kernel,
    // with rigid junctions as YUNG's API always adds. Whether the file changed
    // (the field moving, or a `none` adaptation taken out).
    let mut moved = false;
    if let Some(a) = v
        .as_object_mut()
        .and_then(|o| o.remove("enhanced_terrain_adaptation"))
    {
        moved = true;
        if active(
            &json!({"enhanced_terrain_adaptation": a}),
            "enhanced_terrain_adaptation",
        ) {
            if a["type"] == "yungsapi:custom" {
                let mut converted = a.clone();
                converted["rigid_junctions"] = json!(true);
                v["horizon:enhanced_terrain_adaptation"] = converted;
            } else {
                count(lost, format!("{JIGSAW} enhanced_terrain_adaptation"));
            }
        }
    }
    // spec-yungsapi §2: OPEN-Y1, OPEN-Y2 and §5.
    for field in ["adapt_noise", "max_y", "min_y"] {
        if active(v, field) {
            count(lost, format!("{JIGSAW} {field}"));
        }
    }
    Some(moved)
}

/// A builder's block state as the game's processor JSON writes it
/// (`StructureTemplate.StructureBlockInfo` NBT's shape).
fn state(name: &str) -> Value {
    json!({"Name": name})
}

/// A block state with one property.
fn state_with(name: &str, key: &str, value: &str) -> Value {
    json!({"Name": name, "Properties": {key: value}})
}

/// A block state with several properties.
fn state_props(name: &str, props: &[(&str, &str)]) -> Value {
    let properties = props
        .iter()
        .map(|(key, value)| ((*key).to_owned(), json!(value)))
        .collect::<serde_json::Map<_, _>>();
    json!({"Name": name, "Properties": properties})
}

/// One entry of `horizon:yung_banner`: its wall banner state and its
/// `(pattern, colour)` list, the pattern taken from YUNG's `BannerPatterns`
/// constants.
fn banner(state: Value, patterns: &[(&str, &str)]) -> Value {
    json!({
        "state": state,
        "patterns": patterns
            .iter()
            .map(|(pattern, color)| json!([format!("minecraft:{pattern}"), color]))
            .collect::<Vec<_>>(),
    })
}

/// Better Desert Temples' `LimeBannerProcessor.WALL_BANNERS`.
fn lime_banners() -> Vec<Value> {
    let yellow = || state("minecraft:yellow_wall_banner");
    let black = || state("minecraft:black_wall_banner");
    vec![
        banner(yellow(), &[
            ("stripe_bottom", "black"), ("straight_cross", "yellow"), ("skull", "yellow"),
            ("circle_middle", "black"), ("stripe_top", "black"), ("curly_border", "black"),
        ]),
        banner(yellow(), &[
            ("stripe_bottom", "black"), ("straight_cross", "yellow"), ("skull", "black"),
            ("skull", "yellow"), ("circle_middle", "black"), ("border", "yellow"),
            ("stripe_top", "black"), ("curly_border", "black"),
        ]),
        banner(black(), &[
            ("flower", "yellow"), ("rhombus_middle", "black"), ("straight_cross", "yellow"),
            ("skull", "yellow"), ("circle_middle", "black"), ("border", "black"),
            ("stripe_top", "black"),
        ]),
        banner(black(), &[
            ("flower", "yellow"), ("straight_cross", "yellow"), ("stripe_top", "black"),
            ("skull", "yellow"), ("circle_middle", "black"), ("border", "black"),
        ]),
        banner(black(), &[
            ("stripe_top", "black"), ("triangle_top", "yellow"), ("curly_border", "black"),
            ("straight_cross", "yellow"), ("border", "black"), ("border", "black"),
        ]),
        banner(yellow(), &[
            ("bricks", "black"), ("half_horizontal_mirror", "yellow"),
            ("diagonal_right", "yellow"), ("rhombus_middle", "yellow"),
            ("stripe_small", "yellow"), ("curly_border", "black"),
            ("triangles_top", "black"), ("square_top_left", "black"),
            ("stripe_bottom", "black"), ("mojang", "yellow"),
        ]),
        banner(yellow(), &[
            ("curly_border", "black"), ("stripe_top", "black"), ("circle_middle", "black"),
            ("triangle_bottom", "black"),
        ]),
        banner(yellow(), &[
            ("triangle_bottom", "blue"), ("curly_border", "blue"), ("stripe_top", "blue"),
            ("circle_middle", "blue"),
        ]),
        banner(black(), &[
            ("rhombus_middle", "yellow"), ("flower", "black"),
        ]),
    ]
}

/// Better Desert Temples' `RedBannerProcessor.WALL_BANNERS`: the lime
/// processor's nine banners, with the pyramid and sphinx banners after them.
fn red_banners() -> Vec<Value> {
    let mut banners = lime_banners();
    banners.push(banner(state("minecraft:yellow_wall_banner"), &[
        ("bricks", "white"), ("bricks", "yellow"), ("diagonal_left", "light_blue"),
        ("diagonal_right_mirror", "light_blue"), ("square_top_right", "yellow"),
    ]));
    banners.push(banner(state("minecraft:yellow_wall_banner"), &[
        ("half_horizontal", "yellow"), ("square_top_left", "light_blue"),
        ("curly_border", "light_blue"), ("mojang", "yellow"),
        ("triangles_top", "light_blue"), ("half_horizontal_mirror", "orange"),
    ]));
    banners
}

/// YUNG's `BlockStateRandomizer`: its `defaultBlockState` and the entries
/// (`blockState`, `probability`), as the game's processors read it
/// (`horizon_world::worldgen::structure::processor::pillars::YungRandomizer`).
fn randomizer(default: Value, entries: &[(Value, f32)]) -> Value {
    json!({
        "defaultBlockState": default,
        "entries": entries
            .iter()
            .map(|(state, probability)| json!({"blockState": state, "probability": probability}))
            .collect::<Vec<_>>(),
    })
}

/// `horizon:pick` for a block turned into a draw of a `BlockStateRandomizer`:
/// one `nextFloat` and the first entry whose cumulative share holds it, else
/// the default (`horizon_world`'s `Pick`, written for YUNG's Java pickers).
fn pick(block: &str, entries: &[(Value, f32)], default: Value, keep_properties: bool) -> Value {
    let mut cumulative = 0f32;
    let picks: Vec<Value> = entries
        .iter()
        .map(|(state, probability)| {
            cumulative += *probability;
            json!({"below": cumulative, "state": state})
        })
        .collect();
    json!({
        "processor_type": "horizon:pick",
        "block": block,
        "picks": picks,
        "default": {"state": default},
        "keep_properties": keep_properties,
    })
}

/// `horizon:pick` with `redraw`: each pick draws its own `nextFloat` (the
/// `if (r.nextFloat() < a) ... else if (r.nextFloat() < b) ...` shape).
fn pick_redraw(
    block: &str,
    picks: &[(f32, Value)],
    default: Value,
    keep_properties: bool,
) -> Value {
    json!({
        "processor_type": "horizon:pick",
        "block": block,
        "picks": picks
            .iter()
            .map(|(below, state)| json!({"below": below, "state": state}))
            .collect::<Vec<_>>(),
        "default": {"state": default},
        "keep_properties": keep_properties,
        "redraw": true,
    })
}

/// `horizon:yung_pillar`: YUNG's PillarProcessor, a target block turned into
/// a draw of `output` with a column of `pillar` drawn below it through air
/// and fluids.
fn yung_pillar(target: &str, output: Value, pillar: Value, keep_properties: bool) -> Value {
    json!({
        "processor_type": "horizon:yung_pillar",
        "target_block": state(target),
        "target_block_output": output,
        "pillar_states": pillar,
        "keep_properties": keep_properties,
    })
}

/// YUNG's `ItemRandomizer` defaults: `default: air` and `(item, probability)`
/// entries in Java order.
fn item_randomizer(entries: &[(&str, f32)]) -> Value {
    json!({
        "default": "minecraft:air",
        "entries": entries
            .iter()
            .map(|(item, probability)| json!({"item": item, "probability": probability}))
            .collect::<Vec<_>>(),
    })
}

/// One armor stand equipment set: the four pools by slot.
fn armor_set(
    helmet: Value,
    chestplate: Value,
    leggings: Value,
    boots: Value,
) -> Value {
    json!({
        "helmet": helmet,
        "chestplate": chestplate,
        "leggings": leggings,
        "boots": boots,
    })
}

/// Better Strongholds' `BannerProcessor.WALL_BANNERS`.
fn stronghold_banners() -> Vec<Value> {
    vec![
        banner(state("minecraft:magenta_wall_banner"), &[
            ("stripe_small", "white"), ("stripe_top", "black"),
            ("half_horizontal_mirror", "black"), ("border", "black"),
            ("stripe_middle", "black"), ("stripe_center", "black"),
        ]),
        banner(state("minecraft:black_wall_banner"), &[
            ("stripe_bottom", "gray"), ("stripe_center", "black"),
            ("half_horizontal", "gray"), ("creeper", "black"), ("skull", "black"),
        ]),
        banner(state("minecraft:purple_wall_banner"), &[
            ("stripe_small", "magenta"), ("bricks", "purple"),
            ("curly_border", "magenta"), ("border", "black"),
        ]),
    ]
}

/// YUNG's mod-specific structure processors, whose behaviour lives in the
/// Java class (their codecs carry no fields), as the game's own processors:
/// what replaces one, or `None` while the game has no data form for it.
pub(crate) fn processor(kind: &str, p: &Value) -> Option<Vec<Value>> {
    let bricks = || {
        randomizer(state("minecraft:stone_bricks"), &[
            (state("minecraft:mossy_stone_bricks"), 0.6),
            (state("minecraft:cracked_stone_bricks"), 0.1),
        ])
    };
    Some(match kind {
        // Better Witch Huts
        "betterwitchhuts:leg_processor" => vec![yung_pillar(
            "minecraft:brown_stained_glass",
            randomizer(state_with("minecraft:oak_log", "axis", "y"), &[]),
            randomizer(state_with("minecraft:oak_log", "axis", "y"), &[]),
            false,
        )],
        "betterwitchhuts:fence_leg_processor" => vec![yung_pillar(
            "minecraft:crimson_fence",
            randomizer(state("minecraft:oak_fence"), &[]),
            randomizer(state("minecraft:oak_fence"), &[]),
            true,
        )],
        "betterwitchhuts:witch_circle_processor" => vec![
            pick(
                "minecraft:stone_bricks",
                &[
                    (state("minecraft:mossy_stone_bricks"), 0.6),
                    (state("minecraft:cracked_stone_bricks"), 0.1),
                ],
                state("minecraft:stone_bricks"),
                false,
            ),
            pick(
                "minecraft:mossy_cobblestone",
                &[
                    (state("minecraft:mossy_cobblestone"), 0.6),
                    (state("minecraft:coarse_dirt"), 0.1),
                ],
                state("minecraft:cobblestone"),
                false,
            ),
            pick(
                "minecraft:stone_brick_stairs",
                &[(state("minecraft:mossy_stone_brick_stairs"), 0.6)],
                state("minecraft:stone_brick_stairs"),
                false,
            ),
            yung_pillar("minecraft:gray_stained_glass", bricks(), bricks(), false),
        ],
        "betterwitchhuts:potted_mushroom_processor" => vec![pick(
            "minecraft:potted_red_mushroom",
            &[
                (state("minecraft:potted_brown_mushroom"), 0.2),
                (state("minecraft:potted_cornflower"), 0.1),
                (state("minecraft:potted_cactus"), 0.1),
                (state("minecraft:potted_dead_bush"), 0.1),
                (state("minecraft:potted_fern"), 0.1),
                (state("minecraft:potted_azalea_bush"), 0.1),
            ],
            state("minecraft:potted_red_mushroom"),
            false,
        )],
        "betterwitchhuts:brewing_stand_processor" => {
            vec![json!({"processor_type": "horizon:yung_brewing_stand"})]
        }
        // Better Ocean Monuments
        "betteroceanmonuments:air_processor" => vec![json!({"processor_type": "horizon:flood_air"})],
        "betteroceanmonuments:leg_processor" => vec![yung_pillar(
            "minecraft:blue_stained_glass",
            randomizer(state("minecraft:prismarine_bricks"), &[]),
            randomizer(state("minecraft:prismarine_bricks"), &[]),
            false,
        )],
        "betteroceanmonuments:random_oxidization_processor" => vec![
            pick_redraw(
                "minecraft:oxidized_copper",
                &[
                    (0.1, state("minecraft:exposed_copper")),
                    (0.3, state("minecraft:weathered_copper")),
                ],
                state("minecraft:oxidized_copper"),
                false,
            ),
            pick_redraw(
                "minecraft:oxidized_cut_copper",
                &[
                    (0.1, state("minecraft:exposed_cut_copper")),
                    (0.3, state("minecraft:weathered_cut_copper")),
                ],
                state("minecraft:oxidized_cut_copper"),
                false,
            ),
            pick_redraw(
                "minecraft:oxidized_cut_copper_stairs",
                &[
                    (0.1, state("minecraft:exposed_cut_copper_stairs")),
                    (0.3, state("minecraft:weathered_cut_copper_stairs")),
                ],
                state("minecraft:oxidized_cut_copper_stairs"),
                true,
            ),
            pick_redraw(
                "minecraft:oxidized_cut_copper_slab",
                &[
                    (0.1, state("minecraft:exposed_cut_copper_slab")),
                    (0.3, state("minecraft:weathered_cut_copper_slab")),
                ],
                state("minecraft:oxidized_cut_copper_slab"),
                true,
            ),
        ],
        "betteroceanmonuments:random_sponge_processor" => vec![pick(
            "minecraft:orange_stained_glass",
            &[(state("minecraft:wet_sponge"), 0.75)],
            state("minecraft:water"),
            false,
        )],
        "betteroceanmonuments:sand_gravel_processor" => vec![pick(
            "minecraft:yellow_stained_glass",
            &[],
            state("minecraft:gravel"),
            false,
        )],
        "betteroceanmonuments:seagrass_processor" => vec![
            pick(
                "minecraft:red_sandstone_slab",
                &[],
                json!({"Name": "minecraft:tall_seagrass", "Properties": {"half": "lower"}}),
                false,
            ),
            pick(
                "minecraft:end_stone_brick_slab",
                &[],
                json!({"Name": "minecraft:tall_seagrass", "Properties": {"half": "upper"}}),
                false,
            ),
            pick(
                "minecraft:brick_slab",
                &[],
                state("minecraft:seagrass"),
                false,
            ),
        ],
        "betteroceanmonuments:structure_void_processor" => vec![json!({
            "processor_type": "horizon:keep_world_block",
            "blocks": ["minecraft:purpur_slab", "minecraft:brown_wool"],
        })],
        "betteroceanmonuments:waterlog_processor" => {
            vec![json!({"processor_type": "horizon:waterlog"})]
        }
        "betteroceanmonuments:random_dark_prismarine_slab_decoration_processor" => {
            vec![pick_redraw(
                "minecraft:blue_concrete",
                &[
                    (
                        0.4,
                        json!({"Name": "minecraft:dark_prismarine_slab",
                               "Properties": {"type": "top", "waterlogged": "true"}}),
                    ),
                    (
                        0.8,
                        json!({"Name": "minecraft:dark_prismarine_slab",
                               "Properties": {"type": "bottom", "waterlogged": "true"}}),
                    ),
                ],
                state("minecraft:water"),
                false,
            )]
        }
        "betteroceanmonuments:random_prismarine_slab_decoration_processor" => {
            vec![pick_redraw(
                "minecraft:lime_concrete",
                &[
                    (
                        0.4,
                        json!({"Name": "minecraft:prismarine_slab",
                               "Properties": {"type": "top", "waterlogged": "true"}}),
                    ),
                    (
                        0.8,
                        json!({"Name": "minecraft:prismarine_slab",
                               "Properties": {"type": "bottom", "waterlogged": "true"}}),
                    ),
                ],
                state("minecraft:air"),
                false,
            )]
        }
        // Better Fortresses
        "betterfortresses:pillar_processor" => {
            // YUNG's PillarProcessor: down a column of `pillar_states` below the
            // target block, which becomes a draw of `target_block_output`.
            // Only the defaults (down, unlimited) are the game's behaviour.
            if let Some(dir) = p.get("direction").and_then(Value::as_str)
                && dir != "down"
            {
                return None;
            }
            if let Some(len) = p.get("pillar_length").and_then(Value::as_i64)
                && len != -1
            {
                return None;
            }
            let mut out = p.clone();
            if let Some(o) = out.as_object_mut() {
                o.remove("direction");
                o.remove("pillar_length");
            }
            out["processor_type"] = json!("horizon:yung_pillar");
            out["keep_properties"] = json!(false);
            vec![out]
        }
        "betterfortresses:stair_pillar_processor" => vec![json!({
            "processor_type": "horizon:stair_pillar",
            "blocks": {
                "minecraft:stone_brick_stairs": "minecraft:red_nether_brick_stairs",
                "minecraft:purpur_stairs": "minecraft:red_nether_bricks"
            },
            "front": "minecraft:red_nether_brick_stairs",
            "pillar": "minecraft:red_nether_bricks",
        })],
        "betterfortresses:nether_wart_processor" => vec![pick(
            "minecraft:nether_wart",
            &[(state("minecraft:air"), 0.1)],
            state("minecraft:nether_wart"),
            false,
        )],
        "betterfortresses:red_sandstone_stairs_processor" => vec![yung_pillar(
            "minecraft:red_sandstone_stairs",
            randomizer(state("minecraft:nether_brick_stairs"), &[]),
            randomizer(state("minecraft:nether_bricks"), &[]),
            true,
        )],
        "betterfortresses:item_frame_processor" => vec![json!({
            "processor_type": "horizon:yung_item_frame",
            "pools": {
                "minecraft:stone_sword": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:stone_sword", "probability": 0.025},
                    {"item": "minecraft:iron_sword", "probability": 0.025},
                    {"item": "minecraft:golden_sword", "probability": 0.05},
                    {"item": "minecraft:netherite_sword", "probability": 0.005},
                    {"item": "minecraft:stone_axe", "probability": 0.025},
                    {"item": "minecraft:iron_axe", "probability": 0.025},
                    {"item": "minecraft:golden_axe", "probability": 0.05},
                    {"item": "minecraft:shield", "probability": 0.025},
                ]},
                "minecraft:iron_ingot": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:gold_nugget", "probability": 0.2},
                    {"item": "minecraft:gold_ingot", "probability": 0.1},
                    {"item": "minecraft:nether_wart", "probability": 0.1},
                ]},
                "minecraft:cobweb": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:book", "probability": 0.4},
                    {"item": "minecraft:paper", "probability": 0.1},
                    {"item": "minecraft:writable_book", "probability": 0.1},
                    {"item": "minecraft:enchanted_book", "probability": 0.1},
                ]},
                "minecraft:apple": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:porkchop", "probability": 0.3},
                    {"item": "minecraft:cooked_porkchop", "probability": 0.3},
                    {"item": "minecraft:gold_ingot", "probability": 0.2},
                ]},
                "minecraft:nether_wart": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:quartz", "probability": 0.3},
                    {"item": "minecraft:magma_cream", "probability": 0.3},
                    {"item": "minecraft:fire_charge", "probability": 0.2},
                ]},
            },
        })],
        // The arch builder is the game's own processor of the same name
        // (it grows nether-brick walls/stairs off the stair it replaces).
        "betterfortresses:bridge_arch_processor" => vec![json!({
            "processor_type": "horizon:yung_bridge_arch",
        })],
        "betterfortresses:liquid_block_processor" => {
            // `target_block` becomes `target_block_output` (diorite -> lava).
            let target = p["target_block"]["Name"]
                .as_str()
                .or_else(|| p["target_block"]["id"].as_str())?
                .to_owned();
            let output = p["target_block_output"].clone();
            vec![json!({
                "processor_type": "horizon:pick",
                "block": target,
                "picks": [],
                "default": {"state": output},
            })]
        }
        // Better Desert Temples: the stained glass becomes sand, sandstone
        // and stairs (with a random horizontal facing drawn after the pick),
        // or a pillar of sandstone through air and fluids.
        "betterdeserttemples:orange_stained_glass_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:orange_stained_glass",
            "picks": [
                {"below": 0.01, "state": state("minecraft:suspicious_sand"),
                 "nbt": {"LootTable": "minecraft:archaeology/desert_pyramid"}},
                {"below": 0.1, "state": state("minecraft:sand")},
                {"below": 0.2, "state": state("minecraft:sandstone")},
                {"below": 0.45,
                 "state": state_props("minecraft:sandstone_stairs",
                     &[("half", "top"), ("shape", "straight")]),
                 "draw": {"facing": ["north", "east", "south", "west"]}},
            ],
            "default": {"state": state("minecraft:cut_sandstone")},
        })],
        "betterdeserttemples:red_stained_glass_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:red_stained_glass",
            "picks": [
                {"below": 0.3, "state": state("minecraft:sand")},
                {"below": 0.75, "state": state("minecraft:sandstone")},
            ],
            "default": {
                "state": state_props("minecraft:sandstone_stairs",
                    &[("half", "top"), ("shape", "straight")]),
                "draw": {"facing": ["north", "east", "south", "west"]},
            },
        })],
        "betterdeserttemples:yellow_stained_glass_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:yellow_stained_glass",
            "default": {"state": state("minecraft:sandstone")},
            "pillar": true,
        })],
        "betterdeserttemples:purpur_pillar_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:purpur_pillar",
            "default": {"state": state_props("minecraft:sandstone_wall", &[
                ("east", "none"), ("west", "none"), ("north", "none"), ("south", "none"),
                ("up", "true"), ("waterlogged", "false"),
            ])},
            "column": 8,
        })],
        "betterdeserttemples:end_stone_brick_wall_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:end_stone_brick_wall",
            "default": {"state": state("minecraft:sandstone_wall")},
            "keep_properties": true,
        })],
        // The placeholder banners only hold a bare coloured banner with no
        // patterns. Lime: 90% of them are air, only those under 0.1 get a
        // banner (5.1.1's Java); red: always one of its eleven banners.
        "betterdeserttemples:lime_banner_processor" => vec![json!({
            "processor_type": "horizon:yung_banner",
            "block": "minecraft:lime_wall_banner",
            "keep_below": 0.1,
            "banners": lime_banners(),
        })],
        "betterdeserttemples:red_banner_processor" => vec![json!({
            "processor_type": "horizon:yung_banner",
            "block": "minecraft:red_wall_banner",
            "banners": red_banners(),
        })],
        "betterdeserttemples:sponge_processor" => {
            vec![json!({"processor_type": "horizon:yung_sponge"})]
        }
        "betterdeserttemples:lit_campfire_processor" => {
            vec![json!({"processor_type": "horizon:yung_campfire"})]
        }
        "betterdeserttemples:pot_processor" => {
            vec![json!({"processor_type": "horizon:yung_pot"})]
        }
        "betterdeserttemples:item_frame_processor" => vec![json!({
            "processor_type": "horizon:yung_item_frame",
            "pools": {
                "minecraft:iron_sword": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:stone_sword", "probability": 0.05},
                    {"item": "minecraft:golden_sword", "probability": 0.1},
                    {"item": "minecraft:stone_axe", "probability": 0.05},
                    {"item": "minecraft:golden_axe", "probability": 0.1},
                    {"item": "minecraft:shield", "probability": 0.1},
                    {"item": "minecraft:bow", "probability": 0.1},
                    {"item": "minecraft:arrow", "probability": 0.05},
                    {"item": "minecraft:name_tag", "probability": 0.05},
                ]},
                "minecraft:bread": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:bread", "probability": 0.2},
                    {"item": "minecraft:potato", "probability": 0.2},
                    {"item": "minecraft:honey_bottle", "probability": 0.1},
                    {"item": "minecraft:cookie", "probability": 0.1},
                    {"item": "minecraft:cake", "probability": 0.1},
                    {"item": "minecraft:slime_ball", "probability": 0.05},
                    {"item": "minecraft:beetroot_seeds", "probability": 0.025},
                    {"item": "minecraft:wheat_seeds", "probability": 0.025},
                    {"item": "minecraft:melon_seeds", "probability": 0.025},
                    {"item": "minecraft:pumpkin_seeds", "probability": 0.025},
                    {"item": "minecraft:rabbit_foot", "probability": 0.01},
                ]},
            },
        })],
        "betterdeserttemples:armor_stand_processor" => vec![json!({
            "processor_type": "horizon:yung_armor_stand",
            "special_helmet": "minecraft:iron_helmet",
            "normal": armor_set(
                item_randomizer(&[( "minecraft:chainmail_helmet", 0.2), ("minecraft:leather_helmet", 0.4)]),
                item_randomizer(&[( "minecraft:chainmail_chestplate", 0.2), ("minecraft:leather_chestplate", 0.4)]),
                item_randomizer(&[( "minecraft:chainmail_leggings", 0.2), ("minecraft:leather_leggings", 0.4)]),
                item_randomizer(&[( "minecraft:chainmail_boots", 0.2), ("minecraft:leather_boots", 0.4)]),
            ),
            "special": armor_set(
                item_randomizer(&[( "minecraft:chainmail_helmet", 0.3), ("minecraft:golden_helmet", 0.2)]),
                item_randomizer(&[( "minecraft:chainmail_chestplate", 0.3), ("minecraft:golden_chestplate", 0.2)]),
                item_randomizer(&[( "minecraft:chainmail_leggings", 0.3), ("minecraft:golden_leggings", 0.2)]),
                item_randomizer(&[( "minecraft:chainmail_boots", 0.3), ("minecraft:golden_boots", 0.2)]),
            ),
        })],
        "betterdeserttemples:pharaoh_processor" => vec![json!({
            "processor_type": "horizon:yung_pharaoh",
        })],
        // Better Desert Temples: the simple block swaps and randomizers.
        "betterdeserttemples:acacia_wood_processor" => vec![pick("minecraft:acacia_wood", &[], state("minecraft:sandstone"), false)],
        "betterdeserttemples:diorite_processor" => vec![pick("minecraft:diorite", &[(state("minecraft:cut_sandstone"), 0.25), (state("minecraft:sandstone_slab"), 0.25), (state("minecraft:sand"), 0.25)], state("minecraft:sandstone"), false)],
        "betterdeserttemples:polished_diorite_processor" => vec![pick("minecraft:polished_diorite", &[(state("minecraft:cut_sandstone"), 0.6)], state("minecraft:sandstone"), false)],
        "betterdeserttemples:blue_concrete_processor" => vec![pick("minecraft:blue_concrete", &[], state("minecraft:blue_terracotta"), false)],
        "betterdeserttemples:yellow_concrete_processor" => vec![pick("minecraft:yellow_concrete", &[], state("minecraft:yellow_terracotta"), false)],
        "betterdeserttemples:red_wool_processor" => vec![pick("minecraft:red_wool", &[], state("minecraft:tnt"), false)],
        "betterdeserttemples:white_stained_glass_processor" => vec![pick("minecraft:white_stained_glass", &[(state("minecraft:cobweb"), 0.4)], state("minecraft:air"), false)],
        "betterdeserttemples:quartz_pillar_processor" => vec![yung_pillar("minecraft:quartz_pillar", randomizer(state("minecraft:sandstone"), &[]), randomizer(state("minecraft:sandstone"), &[]), false)],
        // The spawner makers: the placeholder becomes a spawner whose one mob
        // (with gear, for the husks) and spawner fields are the Java values.
        "betterdeserttemples:gravel_processor" => vec![
            pick("minecraft:gravel", &[], state("minecraft:spawner"), false),
            json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {"id": "minecraft:husk"}, "weight": 1}],
                "max_nearby_entities": 8,
                "required_player_range": 24,
                "replacement": {"id": "minecraft:spawner"},
            }),
        ],
        "betterdeserttemples:infested_cracked_stone_bricks_processor" => vec![
            pick("minecraft:infested_cracked_stone_bricks", &[], state("minecraft:spawner"), false),
            json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {"id": "minecraft:silverfish"}, "weight": 1}],
                "required_player_range": 24,
                "replacement": {"id": "minecraft:spawner"},
            }),
        ],
        "betterdeserttemples:bone_block_processor" => vec![
            pick("minecraft:bone_block", &[], state("minecraft:spawner"), false),
            json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {"id": "minecraft:skeleton"}, "weight": 1}],
                "required_player_range": 32,
                "replacement": {"id": "minecraft:spawner"},
            }),
        ],
        "betterdeserttemples:yellow_wool_processor" => vec![
            pick("minecraft:yellow_wool", &[], state("minecraft:spawner"), false),
            json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {
                    "id": "minecraft:husk",
                    "HandItems": [
                        {"id": "minecraft:golden_sword", "Count": 1},
                        {"id": "minecraft:shield", "Count": 1}
                    ],
                }, "weight": 1}],
                "max_nearby_entities": 8,
                "required_player_range": 24,
                "replacement": {"id": "minecraft:spawner"},
            }),
        ],
        // Torches: 95% of them rot away (`nextFloat() > .05` -> air).
        "betterdeserttemples:torch_processor" | "betterjungletemples:torch_processor" => vec![
            pick("minecraft:torch", &[(state("minecraft:air"), 0.95)], state("minecraft:torch"), false),
            pick("minecraft:wall_torch", &[(state("minecraft:air"), 0.95)], state("minecraft:wall_torch"), false),
        ],
        "betterjungletemples:empty_dispenser_processor" => vec![json!({
            "processor_type": "horizon:yung_dispenser",
            "mode": "arrows",
        })],
        "betterjungletemples:fireball_dispenser_processor" => vec![json!({
            "processor_type": "horizon:yung_dispenser",
            "mode": "fireball",
        })],
        "betterjungletemples:blast_furnace_processor" => vec![json!({
            "processor_type": "horizon:yung_blast_furnace",
        })],
        "betterjungletemples:cave_vine_decoration_processor" => vec![json!({
            "processor_type": "horizon:yung_cave_vine",
        })],
        // Jungle's item frame processor only fixes the frame's block position
        // (the game does that for placed entities), so no item pools.
        "betterjungletemples:item_frame_processor" => vec![json!({
            "processor_type": "horizon:yung_item_frame",
            "pools": {},
        })],
        // Better Jungle Temples: `block_replace` carries its own target and
        // output randomizer; the pillar is the fortress' pillar processor.
        "betterjungletemples:block_replace_processor" => {
            let target = p["target_block"]["Name"]
                .as_str()
                .or_else(|| p["target_block"]["id"].as_str())?
                .to_owned();
            let out = &p["output"];
            let default = state(out["defaultBlockState"]["Name"].as_str()?);
            let mut entries = Vec::new();
            if let Some(a) = out["entries"].as_array() {
                for e in a {
                    entries.push((state(e["blockState"]["Name"].as_str()?), e["probability"].as_f64()? as f32));
                }
            }
            vec![pick(&target, &entries, default, false)]
        }
        "betterjungletemples:pillar_processor" => {
            let mut out = p.clone();
            if let Some(o) = out.as_object_mut() {
                o.remove("direction");
                o.remove("pillar_length");
            }
            out["processor_type"] = json!("horizon:yung_pillar");
            out["keep_properties"] = json!(false);
            vec![out]
        }
        // Better Strongholds
        "betterstrongholds:ruin_processor" => vec![json!({
            // YUNG's config default enableStructureRuin = false: the Java
            // processor returns every block unchanged unless enabled.
            "processor_type": "minecraft:nop",
        })],
        "betterstrongholds:banner_processor" => vec![json!({
            "processor_type": "horizon:yung_banner",
            "block": "minecraft:gray_wall_banner",
            "banners": stronghold_banners(),
        })],
        "betterstrongholds:ore_processor" => vec![pick(
            "minecraft:nether_gold_ore",
            &[
                (state("minecraft:coal_ore"), 0.2),
                (state("minecraft:iron_ore"), 0.2),
                (state("minecraft:gold_ore"), 0.2),
                (state("minecraft:lapis_ore"), 0.15),
                (state("minecraft:redstone_ore"), 0.15),
                (state("minecraft:emerald_ore"), 0.05),
                (state("minecraft:diamond_ore"), 0.05),
            ],
            state("minecraft:coal_ore"),
            false,
        )],
        "betterstrongholds:rare_block_processor" => vec![pick(
            "minecraft:purpur_block",
            &[
                (state("minecraft:iron_block"), 0.3),
                (state("minecraft:quartz_block"), 0.3),
                (state("minecraft:gold_block"), 0.3),
                (state("minecraft:diamond_block"), 0.1),
            ],
            state("minecraft:iron_block"),
            false,
        )],
        "betterstrongholds:armorstand_processor" => vec![json!({
            "processor_type": "horizon:yung_armor_stand",
            "special_helmet": "minecraft:diamond_helmet",
            "normal": armor_set(
                item_randomizer(&[
                    ("minecraft:chainmail_helmet", 0.3),
                    ("minecraft:leather_helmet", 0.1),
                    ("minecraft:iron_helmet", 0.3),
                    ("minecraft:carved_pumpkin", 0.01),
                ]),
                item_randomizer(&[
                    ("minecraft:chainmail_chestplate", 0.3),
                    ("minecraft:leather_chestplate", 0.1),
                    ("minecraft:iron_chestplate", 0.3),
                ]),
                item_randomizer(&[
                    ("minecraft:chainmail_leggings", 0.3),
                    ("minecraft:leather_leggings", 0.1),
                    ("minecraft:iron_leggings", 0.3),
                ]),
                item_randomizer(&[
                    ("minecraft:chainmail_boots", 0.3),
                    ("minecraft:leather_boots", 0.1),
                    ("minecraft:iron_boots", 0.3),
                ]),
            ),
            "special": armor_set(
                item_randomizer(&[
                    ("minecraft:diamond_helmet", 0.3),
                    ("minecraft:carved_pumpkin", 0.2),
                ]),
                item_randomizer(&[("minecraft:diamond_chestplate", 0.3)]),
                item_randomizer(&[("minecraft:diamond_leggings", 0.3)]),
                item_randomizer(&[("minecraft:diamond_boots", 0.3)]),
            ),
        })],
        "betterstrongholds:itemframe_processor" => vec![json!({
            "processor_type": "horizon:yung_item_frame",
            "drop_unlisted": true,
            "pools": {
                "minecraft:iron_sword": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:stone_sword", "probability": 0.05},
                    {"item": "minecraft:iron_sword", "probability": 0.1},
                    {"item": "minecraft:golden_sword", "probability": 0.05},
                    {"item": "minecraft:stone_axe", "probability": 0.05},
                    {"item": "minecraft:iron_axe", "probability": 0.1},
                    {"item": "minecraft:golden_axe", "probability": 0.05},
                    {"item": "minecraft:shield", "probability": 0.1},
                    {"item": "minecraft:bow", "probability": 0.1},
                    {"item": "minecraft:arrow", "probability": 0.05},
                    {"item": "minecraft:name_tag", "probability": 0.05},
                ]},
                "minecraft:bread": {"default": "minecraft:air", "entries": [
                    {"item": "minecraft:paper", "probability": 0.25},
                    {"item": "minecraft:map", "probability": 0.25},
                    {"item": "minecraft:flint", "probability": 0.05},
                    {"item": "minecraft:compass", "probability": 0.05},
                    {"item": "minecraft:lead", "probability": 0.05},
                    {"item": "minecraft:cake", "probability": 0.05},
                    {"item": "minecraft:slime_ball", "probability": 0.05},
                    {"item": "minecraft:beetroot_seeds", "probability": 0.025},
                    {"item": "minecraft:wheat_seeds", "probability": 0.025},
                    {"item": "minecraft:melon_seeds", "probability": 0.025},
                    {"item": "minecraft:pumpkin_seeds", "probability": 0.025},
                    {"item": "minecraft:rabbit_foot", "probability": 0.01},
                ]},
            },
        })],
        "betterstrongholds:redstone_processor" => vec![json!({
            "processor_type": "horizon:yung_redstone",
        })],
        "betterstrongholds:leg_processor" => vec![json!({
            "processor_type": "horizon:yung_leg",
        })],
        "betterstrongholds:end_portal_frame_processor" => vec![json!({
            "processor_type": "horizon:yung_end_portal_frame",
            "chance": 0.1,
        })],
        // Better Dungeons
        "betterdungeons:candle_processor" => vec![json!({
            "processor_type": "horizon:yung_candle",
        })],
        "betterdungeons:head_processor" => vec![json!({
            // YUNG's config default enableHeads = true: no-op.
            "processor_type": "minecraft:nop",
        })],
        "betterdungeons:nether_block_processor" => vec![json!({
            // YUNG's config default enableNetherBlocks = true: no-op.
            "processor_type": "minecraft:nop",
        })],
        "betterdungeons:small_dungeon_ore_processor" => vec![json!({
            // YUNG's config default enableOreProps = true: no-op.
            "processor_type": "minecraft:nop",
        })],
        "betterdungeons:mob_spawner_processor" => {
            let mob = p["spawner_mob"].as_str().unwrap_or("minecraft:zombie");
            vec![json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {"id": mob}, "weight": 1}],
                "replacement": state("minecraft:spawner"),
            })]
        }
        "betterdungeons:skeleton_mob_spawner_processor" => vec![json!({
            "processor_type": "horizon:spawner_mobs",
            "mobs": [{"entity": {"id": "minecraft:skeleton"}, "weight": 1}],
            "required_player_range": 18,
            "max_nearby_entities": 8,
            "max_spawn_delay": 650,
            "potentials": false,
            "replacement": state("minecraft:spawner"),
        })],
        "betterdungeons:zombie_mob_spawner_processor" => vec![json!({
            "processor_type": "horizon:spawner_mobs",
            "mobs": [{"entity": {"id": "minecraft:zombie"}, "weight": 1}],
            "max_nearby_entities": 8,
            "potentials": false,
            "replacement": state("minecraft:spawner"),
        })],
        "betterdungeons:zombie_tombstone_spawner_processor" => vec![
            pick(
                "minecraft:black_stained_glass",
                &[],
                state("minecraft:spawner"),
                false,
            ),
            json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": {
                    "id": "minecraft:skeleton",
                    "equipment": {"mainhand": {"id": "minecraft:iron_sword", "count": 1}},
                }, "weight": 1}],
                "potentials": false,
                "replacement": state("minecraft:spawner"),
            }),
        ],
        "betterdungeons:small_nether_dungeon_mob_spawner_processor" => {
            let mob = p["spawner_mob"].as_str().unwrap_or("minecraft:zombie");
            let mut entity = json!({"id": mob});
            if mob == "minecraft:wither_skeleton" {
                entity["equipment"] = json!({
                    "feet": {"id": "minecraft:netherite_boots", "count": 1},
                    "legs": {"id": "minecraft:netherite_leggings", "count": 1},
                    "chest": {"id": "minecraft:netherite_chestplate", "count": 1},
                    "head": {"id": "minecraft:netherite_helmet", "count": 1},
                    "mainhand": {"id": "minecraft:stone_sword", "count": 1},
                });
                entity["drop_chances"] = json!({"feet": 0.0, "legs": 0.0, "chest": 0.0, "head": 0.0});
            }
            vec![json!({
                "processor_type": "horizon:spawner_mobs",
                "mobs": [{"entity": entity, "weight": 1}],
                "replacement": state("minecraft:spawner"),
            })]
        }
        "betterdungeons:skeleton_dungeon_leg_processor" => vec![yung_pillar(
            "minecraft:blue_stained_glass",
            randomizer(state("minecraft:cobblestone"), &[]),
            randomizer(state("minecraft:cobblestone"), &[
                (state("minecraft:mossy_cobblestone"), 0.5),
            ]),
            false,
        )],
        "betterdungeons:small_dungeon_leg_processor" => vec![yung_pillar(
            "minecraft:yellow_stained_glass",
            randomizer(state("minecraft:mossy_cobblestone"), &[]),
            randomizer(state("minecraft:stone_bricks"), &[
                (state("minecraft:mossy_stone_bricks"), 0.5),
                (state("minecraft:cracked_stone_bricks"), 0.2),
            ]),
            false,
        )],
        "betterdungeons:small_nether_dungeon_leg_processor" => vec![yung_pillar(
            "minecraft:orange_terracotta",
            randomizer(state("minecraft:nether_bricks"), &[]),
            randomizer(state("minecraft:nether_bricks"), &[]),
            false,
        )],
        "betterdungeons:skeleton_dungeon_ruined_stone_bricks_processor" => vec![
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:yellow_stained_glass",
                "when_world_air": state("minecraft:cave_air"),
                "picks": [
                    {"below": 0.3, "state": state("minecraft:mossy_stone_bricks")},
                    {"below": 0.5, "state": state("minecraft:cracked_stone_bricks")},
                ],
                "default": {"state": state("minecraft:stone_bricks")},
            }),
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:prismarine_brick_slab",
                "when_world_air": state("minecraft:cave_air"),
                "picks": [
                    {"below": 0.3, "state": state_props("minecraft:mossy_stone_brick_slab",
                        &[("type", "top")])},
                ],
                "default": {"state": state_props("minecraft:stone_brick_slab",
                    &[("type", "top")])},
            }),
        ],
        "betterdungeons:small_dungeon_banner_processor" => {
            let kind = p["dungeon_type"].as_str().unwrap_or("skeleton");
            let (state_name, patterns): (&str, &[(&str, &str)]) = match kind {
                "zombie" => ("minecraft:red_wall_banner", &[
                    ("triangle_bottom", "pink"), ("circle_middle", "gray"),
                    ("gradient", "black"), ("triangles_top", "white"),
                    ("triangles_bottom", "white"), ("border", "green"),
                ]),
                "spider" => ("minecraft:red_wall_banner", &[
                    ("flower", "gray"), ("border", "gray"), ("straight_cross", "gray"),
                    ("half_horizontal", "gray"), ("stripe_bottom", "gray"),
                    ("gradient", "black"),
                ]),
                _ => ("minecraft:black_wall_banner", &[
                    ("curly_border", "white"), ("stripe_center", "white"),
                    ("stripe_bottom", "black"), ("stripe_top", "white"),
                    ("creeper", "white"), ("gradient", "black"),
                ]),
            };
            vec![json!({
                "processor_type": "horizon:yung_banner",
                "block": "minecraft:red_wall_banner",
                "keep_below": 0.1,
                "max_count": 2,
                "replacement": state("minecraft:cave_air"),
                "banners": [banner(state(state_name), patterns)],
            })]
        }
        "betterdungeons:small_nether_dungeon_banner_processor" => {
            let kind = p["dungeon_type"].as_str().unwrap_or("skeleton");
            let (state_name, patterns): (&str, &[(&str, &str)]) = match kind {
                "wither_skeleton" => ("minecraft:red_wall_banner", &[
                    ("curly_border", "black"), ("stripe_center", "black"),
                    ("stripe_bottom", "red"), ("creeper", "black"),
                    ("stripe_top", "black"), ("gradient_up", "black"),
                ]),
                "zombified_piglin" => ("minecraft:pink_wall_banner", &[
                    ("stripe_left", "green"), ("triangles_top", "black"),
                    ("triangles_top", "pink"), ("stripe_center", "pink"),
                    ("half_vertical_mirror", "light_gray"), ("diagonal_right", "green"),
                    ("creeper", "white"), ("half_horizontal_mirror", "pink"),
                    ("rhombus_middle", "pink"), ("piglin", "black"),
                    ("gradient_up", "pink"), ("stripe_bottom", "black"),
                ]),
                "blaze" => ("minecraft:red_wall_banner", &[
                    ("stripe_small", "yellow"), ("triangle_top", "red"),
                    ("triangle_top", "red"), ("flower", "orange"), ("skull", "yellow"),
                    ("curly_border", "red"), ("gradient_up", "black"),
                ]),
                _ => ("minecraft:black_wall_banner", &[
                    ("curly_border", "white"), ("stripe_center", "white"),
                    ("stripe_bottom", "black"), ("stripe_top", "white"),
                    ("creeper", "white"), ("gradient", "black"),
                ]),
            };
            vec![json!({
                "processor_type": "horizon:yung_banner",
                "block": "minecraft:gray_wall_banner",
                "keep_below": 0.1,
                "max_count": 2,
                "banners": [banner(state(state_name), patterns)],
            })]
        }
        "betterdungeons:small_dungeon_ceiling_lamp_processor" => vec![pick(
            "minecraft:cyan_stained_glass",
            &[(state("minecraft:iron_chain"), 0.625)],
            state("minecraft:cave_air"),
            false,
        )],
        "betterdungeons:small_dungeon_ceiling_processor" => vec![json!({
            "processor_type": "horizon:yung_ceiling",
        })],
        "betterdungeons:small_dungeon_ceiling_prop_processor" => vec![json!({
            "processor_type": "horizon:yung_ceiling_prop",
        })],
        "betterdungeons:small_dungeon_chest_processor" => vec![json!({
            "processor_type": "horizon:count_cap",
            "blocks": ["minecraft:chest", "minecraft:trapped_chest"],
            "min": 1,
            "max": 2,
            "chance": 0.2,
            "replacement": state("minecraft:cave_air"),
        })],
        "betterdungeons:small_dungeon_cobblestone_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:cobblestone",
            "when_world_air": state("minecraft:cave_air"),
        })],
        "betterdungeons:small_nether_dungeon_entrance_stairs_processor" => vec![json!({
            "processor_type": "horizon:yung_entrance_stairs",
        })],
        "betterdungeons:small_nether_dungeon_head_processor" => vec![json!({
            "processor_type": "horizon:yung_skull",
            "keep_chance": 0.167,
            "replacement": "minecraft:air",
        })],
        "betterdungeons:small_nether_dungeon_lava_block_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:orange_wool",
            "default": {
                "state": state("minecraft:lava"),
                "mark_postprocessing": true,
            },
        })],
        "betterdungeons:zombie_dungeon_cubby_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:cobblestone_stairs",
            "picks": [
                {"below": 0.4, "state": state("minecraft:mossy_cobblestone_stairs")},
                {"below": 0.5, "state": state("minecraft:cobblestone_slab"),
                 "half_top_slab": true},
                {"below": 0.6, "state": state("minecraft:mossy_cobblestone_slab"),
                 "half_top_slab": true},
            ],
            "default": {"state": state("minecraft:cobblestone_stairs")},
            "keep_properties": true,
        })],
        "betterdungeons:zombie_dungeon_flower_pot_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:potted_cornflower",
            "picks": [
                {"below": 0.1, "state": state("minecraft:potted_cornflower")},
                {"below": 0.2, "state": state("minecraft:potted_brown_mushroom")},
                {"below": 0.3, "state": state("minecraft:potted_red_mushroom")},
                {"below": 0.7, "state": state("minecraft:potted_dead_bush")},
                {"below": 0.8, "state": state("minecraft:potted_poppy")},
            ],
            "default": {"state": state("minecraft:flower_pot")},
        })],
        "betterdungeons:zombie_dungeon_leg_processor" => vec![
            json!({"processor_type": "horizon:yung_zombie_leg", "mode": "glass"}),
            json!({"processor_type": "horizon:yung_zombie_leg", "mode": "slab"}),
        ],
        "betterdungeons:zombie_dungeon_stair_processor" => vec![json!({
            "processor_type": "horizon:yung_state_replace",
            "block": "minecraft:cobblestone_stairs",
            "when_world_air": state("minecraft:cave_air"),
            "picks": [
                {"below": 0.4, "state": state("minecraft:mossy_cobblestone_stairs")},
                {"below": 0.5, "state": state("minecraft:cobblestone_slab")},
                {"below": 0.6, "state": state("minecraft:mossy_cobblestone_slab")},
                {"below": 0.7, "state": state("minecraft:cave_air")},
                {"below": 0.8, "state": state("minecraft:cobblestone")},
                {"below": 0.9, "state": state("minecraft:mossy_cobblestone")},
            ],
            "default": {"state": state("minecraft:cobblestone_stairs")},
            "keep_properties": true,
        })],
        "betterdungeons:zombie_main_stairs_processor" => vec![json!({
            "processor_type": "horizon:yung_zombie_stairs",
        })],
        "betterdungeons:zombie_rot_processor" => vec![
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:cobblestone",
                "when_world_air": state("minecraft:cave_air"),
            }),
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:cyan_terracotta",
                "when_world_air": state("minecraft:cave_air"),
            }),
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:cobblestone_stairs",
                "when_world_air": state("minecraft:cave_air"),
            }),
        ],
        _ => return None,
    })
}

/// A `yung_single_element` pool element, carried as it is; whether it was one.
pub(crate) fn upgrade_pool_element(element: &Value, lost: &mut BTreeMap<String, usize>) -> bool {
    if element["element_type"] != ELEMENT {
        return false;
    }
    // spec-yungsapi §4 and §5. `name`, `max_count`, `is_priority`,
    // `min_required_depth` and `ignore_bounds` are run (§3, §3.2).
    for field in ["condition", "enhanced_terrain_adaptation", "modifiers"] {
        if active(element, field) {
            count(lost, format!("{ELEMENT} {field}"));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn yung_placements_become_the_games() {
        let mut lost = BTreeMap::new();
        let mut tags = BTreeMap::new();
        tags.insert(
            "betterfortresses:fortress_avoid".to_owned(),
            vec!["minecraft:nether_complexes".to_owned()],
        );
        // Better Desert Temples: random spread avoiding oceans and rivers.
        let mut set = json!({"structures": [], "placement": {"type": "betterdeserttemples:desert_temple",
            "salt": 1, "spacing": 30, "separation": 20}});
        assert_eq!(upgrade("structure_set", &mut set, &mut lost, &tags), Some(true));
        assert_eq!(set["placement"]["type"], "minecraft:random_spread");
        assert_eq!(set["placement"]["horizon:avoid_biomes"]["radius"], 48);
        assert_eq!(set["placement"]["horizon:avoid_biomes"]["y"], 120);
        assert_eq!(set["placement"]["spacing"], 30);
        // YUNG's enhanced random spread: the zone's tag expanded into sets.
        let mut set = json!({"structures": [], "placement": {"type": "yungsapi:enhanced_random_spread",
            "salt": 1, "spacing": 30, "separation": 20,
            "enhanced_exclusion_zone": {"other_set": "#betterfortresses:fortress_avoid", "chunk_count": 10}}});
        assert_eq!(upgrade("structure_set", &mut set, &mut lost, &tags), Some(true));
        assert!(set["placement"].get("enhanced_exclusion_zone").is_none());
        assert_eq!(
            set["placement"]["horizon:exclusion_zone"]["other_sets"],
            json!(["minecraft:nether_complexes"])
        );
        assert_eq!(set["placement"]["horizon:exclusion_zone"]["chunk_count"], 10);
        // Better Strongholds: odd rings of chunks.
        let mut set = json!({"structures": [], "placement": {"type": "betterstrongholds:stronghold",
            "salt": 1, "spacing": 85, "separation": 50,
            "chunk_distance_to_first_ring": 80, "ring_chunk_thickness": 96, "max_ring_section": 5}});
        assert_eq!(upgrade("structure_set", &mut set, &mut lost, &tags), Some(true));
        assert_eq!(set["placement"]["type"], "minecraft:random_spread");
        assert!(set["placement"].get("chunk_distance_to_first_ring").is_none());
        assert_eq!(
            set["placement"]["horizon:ring_sections"],
            json!({"distance_to_first_ring": 80, "thickness": 96, "max_section": 5})
        );
        // Another mod's placement is left alone.
        let mut set = json!({"placement": {"type": "othermod:placement"}});
        assert_eq!(upgrade("structure_set", &mut set, &mut lost, &tags), None);
    }

    #[test]
    fn witch_hut_processors_become_the_games() {
        let leg = processor("betterwitchhuts:leg_processor", &json!({})).unwrap();
        assert_eq!(leg.len(), 1);
        assert_eq!(leg[0]["processor_type"], "horizon:yung_pillar");
        assert_eq!(leg[0]["target_block"]["Name"], "minecraft:brown_stained_glass");
        assert_eq!(leg[0]["keep_properties"], false);
        let fence = &processor("betterwitchhuts:fence_leg_processor", &json!({})).unwrap()[0];
        assert_eq!(fence["keep_properties"], true);
        assert_eq!(fence["target_block"]["Name"], "minecraft:crimson_fence");

        let circle = processor("betterwitchhuts:witch_circle_processor", &json!({})).unwrap();
        let types: Vec<&str> = circle
            .iter()
            .map(|p| p["processor_type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["horizon:pick", "horizon:pick", "horizon:pick", "horizon:yung_pillar"]);
        // Cumulative shares of the bricks randomizer: 0.6, then 0.7 (f32, as
        // the game's randomizers compare them).
        let below = |v: &Value| v.as_f64().unwrap() as f32;
        assert_eq!(below(&circle[0]["picks"][0]["below"]), 0.6);
        // 0.6f32 + 0.1f32, summed the way the game's randomizer sums them.
        assert!((below(&circle[0]["picks"][1]["below"]) - 0.7).abs() < 1e-6);
        assert_eq!(circle[0]["default"]["state"]["Name"], "minecraft:stone_bricks");

        let pots = &processor("betterwitchhuts:potted_mushroom_processor", &json!({})).unwrap()[0];
        assert_eq!(pots["picks"].as_array().unwrap().len(), 6);
        assert_eq!(
            processor("betterwitchhuts:brewing_stand_processor", &json!({})).unwrap()[0]["processor_type"],
            "horizon:yung_brewing_stand"
        );
        assert!(processor("somethingelse:processor", &json!({})).is_none());
    }

    #[test]
    fn jigsaws_and_elements_are_carried_as_written() {
        let mut lost = BTreeMap::new();
        let dungeon =
            json!({"type": JIGSAW, "start_pool": "a:b", "size": 10, "adapt_noise": false});
        let empty = BTreeMap::new();
        assert_eq!(upgrade("structure", &mut dungeon.clone(), &mut lost, &empty), Some(false));
        assert!(lost.is_empty());
        let stronghold = json!({"type": JIGSAW, "max_y": 0,
            "enhanced_terrain_adaptation": {"type": "yungsapi:carved"}});
        // `yungsapi:carved` is not a custom adaptation: it is taken out and counted,
        // which changes the file.
        assert_eq!(upgrade("structure", &mut stronghold.clone(), &mut lost, &empty), Some(true));
        assert_eq!(lost[&format!("{JIGSAW} max_y")], 1);
        assert_eq!(lost[&format!("{JIGSAW} enhanced_terrain_adaptation")], 1);
        // A custom adaptation moves to the game's own field.
        let mut stronghold2 = json!({"type": JIGSAW, "enhanced_terrain_adaptation":
            {"type": "yungsapi:custom", "kernel_size": 24, "kernel_distance": 24,
             "top": "bury", "bottom": "bury"}});
        assert_eq!(upgrade("structure", &mut stronghold2, &mut lost, &empty), Some(true));
        assert!(stronghold2.get("enhanced_terrain_adaptation").is_none());
        assert_eq!(stronghold2["horizon:enhanced_terrain_adaptation"]["kernel_size"], 24);
        assert_eq!(stronghold2["horizon:enhanced_terrain_adaptation"]["rigid_junctions"], true);
        assert_eq!(
            upgrade("structure", &mut json!({"type": "minecraft:jigsaw"}), &mut lost, &empty),
            None
        );
        assert_eq!(upgrade("structure_set", &mut dungeon.clone(), &mut lost, &empty), None);

        let mut lost = BTreeMap::new();
        let pile = json!({"element_type": ELEMENT, "name": "loot_pile_0", "max_count": 1,
            "enhanced_terrain_adaptation": {"type": NO_ADAPTATION}, "is_priority": true,
            "min_required_depth": 2, "ignore_bounds": true});
        assert!(upgrade_pool_element(&pile, &mut lost));
        assert!(lost.is_empty());
        let gated = json!({"element_type": ELEMENT, "condition": {"type": "yungsapi:not"}});
        assert!(upgrade_pool_element(&gated, &mut lost));
        assert_eq!(lost[&format!("{ELEMENT} condition")], 1);
        let single = json!({"element_type": "minecraft:single_pool_element"});
        assert!(!upgrade_pool_element(&single, &mut lost));
    }
}
