//! `horizon:yung_*`: YUNG's structure processors whose behaviour is code in
//! the mod, written as the game's own processors:
//! - `horizon:yung_state_replace`: a placeholder block takes one of several
//!   states (with randomly drawn state properties kept or copied from the
//!   placeholder), optionally writing a column or a pillar below it (Better
//!   Desert Temples' glass, wall and pillar processors);
//! - `horizon:yung_banner`: a placeholder banner becomes a random banner
//!   pattern with the placeholder's facing, or air (Desert Temples);
//! - `horizon:yung_campfire`: a lit campfire is put out most of the time;
//! - `horizon:yung_sponge`: a sponge becomes a small cluster of candles or
//!   air (Desert Temples);
//! - `horizon:yung_pot`: a decorated pot gets four random sherds;
//! - `horizon:yung_dispenser`: an empty dispenser is stocked with arrows, or
//!   an orange concrete placeholder becomes an up-facing dispenser of fire
//!   charges (Jungle Temples);
//! - `horizon:yung_blast_furnace`: a blast furnace becomes a dispenser,
//!   dropper or observer keeping its facing (Jungle Temples);
//! - `horizon:yung_cave_vine`: green stained glass becomes slabs, cave vines
//!   or hanging roots (Jungle Temples).
use {
    super::{
        PlaceSettings, ProcessResult, ProcessorRandom, pillars::outside_chunk, with_properties_of,
    },
    crate::{
        fluid::{FluidKind, FluidStateTable},
        registry::{BlockRegistry, BlockStateId},
        worldgen::{
            DecodeError,
            block_feature::FeatureBlockBindings,
            placement::{PlacementContext, PlacementQueryError},
            structure::{BlockInfo, StructureResources},
        },
    },
    horizon_core::{
        geometry::Direction,
        nbt::{Compound, JavaString, Tag},
    },
    serde_json::Value,
    std::sync::Arc,
};

fn identifier(name: &str) -> Result<String, DecodeError> {
    Ok(crate::worldgen::tags::identifier(name)?.to_string())
}

fn known(registry: &BlockRegistry, name: &str) -> Result<BlockStateId, DecodeError> {
    registry
        .default_state(name)
        .ok_or_else(|| DecodeError::Registry(format!("unknown block {name}")))
}

/// The block's default state with `props` applied to properties it has.
fn variant(
    registry: &BlockRegistry,
    name: &str,
    props: &[(&str, &str)],
) -> Result<BlockStateId, DecodeError> {
    let default = known(registry, name)?;
    let mut state = registry
        .state(default)
        .ok_or_else(|| DecodeError::Registry(format!("unknown block {name}")))?
        .clone();
    for (key, value) in props {
        if state.properties.contains_key(*key) {
            state.properties.insert((*key).to_owned(), (*value).to_owned());
        }
    }
    registry.id(&state).ok_or_else(|| {
        DecodeError::Registry(format!("unknown block state {name} with {props:?}"))
    })
}

fn state_name<'a>(registry: &'a BlockRegistry, state: BlockStateId) -> Option<&'a str> {
    registry.state(state).map(|s| s.name.as_str())
}

// ---------------------------------------------------------------------------
// horizon:yung_state_replace
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Outcome {
    state: BlockStateId,
    /// Properties drawn from their values after the pick: `(property,
    /// values)`, each picked by `nextInt(values.len())`.
    draw: Vec<(String, Vec<String>)>,
    /// The new block entity; the template's stays when missing.
    nbt: Option<Compound>,
    /// A slab becomes `type=top` when the placeholder stair has `half=top`
    /// (Better Dungeons' cubby processor).
    half_top_slab: bool,
    /// Mark the placed block for postprocessing (fluid ticks: small nether
    /// dungeon lava).
    mark_postprocessing: bool,
}

/// `horizon:yung_state_replace`: a block of `block` becomes the first of
/// `picks` whose `below` is past one `nextFloat()`, else `default` (no
/// float is drawn when there are no picks). An outcome's drawn properties
/// take `nextInt` draws after the pick. With `keep_properties` the chosen
/// block takes the placeholder's shared properties (`withPropertiesOf`).
/// `column` writes the chosen state over that many blocks starting at the
/// placeholder downward; `pillar` continues downward below it through air
/// and fluids (Better Desert Temples' stained glass and purpur pillars).
#[derive(Clone, Debug)]
pub struct StateReplace {
    block: String,
    picks: Vec<(f32, Outcome)>,
    default: Option<Outcome>,
    keep_properties: bool,
    column: u32,
    pillar: bool,
    /// When the world at the placeholder's position is air, the block
    /// becomes this state instead (Better Dungeons' ruined processors).
    when_world_air: Option<BlockStateId>,
    air: [BlockStateId; 3],
    fluids: Arc<FluidStateTable>,
}

impl StateReplace {
    pub(super) fn decode(
        value: &Value,
        bindings: &FeatureBlockBindings<'_>,
        state: impl Fn(&Value) -> Result<BlockStateId, DecodeError>,
    ) -> Result<Self, DecodeError> {
        let outcome = |v: &Value| -> Result<Outcome, DecodeError> {
            let state = state(&v["state"])?;
            let mut draw = Vec::new();
            if let Some(draws) = v.get("draw").and_then(Value::as_object) {
                for (property, values) in draws {
                    let values = values
                        .as_array()
                        .ok_or(DecodeError::Field("yung_state_replace draw"))?
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .ok_or(DecodeError::Field("yung_state_replace draw"))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    draw.push((property.clone(), values));
                }
            }
            let nbt = match v.get("nbt").map(super::json_to_nbt) {
                Some(Tag::Compound(c)) => Some(c),
                Some(_) => return Err(DecodeError::Field("yung_state_replace nbt")),
                None => None,
            };
            Ok(Outcome {
                state,
                draw,
                nbt,
                half_top_slab: v["half_top_slab"].as_bool().unwrap_or(false),
                mark_postprocessing: v["mark_postprocessing"].as_bool().unwrap_or(false),
            })
        };
        let block = value["block"]
            .as_str()
            .ok_or(DecodeError::Field("yung_state_replace block"))?;
        let picks = value["picks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| Ok((super::below(p)?, outcome(p)?)))
            .collect::<Result<Vec<_>, DecodeError>>()?;
        Ok(Self {
            block: identifier(block)?,
            picks,
            default: value.get("default").map(outcome).transpose()?,
            keep_properties: value["keep_properties"].as_bool().unwrap_or(false),
            column: value["column"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            pillar: value["pillar"].as_bool().unwrap_or(false),
            when_world_air: value
                .get("when_world_air")
                .map(&state)
                .transpose()?,
            air: bindings.air,
            fluids: bindings.fluids.table().clone(),
        })
    }

    fn resolve(
        &self,
        outcome: &Outcome,
        random: &mut dyn ProcessorRandom,
        registry: &BlockRegistry,
    ) -> BlockStateId {
        let mut state = outcome.state;
        if !outcome.draw.is_empty()
            && let Some(base) = registry.state(state).cloned()
        {
            let mut drawn = base;
            for (property, values) in &outcome.draw {
                if values.is_empty() || !drawn.properties.contains_key(property) {
                    continue;
                }
                let value = &values[random.int(values.len() as i32) as usize];
                drawn.properties.insert(property.clone(), value.clone());
            }
            if let Some(id) = registry.id(&drawn) {
                state = id;
            }
        }
        state
    }

    fn passable(&self, state: BlockStateId) -> bool {
        self.air.contains(&state)
            || self
                .fluids
                .get(state)
                .is_some_and(|f| f.kind() != FluidKind::Empty)
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let registry = resources.registry;
        if state_name(registry, info.state) != Some(self.block.as_str()) {
            return Ok(Some(info));
        }
        if self.pillar && outside_chunk(settings, info.pos) {
            return Ok(Some(info));
        }
        let origin = info.pos;
        if let Some(when_air) = self.when_world_air
            && !outside_chunk(settings, origin)
        {
            let current = world.block_state(origin)?;
            if self.air.contains(&current) {
                return Ok(Some(BlockInfo {
                    state: when_air,
                    nbt: None,
                    pos: origin,
                }));
            }
        }
        let chosen = settings.with_random(origin, |random| {
            let outcome = match self.picks.is_empty() {
                true => self.default.as_ref(),
                false => {
                    let f = random.float();
                    self.picks
                        .iter()
                        .find(|(below, _)| f < *below)
                        .map(|(_, o)| o)
                        .or(self.default.as_ref())
                }
            };
            let outcome = outcome?;
            let state = self.resolve(outcome, random, registry);
            let nbt = outcome.nbt.clone().map(Box::new).or(info.nbt.clone());
            Some((state, nbt, outcome.half_top_slab, outcome.mark_postprocessing))
        });
        let Some((mut state, nbt, half_top_slab, mark_postprocessing)) = chosen else {
            return Ok(Some(info));
        };
        if self.keep_properties
            && let Some(kept) = registry
                .state(state)
                .and_then(|s| with_properties_of(registry, &s.name, info.state))
        {
            state = kept;
        }
        if half_top_slab
            && registry
                .state(info.state)
                .is_some_and(|s| s.properties.get("half").map(String::as_str) == Some("top"))
            && let Some(base) = registry.state(state).cloned()
            && base.properties.contains_key("type")
        {
            let mut top = base;
            top.properties.insert("type".into(), "top".into());
            if let Some(id) = registry.id(&top) {
                state = id;
            }
        }
        if mark_postprocessing && !outside_chunk(settings, origin) {
            world.mark_postprocessing(origin)?;
        }
        if self.pillar {
            let (min, max) = (world.min_y()?, world.max_y()?);
            let mut at = [origin[0], origin[1] - 1, origin[2]];
            while at[1] > min && at[1] < max {
                let Some(block) = world.section_block(at)? else {
                    break;
                };
                if !self.passable(block) {
                    break;
                }
                world.set_chunk_block(at, state)?;
                at[1] -= 1;
            }
        }
        if self.column > 1 {
            let (min, max) = (world.min_y()?, world.max_y()?);
            for i in 0..self.column {
                let y = origin[1] - i as i32;
                if y < min || y > max {
                    break;
                }
                world.set_chunk_block([origin[0], y, origin[2]], state)?;
            }
        }
        Ok(Some(BlockInfo { state, nbt, ..info }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_banner
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct BannerOption {
    state: BlockStateId,
    patterns: Vec<(String, String)>,
}

/// `horizon:yung_banner`: Desert Temples' banner processors. A placeholder
/// (one of `block` whose template NBT has no patterns) is rolled when
/// `keep_below` is set: a float past it turns it to air; otherwise (and
/// always when `keep_below` is missing) a random banner from `banners` is
/// drawn, keeping the placeholder's facing and getting its patterns NBT.
#[derive(Clone, Debug)]
pub struct Banner {
    block: String,
    keep_below: Option<f32>,
    /// At most this many banners per placement (Better Dungeons' per-piece
    /// DungeonContext banner count).
    max_count: Option<u32>,
    banners: Vec<BannerOption>,
    replacement: BlockStateId,
}

impl Banner {
    pub(super) fn decode(
        value: &Value,
        resources: &StructureResources,
        state: impl Fn(&Value) -> Result<BlockStateId, DecodeError>,
    ) -> Result<Self, DecodeError> {
        let block = value["block"]
            .as_str()
            .ok_or(DecodeError::Field("yung_banner block"))?;
        let banners = value["banners"]
            .as_array()
            .ok_or(DecodeError::Field("yung_banner banners"))?
            .iter()
            .map(|b| {
                let state = state(&b["state"])?;
                let patterns = b["patterns"]
                    .as_array()
                    .ok_or(DecodeError::Field("yung_banner patterns"))?
                    .iter()
                    .map(|p| {
                        let pair = p
                            .as_array()
                            .filter(|a| a.len() == 2)
                            .ok_or(DecodeError::Field("yung_banner patterns"))?;
                        let text = |v: &Value| {
                            v.as_str()
                                .map(str::to_owned)
                                .ok_or(DecodeError::Field("yung_banner patterns"))
                        };
                        Ok((text(&pair[0])?, text(&pair[1])?))
                    })
                    .collect::<Result<Vec<_>, DecodeError>>()?;
                Ok(BannerOption { state, patterns })
            })
            .collect::<Result<Vec<_>, DecodeError>>()?;
        if banners.is_empty() {
            return Err(DecodeError::Field("yung_banner banners"));
        }
        let replacement = match value.get("replacement") {
            Some(v) => state(v)?,
            None => known(resources.registry, "minecraft:air")?,
        };
        Ok(Self {
            block: identifier(block)?,
            keep_below: value
                .get("keep_below")
                .map(|v| {
                    v.as_f64()
                        .map(|f| f as f32)
                        .ok_or(DecodeError::Field("yung_banner keep_below"))
                })
                .transpose()?,
            max_count: value
                .get("max_count")
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or(DecodeError::Field("yung_banner max_count"))
                })
                .transpose()?,
            banners,
            replacement,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != self.block {
            return Ok(Some(info));
        }
        let has_patterns = info
            .nbt
            .as_deref()
            .and_then(|nbt| nbt.get(&JavaString::from("patterns")))
            .is_some_and(|patterns| matches!(patterns, Tag::List(l) if !l.is_empty()));
        if has_patterns {
            return Ok(Some(info));
        }
        if let Some(max) = self.max_count
            && settings.yung_banners >= max
        {
            return Ok(Some(BlockInfo {
                state: self.replacement,
                nbt: None,
                ..info
            }));
        }
        let drawn = settings.with_random(info.pos, |random| {
            if let Some(keep_below) = self.keep_below
                && random.float() > keep_below
            {
                return None;
            }
            let index = match self.banners.len() {
                1 => 0,
                count => random.int(count as i32) as usize,
            };
            Some(self.banners[index].clone())
        });
        let Some(option) = drawn else {
            return Ok(Some(BlockInfo {
                state: self.replacement,
                nbt: None,
                ..info
            }));
        };
        settings.yung_banners += 1;
        let state = match old.properties.get("facing").cloned() {
            Some(facing) => registry
                .state(option.state)
                .cloned()
                .map(|mut st| {
                    if st.properties.contains_key("facing") {
                        st.properties.insert("facing".into(), facing);
                    }
                    registry.id(&st).unwrap_or(option.state)
                })
                .unwrap_or(option.state),
            None => option.state,
        };
        let mut nbt = Compound::new();
        let patterns = option
            .patterns
            .iter()
            .map(|(pattern, color)| {
                let mut entry = Compound::new();
                entry.insert(
                    JavaString::from("pattern"),
                    Tag::String(JavaString::from(pattern.as_str())),
                );
                entry.insert(
                    JavaString::from("color"),
                    Tag::String(JavaString::from(color.as_str())),
                );
                Tag::Compound(entry)
            })
            .collect::<Vec<_>>();
        nbt.insert(JavaString::from("patterns"), Tag::List(patterns));
        nbt.insert(
            JavaString::from("components"),
            Tag::Compound(Compound::new()),
        );
        nbt.insert(
            JavaString::from("id"),
            Tag::String(JavaString::from("minecraft:banner")),
        );
        Ok(Some(BlockInfo {
            state,
            nbt: Some(Box::new(nbt)),
            ..info
        }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_campfire
// ---------------------------------------------------------------------------

/// `horizon:yung_campfire`: Desert Temples' LitCampfireProcessor. A lit
/// campfire is put out when one `nextFloat()` is past 0.25 (lit stays a
/// quarter of the time).
#[derive(Clone, Debug)]
pub struct Campfire;

impl Campfire {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        known(resources.registry, "minecraft:campfire")?;
        Ok(Self)
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != "minecraft:campfire"
            || old.properties.get("lit").map(String::as_str) != Some("true")
        {
            return Ok(Some(info));
        }
        let put_out = settings.with_random(info.pos, |random| random.float() > 0.25);
        if !put_out {
            return Ok(Some(info));
        }
        let mut state = old.clone();
        state.properties.insert("lit".into(), "false".into());
        let state = registry.id(&state).unwrap_or(info.state);
        Ok(Some(BlockInfo { state, ..info }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_sponge
// ---------------------------------------------------------------------------

/// `horizon:yung_sponge`: Desert Temples' SpongeProcessor. A sponge (or
/// plain candle) becomes, 80% of the time, a candle cluster of 1-4 candles
/// (40% lit) in one of six colours, and otherwise air. The draws are
/// Java's: the chance float, the cluster float, the lit float, then
/// `nextInt(6)` for the colour.
#[derive(Clone, Debug)]
pub struct Sponge {
    /// `[colour][(count - 1) * 2 + lit]`.
    states: [[BlockStateId; 8]; 6],
    air: BlockStateId,
}

const CANDLES: [&str; 6] = [
    "minecraft:candle",
    "minecraft:white_candle",
    "minecraft:gray_candle",
    "minecraft:light_gray_candle",
    "minecraft:brown_candle",
    "minecraft:orange_candle",
];

impl Sponge {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        let mut states = [[BlockStateId(0); 8]; 6];
        for (color, name) in CANDLES.into_iter().enumerate() {
            for count in 1..=4 {
                let count_text = count.to_string();
                for lit in [false, true] {
                    let lit_text = if lit { "true" } else { "false" };
                    let index = (count - 1) * 2 + usize::from(lit);
                    states[color][index] = variant(
                        registry,
                        name,
                        &[("candles", &count_text), ("lit", lit_text)],
                    )?;
                }
            }
        }
        Ok(Self {
            states,
            air: known(registry, "minecraft:air")?,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(name) = state_name(registry, info.state) else {
            return Ok(Some(info));
        };
        if !matches!(
            name,
            "minecraft:sponge" | "minecraft:wet_sponge" | "minecraft:candle"
        ) {
            return Ok(Some(info));
        }
        let picked = settings.with_random(info.pos, |random| {
            if random.float() >= 0.8 {
                return None;
            }
            let roll = random.float();
            let count = if roll < 0.1 {
                2
            } else if roll < 0.15 {
                3
            } else if roll < 0.2 {
                4
            } else {
                1
            };
            let lit = random.float() < 0.4;
            let color = random.int(CANDLES.len() as i32) as usize;
            Some(self.states[color][(count - 1) * 2 + usize::from(lit)])
        });
        Ok(Some(match picked {
            Some(state) => BlockInfo { state, ..info },
            None => BlockInfo {
                state: self.air,
                nbt: None,
                pos: info.pos,
            },
        }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_pot
// ---------------------------------------------------------------------------

/// `horizon:yung_pot`: Desert Temples' PotProcessor. A decorated pot gets
/// its default state and four random sherds (5% each of archer, miner,
/// prize and skull, else brick) in its `sherds` NBT list.
#[derive(Clone, Debug)]
pub struct Pot {
    pot: BlockStateId,
}

impl Pot {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        Ok(Self {
            pot: known(resources.registry, "minecraft:decorated_pot")?,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        if state_name(registry, info.state) != Some("minecraft:decorated_pot") {
            return Ok(Some(info));
        }
        let sherds = settings.with_random(info.pos, |random| {
            (0..4)
                .map(|_| {
                    let f = random.float();
                    let sherd = if f < 0.05 {
                        "minecraft:archer_pottery_sherd"
                    } else if f < 0.1 {
                        "minecraft:miner_pottery_sherd"
                    } else if f < 0.15 {
                        "minecraft:prize_pottery_sherd"
                    } else if f < 0.2 {
                        "minecraft:skull_pottery_sherd"
                    } else {
                        "minecraft:brick"
                    };
                    Tag::String(JavaString::from(sherd))
                })
                .collect::<Vec<_>>()
        });
        let mut nbt = info.nbt.unwrap_or_default();
        nbt.insert(JavaString::from("sherds"), Tag::List(sherds));
        Ok(Some(BlockInfo {
            state: self.pot,
            nbt: Some(nbt),
            pos: info.pos,
        }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_dispenser
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DispenserMode {
    /// EmptyDispenserProcessor: each of the nine slots takes an arrow (20%)
    /// or a poison tipped arrow (10%).
    Arrows,
    /// FireballDispenserProcessor: one tenth of the slots (and slot 4) get a
    /// fire charge in a new up-facing dispenser.
    Fireball,
}

/// `horizon:yung_dispenser`: Jungle Temples' dispenser processors.
#[derive(Clone, Debug)]
pub struct Dispenser {
    mode: DispenserMode,
    up: BlockStateId,
}

fn item_tag(slot: i8, id: &str, potion: Option<&str>) -> Tag {
    let mut tag = Compound::new();
    tag.insert(JavaString::from("Slot"), Tag::Byte(slot));
    tag.insert(JavaString::from("id"), Tag::String(JavaString::from(id)));
    tag.insert(JavaString::from("Count"), Tag::Byte(1));
    if let Some(potion) = potion {
        let mut contents = Compound::new();
        contents.insert(
            JavaString::from("potion"),
            Tag::String(JavaString::from(potion)),
        );
        let mut components = Compound::new();
        components.insert(
            JavaString::from("minecraft:potion_contents"),
            Tag::Compound(contents),
        );
        tag.insert(JavaString::from("components"), Tag::Compound(components));
    }
    Tag::Compound(tag)
}

impl Dispenser {
    pub(super) fn decode(
        value: &Value,
        resources: &StructureResources,
    ) -> Result<Self, DecodeError> {
        let mode = match value["mode"].as_str() {
            Some("arrows") => DispenserMode::Arrows,
            Some("fireball") => {
                known(resources.registry, "minecraft:orange_concrete")?;
                DispenserMode::Fireball
            }
            _ => return Err(DecodeError::Field("yung_dispenser mode")),
        };
        Ok(Self {
            mode,
            up: variant(resources.registry, "minecraft:dispenser", &[("facing", "up")])?,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(name) = state_name(registry, info.state) else {
            return Ok(Some(info));
        };
        match self.mode {
            DispenserMode::Arrows => {
                if name != "minecraft:dispenser" {
                    return Ok(Some(info));
                }
                let mut nbt = info.nbt.unwrap_or_default();
                if let Some(Tag::List(items)) = nbt.get(&JavaString::from("Items"))
                    && !items.is_empty()
                {
                    return Ok(Some(BlockInfo {
                        nbt: Some(nbt),
                        ..info
                    }));
                }
                let items = settings.with_random(info.pos, |random| {
                    let mut items = Vec::new();
                    for slot in 0..9 {
                        let roll = random.float();
                        let (id, potion) = if roll < 0.2 {
                            ("minecraft:arrow", None)
                        } else if roll < 0.3 {
                            ("minecraft:tipped_arrow", Some("minecraft:poison"))
                        } else {
                            continue;
                        };
                        items.push(item_tag(slot as i8, id, potion));
                    }
                    items
                });
                nbt.insert(
                    JavaString::from("Items"),
                    Tag::List(items),
                );
                Ok(Some(BlockInfo {
                    nbt: Some(nbt),
                    ..info
                }))
            }
            DispenserMode::Fireball => {
                if name != "minecraft:orange_concrete" {
                    return Ok(Some(info));
                }
                let items = settings.with_random(info.pos, |random| {
                    let mut items = Vec::new();
                    for slot in 0..9 {
                        if random.float() < 0.1 || slot == 4 {
                            items.push(item_tag(slot as i8, "minecraft:fire_charge", None));
                        }
                    }
                    items
                });
                let mut nbt = Compound::new();
                nbt.insert(JavaString::from("Items"), Tag::List(items));
                Ok(Some(BlockInfo {
                    state: self.up,
                    nbt: Some(Box::new(nbt)),
                    ..info
                }))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_blast_furnace
// ---------------------------------------------------------------------------

/// `horizon:yung_blast_furnace`: Jungle Temples' BlastFurnaceProcessor. A
/// blast furnace becomes a dispenser (60%), dropper (40% of 0..1) or
/// observer (20% of 0.4..0.6), keeping its facing and dropping its NBT.
#[derive(Clone, Debug)]
pub struct BlastFurnace {
    dispenser: BlockStateId,
    dropper: BlockStateId,
    observer: BlockStateId,
}

impl BlastFurnace {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        Ok(Self {
            dispenser: known(registry, "minecraft:dispenser")?,
            dropper: known(registry, "minecraft:dropper")?,
            observer: known(registry, "minecraft:observer")?,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != "minecraft:blast_furnace" {
            return Ok(Some(info));
        }
        let facing = old.properties.get("facing").cloned();
        let picked = settings.with_random(info.pos, |random| {
            let target = random.float();
            let mut bottom = 0f32;
            let entries = [(self.dropper, 0.4f32), (self.observer, 0.2f32)];
            for (state, probability) in entries {
                if bottom <= target && target < bottom + probability {
                    return state;
                }
                bottom += probability;
            }
            self.dispenser
        });
        let state = match (registry.state(picked).cloned(), facing) {
            (Some(mut state), Some(facing)) if state.properties.contains_key("facing") => {
                state.properties.insert("facing".into(), facing);
                registry.id(&state).unwrap_or(picked)
            }
            _ => picked,
        };
        Ok(Some(BlockInfo {
            state,
            nbt: None,
            ..info
        }))
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_cave_vine
// ---------------------------------------------------------------------------

/// `horizon:yung_cave_vine`: Jungle Temples'
/// CaveVineDecorationProcessor. Green stained glass becomes a top slab
/// (5% cobblestone, 5% mossy), cave vines (2%, with age 0..=25 and 25%
/// berries) or hanging roots (2%), else air.
#[derive(Clone, Debug)]
pub struct CaveVine {
    cobblestone_slab: BlockStateId,
    mossy_cobblestone_slab: BlockStateId,
    cave_vines: BlockStateId,
    hanging_roots: BlockStateId,
    air: BlockStateId,
}

impl CaveVine {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        Ok(Self {
            cobblestone_slab: variant(
                registry,
                "minecraft:cobblestone_slab",
                &[("type", "top")],
            )?,
            mossy_cobblestone_slab: variant(
                registry,
                "minecraft:mossy_cobblestone_slab",
                &[("type", "top")],
            )?,
            cave_vines: known(registry, "minecraft:cave_vines")?,
            hanging_roots: known(registry, "minecraft:hanging_roots")?,
            air: known(registry, "minecraft:air")?,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        if state_name(registry, info.state) != Some("minecraft:green_stained_glass") {
            return Ok(Some(info));
        }
        let state = settings.with_random(info.pos, |random| {
            let target = random.float();
            let mut bottom = 0f32;
            let entries = [
                (self.cobblestone_slab, 0.05f32),
                (self.mossy_cobblestone_slab, 0.05f32),
                (self.cave_vines, 0.02f32),
                (self.hanging_roots, 0.02f32),
            ];
            for (state, probability) in entries {
                if bottom <= target && target < bottom + probability {
                    if state == self.cave_vines {
                        let age = random.int(26);
                        let berries = random.float() < 0.25;
                        let mut vines = registry
                            .state(self.cave_vines)
                            .cloned()
                            .unwrap_or_else(|| unreachable!("decoded cave vines"));
                        vines.properties.insert("age".into(), age.to_string());
                        vines
                            .properties
                            .insert("berries".into(), berries.to_string());
                        return registry.id(&vines).unwrap_or(self.cave_vines);
                    }
                    return state;
                }
                bottom += probability;
            }
            self.air
        });
        Ok(Some(BlockInfo {
            state,
            nbt: None,
            ..info
        }))
    }
}

// ---------------------------------------------------------------------------
// entity processors: armor stands and the pharaoh
// ---------------------------------------------------------------------------

fn compound_string(compound: &Compound, key: &str) -> Option<String> {
    match compound.get(&JavaString::from(key))? {
        Tag::String(s) => s.to_string().ok(),
        _ => None,
    }
}

fn compound_at<'a>(compound: &'a Compound, key: &str) -> Option<&'a Compound> {
    match compound.get(&JavaString::from(key))? {
        Tag::Compound(c) => Some(c),
        _ => None,
    }
}

/// YUNG's `ItemRandomizer.get`: one `nextFloat`, the first entry whose
/// share of `[0, 1)` holds it, else the default.
#[derive(Clone, Debug)]
struct ItemPool {
    default: String,
    entries: Vec<(String, f32)>,
}

impl ItemPool {
    fn decode(v: &Value) -> Result<Self, DecodeError> {
        Ok(Self {
            default: v["default"]
                .as_str()
                .ok_or(DecodeError::Field("item pool default"))?
                .to_owned(),
            entries: v["entries"]
                .as_array()
                .ok_or(DecodeError::Field("item pool entries"))?
                .iter()
                .map(|e| {
                    Ok((
                        e["item"]
                            .as_str()
                            .ok_or(DecodeError::Field("item pool item"))?
                            .to_owned(),
                        e["probability"]
                            .as_f64()
                            .ok_or(DecodeError::Field("item pool probability"))?
                            as f32,
                    ))
                })
                .collect::<Result<Vec<_>, DecodeError>>()?,
        })
    }

    fn get(&self, random: &mut dyn ProcessorRandom) -> String {
        let target = random.float();
        let mut bottom = 0f32;
        for (item, probability) in &self.entries {
            if bottom <= target && target < bottom + probability {
                return item.clone();
            }
            bottom += probability;
        }
        self.default.clone()
    }
}

fn armor_set(v: &Value) -> Result<[ItemPool; 4], DecodeError> {
    Ok([
        ItemPool::decode(&v["boots"])?,
        ItemPool::decode(&v["leggings"])?,
        ItemPool::decode(&v["chestplate"])?,
        ItemPool::decode(&v["helmet"])?,
    ])
}

/// `horizon:yung_armor_stand`: Better Desert Temples' and Better Strongholds'
/// ArmorStandProcessors. An armor stand's `equipment.head.id` picks the
/// normal or special set (desert: iron_helmet → armory else wardrobe;
/// strongholds: diamond_helmet → rare else common); each of feet, legs,
/// chest and head is drawn from its pool and put in `equipment` as
/// `{id, count: 1}`, skipping air.
#[derive(Clone, Debug)]
pub struct ArmorStand {
    special_helmet: String,
    normal: [ItemPool; 4],
    special: [ItemPool; 4],
}

impl ArmorStand {
    pub(super) fn decode(value: &Value) -> Result<Self, DecodeError> {
        Ok(Self {
            special_helmet: value["special_helmet"]
                .as_str()
                .ok_or(DecodeError::Field("yung_armor_stand special_helmet"))?
                .to_owned(),
            normal: armor_set(&value["normal"])?,
            special: armor_set(&value["special"])?,
        })
    }

    pub(super) fn process_entity(
        &self,
        nbt: &mut Compound,
        block_pos: [i32; 3],
        settings: &mut PlaceSettings<'_>,
    ) -> bool {
        if compound_string(nbt, "id").as_deref() != Some("minecraft:armor_stand") {
            return true;
        }
        let head = nbt
            .get(&JavaString::from("equipment"))
            .and_then(|equipment| match equipment {
                Tag::Compound(c) => Some(c),
                _ => None,
            })
            .and_then(|equipment| compound_at(equipment, "head"))
            .and_then(|head| compound_string(head, "id"))
            .unwrap_or_default();
        let special = head == self.special_helmet;
        let drawn = settings.with_random(block_pos, |random| {
            let set = if special { &self.special } else { &self.normal };
            ["feet", "legs", "chest", "head"]
                .into_iter()
                .zip(set.iter())
                .filter_map(|(slot, pool)| {
                    let item = pool.get(random);
                    (item != "minecraft:air").then(|| (slot, item))
                })
                .collect::<Vec<_>>()
        });
        let mut equipment = match nbt.get(&JavaString::from("equipment")) {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        for (slot, item) in drawn {
            let mut entry = Compound::new();
            entry.insert(
                JavaString::from("id"),
                Tag::String(JavaString::from(item.as_str())),
            );
            entry.insert(JavaString::from("count"), Tag::Int(1));
            equipment.insert(JavaString::from(slot), Tag::Compound(entry));
        }
        nbt.insert(JavaString::from("equipment"), Tag::Compound(equipment));
        true
    }
}

/// `horizon:yung_pharaoh`: Better Desert Temples' PharaohProcessor. A husk
/// wearing the pharaoh's player head (ArmorItems[3], `textures` profile
/// property) is given `bdtOriginalSpawnPos` = its placed `Pos`.
#[derive(Clone, Debug)]
pub struct Pharaoh;

const PHARAOH_HEAD_TEXTURE: &str = "eyJ0ZX...9fX0=";

impl Pharaoh {
    pub(super) fn decode() -> Self {
        Self
    }

    pub(super) fn process_entity(&self, nbt: &mut Compound, block_pos: [i32; 3]) -> bool {
        if compound_string(nbt, "id").as_deref() != Some("minecraft:husk") {
            return true;
        }
        let Some(Tag::List(armor)) = nbt.get(&JavaString::from("ArmorItems")) else {
            return true;
        };
        if armor.len() != 4 {
            return true;
        }
        let Some(Tag::Compound(head)) = armor.get(3) else {
            return true;
        };
        if compound_string(head, "id").as_deref() != Some("minecraft:player_head") {
            return true;
        }
        let is_pharaoh_head = compound_at(head, "components")
            .and_then(|components| compound_at(components, "minecraft:profile"))
            .and_then(|profile| match profile.get(&JavaString::from("properties")) {
                Some(Tag::List(properties)) => Some(properties),
                _ => None,
            })
            .is_some_and(|properties| {
                properties.iter().any(|property| match property {
                    Tag::Compound(c) => {
                        compound_string(c, "name").as_deref() == Some("textures")
                            && compound_string(c, "value").as_deref()
                                == Some(PHARAOH_HEAD_TEXTURE)
                    }
                    _ => false,
                })
            });
        if !is_pharaoh_head {
            return true;
        }
        let spawn_pos = match nbt.get(&JavaString::from("Pos")) {
            Some(Tag::List(pos))
                if pos.len() == 3 && pos.iter().all(|t| matches!(t, Tag::Double(_))) =>
            {
                pos.clone()
            }
            _ => vec![
                Tag::Double(f64::from(block_pos[0]).to_bits()),
                Tag::Double(f64::from(block_pos[1]).to_bits()),
                Tag::Double(f64::from(block_pos[2]).to_bits()),
            ],
        };
        nbt.insert(
            JavaString::from("bdtOriginalSpawnPos"),
            Tag::List(spawn_pos),
        );
        true
    }
}

// ---------------------------------------------------------------------------
// horizon:yung_redstone, horizon:yung_end_portal_frame, horizon:yung_leg
// ---------------------------------------------------------------------------

/// `horizon:yung_redstone`: Better Strongholds' RedstoneProcessor. A
/// redstone wire whose block below is missing or does not hold the UP face
/// gets `below_block` (default `minecraft:stone_bricks`) put under it.
#[derive(Clone, Debug)]
pub struct Redstone {
    below: BlockStateId,
}

impl Redstone {
    pub(super) fn decode(
        value: &Value,
        resources: &StructureResources,
    ) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        let below = match value.get("below_block") {
            None => known(registry, "minecraft:stone_bricks")?,
            Some(Value::String(s)) => known(registry, &identifier(s)?)?,
            Some(_) => return Err(DecodeError::Field("yung_redstone below_block")),
        };
        Ok(Self { below })
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        registry: &BlockRegistry,
        info: BlockInfo,
    ) -> ProcessResult {
        if state_name(registry, info.state) != Some("minecraft:redstone_wire") {
            return Ok(Some(info));
        }
        let below = [info.pos[0], info.pos[1] - 1, info.pos[2]];
        let sturdy = match world.section_block(below)? {
            None => false,
            Some(state) => world.state_face_sturdy(state, below, Direction::Up)?,
        };
        if !sturdy {
            world.set_chunk_block(below, self.below)?;
        }
        Ok(Some(info))
    }
}

/// `horizon:yung_end_portal_frame`: Better Strongholds'
/// EndPortalFrameProcessor. Each end portal frame gets its eye when one
/// `nextFloat()` is under `chance` (the mod's default 0.1).
#[derive(Clone, Debug)]
pub struct EndPortalFrame {
    chance: f32,
}

impl EndPortalFrame {
    pub(super) fn decode(value: &Value) -> Result<Self, DecodeError> {
        let chance = match value.get("chance") {
            Some(v) => v
                .as_f64()
                .ok_or(DecodeError::Field("yung_end_portal_frame chance"))? as f32,
            None => 0.1,
        };
        Ok(Self { chance })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != "minecraft:end_portal_frame" {
            return Ok(Some(info));
        }
        if !settings.with_random(info.pos, |random| random.float() < self.chance) {
            return Ok(Some(info));
        }
        let mut state = old.clone();
        state.properties.insert("has_eye".into(), "true".into());
        let state = registry.id(&state).unwrap_or(info.state);
        Ok(Some(BlockInfo { state, ..info }))
    }
}

const HORIZONTAL: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// `horizon:yung_leg`: Better Strongholds' LegProcessor. Yellow and orange
/// stained glass becomes a stone-brick (or cyan terracotta) pillar down
/// through air and fluids, with stone-brick stair/slab rafters at the first
/// two blocks below and corner supports when a neighbour matches.
#[derive(Clone, Debug)]
pub struct Leg {
    stone_bricks: BlockStateId,
    mossy: BlockStateId,
    cracked: BlockStateId,
    infested: BlockStateId,
    cyan: BlockStateId,
    /// `[facing north/east/south/west][waterlogged]`.
    stairs: [[BlockStateId; 2]; 4],
    slabs: [BlockStateId; 2],
    air: [BlockStateId; 3],
    fluids: Arc<FluidStateTable>,
}

impl Leg {
    pub(super) fn decode(
        resources: &StructureResources,
        bindings: &FeatureBlockBindings<'_>,
    ) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        let mut stairs = [[BlockStateId(0); 2]; 4];
        for (i, facing) in ["north", "east", "south", "west"].into_iter().enumerate() {
            for (w, waterlogged) in ["false", "true"].into_iter().enumerate() {
                stairs[i][w] = variant(
                    registry,
                    "minecraft:stone_brick_stairs",
                    &[
                        ("half", "top"),
                        ("shape", "straight"),
                        ("facing", facing),
                        ("waterlogged", waterlogged),
                    ],
                )?;
            }
        }
        let slabs = [
            variant(
                registry,
                "minecraft:stone_brick_slab",
                &[("type", "top"), ("waterlogged", "false")],
            )?,
            variant(
                registry,
                "minecraft:stone_brick_slab",
                &[("type", "top"), ("waterlogged", "true")],
            )?,
        ];
        Ok(Self {
            stone_bricks: known(registry, "minecraft:stone_bricks")?,
            mossy: known(registry, "minecraft:mossy_stone_bricks")?,
            cracked: known(registry, "minecraft:cracked_stone_bricks")?,
            infested: known(registry, "minecraft:infested_stone_bricks")?,
            cyan: known(registry, "minecraft:cyan_terracotta")?,
            stairs,
            slabs,
            air: bindings.air,
            fluids: bindings.fluids.table().clone(),
        })
    }

    fn select(&self, random: &mut dyn ProcessorRandom) -> BlockStateId {
        let target = random.float();
        let mut bottom = 0f32;
        for (state, probability) in [
            (self.mossy, 0.3f32),
            (self.cracked, 0.2f32),
            (self.infested, 0.05f32),
        ] {
            if bottom <= target && target < bottom + probability {
                return state;
            }
            bottom += probability;
        }
        self.stone_bricks
    }

    fn passable(&self, state: BlockStateId) -> bool {
        self.air.contains(&state)
            || self
                .fluids
                .get(state)
                .is_some_and(|f| f.kind() != FluidKind::Empty)
    }

    fn water<W: PlacementContext>(
        &self,
        world: &mut W,
        pos: [i32; 3],
    ) -> Result<bool, PlacementQueryError> {
        Ok(match world.section_block(pos)? {
            Some(state) => self
                .fluids
                .get(state)
                .is_some_and(|f| f.kind().same_family(FluidKind::Water)),
            None => false,
        })
    }

    fn stair_state(&self, facing: Direction, water: bool) -> BlockStateId {
        let index = match facing {
            Direction::North => 0,
            Direction::East => 1,
            Direction::South => 2,
            Direction::West => 3,
            _ => 0,
        };
        self.stairs[index][usize::from(water)]
    }

    fn slab_state(&self, water: bool) -> BlockStateId {
        self.slabs[usize::from(water)]
    }

    fn rafter_row<W: PlacementContext>(
        &self,
        world: &mut W,
        registry: &BlockRegistry,
        center: [i32; 3],
        y_below: i32,
    ) -> Result<(), PlacementQueryError> {
        let offset = |p: [i32; 3], d: Direction, n: i32| -> [i32; 3] {
            let v = d.normal();
            [p[0] + v[0] * n, p[1] + v[1] * n, p[2] + v[2] * n]
        };
        for direction in HORIZONTAL {
            let p1 = offset(center, direction, 1);
            let w1 = self.water(world, p1)?;
            world.set_chunk_block(p1, self.stair_state(direction.opposite(), w1))?;
            let p2 = offset(center, direction, 2);
            let w2 = self.water(world, p2)?;
            if y_below == 1 {
                world.set_chunk_block(p2, self.stair_state(direction, w2))?;
                let above_pos = offset(offset(p2, direction, 1), Direction::Up, 1);
                let below_pos = offset(p2, direction, 2);
                let above = world.section_block(above_pos)?;
                let below = world.section_block(below_pos)?;
                let above_ok = above
                    .and_then(|s| registry.state(s))
                    .is_some_and(|s| {
                        matches!(
                            s.name.as_str(),
                            "minecraft:stone_bricks"
                                | "minecraft:cracked_stone_bricks"
                                | "minecraft:mossy_stone_bricks"
                                | "minecraft:infested_stone_bricks"
                        )
                    });
                let below_ok = below
                    .and_then(|s| registry.state(s))
                    .is_some_and(|s| s.name == "minecraft:stone_brick_stairs");
                if above_ok || below_ok {
                    let p3 = offset(p2, direction, 1);
                    world.set_chunk_block(p3, self.stone_bricks)?;
                }
            } else {
                world.set_chunk_block(p2, self.slab_state(w2))?;
            }
        }
        Ok(())
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let registry = resources.registry;
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        let yellow = old.name == "minecraft:yellow_stained_glass";
        let orange = old.name == "minecraft:orange_stained_glass";
        if !yellow && !orange {
            return Ok(Some(info));
        }
        if outside_chunk(settings, info.pos) {
            return Ok(Some(info));
        }
        let origin = info.pos;
        let replacement =
            settings.with_random(origin, |random| -> Result<BlockStateId, PlacementQueryError> {
                let replacement = if yellow { self.select(random) } else { self.cyan };
                let (min, max) = (world.min_y()?, world.max_y()?);
                let mut at = [origin[0], origin[1] - 1, origin[2]];
                let mut y_below = 1;
                while at[1] > min && at[1] < max {
                    let Some(block) = world.section_block(at)? else {
                        break;
                    };
                    if !self.passable(block) {
                        break;
                    }
                    world.set_chunk_block(at, self.select(random))?;
                    if y_below == 1 || y_below == 2 {
                        self.rafter_row(world, registry, at, y_below)?;
                    }
                    at[1] -= 1;
                    y_below += 1;
                }
                Ok(replacement)
            })?;
        Ok(Some(BlockInfo {
            state: replacement,
            nbt: None,
            ..info
        }))
    }
}



// ---------------------------------------------------------------------------
// Better Dungeons' processors
// ---------------------------------------------------------------------------

fn direction_from_name(name: &str) -> Option<Direction> {
    Some(match name {
        "north" => Direction::North,
        "east" => Direction::East,
        "south" => Direction::South,
        "west" => Direction::West,
        "up" => Direction::Up,
        "down" => Direction::Down,
        _ => return None,
    })
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::North => "north",
        Direction::East => "east",
        Direction::South => "south",
        Direction::West => "west",
        Direction::Up => "up",
        Direction::Down => "down",
    }
}

fn horizontal_step(direction: Direction, steps: i32) -> Direction {
    let order = [
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ];
    let Some(index) = order.iter().position(|d| *d == direction) else {
        return direction;
    };
    order[(index as i32 + steps).rem_euclid(4) as usize]
}

fn shift(pos: [i32; 3], direction: Direction, n: i32) -> [i32; 3] {
    let v = direction.normal();
    [pos[0] + v[0] * n, pos[1] + v[1] * n, pos[2] + v[2] * n]
}

/// `horizon:yung_candle`: Better Dungeons' CandleProcessor. A sea pickle
/// becomes a candle cluster of 1-4 candles (10% lit) in one of eight colours;
/// the draws are `nextInt(4)`, `nextFloat() < .1`, `nextInt(8)`.
#[derive(Clone, Debug)]
pub struct Candle {
    /// `[colour][(count - 1) * 2 + lit]`.
    states: [[BlockStateId; 8]; 8],
}

const DUNGEON_CANDLES: [&str; 8] = [
    "minecraft:candle",
    "minecraft:white_candle",
    "minecraft:gray_candle",
    "minecraft:light_gray_candle",
    "minecraft:brown_candle",
    "minecraft:green_candle",
    "minecraft:purple_candle",
    "minecraft:black_candle",
];

impl Candle {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        let mut states = [[BlockStateId(0); 8]; 8];
        for (color, name) in DUNGEON_CANDLES.into_iter().enumerate() {
            for count in 1..=4 {
                let count_text = count.to_string();
                for lit in [false, true] {
                    let lit_text = if lit { "true" } else { "false" };
                    let index = (count - 1) * 2 + usize::from(lit);
                    states[color][index] = variant(
                        registry,
                        name,
                        &[("candles", &count_text), ("lit", lit_text)],
                    )?;
                }
            }
        }
        Ok(Self { states })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        if state_name(registry, info.state) != Some("minecraft:sea_pickle") {
            return Ok(Some(info));
        }
        let state = settings.with_random(info.pos, |random| {
            let count = random.int(4) + 1;
            let lit = random.float() < 0.1;
            let color = random.int(8);
            self.states[color as usize][(count as usize - 1) * 2 + usize::from(lit)]
        });
        Ok(Some(BlockInfo { state, ..info }))
    }
}

/// `horizon:yung_skull`: Better Dungeons' SmallNetherDungeonHeadProcessor.
/// Any skull is kept with one `nextFloat() <= keep_chance` (the mod's .167),
/// otherwise it becomes `replacement` (air) with its NBT dropped.
#[derive(Clone, Debug)]
pub struct Skull {
    keep_chance: f32,
    skulls: std::collections::BTreeSet<String>,
    replacement: BlockStateId,
}

impl Skull {
    pub(super) fn decode(
        value: &Value,
        resources: &StructureResources,
    ) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        let keep_chance = value
            .get("keep_chance")
            .and_then(Value::as_f64)
            .unwrap_or(0.167) as f32;
        let replacement = match value.get("replacement") {
            Some(v) => {
                let id = v
                    .as_str()
                    .or_else(|| v.get("id").and_then(Value::as_str))
                    .ok_or(DecodeError::Field("yung_skull replacement"))?;
                let id = identifier(id)?;
                known(registry, &id)?
            }
            None => known(registry, "minecraft:air")?,
        };
        let names = [
            "minecraft:skeleton_skull",
            "minecraft:skeleton_wall_skull",
            "minecraft:wither_skeleton_skull",
            "minecraft:wither_skeleton_wall_skull",
            "minecraft:zombie_head",
            "minecraft:zombie_wall_head",
            "minecraft:player_head",
            "minecraft:player_wall_head",
            "minecraft:creeper_head",
            "minecraft:creeper_wall_head",
            "minecraft:piglin_head",
            "minecraft:piglin_wall_head",
            "minecraft:dragon_head",
            "minecraft:dragon_wall_head",
        ];
        let skulls = names
            .into_iter()
            .filter(|n| registry.default_state(n).is_some())
            .map(str::to_owned)
            .collect();
        Ok(Self {
            keep_chance,
            skulls,
            replacement,
        })
    }

    pub(super) fn process(
        &self,
        registry: &BlockRegistry,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(name) = state_name(registry, info.state) else {
            return Ok(Some(info));
        };
        if !self.skulls.contains(name) {
            return Ok(Some(info));
        }
        let vanish = settings.with_random(info.pos, |random| random.float() > self.keep_chance);
        if !vanish {
            return Ok(Some(info));
        }
        Ok(Some(BlockInfo {
            state: self.replacement,
            nbt: None,
            pos: info.pos,
        }))
    }
}

/// `horizon:yung_ceiling`: Better Dungeons' SmallDungeonCeilingProcessor.
/// Orange stained glass becomes cobblestone where the world holds water or
/// lava, else the world's own block.
#[derive(Clone, Debug)]
pub struct Ceiling {
    block: String,
    fluid_replacement: BlockStateId,
}

impl Ceiling {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        Ok(Self {
            block: "minecraft:orange_stained_glass".to_owned(),
            fluid_replacement: known(resources.registry, "minecraft:cobblestone")?,
        })
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &PlaceSettings<'_>,
    ) -> ProcessResult {
        if state_name(resources.registry, info.state) != Some(self.block.as_str()) {
            return Ok(Some(info));
        }
        if outside_chunk(settings, info.pos) {
            return Ok(Some(info));
        }
        let fluid = world.fluid_state(info.pos)?;
        let wet = matches!(
            fluid.kind(),
            FluidKind::Water | FluidKind::FlowingWater | FluidKind::Lava | FluidKind::FlowingLava
        );
        let state = match wet {
            true => self.fluid_replacement,
            false => world.block_state(info.pos)?,
        };
        Ok(Some(BlockInfo {
            state,
            nbt: None,
            pos: info.pos,
        }))
    }
}

/// `horizon:yung_ceiling_prop`: Better Dungeons'
/// SmallDungeonCeilingPropProcessor. Magenta and brown stained glass place a
/// chain (20% / 50%) or cave air, only where the ceiling is sturdy; an iron
/// chain is removed when the ceiling above it is not sturdy.
#[derive(Clone, Debug)]
pub struct CeilingProp {
    cave_air: BlockStateId,
    chain: BlockStateId,
}

impl CeilingProp {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        Ok(Self {
            cave_air: known(resources.registry, "minecraft:cave_air")?,
            chain: known(resources.registry, "minecraft:iron_chain")?,
        })
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let Some(name) = state_name(resources.registry, info.state) else {
            return Ok(Some(info));
        };
        let origin = info.pos;
        let above = shift(origin, Direction::Up, 1);
        match name {
            "minecraft:magenta_stained_glass" => {
                let sturdy = match world.section_block(above)? {
                    Some(state) => world.state_face_sturdy(state, above, Direction::Down)?,
                    None => false,
                };
                if !sturdy {
                    return Ok(Some(BlockInfo {
                        state: self.cave_air,
                        nbt: None,
                        pos: origin,
                    }));
                }
                let state = settings.with_random(origin, |random| {
                    if random.float() < 0.2 {
                        self.chain
                    } else {
                        self.cave_air
                    }
                });
                Ok(Some(BlockInfo { state, ..info }))
            }
            "minecraft:brown_stained_glass" => {
                let two = shift(origin, Direction::Up, 2);
                let sturdy = match world.section_block(two)? {
                    Some(state) => world.state_face_sturdy(state, above, Direction::Down)?,
                    None => false,
                };
                if !sturdy {
                    return Ok(Some(BlockInfo {
                        state: self.cave_air,
                        nbt: None,
                        pos: origin,
                    }));
                }
                let state = settings.with_random(origin, |random| {
                    if random.float() < 0.5 {
                        self.chain
                    } else {
                        self.cave_air
                    }
                });
                Ok(Some(BlockInfo { state, ..info }))
            }
            "minecraft:iron_chain" => {
                let sturdy = match world.section_block(above)? {
                    Some(state) => world.state_face_sturdy(state, above, Direction::Down)?,
                    None => false,
                };
                if !sturdy {
                    return Ok(Some(BlockInfo {
                        state: self.cave_air,
                        nbt: None,
                        pos: origin,
                    }));
                }
                Ok(Some(info))
            }
            _ => Ok(Some(info)),
        }
    }
}

/// `horizon:yung_entrance_stairs`: Better Dungeons'
/// SmallNetherDungeonEntranceStairsProcessor. Brick stairs become nether
/// bricks and put nether brick stairs (keeping their properties) in the
/// block they face, rotated with the piece.
#[derive(Clone, Debug)]
pub struct EntranceStairs {
    marker: String,
    replacement: BlockStateId,
}

impl EntranceStairs {
    pub(super) fn decode(resources: &StructureResources) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        known(registry, "minecraft:nether_brick_stairs")?;
        Ok(Self {
            marker: "minecraft:brick_stairs".to_owned(),
            replacement: known(registry, "minecraft:nether_bricks")?,
        })
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let registry = resources.registry;
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != self.marker {
            return Ok(Some(info));
        }
        if outside_chunk(settings, info.pos) {
            return Ok(Some(info));
        }
        let facing = old
            .properties
            .get("facing")
            .and_then(|f| direction_from_name(f))
            .unwrap_or(Direction::North);
        let facing = settings.rotation.rotate_direction(facing);
        let front = shift(info.pos, facing, 1);
        let front_facing = direction_name(facing.opposite()).to_owned();
        let default_stair = registry
            .default_state("minecraft:nether_brick_stairs")
            .unwrap_or(BlockStateId(0));
        let mut stair = with_properties_of(registry, "minecraft:nether_brick_stairs", info.state)
            .unwrap_or(default_stair);
        if let Some(descriptor) = registry.state(stair).cloned() {
            if descriptor.properties.contains_key("facing") {
                let mut descriptor = descriptor;
                descriptor.properties.insert("facing".into(), front_facing);
                if let Some(id) = registry.id(&descriptor) {
                    stair = id;
                }
            }
        }
        world.set_chunk_block(front, stair)?;
        Ok(Some(BlockInfo {
            state: self.replacement,
            nbt: info.nbt,
            pos: info.pos,
        }))
    }
}

/// `horizon:yung_zombie_leg`: Better Dungeons' ZombieDungeonLegProcessor.
/// `"glass"` replaces magenta stained glass (smooth stone when the world is
/// air or liquid, else the world's block) and runs a polished andesite /
/// cobblestone pillar down through air and fluids; `"slab"` turns purpur
/// slabs into smooth stone slabs only where the world is air or liquid,
/// removing them otherwise.
#[derive(Clone, Debug)]
pub struct ZombieLeg {
    slab: bool,
    polished: BlockStateId,
    cobblestone: BlockStateId,
    smooth_stone: BlockStateId,
    smooth_slab: BlockStateId,
    air: [BlockStateId; 3],
    fluids: Arc<FluidStateTable>,
}

impl ZombieLeg {
    pub(super) fn decode(
        value: &Value,
        resources: &StructureResources,
        bindings: &FeatureBlockBindings<'_>,
    ) -> Result<Self, DecodeError> {
        let slab = match value["mode"].as_str() {
            Some("glass") => false,
            Some("slab") => true,
            _ => return Err(DecodeError::Field("yung_zombie_leg mode")),
        };
        let registry = resources.registry;
        Ok(Self {
            slab,
            polished: known(registry, "minecraft:polished_andesite")?,
            cobblestone: known(registry, "minecraft:cobblestone")?,
            smooth_stone: known(registry, "minecraft:smooth_stone")?,
            smooth_slab: known(registry, "minecraft:smooth_stone_slab")?,
            air: bindings.air,
            fluids: bindings.fluids.table().clone(),
        })
    }

    fn passable(&self, state: BlockStateId) -> bool {
        self.air.contains(&state)
            || self
                .fluids
                .get(state)
                .is_some_and(|f| !f.kind().same_family(FluidKind::Empty))
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let registry = resources.registry;
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        let air_or_liquid = |state: BlockStateId| {
            self.air.contains(&state)
                || state_name(registry, state)
                    .is_some_and(|n| n == "minecraft:water" || n == "minecraft:lava")
        };
        if self.slab {
            if old.name != "minecraft:purpur_slab" {
                return Ok(Some(info));
            }
            let replace = match world.section_block(info.pos)? {
                None => true,
                Some(state) => air_or_liquid(state),
            };
            if replace {
                return Ok(Some(BlockInfo {
                    state: self.smooth_slab,
                    nbt: None,
                    pos: info.pos,
                }));
            }
            return Ok(None);
        }
        if old.name != "minecraft:magenta_stained_glass" {
            return Ok(Some(info));
        }
        let origin = info.pos;
        let replacement = match world.section_block(origin)? {
            None => self.smooth_stone,
            Some(state) if air_or_liquid(state) => self.smooth_stone,
            Some(state) => state,
        };
        let (min, max) = (world.min_y()?, world.max_y()?);
        settings.with_random(origin, |random| -> Result<Option<BlockInfo>, PlacementQueryError> {
            let mut at = [origin[0], origin[1] - 1, origin[2]];
            while at[1] > min && at[1] < max {
                let Some(block) = world.section_block(at)? else {
                    break;
                };
                if !self.passable(block) {
                    break;
                }
                let state = if random.float() < 0.8 {
                    self.polished
                } else {
                    self.cobblestone
                };
                world.set_chunk_block(at, state)?;
                at[1] -= 1;
            }
            Ok(Some(BlockInfo {
                state: replacement,
                nbt: None,
                pos: origin,
            }))
        })
    }
}

/// `horizon:yung_zombie_stairs`: Better Dungeons' ZombieMainStairsProcessor.
/// A warped stairs marker builds a cobblestone staircase up to the surface
/// with its doorway, lantern, corners and walls (the mod's 20-block limit).
#[derive(Clone, Debug)]
pub struct ZombieStairs {
    stairs: [BlockStateId; 7],
    cobble: (BlockStateId, BlockStateId),
    tomb: (BlockStateId, BlockStateId),
    polished: BlockStateId,
    smooth_stone: BlockStateId,
    smooth_slab: BlockStateId,
    soul_lantern: BlockStateId,
    cave_air: BlockStateId,
    air: [BlockStateId; 3],
}

impl ZombieStairs {
    pub(super) fn decode(
        resources: &StructureResources,
        bindings: &FeatureBlockBindings<'_>,
    ) -> Result<Self, DecodeError> {
        let registry = resources.registry;
        Ok(Self {
            stairs: [
                known(registry, "minecraft:mossy_cobblestone_stairs")?,
                known(registry, "minecraft:cobblestone_slab")?,
                known(registry, "minecraft:mossy_cobblestone_slab")?,
                known(registry, "minecraft:cave_air")?,
                known(registry, "minecraft:cobblestone")?,
                known(registry, "minecraft:mossy_cobblestone")?,
                known(registry, "minecraft:cobblestone_stairs")?,
            ],
            cobble: (
                known(registry, "minecraft:mossy_cobblestone")?,
                known(registry, "minecraft:cobblestone")?,
            ),
            tomb: (
                known(registry, "minecraft:mossy_cobblestone")?,
                known(registry, "minecraft:cobblestone")?,
            ),
            polished: known(registry, "minecraft:polished_andesite")?,
            smooth_stone: known(registry, "minecraft:smooth_stone")?,
            smooth_slab: known(registry, "minecraft:smooth_stone_slab")?,
            soul_lantern: variant(registry, "minecraft:soul_lantern", &[("hanging", "true")])?,
            cave_air: known(registry, "minecraft:cave_air")?,
            air: bindings.air,
        })
    }

    fn is_air(&self, state: BlockStateId) -> bool {
        self.air.contains(&state)
    }

    fn air_safe<W: PlacementContext>(
        &self,
        world: &mut W,
        pos: [i32; 3],
    ) -> Result<bool, PlacementQueryError> {
        Ok(match world.section_block(pos)? {
            Some(state) => self.is_air(state),
            None => false,
        })
    }

    fn liquid_safe<W: PlacementContext>(
        &self,
        world: &mut W,
        registry: &BlockRegistry,
        pos: [i32; 3],
    ) -> Result<bool, PlacementQueryError> {
        Ok(match world.section_block(pos)? {
            Some(state) => state_name(registry, state)
                .is_some_and(|n| n == "minecraft:water" || n == "minecraft:lava"),
            None => false,
        })
    }

    fn stair_state(&self, random: &mut dyn ProcessorRandom) -> BlockStateId {
        let target = random.float();
        if target < 0.4 {
            self.stairs[0]
        } else if target < 0.5 {
            self.stairs[1]
        } else if target < 0.6 {
            self.stairs[2]
        } else if target < 0.7 {
            self.stairs[3]
        } else if target < 0.8 {
            self.stairs[4]
        } else if target < 0.9 {
            self.stairs[5]
        } else {
            self.stairs[6]
        }
    }

    fn cobble_state(&self, random: &mut dyn ProcessorRandom) -> BlockStateId {
        if random.float() < 0.3 {
            self.cobble.0
        } else {
            self.cobble.1
        }
    }

    fn tomb_state(&self, random: &mut dyn ProcessorRandom) -> BlockStateId {
        if random.float() < 0.4 {
            self.tomb.0
        } else {
            self.tomb.1
        }
    }

    fn placed(
        &self,
        resources: &StructureResources,
        mirror: crate::worldgen::structure::Mirror,
        rotation: crate::worldgen::structure::Rotation,
        state: BlockStateId,
    ) -> BlockStateId {
        let state = resources.transforms.mirror(state, mirror);
        resources.transforms.rotate(state, rotation)
    }

    fn put<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        mirror: crate::worldgen::structure::Mirror,
        rotation: crate::worldgen::structure::Rotation,
        pos: [i32; 3],
        state: BlockStateId,
    ) -> Result<(), PlacementQueryError> {
        let state = self.placed(resources, mirror, rotation, state);
        world.set_chunk_block(pos, state)
    }

    fn set_column<W: PlacementContext>(
        &self,
        world: &mut W,
        registry: &BlockRegistry,
        mut pos: [i32; 3],
        random: &mut dyn ProcessorRandom,
    ) -> Result<(), PlacementQueryError> {
        let min = world.min_y()?;
        loop {
            let current = world.section_block(pos)?;
            let passable = match current {
                None => true,
                Some(state) => {
                    self.is_air(state)
                        || state_name(registry, state)
                            .is_some_and(|n| n == "minecraft:water" || n == "minecraft:lava")
                }
            };
            if pos[1] <= min || !passable {
                break;
            }
            let state = self.tomb_state(random);
            world.set_chunk_block(pos, state)?;
            pos[1] -= 1;
        }
        Ok(())
    }

    pub(super) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        resources: &StructureResources,
        info: BlockInfo,
        settings: &mut PlaceSettings<'_>,
    ) -> ProcessResult {
        let registry = resources.registry;
        let Some(old) = registry.state(info.state) else {
            return Ok(Some(info));
        };
        if old.name != "minecraft:warped_stairs" {
            return Ok(Some(info));
        }
        let origin = info.pos;
        let raw_facing = old
            .properties
            .get("facing")
            .and_then(|f| direction_from_name(f))
            .unwrap_or(Direction::North);
        let facing = settings.rotation.rotate_direction(raw_facing);
        let rotation = settings
            .rotation
            .get_rotated(crate::worldgen::structure::Rotation::Clockwise180);
        let max_length = 20i32;
        let surface_height = {
            let temp = shift(origin, facing, max_length);
            world.height(
                crate::heightmap::HeightmapType::WorldSurfaceWg,
                temp[0],
                temp[2],
            )?
        };
        let mirror = settings.mirror;
        let max_y = origin[1] + max_length;
        if surface_height >= max_y || surface_height <= origin[1] {
            return Ok(Some(BlockInfo {
                state: self.cave_air,
                nbt: None,
                pos: origin,
            }));
        }
        settings.with_random(origin, |random| -> Result<Option<BlockInfo>, PlacementQueryError> {
            let left_dir = horizontal_step(facing, -1);
            let right_dir = horizontal_step(facing, 1);
            let mut left = shift(origin, left_dir, 1);
            let mut middle = origin;
            let mut right = shift(origin, right_dir, 1);
            for i in 0..max_length {
                let middle_height = world.height(
                    crate::heightmap::HeightmapType::WorldSurfaceWg,
                    middle[0],
                    middle[2],
                )?;
                if middle_height < middle[1] {
                    break;
                }
                // Left, middle and right stairs: the selector draws even
                // where the template's block is air.
                for side in 0..3 {
                    let pos = match side {
                        0 => left,
                        1 => middle,
                        _ => right,
                    };
                    let temp_state = self.stair_state(random);
                    if !self.air_safe(world, pos)? {
                        let wet = self.liquid_safe(world, registry, shift(pos, facing, 1))?;
                        let state = if wet { self.stairs[4] } else { temp_state };
                        self.put(world, resources, mirror, rotation, pos, state)?;
                    }
                }
                // Air above stairs, three high.
                for y in middle[1] + 1..=middle[1] + 3 {
                    for pos in [left, middle, right] {
                        self.put(
                            world,
                            resources,
                            mirror,
                            rotation,
                            [pos[0], y, pos[2]],
                            self.cave_air,
                        )?;
                    }
                }
                let cobble_chance = ((max_length - i) as f32 / max_length as f32).max(0.25);
                // Cobble above air.
                for pos in [left, middle, right] {
                    let at = [pos[0], pos[1] + 4, pos[2]];
                    let current = world.section_block(at)?;
                    let write = match current {
                        None => true,
                        Some(state) => {
                            let liquid = state_name(registry, state)
                                .is_some_and(|n| n == "minecraft:water" || n == "minecraft:lava");
                            if liquid {
                                true
                            } else {
                                let roll = random.float() < cobble_chance;
                                roll && world.collision_full_block(state, at)?
                            }
                        }
                    };
                    if write {
                        let state = self.cobble_state(random);
                        self.put(world, resources, mirror, rotation, at, state)?;
                    }
                }
                // Cobble in the left and right walls, five high.
                for (base, side_dir) in [(left, left_dir), (right, right_dir)] {
                    let mut at = shift(base, side_dir, 1);
                    for _ in 0..=4 {
                        let current = world.section_block(at)?;
                        let write = match current {
                            None => true,
                            Some(state) => {
                                let liquid = state_name(registry, state).is_some_and(|n| {
                                    n == "minecraft:water" || n == "minecraft:lava"
                                });
                                if liquid {
                                    true
                                } else {
                                    let roll = random.float() < cobble_chance;
                                    roll && world.collision_full_block(state, at)?
                                }
                            }
                        };
                        if write {
                            let state = self.cobble_state(random);
                            self.put(world, resources, mirror, rotation, at, state)?;
                        }
                        at[1] += 1;
                    }
                }
                left = shift(shift(left, facing, 1), Direction::Up, 1);
                middle = shift(shift(middle, facing, 1), Direction::Up, 1);
                right = shift(shift(right, facing, 1), Direction::Up, 1);
            }
            // Opening at the surface: back up one and down one.
            for pos in [&mut left, &mut middle, &mut right] {
                *pos = shift(shift(*pos, facing.opposite(), 1), Direction::Down, 1);
            }
            // Slabs in the doorway.
            for pos in [left, middle, right] {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    shift(pos, Direction::Up, 2),
                    self.smooth_slab,
                )?;
            }
            // Smooth stone atop the doorway.
            for pos in [left, middle, right] {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    shift(pos, Direction::Up, 3),
                    self.smooth_stone,
                )?;
            }
            // Chance of a hanging soul lantern.
            let lantern = self.soul_lantern;
            if random.float() < 0.25 {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    shift(left, Direction::Up, 1),
                    lantern,
                )?;
            } else if random.float() < 0.25 {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    shift(right, Direction::Up, 1),
                    lantern,
                )?;
            }
            // Andesite corners.
            left = shift(left, left_dir, 1);
            right = shift(right, right_dir, 1);
            self.set_column(world, registry, shift(left, Direction::Down, 1), random)?;
            self.set_column(world, registry, shift(right, Direction::Down, 1), random)?;
            for pos in [left, right] {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    pos,
                    self.polished,
                )?;
            }
            left[1] += 1;
            right[1] += 1;
            for pos in [left, right] {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    pos,
                    self.polished,
                )?;
            }
            left[1] += 1;
            right[1] += 1;
            for pos in [left, right] {
                self.put(
                    world,
                    resources,
                    mirror,
                    rotation,
                    pos,
                    self.smooth_stone,
                )?;
            }
            left[1] += 1;
            right[1] += 1;
            for pos in [left, right] {
                if random.float() < 0.5 {
                    self.put(
                        world,
                        resources,
                        mirror,
                        rotation,
                        pos,
                        self.smooth_stone,
                    )?;
                }
            }
            // Cobble walls: three layers.
            // Layer 1.
            left = shift(shift(left, Direction::Down, 1), facing.opposite(), 1);
            left[1] -= 2;
            right = shift(shift(right, Direction::Down, 1), facing.opposite(), 1);
            right[1] -= 2;
            self.set_column(world, registry, shift(left, Direction::Down, 1), random)?;
            self.set_column(world, registry, shift(right, Direction::Down, 1), random)?;
            for pos in [left, right] {
                let state = self.tomb_state(random);
                self.put(world, resources, mirror, rotation, pos, state)?;
            }
            left[1] += 1;
            right[1] += 1;
            for pos in [left, right] {
                let state = self.tomb_state(random);
                self.put(world, resources, mirror, rotation, pos, state)?;
            }
            left[1] += 1;
            right[1] += 1;
            for pos in [left, right] {
                let state = self.tomb_state(random);
                if random.float() < 0.5 {
                    self.put(world, resources, mirror, rotation, pos, state)?;
                }
            }
            // Layer 2.
            left = shift(shift(left, Direction::Down, 1), facing.opposite(), 1);
            left[1] -= 1;
            right = shift(shift(right, Direction::Down, 1), facing.opposite(), 1);
            right[1] -= 1;
            self.set_column(world, registry, shift(left, Direction::Down, 1), random)?;
            self.set_column(world, registry, shift(right, Direction::Down, 1), random)?;
            for pos in [left, right] {
                let state = self.tomb_state(random);
                self.put(world, resources, mirror, rotation, pos, state)?;
            }
            left[1] += 1;
            right[1] += 1;
            {
                let state = self.tomb_state(random);
                if random.float() < 0.5 {
                    self.put(world, resources, mirror, rotation, left, state)?;
                }
            }
            {
                let state = self.tomb_state(random);
                self.put(world, resources, mirror, rotation, right, state)?;
            }
            left[1] += 1;
            right[1] += 1;
            {
                let state = self.tomb_state(random);
                if random.float() < 0.5 {
                    self.put(world, resources, mirror, rotation, right, state)?;
                }
            }
            // Layer 3.
            left = shift(shift(left, Direction::Down, 1), facing.opposite(), 1);
            left[1] -= 1;
            right = shift(shift(right, Direction::Down, 1), facing.opposite(), 1);
            right[1] -= 1;
            self.set_column(world, registry, shift(left, Direction::Down, 1), random)?;
            self.set_column(world, registry, shift(right, Direction::Down, 1), random)?;
            {
                let state = self.tomb_state(random);
                if random.float() < 0.5 {
                    self.put(world, resources, mirror, rotation, left, state)?;
                }
            }
            {
                let state = self.tomb_state(random);
                self.put(world, resources, mirror, rotation, right, state)?;
            }
            {
                let state = self.tomb_state(random);
                if random.float() < 0.5 {
                    self.put(world, resources, mirror, rotation, right, state)?;
                }
            }
            // The warped stairs marker itself becomes a stair-selector pick.
            let state = self.stair_state(random);
            Ok(Some(BlockInfo {
                state,
                nbt: info.nbt,
                pos: origin,
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        heightmap::HeightmapType,
        worldgen::{
            anchor::WorldGenerationContext,
            placement::PlacementQueryError,
            structure::{BlockInfo, Rotation, StateTransforms, StructureResources},
        },
    };
    use super::super::{PlaceSettings, ProcessorList};
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    /// Every combination of `properties`' values, the first one the default.
    fn states(name: &str, properties: &[(&str, &[&str])]) -> Vec<Value> {
        let mut out = vec![serde_json::Map::new()];
        for (key, values) in properties {
            out = out
                .iter()
                .flat_map(|o| {
                    values.iter().map(move |v| {
                        let mut o = o.clone();
                        o.insert((*key).into(), (*v).into());
                        o
                    })
                })
                .collect();
        }
        out.into_iter()
            .map(|p| json!([name, name.ends_with("air"), name == "minecraft:water", "", {"id": name, "properties": p}]))
            .collect()
    }

    fn registry() -> &'static BlockRegistry {
        let stairs: &[(&str, &[&str])] = &[
            ("facing", &["north", "east", "south", "west"]),
            ("half", &["bottom", "top"]),
            ("shape", &["straight"]),
        ];
        let wall: &[(&str, &[&str])] = &[
            ("east", &["none", "low"]),
            ("west", &["none", "low"]),
            ("north", &["none", "low"]),
            ("south", &["none", "low"]),
            ("up", &["true", "false"]),
            ("waterlogged", &["false", "true"]),
        ];
        let facing = &[("facing", &["north", "east", "south", "west"][..])];
        let facing6 = &[("facing", &["north", "east", "south", "west", "up", "down"][..])];
        let candle = &[
            ("candles", &["1", "2", "3", "4"][..]),
            ("lit", &["false", "true"][..]),
            ("waterlogged", &["false", "true"][..]),
        ];
        let campfire = &[
            ("facing", &["north"][..]),
            ("lit", &["true", "false"][..]),
            ("signal_fire", &["false", "true"][..]),
            ("waterlogged", &["false", "true"][..]),
        ];
        let slab = &[("type", &["bottom", "top", "double"][..])];
        let lantern: &[(&str, &[&str])] = &[
            ("hanging", &["true", "false"][..]),
            ("waterlogged", &["false", "true"][..]),
        ];
        let pot = &[
            ("facing", &["north", "east"][..]),
            ("waterlogged", &["false", "true"][..]),
            ("cracked", &["false", "true"][..]),
        ];
        let axis = &[("axis", &["y", "x", "z"][..])];
        let levels: Vec<String> = (0..16).map(|n| n.to_string()).collect();
        let levels: Vec<&str> = levels.iter().map(String::as_str).collect();
        let water_props: &[(&str, &[&str])] = &[("level", &levels)];
        let cave_vines: &[(&str, &[&str])] = &[
            ("age", &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25"]),
            ("berries", &["false", "true"]),
        ];
        let portal_frame: &[(&str, &[&str])] = &[
            ("facing", &["north", "east", "south", "west"]),
            ("has_eye", &["false", "true"]),
            ("waterlogged", &["false", "true"]),
        ];
        let slab_wet: &[(&str, &[&str])] = &[
            ("type", &["bottom", "top", "double"]),
            ("waterlogged", &["false", "true"]),
        ];
        let stairs_wet: &[(&str, &[&str])] = &[
            ("facing", &["north", "east", "south", "west"]),
            ("half", &["bottom", "top"]),
            ("shape", &["straight"]),
            ("waterlogged", &["false", "true"]),
        ];
        let none: &[(&str, &[&str])] = &[];
        let blocks: Vec<(&str, &[(&str, &[&str])])> = vec![
            ("minecraft:air", none),
            ("minecraft:cave_air", none),
            ("minecraft:void_air", none),
            ("minecraft:stone", none),
            ("minecraft:water", water_props),
            ("minecraft:orange_stained_glass", none),
            ("minecraft:red_stained_glass", none),
            ("minecraft:yellow_stained_glass", none),
            ("minecraft:green_stained_glass", none),
            ("minecraft:suspicious_sand", none),
            ("minecraft:sand", none),
            ("minecraft:sandstone", none),
            ("minecraft:cut_sandstone", none),
            ("minecraft:sandstone_stairs", stairs),
            ("minecraft:sandstone_wall", wall),
            ("minecraft:end_stone_brick_wall", wall),
            ("minecraft:purpur_pillar", axis),
            ("minecraft:lime_wall_banner", facing),
            ("minecraft:red_wall_banner", facing),
            ("minecraft:yellow_wall_banner", facing),
            ("minecraft:black_wall_banner", facing),
            ("minecraft:campfire", campfire),
            ("minecraft:sponge", none),
            ("minecraft:wet_sponge", none),
            ("minecraft:candle", candle),
            ("minecraft:white_candle", candle),
            ("minecraft:gray_candle", candle),
            ("minecraft:light_gray_candle", candle),
            ("minecraft:brown_candle", candle),
            ("minecraft:orange_candle", candle),
            ("minecraft:decorated_pot", pot),
            ("minecraft:dispenser", facing6),
            ("minecraft:dropper", facing6),
            ("minecraft:observer", facing6),
            ("minecraft:orange_concrete", none),
            ("minecraft:blast_furnace", facing),
            ("minecraft:cobblestone_slab", slab),
            ("minecraft:mossy_cobblestone_slab", slab),
            ("minecraft:cave_vines", cave_vines),
            ("minecraft:hanging_roots", none),
            ("minecraft:redstone_wire", none),
            ("minecraft:end_portal_frame", portal_frame),
            ("minecraft:stone_bricks", none),
            ("minecraft:mossy_stone_bricks", none),
            ("minecraft:cracked_stone_bricks", none),
            ("minecraft:infested_stone_bricks", none),
            ("minecraft:cyan_terracotta", none),
            ("minecraft:stone_brick_stairs", stairs_wet),
            ("minecraft:stone_brick_slab", slab_wet),
            ("minecraft:sea_pickle", none),
            ("minecraft:green_candle", candle),
            ("minecraft:purple_candle", candle),
            ("minecraft:black_candle", candle),
            ("minecraft:skeleton_skull", none),
            ("minecraft:cobblestone", none),
            ("minecraft:mossy_cobblestone", none),
            ("minecraft:smooth_stone", none),
            ("minecraft:smooth_stone_slab", slab),
            ("minecraft:purpur_slab", slab),
            ("minecraft:polished_andesite", none),
            ("minecraft:magenta_stained_glass", none),
            ("minecraft:blue_stained_glass", none),
            ("minecraft:cyan_stained_glass", none),
            ("minecraft:brown_stained_glass", none),
            ("minecraft:iron_chain", axis),
            ("minecraft:orange_terracotta", none),
            ("minecraft:nether_bricks", none),
            ("minecraft:brick_stairs", stairs_wet),
            ("minecraft:nether_brick_stairs", stairs_wet),
            ("minecraft:cobblestone_stairs", stairs_wet),
            ("minecraft:mossy_cobblestone_stairs", stairs_wet),
            ("minecraft:warped_stairs", stairs_wet),
            ("minecraft:soul_lantern", lantern),
            ("minecraft:potted_cornflower", none),
            ("minecraft:potted_brown_mushroom", none),
            ("minecraft:potted_red_mushroom", none),
            ("minecraft:potted_dead_bush", none),
            ("minecraft:potted_poppy", none),
            ("minecraft:flower_pot", none),
        ];
        let mut rows = Vec::new();
        let mut defaults = BTreeMap::new();
        for (name, properties) in blocks {
            defaults.insert(name.to_owned(), rows.len() as i64);
            rows.extend(states(name, properties));
        }
        let facts = json!({"states": rows, "defaults": defaults});
        Box::leak(Box::new(
            BlockRegistry::from_facts_json(facts.to_string().as_bytes()).unwrap(),
        ))
    }

    fn block_state(registry: &BlockRegistry, name: &str, props: &[(&str, &str)]) -> BlockStateId {
        let default = registry.default_state(name).unwrap();
        let mut s = registry.state(default).unwrap().clone();
        for (k, v) in props {
            s.properties.insert((*k).to_owned(), (*v).to_owned());
        }
        registry.id(&s).unwrap_or_else(|| panic!("no state {name} {props:?}"))
    }

    struct World {
        blocks: BTreeMap<[i32; 3], BlockStateId>,
        fill: BlockStateId,
        sturdy: Option<BlockStateId>,
        writes: Vec<([i32; 3], BlockStateId)>,
        fluids: BTreeMap<[i32; 3], FluidKind>,
        heights: BTreeMap<[i32; 2], i32>,
        height_default: Option<i32>,
        post: Vec<[i32; 3]>,
    }
    impl World {
        fn new(fill: BlockStateId) -> Self {
            Self {
                blocks: BTreeMap::new(),
                fill,
                sturdy: None,
                writes: Vec::new(),
                fluids: BTreeMap::new(),
                heights: BTreeMap::new(),
                height_default: None,
                post: Vec::new(),
            }
        }
    }
    impl PlacementContext for World {
        fn generation(&self) -> WorldGenerationContext {
            WorldGenerationContext::new(-64, 384, 63)
        }
        fn min_y(&mut self) -> Result<i32, PlacementQueryError> {
            Ok(-64)
        }
        fn max_y(&mut self) -> Result<i32, PlacementQueryError> {
            Ok(319)
        }
        fn height(&mut self, _: HeightmapType, x: i32, z: i32) -> Result<i32, PlacementQueryError> {
            if let Some(h) = self.heights.get(&[x, z]) {
                return Ok(*h);
            }
            self.height_default.ok_or(PlacementQueryError::Unavailable)
        }
        fn fluid_state(
            &mut self,
            pos: [i32; 3],
        ) -> Result<crate::fluid::FluidState, PlacementQueryError> {
            let state = match self.fluids.get(&pos) {
                Some(kind) => crate::fluid::FluidState::from_json(&format!(
                    "{{\"id\":\"{}\"}}",
                    kind.name()
                ))
                .unwrap(),
                None => crate::fluid::FluidState::EMPTY,
            };
            Ok(state)
        }
        fn collision_full_block(
            &mut self,
            state: BlockStateId,
            _pos: [i32; 3],
        ) -> Result<bool, PlacementQueryError> {
            Ok(self.sturdy == Some(state))
        }
        fn mark_postprocessing(&mut self, pos: [i32; 3]) -> Result<(), PlacementQueryError> {
            self.post.push(pos);
            Ok(())
        }
        fn block_state(&mut self, pos: [i32; 3]) -> Result<BlockStateId, PlacementQueryError> {
            Ok(self.blocks.get(&pos).copied().unwrap_or(self.fill))
        }
        fn set_chunk_block(
            &mut self,
            pos: [i32; 3],
            state: BlockStateId,
        ) -> Result<(), PlacementQueryError> {
            self.writes.push((pos, state));
            self.blocks.insert(pos, state);
            Ok(())
        }
        fn state_face_sturdy(
            &mut self,
            state: BlockStateId,
            _pos: [i32; 3],
            _direction: Direction,
        ) -> Result<bool, PlacementQueryError> {
            Ok(self.sturdy == Some(state))
        }
    }

    struct Scripted {
        floats: std::vec::IntoIter<f32>,
        ints: std::vec::IntoIter<i32>,
    }
    impl Scripted {
        fn new(floats: &[f32], ints: &[i32]) -> Self {
            Self {
                floats: floats.to_vec().into_iter(),
                ints: ints.to_vec().into_iter(),
            }
        }
    }
    impl ProcessorRandom for Scripted {
        fn float(&mut self) -> f32 {
            self.floats.next().expect("unexpected float draw")
        }
        fn int(&mut self, _: i32) -> i32 {
            self.ints.next().expect("unexpected int draw")
        }
        fn long(&mut self) -> i64 {
            unreachable!()
        }
        fn next_boolean(&mut self) -> bool {
            unreachable!()
        }
    }

    fn resources() -> (StructureResources, FeatureBlockBindings<'static>) {
        let registry = registry();
        let resources = StructureResources::new(
            registry,
            StateTransforms::default(),
            std::path::Path::new("/nonexistent"),
            BTreeMap::new(),
            &BTreeMap::new(),
        );
        let bindings = FeatureBlockBindings::new(registry, BTreeSet::new()).unwrap();
        (resources, bindings)
    }

    fn decode(
        resources: &StructureResources,
        bindings: &FeatureBlockBindings<'_>,
        processor: Value,
    ) -> ProcessorList {
        ProcessorList::decode(
            &json!({"processors": [processor]}).to_string(),
            resources,
            bindings,
        )
        .unwrap()
    }

    fn run(
        list: &ProcessorList,
        resources: &StructureResources,
        world: &mut World,
        info: BlockInfo,
        random: &mut dyn ProcessorRandom,
    ) -> Option<BlockInfo> {
        let mut settings = PlaceSettings::new(Rotation::None);
        settings.random = Some(random);
        super::super::process_list(
            list,
            world,
            resources,
            [0; 3],
            [0; 3],
            [0; 3],
            info,
            &mut settings,
        )
        .unwrap()
    }

    fn info(state: BlockStateId, pos: [i32; 3]) -> BlockInfo {
        BlockInfo {
            pos,
            state,
            nbt: None,
        }
    }

    #[test]
    fn state_replace_picks_draw_properties_and_keep_properties() {
        let registry = registry();
        let (resources, bindings) = resources();
        let orange = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:orange_stained_glass",
                "picks": [
                    {"below": 0.01, "state": {"id": "minecraft:suspicious_sand"},
                     "nbt": {"LootTable": "minecraft:archaeology/desert_pyramid"}},
                    {"below": 0.1, "state": {"id": "minecraft:sand"}},
                    {"below": 0.2, "state": {"id": "minecraft:sandstone"}},
                    {"below": 0.45,
                     "state": {"id": "minecraft:sandstone_stairs",
                               "properties": {"half": "top", "shape": "straight"}},
                     "draw": {"facing": ["north", "east", "south", "west"]}},
                ],
                "default": {"state": {"id": "minecraft:cut_sandstone"}},
            }),
        );
        let glass = block_state(registry, "minecraft:orange_stained_glass", &[]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        // A stair pick draws its facing (nextInt 4); 2 is south.
        let mut random = Scripted::new(&[0.3], &[2]);
        let out = run(&orange, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:sandstone_stairs", &[
                ("facing", "south"), ("half", "top"), ("shape", "straight")])
        );
        assert!(out.nbt.is_none());
        // Under 0.01: suspicious sand with its loot table.
        let mut random = Scripted::new(&[0.005], &[]);
        let out = run(&orange, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:suspicious_sand", &[]));
        let nbt = out.nbt.unwrap();
        assert_eq!(
            nbt.get(&JavaString::from("LootTable")),
            Some(&Tag::String(JavaString::from("minecraft:archaeology/desert_pyramid")))
        );
        // The default takes no property draw.
        let mut random = Scripted::new(&[0.8], &[]);
        let out = run(&orange, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:cut_sandstone", &[]));

        // End stone brick walls copy all their wall properties to sandstone.
        let walls = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:end_stone_brick_wall",
                "default": {"state": {"id": "minecraft:sandstone_wall"}},
                "keep_properties": true,
            }),
        );
        let from = block_state(registry, "minecraft:end_stone_brick_wall", &[
            ("east", "low"), ("west", "none"), ("north", "low"), ("south", "none"),
            ("up", "false"), ("waterlogged", "true")]);
        let mut random = Scripted::new(&[], &[]);
        let out = run(&walls, &resources, &mut world, info(from, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:sandstone_wall", &[
                ("east", "low"), ("west", "none"), ("north", "low"), ("south", "none"),
                ("up", "false"), ("waterlogged", "true")])
        );
    }

    #[test]
    fn state_replace_writes_columns_and_pillars() {
        let registry = registry();
        let (resources, bindings) = resources();
        let air = registry.default_state("minecraft:air").unwrap();
        let stone = registry.default_state("minecraft:stone").unwrap();
        let water = block_state(registry, "minecraft:water", &[("level", "0")]);
        let purpur = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:purpur_pillar",
                "default": {"state": {"id": "minecraft:sandstone_wall", "properties": {
                    "east": "none", "west": "none", "north": "none", "south": "none",
                    "up": "true", "waterlogged": "false"}}},
                "column": 8,
            }),
        );
        let mut world = World::new(air);
        let target = block_state(registry, "minecraft:sandstone_wall", &[
            ("east", "none"), ("west", "none"), ("north", "none"), ("south", "none"),
            ("up", "true"), ("waterlogged", "false")]);
        let mut random = Scripted::new(&[], &[]);
        let pillar = block_state(registry, "minecraft:purpur_pillar", &[("axis", "y")]);
        let out = run(&purpur, &resources, &mut world, info(pillar, [0, 70, 0]), &mut random).unwrap();
        assert_eq!(out.state, target);
        assert_eq!(world.writes.len(), 8);
        for (i, (pos, state)) in world.writes.iter().enumerate() {
            assert_eq!(*pos, [0, 70 - i as i32, 0]);
            assert_eq!(*state, target);
        }

        let yellow = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_state_replace",
                "block": "minecraft:yellow_stained_glass",
                "default": {"state": {"id": "minecraft:sandstone"}},
                "pillar": true,
            }),
        );
        let mut world = World::new(air);
        world.blocks.insert([2, 68, 2], water);
        world.blocks.insert([2, 67, 2], stone);
        let sandstone = registry.default_state("minecraft:sandstone").unwrap();
        let mut random = Scripted::new(&[], &[]);
        let glass = block_state(registry, "minecraft:yellow_stained_glass", &[]);
        let out = run(&yellow, &resources, &mut world, info(glass, [2, 70, 2]), &mut random).unwrap();
        assert_eq!(out.state, sandstone);
        // Air at 69, water at 68, then stone stops the column.
        assert_eq!(world.writes, vec![([2, 69, 2], sandstone), ([2, 68, 2], sandstone)]);
    }

    #[test]
    fn banner_keeps_facing_and_draws_patterns() {
        let registry = registry();
        let (resources, bindings) = resources();
        let lime = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_banner",
                "block": "minecraft:lime_wall_banner",
                "keep_below": 0.1,
                "banners": [
                    {"state": {"id": "minecraft:yellow_wall_banner"},
                     "patterns": [["minecraft:stripe_bottom", "black"], ["minecraft:skull", "yellow"]]},
                    {"state": {"id": "minecraft:black_wall_banner"}, "patterns": []},
                ],
            }),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let placeholder = block_state(registry, "minecraft:lime_wall_banner", &[("facing", "east")]);
        // 0.05 <= 0.1 keeps a banner; nextInt(2) picks the second.
        let mut random = Scripted::new(&[0.05], &[1]);
        let out = run(&lime, &resources, &mut world, info(placeholder, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:black_wall_banner", &[("facing", "east")])
        );
        let nbt = out.nbt.unwrap();
        assert_eq!(
            nbt.get(&JavaString::from("id")),
            Some(&Tag::String(JavaString::from("minecraft:banner")))
        );
        // Past 0.1 it vanishes to air with no NBT.
        let mut random = Scripted::new(&[0.5], &[]);
        let out = run(&lime, &resources, &mut world, info(placeholder, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:air").unwrap());
        assert!(out.nbt.is_none());
        // A banner that already has patterns is left alone (no draw).
        let mut nbt = Compound::new();
        nbt.insert(
            JavaString::from("patterns"),
            Tag::List(vec![Tag::Compound(Compound::new())]),
        );
        let mut random = Scripted::new(&[], &[]);
        let mut marked = info(placeholder, [0, 64, 0]);
        marked.nbt = Some(Box::new(nbt));
        let out = run(&lime, &resources, &mut world, marked, &mut random).unwrap();
        assert_eq!(out.state, placeholder);
        // The first banner's patterns are written when it is picked.
        let mut random = Scripted::new(&[0.0], &[0]);
        let out = run(&lime, &resources, &mut world, info(placeholder, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:yellow_wall_banner", &[("facing", "east")])
        );
        let Some(Tag::List(patterns)) = out.nbt.unwrap().get(&JavaString::from("patterns")).cloned() else {
            panic!("patterns");
        };
        assert_eq!(patterns.len(), 2);
    }

    #[test]
    fn campfire_puts_out_lit_most_of_the_time() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_campfire"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let lit = block_state(registry, "minecraft:campfire", &[("lit", "true")]);
        let unlit = block_state(registry, "minecraft:campfire", &[("lit", "false")]);
        // 0.25 or under stays lit; past 0.25 is put out.
        let mut random = Scripted::new(&[0.25], &[]);
        let out = run(&list, &resources, &mut world, info(lit, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, lit);
        let mut random = Scripted::new(&[0.26], &[]);
        let out = run(&list, &resources, &mut world, info(lit, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, unlit);
        // An unlit campfire draws nothing.
        let mut random = Scripted::new(&[], &[]);
        let out = run(&list, &resources, &mut world, info(unlit, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, unlit);
    }

    #[test]
    fn sponge_draws_candles_or_air() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_sponge"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let sponge = block_state(registry, "minecraft:sponge", &[]);
        // 0.5 < 0.8: cluster 3 (0.12 < 0.15), lit (0.3 < 0.4), colour 4 brown.
        let mut random = Scripted::new(&[0.5, 0.12, 0.3], &[4]);
        let out = run(&list, &resources, &mut world, info(sponge, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:brown_candle", &[("candles", "3"), ("lit", "true")])
        );
        // 0.8 or over: air, no block entity.
        let mut random = Scripted::new(&[0.8], &[]);
        let out = run(&list, &resources, &mut world, info(sponge, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:air").unwrap());
        assert!(out.nbt.is_none());
        // A plain candle is also a placeholder; 4 candles, unlit, plain colour.
        let candle = block_state(registry, "minecraft:candle", &[("candles", "1"), ("lit", "false")]);
        let mut random = Scripted::new(&[0.1, 0.18, 0.7], &[0]);
        let out = run(&list, &resources, &mut world, info(candle, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:candle", &[("candles", "4"), ("lit", "false")])
        );
    }

    #[test]
    fn pot_draws_four_sherds() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_pot"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let pot = block_state(registry, "minecraft:decorated_pot", &[("facing", "east")]);
        // Each sherd one float: archer, miner, skull, brick.
        let mut random = Scripted::new(&[0.01, 0.08, 0.17, 0.5], &[]);
        let out = run(&list, &resources, &mut world, info(pot, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:decorated_pot").unwrap());
        let Some(Tag::List(sherds)) = out.nbt.unwrap().get(&JavaString::from("sherds")).cloned() else {
            panic!("sherds");
        };
        let sherds: Vec<String> = sherds
            .iter()
            .map(|t| match t {
                Tag::String(s) => s.to_string_lossy(),
                other => panic!("sherd {other:?}"),
            })
            .collect();
        assert_eq!(
            sherds,
            [
                "minecraft:archer_pottery_sherd",
                "minecraft:miner_pottery_sherd",
                "minecraft:skull_pottery_sherd",
                "minecraft:brick"
            ]
        );
    }

    #[test]
    fn dispenser_fills_arrows_and_fireballs() {
        let registry = registry();
        let (resources, bindings) = resources();
        let arrows = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_dispenser", "mode": "arrows"}),
        );
        let dispenser = block_state(registry, "minecraft:dispenser", &[("facing", "north")]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        // Slot 0 arrow, slot 1 poison tipped arrow, the rest nothing.
        let mut floats = vec![0.5; 9];
        floats[0] = 0.1;
        floats[1] = 0.25;
        let mut random = Scripted::new(&floats, &[]);
        let out = run(&arrows, &resources, &mut world, info(dispenser, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, dispenser);
        let nbt = out.nbt.unwrap();
        let Some(Tag::List(items)) = nbt.get(&JavaString::from("Items")).cloned() else {
            panic!("Items");
        };
        assert_eq!(items.len(), 2);
        let field = |tag: &Tag, key: &str| match tag {
            Tag::Compound(c) => c.get(&JavaString::from(key)).cloned(),
            _ => None,
        };
        assert_eq!(field(&items[0], "Slot"), Some(Tag::Byte(0)));
        assert_eq!(field(&items[0], "id"), Some(Tag::String(JavaString::from("minecraft:arrow"))));
        assert_eq!(field(&items[0], "Count"), Some(Tag::Byte(1)));
        assert_eq!(field(&items[1], "Slot"), Some(Tag::Byte(1)));
        assert_eq!(
            field(&items[1], "id"),
            Some(Tag::String(JavaString::from("minecraft:tipped_arrow")))
        );
        assert!(matches!(field(&items[1], "components"), Some(Tag::Compound(_))));

        // A dispenser with items keeps them and draws nothing.
        let mut existing = Compound::new();
        existing.insert(JavaString::from("Items"), Tag::List(vec![Tag::Compound(Compound::new())]));
        let mut marked = info(dispenser, [0, 64, 0]);
        marked.nbt = Some(Box::new(existing));
        let mut random = Scripted::new(&[], &[]);
        let out = run(&arrows, &resources, &mut world, marked, &mut random).unwrap();
        assert_eq!(out.nbt.unwrap().get(&JavaString::from("Items")).cloned().map(|t| match t {
            Tag::List(l) => l.len(),
            _ => 0,
        }), Some(1));

        // Fireball: orange concrete becomes an up-facing dispenser; slot 4
        // always has a fire charge, slot 1 when its float is under 0.1.
        let fireball = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_dispenser", "mode": "fireball"}),
        );
        let concrete = registry.default_state("minecraft:orange_concrete").unwrap();
        let mut floats = vec![0.5; 9];
        floats[1] = 0.05;
        let mut random = Scripted::new(&floats, &[]);
        let out = run(&fireball, &resources, &mut world, info(concrete, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:dispenser", &[("facing", "up")]));
        let Some(Tag::List(items)) = out.nbt.unwrap().get(&JavaString::from("Items")).cloned() else {
            panic!("Items");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(field(&items[0], "Slot"), Some(Tag::Byte(1)));
        assert_eq!(field(&items[0], "id"), Some(Tag::String(JavaString::from("minecraft:fire_charge"))));
        assert_eq!(field(&items[1], "Slot"), Some(Tag::Byte(4)));
    }

    #[test]
    fn blast_furnace_picks_blocks_keeping_facing() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_blast_furnace"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let furnace = block_state(registry, "minecraft:blast_furnace", &[("facing", "east")]);
        for (roll, name) in [(0.2, "minecraft:dropper"), (0.5, "minecraft:observer"), (0.7, "minecraft:dispenser")] {
            let mut random = Scripted::new(&[roll], &[]);
            let mut input = info(furnace, [0, 64, 0]);
            input.nbt = Some(Box::new(Compound::new()));
            let out = run(&list, &resources, &mut world, input, &mut random).unwrap();
            assert_eq!(out.state, block_state(registry, name, &[("facing", "east")]), "roll {roll}");
            assert!(out.nbt.is_none());
        }
    }

    #[test]
    fn cave_vine_draws_decoration() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_cave_vine"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let glass = block_state(registry, "minecraft:green_stained_glass", &[]);
        let run_one = |world: &mut World, random: &mut dyn ProcessorRandom| {
            run(&list, &resources, world, info(glass, [0, 64, 0]), random).unwrap().state
        };
        assert_eq!(
            run_one(&mut world, &mut Scripted::new(&[0.03], &[])),
            block_state(registry, "minecraft:cobblestone_slab", &[("type", "top")])
        );
        assert_eq!(
            run_one(&mut world, &mut Scripted::new(&[0.07], &[])),
            block_state(registry, "minecraft:mossy_cobblestone_slab", &[("type", "top")])
        );
        assert_eq!(
            run_one(&mut world, &mut Scripted::new(&[0.115, 0.1], &[13])),
            block_state(registry, "minecraft:cave_vines", &[("age", "13"), ("berries", "true")])
        );
        assert_eq!(
            run_one(&mut world, &mut Scripted::new(&[0.135], &[])),
            registry.default_state("minecraft:hanging_roots").unwrap()
        );
        assert_eq!(
            run_one(&mut world, &mut Scripted::new(&[0.5], &[])),
            registry.default_state("minecraft:air").unwrap()
        );
    }

    #[test]
    fn armor_stand_gets_pooled_equipment() {
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_armor_stand",
                "special_helmet": "minecraft:iron_helmet",
                "normal": {
                    "helmet": {"default": "minecraft:air", "entries": [{"item": "minecraft:chainmail_helmet", "probability": 0.2}]},
                    "chestplate": {"default": "minecraft:air", "entries": [{"item": "minecraft:chainmail_chestplate", "probability": 0.2}]},
                    "leggings": {"default": "minecraft:air", "entries": [{"item": "minecraft:chainmail_leggings", "probability": 0.2}]},
                    "boots": {"default": "minecraft:air", "entries": [{"item": "minecraft:chainmail_boots", "probability": 0.2}]},
                },
                "special": {
                    "helmet": {"default": "minecraft:air", "entries": [{"item": "minecraft:golden_helmet", "probability": 0.2}]},
                    "chestplate": {"default": "minecraft:air", "entries": [{"item": "minecraft:golden_chestplate", "probability": 0.2}]},
                    "leggings": {"default": "minecraft:air", "entries": [{"item": "minecraft:golden_leggings", "probability": 0.2}]},
                    "boots": {"default": "minecraft:air", "entries": [{"item": "minecraft:golden_boots", "probability": 0.2}]},
                },
            }),
        );
        let mut nbt = Compound::new();
        nbt.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:armor_stand")));
        let mut settings = PlaceSettings::new(Rotation::None);
        let mut random = Scripted::new(&[0.1, 0.5, 0.1, 0.1], &[]);
        settings.random = Some(&mut random);
        assert!(list.0[0].clone().process_entity(&mut nbt, [0, 64, 0], &mut settings));
        let equipment = compound_at(&nbt, "equipment").unwrap();
        let slot = |name: &str| compound_at(equipment, name).and_then(|s| compound_string(s, "id"));
        assert_eq!(slot("feet").as_deref(), Some("minecraft:chainmail_boots"));
        assert_eq!(slot("legs"), None);
        assert_eq!(slot("chest").as_deref(), Some("minecraft:chainmail_chestplate"));
        assert_eq!(slot("head").as_deref(), Some("minecraft:chainmail_helmet"));
        match compound_at(equipment, "head").unwrap().get(&JavaString::from("count")) {
            Some(Tag::Int(1)) => {}
            other => panic!("count {other:?}"),
        }

        // A diamond helmet in `equipment.head` chooses the special set.
        let mut special = Compound::new();
        special.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:armor_stand")));
        let mut old_eq = Compound::new();
        let mut head = Compound::new();
        head.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:iron_helmet")));
        old_eq.insert(JavaString::from("head"), Tag::Compound(head));
        special.insert(JavaString::from("equipment"), Tag::Compound(old_eq));
        let mut random = Scripted::new(&[0.1, 0.1, 0.1, 0.1], &[]);
        settings.random = Some(&mut random);
        assert!(list.0[0].clone().process_entity(&mut special, [0, 64, 0], &mut settings));
        let equipment = compound_at(&special, "equipment").unwrap();
        assert_eq!(compound_at(equipment, "head").and_then(|s| compound_string(s, "id")).as_deref(), Some("minecraft:golden_helmet"));
    }

    #[test]
    fn pharaoh_husk_gets_its_spawn_pos() {
        let (resources, bindings) = resources();
        let list = decode(&resources, &bindings, json!({"processor_type": "horizon:yung_pharaoh"}));

        let mut head = Compound::new();
        head.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:player_head")));
        let mut property = Compound::new();
        property.insert(JavaString::from("name"), Tag::String(JavaString::from("textures")));
        property.insert(JavaString::from("value"), Tag::String(JavaString::from(PHARAOH_HEAD_TEXTURE)));
        let mut profile = Compound::new();
        profile.insert(JavaString::from("properties"), Tag::List(vec![Tag::Compound(property)]));
        let mut components = Compound::new();
        components.insert(JavaString::from("minecraft:profile"), Tag::Compound(profile));
        head.insert(JavaString::from("components"), Tag::Compound(components));
        let mut armor = vec![Tag::Compound(Compound::new()), Tag::Compound(Compound::new()), Tag::Compound(Compound::new()), Tag::Compound(head)];
        let mut nbt = Compound::new();
        nbt.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:husk")));
        nbt.insert(JavaString::from("ArmorItems"), Tag::List(armor.clone()));
        let pos = vec![
            Tag::Double(1.5f64.to_bits()),
            Tag::Double(64.0f64.to_bits()),
            Tag::Double(2.5f64.to_bits()),
        ];
        nbt.insert(JavaString::from("Pos"), Tag::List(pos.clone()));
        let mut settings = PlaceSettings::new(Rotation::None);
        assert!(list.0[0].clone().process_entity(&mut nbt, [1, 64, 2], &mut settings));
        assert_eq!(nbt.get(&JavaString::from("bdtOriginalSpawnPos")).cloned(), Some(Tag::List(pos)));

        // A normal player head does not get the tag.
        armor[3] = Tag::Compound(Compound::new());
        let mut plain = Compound::new();
        plain.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:husk")));
        plain.insert(JavaString::from("ArmorItems"), Tag::List(armor));
        assert!(list.0[0].clone().process_entity(&mut plain, [1, 64, 2], &mut settings));
        assert!(plain.get(&JavaString::from("bdtOriginalSpawnPos")).is_none());
    }

    #[test]
    fn redstone_wire_gets_support_below() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_redstone"}),
        );
        let wire = block_state(registry, "minecraft:redstone_wire", &[]);
        let stone = registry.default_state("minecraft:stone").unwrap();
        let bricks = registry.default_state("minecraft:stone_bricks").unwrap();
        let air = registry.default_state("minecraft:air").unwrap();
        // Stone below is sturdy: no write.
        let mut world = World::new(stone);
        world.sturdy = Some(stone);
        let mut random = Scripted::new(&[], &[]);
        run(&list, &resources, &mut world, info(wire, [0, 64, 0]), &mut random).unwrap();
        assert!(world.writes.is_empty());
        // Air below: stone bricks go under the wire.
        let mut world = World::new(air);
        world.sturdy = Some(stone);
        let mut random = Scripted::new(&[], &[]);
        run(&list, &resources, &mut world, info(wire, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(world.writes, vec![([0, 63, 0], bricks)]);
    }

    #[test]
    fn portal_frames_roll_for_eyes() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_end_portal_frame", "chance": 0.1}),
        );
        let frame = block_state(registry, "minecraft:end_portal_frame", &[("has_eye", "false"), ("facing", "east")]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let mut random = Scripted::new(&[0.05], &[]);
        let out = run(&list, &resources, &mut world, info(frame, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:end_portal_frame", &[("has_eye", "true"), ("facing", "east")])
        );
        let mut random = Scripted::new(&[0.1], &[]);
        let out = run(&list, &resources, &mut world, info(frame, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, frame);
    }

    #[test]
    fn leg_builds_pillar_and_rafters() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_leg"}),
        );
        let air = registry.default_state("minecraft:air").unwrap();
        let stone = registry.default_state("minecraft:stone").unwrap();
        let glass = block_state(registry, "minecraft:yellow_stained_glass", &[]);
        let mossy = registry.default_state("minecraft:mossy_stone_bricks").unwrap();
        let mut world = World::new(air);
        world.blocks.insert([0, 62, 0], stone);
        // Replacement, column at y=64, column at y=63 all draw 0 -> mossy.
        let mut random = Scripted::new(&[0.0, 0.0, 0.0], &[]);
        let out = run(&list, &resources, &mut world, info(glass, [0, 65, 0]), &mut random).unwrap();
        assert_eq!(out.state, mossy);
        assert_eq!(world.blocks.get(&[0, 64, 0]), Some(&mossy));
        assert_eq!(world.blocks.get(&[0, 63, 0]), Some(&mossy));
        // y=64: two stairs per side around the column; y=63: stair + slab.
        let stair_west = block_state(registry, "minecraft:stone_brick_stairs", &[
            ("half", "top"), ("shape", "straight"), ("facing", "west"), ("waterlogged", "false")]);
        let stair_east = block_state(registry, "minecraft:stone_brick_stairs", &[
            ("half", "top"), ("shape", "straight"), ("facing", "east"), ("waterlogged", "false")]);
        let slab = block_state(registry, "minecraft:stone_brick_slab", &[
            ("type", "top"), ("waterlogged", "false")]);
        assert_eq!(world.blocks.get(&[1, 64, 0]), Some(&stair_west));
        assert_eq!(world.blocks.get(&[2, 64, 0]), Some(&stair_east));
        assert_eq!(world.blocks.get(&[2, 63, 0]), Some(&slab));
        // Column stopped before y=62 (stone).
        assert_eq!(world.blocks.get(&[0, 62, 0]), Some(&stone));
    }

    #[test]
    fn item_frame_drops_unlisted_placeholders_when_asked() {
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({
                "processor_type": "horizon:yung_item_frame",
                "drop_unlisted": true,
                "pools": {},
            }),
        );
        let mut nbt = Compound::new();
        nbt.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:item_frame")));
        let mut item = Compound::new();
        item.insert(JavaString::from("id"), Tag::String(JavaString::from("minecraft:map")));
        nbt.insert(JavaString::from("Item"), Tag::Compound(item));
        let mut settings = PlaceSettings::new(Rotation::None);
        assert!(!list.0[0].clone().process_entity(&mut nbt, [0, 64, 0], &mut settings));
    }


    #[test]
    fn dungeon_candle_turns_sea_pickle_into_black_cluster() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(&resources, &bindings, json!({"processor_type": "horizon:yung_candle"}));
        let pickle = block_state(registry, "minecraft:sea_pickle", &[]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let mut random = Scripted::new(&[0.05], &[2, 7]);
        let out = run(&list, &resources, &mut world, info(pickle, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(
            out.state,
            block_state(registry, "minecraft:black_candle", &[("candles", "3"), ("lit", "true")])
        );
    }

    #[test]
    fn dungeon_skull_mostly_vanishes() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_skull", "keep_chance": 0.167,
                   "replacement": "minecraft:air"}),
        );
        let skull = block_state(registry, "minecraft:skeleton_skull", &[]);
        let air = registry.default_state("minecraft:air").unwrap();
        let mut world = World::new(air);
        let mut random = Scripted::new(&[0.2], &[]);
        let out = run(&list, &resources, &mut world, info(skull, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, air);
        assert!(out.nbt.is_none());
        let mut random = Scripted::new(&[0.1], &[]);
        let out = run(&list, &resources, &mut world, info(skull, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, skull);
    }

    #[test]
    fn dungeon_ceiling_swaps_fluid_for_cobble_else_world_block() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_ceiling"}),
        );
        let glass = block_state(registry, "minecraft:orange_stained_glass", &[]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        world.fluids.insert([0, 64, 0], FluidKind::Water);
        let mut random = Scripted::new(&[], &[]);
        let out = run(&list, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:cobblestone").unwrap());
        let stone = registry.default_state("minecraft:stone").unwrap();
        world.fluids.remove(&[0, 64, 0]);
        world.blocks.insert([0, 64, 0], stone);
        let mut random = Scripted::new(&[], &[]);
        let out = run(&list, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, stone);
    }

    #[test]
    fn dungeon_ceiling_props_need_a_sturdy_ceiling() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_ceiling_prop"}),
        );
        let stone = registry.default_state("minecraft:stone").unwrap();
        let magenta = block_state(registry, "minecraft:magenta_stained_glass", &[]);
        let brown = block_state(registry, "minecraft:brown_stained_glass", &[]);
        let chain = registry.default_state("minecraft:iron_chain").unwrap();
        let cave_air = registry.default_state("minecraft:cave_air").unwrap();
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        world.sturdy = Some(stone);
        world.blocks.insert([0, 65, 0], stone);
        world.blocks.insert([0, 66, 0], stone);
        let mut random = Scripted::new(&[0.1], &[]);
        let out = run(&list, &resources, &mut world, info(magenta, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, chain);
        let mut random = Scripted::new(&[0.4], &[]);
        let out = run(&list, &resources, &mut world, info(brown, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, chain);
        let mut random = Scripted::new(&[0.6], &[]);
        let out = run(&list, &resources, &mut world, info(brown, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, cave_air);
        // No sturdy ceiling: cave air without a draw.
        world.sturdy = None;
        let mut random = Scripted::new(&[], &[]);
        let out = run(&list, &resources, &mut world, info(magenta, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, cave_air);
    }

    #[test]
    fn dungeon_entrance_stairs_turn_and_place_in_front() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_entrance_stairs"}),
        );
        let marker = block_state(registry, "minecraft:brick_stairs", &[
            ("facing", "north"), ("half", "bottom"), ("shape", "straight"),
            ("waterlogged", "false")]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let mut settings = PlaceSettings::new(Rotation::Clockwise90);
        let mut random = Scripted::new(&[], &[]);
        settings.random = Some(&mut random);
        let out = super::super::process_list(
            &list, &mut world, &resources, [0;3], [0;3], [0;3], info(marker, [0, 64, 0]), &mut settings,
        ).unwrap().unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:nether_bricks").unwrap());
        let front = block_state(registry, "minecraft:nether_brick_stairs", &[
            ("facing", "west"), ("half", "bottom"), ("shape", "straight"),
            ("waterlogged", "false")]);
        assert_eq!(world.blocks.get(&[1, 64, 0]), Some(&front));
    }

    #[test]
    fn dungeon_zombie_leg_pillars_and_slabs_follow_the_world() {
        let registry = registry();
        let (resources, bindings) = resources();
        let glass = block_state(registry, "minecraft:magenta_stained_glass", &[]);
        let stone = registry.default_state("minecraft:stone").unwrap();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_zombie_leg", "mode": "glass"}),
        );
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        world.blocks.insert([0, 61, 0], stone);
        let mut random = Scripted::new(&[0.1, 0.9], &[]);
        let out = run(&list, &resources, &mut world, info(glass, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:smooth_stone").unwrap());
        assert_eq!(
            world.writes,
            vec![
                ([0, 63, 0], registry.default_state("minecraft:polished_andesite").unwrap()),
                ([0, 62, 0], registry.default_state("minecraft:cobblestone").unwrap()),
            ]
        );
        let slab_list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_zombie_leg", "mode": "slab"}),
        );
        let purpur = block_state(registry, "minecraft:purpur_slab", &[("type", "bottom")]);
        let mut world = World::new(registry.default_state("minecraft:air").unwrap());
        let mut random = Scripted::new(&[], &[]);
        let out = run(&slab_list, &resources, &mut world, info(purpur, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:smooth_stone_slab", &[("type", "bottom")]));
        let mut world = World::new(stone);
        let mut random = Scripted::new(&[], &[]);
        assert!(run(&slab_list, &resources, &mut world, info(purpur, [0, 64, 0]), &mut random).is_none());
    }

    #[test]
    fn dungeon_state_replace_ruins_cubbies_and_marks_fluid_ticks() {
        let registry = registry();
        let (resources, bindings) = resources();
        let cobble = registry.default_state("minecraft:cobblestone").unwrap();
        let air = registry.default_state("minecraft:air").unwrap();
        let cave_air = registry.default_state("minecraft:cave_air").unwrap();
        let ruin = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_state_replace",
                   "block": "minecraft:cobblestone",
                   "when_world_air": {"id": "minecraft:cave_air"}}),
        );
        let mut world = World::new(air);
        let mut random = Scripted::new(&[], &[]);
        let out = run(&ruin, &resources, &mut world, info(cobble, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, cave_air);
        let mut world = World::new(registry.default_state("minecraft:stone").unwrap());
        let mut random = Scripted::new(&[], &[]);
        let out = run(&ruin, &resources, &mut world, info(cobble, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, cobble);

        let cubby = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_state_replace",
                   "block": "minecraft:cobblestone_stairs",
                   "picks": [{"below": 0.5, "state": {"id": "minecraft:cobblestone_slab"},
                              "half_top_slab": true}],
                   "default": {"state": {"id": "minecraft:cobblestone_stairs"}},
                   "keep_properties": true}),
        );
        let stair = block_state(registry, "minecraft:cobblestone_stairs", &[
            ("facing", "east"), ("half", "top"), ("shape", "straight"), ("waterlogged", "false")]);
        let mut world = World::new(air);
        let mut random = Scripted::new(&[0.2], &[]);
        let out = run(&cubby, &resources, &mut world, info(stair, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:cobblestone_slab", &[
            ("type", "top")]));

        let lava = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_state_replace",
                   "block": "minecraft:orange_stained_glass",
                   "default": {"state": {"id": "minecraft:stone"}, "mark_postprocessing": true}}),
        );
        let mut world = World::new(air);
        let mut random = Scripted::new(&[], &[]);
        run(&lava, &resources, &mut world, info(
            block_state(registry, "minecraft:orange_stained_glass", &[]), [0, 64, 0]), &mut random).unwrap();
        assert_eq!(world.post, vec![[0, 64, 0]]);
    }

    #[test]
    fn dungeon_banners_respect_the_piece_cap() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_banner",
                   "block": "minecraft:red_wall_banner",
                   "keep_below": 0.1,
                   "max_count": 1,
                   "replacement": {"id": "minecraft:cave_air"},
                   "banners": [{"state": {"id": "minecraft:black_wall_banner"},
                                "patterns": [["minecraft:creeper", "white"]]}]}),
        );
        let placeholder = block_state(registry, "minecraft:red_wall_banner", &[("facing", "north")]);
        let air = registry.default_state("minecraft:air").unwrap();
        let cave_air = registry.default_state("minecraft:cave_air").unwrap();
        let mut world = World::new(air);
        let mut random = Scripted::new(&[0.05], &[]);
        let mut settings = PlaceSettings::new(Rotation::None);
        settings.random = Some(&mut random);
        let out = super::super::process_list(
            &list, &mut world, &resources, [0;3], [0;3], [0;3], info(placeholder, [0, 64, 0]), &mut settings,
        ).unwrap().unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:black_wall_banner", &[("facing", "north")]));
        let out = super::super::process_list(
            &list, &mut world, &resources, [0;3], [0;3], [0;3], info(placeholder, [0, 64, 1]), &mut settings,
        ).unwrap().unwrap();
        assert_eq!(out.state, cave_air);
    }

    #[test]
    fn dungeon_zombie_main_stairs_uses_the_surface() {
        let registry = registry();
        let (resources, bindings) = resources();
        let list = decode(
            &resources,
            &bindings,
            json!({"processor_type": "horizon:yung_zombie_stairs"}),
        );
        struct Zeros;
        impl ProcessorRandom for Zeros {
            fn float(&mut self) -> f32 { 0.0 }
            fn int(&mut self, _: i32) -> i32 { 0 }
            fn long(&mut self) -> i64 { 0 }
            fn next_boolean(&mut self) -> bool { false }
        }
        let marker = block_state(registry, "minecraft:warped_stairs", &[
            ("facing", "north"), ("half", "bottom"), ("shape", "straight"), ("waterlogged", "false")]);
        let air = registry.default_state("minecraft:air").unwrap();
        let mut world = World::new(air);
        // Surface at the far end lets the staircase start; the first middle
        // column is already at the surface, breaking out of the loop.
        world.heights.insert([0, -20], 70);
        world.heights.insert([0, 0], 63);
        let mut random = Zeros;
        let out = run(&list, &resources, &mut world, info(marker, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, block_state(registry, "minecraft:mossy_cobblestone_stairs", &[
            ("facing", "north"), ("half", "bottom"), ("shape", "straight"), ("waterlogged", "false")]));
        assert!(world.writes.len() > 10);
        // Too far below the surface: the marker becomes cave air.
        let mut world = World::new(air);
        world.height_default = Some(60);
        let mut random = Zeros;
        let out = run(&list, &resources, &mut world, info(marker, [0, 64, 0]), &mut random).unwrap();
        assert_eq!(out.state, registry.default_state("minecraft:cave_air").unwrap());
    }

}
