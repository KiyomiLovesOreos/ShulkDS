//! YUNG's Better Caves: its multi-layer noise carver and liquid regions.
mod noise;
use crate::{
    registry::{BlockRegistry, BlockStateId},
    worldgen::{
        DecodeError,
        terrain::{TerrainAquifer, TerrainBlockStates, TerrainChunk},
    },
};
use horizon_core::density::SamplerContext;
use horizon_core::{
    position::{BlockPos, ChunkPos},
    random::{PositionalRandom, RandomSource},
};
use noise::{CellularDistanceFunction, FastNoise, FractalType, NoiseType, OpenSimplex2S};
use serde_json::Value;
use std::collections::BTreeSet;

const DEFAULT_LIQUID_ALTITUDE: i32 = -55;
const DEFAULT_LIQUID_REGION_SIZE: f64 = 0.001;
const DEFAULT_WATER_CHANCE: f64 = 40.0;

#[derive(Clone, Debug)]
struct NoiseParams {
    noise_type: NoiseType,
    octaves: i32,
    gain: f32,
    frequency: f32,
    threshold: f32,
    num_generators: i32,
    fast_noise: bool,
    y_adjust: bool,
    y_adjust_f1: f32,
    y_adjust_f2: f32,
}

#[derive(Clone, Debug)]
struct CaveSub {
    bottom_y: i32,
    top_y: i32,
    surface_cutoff: i32,
    y_compression: f32,
    xz_compression: f32,
    spawn_weight: i32,
    noise: NoiseParams,
}
#[derive(Clone, Debug)]
struct CaveLayerConfig {
    carvers: Vec<CaveSub>,
    spawn_chance: f64,
    region_size: f64,
}
#[derive(Clone, Debug)]
struct CavernSub {
    bottom_y: i32,
    top_y: i32,
    y_compression: f32,
    xz_compression: f32,
    spawn_weight: i32,
    floored: bool,
    noise: NoiseParams,
}
#[derive(Clone, Debug)]
struct CavernLayerConfig {
    carvers: Vec<CavernSub>,
    spawn_chance: f64,
    region_size: f64,
}
#[derive(Clone, Debug)]
struct BetterCavesConfig {
    cave_layers: Vec<CaveLayerConfig>,
    cavern_layers: Vec<CavernLayerConfig>,
    replaceable: String,
    override_surface_detection: bool,
    debug_enabled: bool,
    debug_top_y: i32,
}
#[derive(Clone, Debug)]
pub struct BetterCavesCarver {
    config: BetterCavesConfig,
}

fn string_field(v: &Value, k: &str) -> Result<String, DecodeError> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(DecodeError::Field("better caves string field"))
}
fn f64_field(v: &Value, k: &str) -> Result<f64, DecodeError> {
    v.get(k)
        .and_then(Value::as_f64)
        .ok_or(DecodeError::Field("better caves number"))
}
fn i32_field(v: &Value, k: &str) -> Result<i32, DecodeError> {
    v.get(k)
        .and_then(Value::as_i64)
        .map(|x| x as i32)
        .ok_or(DecodeError::Field("better caves integer"))
}
fn noise_params(advanced: &Value, y_adjust: bool) -> Result<NoiseParams, DecodeError> {
    let noise_type = match string_field(advanced, "noise_type")?.as_str() {
        "Simplex" => NoiseType::Simplex,
        "SimplexFractal" => NoiseType::SimplexFractal,
        "Cellular" => NoiseType::Cellular,
        "Cubic" => NoiseType::Cubic,
        "CubicFractal" => NoiseType::CubicFractal,
        _ => return Err(DecodeError::Field("better caves noise type")),
    };
    Ok(NoiseParams {
        noise_type,
        octaves: i32_field(advanced, "fractal_octaves")?,
        gain: f64_field(advanced, "fractal_gain")? as f32,
        frequency: f64_field(advanced, "fractal_frequency")? as f32,
        threshold: f64_field(advanced, "noise_threshold")? as f32,
        num_generators: i32_field(advanced, "num_generators")?,
        fast_noise: advanced
            .get("is_fast_noise")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        y_adjust,
        y_adjust_f1: advanced
            .get("y_adjust_f1")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32,
        y_adjust_f2: advanced
            .get("y_adjust_f2")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32,
    })
}
impl BetterCavesCarver {
    pub fn from_json(json: &str) -> Result<Self, DecodeError> {
        let value: Value = serde_json::from_str(json)?;
        let config = value.get("config").unwrap_or(&value);
        let mut cave_layers = Vec::new();
        for layer in config
            .get("cave_layers")
            .and_then(Value::as_array)
            .ok_or(DecodeError::Field("better caves cave_layers"))?
        {
            let mut carvers = Vec::new();
            for c in layer
                .get("carvers")
                .and_then(Value::as_array)
                .ok_or(DecodeError::Field("better caves carvers"))?
            {
                let advanced = c
                    .get("advanced")
                    .ok_or(DecodeError::Field("better caves advanced"))?;
                carvers.push(CaveSub {
                    bottom_y: i32_field(c, "bottom_y")?,
                    top_y: i32_field(c, "top_y")?,
                    surface_cutoff: i32_field(c, "surface_cutoff_distance")?,
                    y_compression: f64_field(c, "y_compression")? as f32,
                    xz_compression: f64_field(c, "xz_compression")? as f32,
                    spawn_weight: i32_field(c, "spawn_weight")?,
                    noise: noise_params(
                        advanced,
                        advanced
                            .get("y_adjust")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    )?,
                });
            }
            cave_layers.push(CaveLayerConfig {
                carvers,
                spawn_chance: f64_field(layer, "cave_spawn_chance")?,
                region_size: f64_field(layer, "cave_region_size_frequency")?,
            });
        }
        let mut cavern_layers = Vec::new();
        for layer in config
            .get("cavern_layers")
            .and_then(Value::as_array)
            .ok_or(DecodeError::Field("better caves cavern_layers"))?
        {
            let mut carvers = Vec::new();
            for c in layer
                .get("carvers")
                .and_then(Value::as_array)
                .ok_or(DecodeError::Field("better caves carvers"))?
            {
                let advanced = c
                    .get("advanced")
                    .ok_or(DecodeError::Field("better caves advanced"))?;
                carvers.push(CavernSub {
                    bottom_y: i32_field(c, "bottom_y")?,
                    top_y: i32_field(c, "top_y")?,
                    y_compression: f64_field(c, "y_compression")? as f32,
                    xz_compression: f64_field(c, "xz_compression")? as f32,
                    spawn_weight: i32_field(c, "spawn_weight")?,
                    floored: c
                        .get("is_floored")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    noise: noise_params(advanced, false)?,
                });
            }
            cavern_layers.push(CavernLayerConfig {
                carvers,
                spawn_chance: f64_field(layer, "cavern_spawn_chance")?,
                region_size: f64_field(layer, "cavern_region_size_frequency")?,
            });
        }
        let misc = config
            .get("misc")
            .ok_or(DecodeError::Field("better caves misc"))?;
        let replaceable = match misc.get("replaceable") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .next()
                .unwrap_or("")
                .to_owned(),
            _ => "#minecraft:overworld_carver_replaceables".to_owned(),
        };
        let debug = config.get("debug_settings");
        Ok(Self {
            config: BetterCavesConfig {
                cave_layers,
                cavern_layers,
                replaceable,
                override_surface_detection: misc
                    .get("override_surface_detection")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                debug_enabled: debug
                    .and_then(|d| d.get("enabled"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                debug_top_y: debug
                    .and_then(|d| d.get("top_y"))
                    .and_then(Value::as_i64)
                    .unwrap_or(128) as i32,
            },
        })
    }
    pub fn replaceable_names(
        &self,
        block_tags: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> BTreeSet<String> {
        let token = self.config.replaceable.trim();
        if let Some(tag) = token.strip_prefix('#') {
            let tag = if tag.contains(':') {
                tag.to_owned()
            } else {
                format!("minecraft:{tag}")
            };
            block_tags
                .get(&tag)
                .map(|list| list.iter().cloned().collect())
                .unwrap_or_default()
        } else if token.is_empty() {
            BTreeSet::new()
        } else {
            BTreeSet::from([token.to_owned()])
        }
    }
    pub fn debug_settings(&self) -> (bool, i32, bool) {
        (
            self.config.debug_enabled,
            self.config.debug_top_y,
            self.config.override_surface_detection,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn carve_chunk<B: TerrainBlockStates>(
        &self,
        chunk: &mut TerrainChunk<'_, B>,
        pos: ChunkPos,
        world_seed: i64,
        surfaces: &[[i32; 16]; 16],
        liquid_blocks: &[Option<BlockStateId>; 256],
        liquid_altitude: i32,
        replaceable: &BTreeSet<String>,
        aquifer: &mut dyn TerrainAquifer,
        context: &mut SamplerContext,
        registry: &BlockRegistry,
    ) {
        let settings = Settings::new(world_seed, registry);
        let cave_layers: Vec<_> = self
            .config
            .cave_layers
            .iter()
            .filter_map(|layer| CaveLayerRuntime::new(&settings, layer))
            .collect();
        let cavern_layers: Vec<_> = self
            .config
            .cavern_layers
            .iter()
            .filter_map(|layer| CavernLayerRuntime::new(&settings, layer))
            .collect();
        if cave_layers.is_empty() && cavern_layers.is_empty() {
            return;
        }
        let debug = self.config.debug_enabled;
        let debug_top = self.config.debug_top_y;
        let override_surface = self.config.override_surface_detection;
        for layer in &cave_layers {
            layer.carve_chunk(
                &settings,
                chunk,
                pos,
                surfaces,
                liquid_blocks,
                liquid_altitude,
                replaceable,
                aquifer,
                context,
                registry,
                debug,
                debug_top,
                override_surface,
            );
        }
        for layer in &cavern_layers {
            layer.carve_chunk(
                &settings,
                chunk,
                pos,
                surfaces,
                liquid_blocks,
                liquid_altitude,
                replaceable,
                aquifer,
                context,
                registry,
                debug,
                debug_top,
                override_surface,
            );
        }
    }
}

#[derive(Clone)]
struct Settings {
    seed: i64,
    air: BlockStateId,
    lava: BlockStateId,
    water: BlockStateId,
}
impl Settings {
    fn new(seed: i64, registry: &BlockRegistry) -> Self {
        Self {
            seed,
            air: registry
                .default_state("minecraft:air")
                .unwrap_or(BlockStateId(0)),
            lava: registry
                .default_state("minecraft:lava")
                .unwrap_or(BlockStateId(0)),
            water: registry
                .default_state("minecraft:water")
                .unwrap_or(BlockStateId(0)),
        }
    }
}

#[derive(Clone)]
struct GeneratorSet {
    generators: Vec<NoiseSource>,
    xz: f32,
    y: f32,
    num: usize,
}
#[derive(Clone)]
enum NoiseSource {
    Fast(FastNoise),
    Open(OpenSimplex2S),
}
impl NoiseSource {
    fn noise(&self, x: f32, y: f32, z: f32) -> f64 {
        match self {
            NoiseSource::Fast(n) => f64::from(n.get_noise_3d(x, y, z)),
            NoiseSource::Open(n) => f64::from(n.get_noise(x, y, z)),
        }
    }
}
impl GeneratorSet {
    fn new(seed: i64, noise: &NoiseParams, y_comp: f32, xz_comp: f32) -> Self {
        let mut generators = Vec::new();
        for i in 0..noise.num_generators.max(0) {
            if noise.fast_noise {
                let mut n =
                    FastNoise::new((seed as i32).wrapping_add(1111i32.wrapping_mul(i + 1)));
                n.frequency = noise.frequency;
                n.octaves = noise.octaves;
                n.gain = noise.gain;
                n.fractal_type = FractalType::RigidMulti;
                n.noise_type = noise.noise_type;
                n.cellular_distance = CellularDistanceFunction::Euclidean;
                n.calculate_fractal_bounding();
                generators.push(NoiseSource::Fast(n));
            } else {
                let mut n = OpenSimplex2S::new(
                    seed.wrapping_add(1111i64.wrapping_mul(i64::from(i) + 1)),
                );
                n.set_octaves(noise.octaves);
                n.set_gain(f64::from(noise.gain));
                n.set_frequency(f64::from(noise.frequency));
                n.set_lacunarity(2.0);
                generators.push(NoiseSource::Open(n));
            }
        }
        Self {
            generators,
            xz: xz_comp,
            y: y_comp,
            num: noise.num_generators.max(0) as usize,
        }
    }
    fn noise_column(&self, x: i32, z: i32, bottom: i32, top: i32) -> Vec<Vec<f64>> {
        let len = (top - bottom + 1).max(0) as usize;
        let mut out = vec![vec![0.0; self.num]; len];
        if len == 0 || self.num == 0 {
            return out;
        }
        let fx = x as f32 * self.xz;
        let fz = z as f32 * self.xz;
        for y in bottom..=top {
            let fy = y as f32 * self.y;
            let row = &mut out[(y - bottom) as usize];
            for (i, generator) in self.generators.iter().enumerate() {
                row[i] = generator.noise(fx, fy, fz);
            }
        }
        out
    }
    fn interpolate_cube(
        &self,
        start_x: i32,
        start_z: i32,
        bottom: i32,
        top: i32,
    ) -> Vec<Vec<Vec<Vec<f64>>>> {
        let start_coeffs = [1.0f32, 2.0 / 3.0, 1.0 / 3.0, 0.0];
        let end_coeffs = [0.0f32, 1.0 / 3.0, 2.0 / 3.0, 1.0];
        let end_x = start_x + 3;
        let end_z = start_z + 3;
        let c00 = self.noise_column(start_x, start_z, bottom, top);
        let c01 = self.noise_column(start_x, end_z, bottom, top);
        let c10 = self.noise_column(end_x, start_z, bottom, top);
        let c11 = self.noise_column(end_x, end_z, bottom, top);
        let ylen = c00.len();
        let mut cube = vec![vec![vec![vec![0.0; self.num]; ylen]; 4]; 4];
        for y in 0..ylen {
            cube[0][0][y] = c00[y].clone();
            cube[0][3][y] = c01[y].clone();
            cube[3][0][y] = c10[y].clone();
            cube[3][3][y] = c11[y].clone();
        }
        for x in 1..3 {
            let sc = f64::from(start_coeffs[x]);
            let ec = f64::from(end_coeffs[x]);
            for y in 0..ylen {
                for i in 0..self.num {
                    cube[x][0][y][i] = cube[0][0][y][i] * sc + cube[3][0][y][i] * ec;
                    cube[x][3][y][i] = cube[0][3][y][i] * sc + cube[3][3][y][i] * ec;
                }
            }
        }
        for x in 0..4 {
            for z in 1..3 {
                let sc = f64::from(start_coeffs[z]);
                let ec = f64::from(end_coeffs[z]);
                for y in 0..ylen {
                    for i in 0..self.num {
                        cube[x][z][y][i] = cube[x][0][y][i] * sc + cube[x][3][y][i] * ec;
                    }
                }
            }
        }
        cube
    }
}

#[derive(Clone)]
struct NoiseRange {
    bottom: f32,
    top: f32,
    smooth_bottom_cutoff: f32,
    smooth_top_cutoff: f32,
    carver: usize,
}
impl NoiseRange {
    fn new(bottom: f32, top: f32, carver: usize) -> Self {
        let percent = noise_percent_length(bottom, top) * 0.3;
        Self {
            bottom,
            top,
            smooth_bottom_cutoff: simplex_noise_offset_by_percent(bottom, percent),
            smooth_top_cutoff: simplex_noise_negative_offset_by_percent(top, percent),
            carver,
        }
    }
    fn contains(&self, noise: f32) -> bool {
        self.bottom <= noise && noise < self.top
    }
    fn smooth_amp(&self, noise: f32) -> f32 {
        if self.bottom <= noise && noise <= self.smooth_bottom_cutoff {
            (noise - self.bottom) / (self.smooth_bottom_cutoff - self.bottom)
        } else if self.smooth_top_cutoff <= noise && noise < self.top {
            (noise - self.top) / (self.smooth_top_cutoff - self.top)
        } else {
            1.0
        }
    }
}
fn noise_to_cdf(x: f32) -> f32 {
    (-0.435999f32 * x * x * x) + (0.000303f32 * x * x) + (0.916298f32 * x) + 0.499721f32
}
fn noise_percent_length(bottom: f32, top: f32) -> f32 {
    (if top == 1.0 { 1.0 } else { noise_to_cdf(top) })
        - (if bottom == -1.0 {
            0.0
        } else {
            noise_to_cdf(bottom)
        })
}
fn simplex_noise_offset_by_percent(base_noise: f32, percent: f32) -> f32 {
    let mut cdf = 0.0f32;
    let base_percent = if base_noise == -1.0 {
        0.0
    } else {
        noise_to_cdf(base_noise)
    };
    let mut curr = base_noise;
    while cdf < percent && curr < 1.0 {
        cdf = noise_to_cdf(curr) - base_percent;
        curr += 0.01;
    }
    curr - 0.01
}
fn simplex_noise_negative_offset_by_percent(base_noise: f32, percent: f32) -> f32 {
    let mut cdf = 0.0f32;
    let mut curr = base_noise;
    let base_percent = if base_noise == 1.0 {
        1.0
    } else {
        noise_to_cdf(base_noise)
    };
    while cdf < percent && curr > -1.0 {
        cdf = base_percent - noise_to_cdf(curr);
        curr -= 0.01;
    }
    curr + 0.01
}

struct CaveLayerRuntime {
    region_sampler: FastNoise,
    ranges: Vec<NoiseRange>,
    carvers: Vec<CaveRuntime>,
}
struct CaveRuntime {
    bottom_y: i32,
    top_y: i32,
    surface_cutoff: i32,
    threshold: f32,
    y_adjust: bool,
    f1: f32,
    f2: f32,
    num_gens: usize,
    generators: GeneratorSet,
}
impl CaveLayerRuntime {
    fn new(settings: &Settings, layer: &CaveLayerConfig) -> Option<Self> {
        let mut carvers = Vec::new();
        for c in &layer.carvers {
            if c.spawn_weight == 0 {
                continue;
            }
            carvers.push(CaveRuntime {
                bottom_y: c.bottom_y,
                top_y: c.top_y,
                surface_cutoff: c.surface_cutoff,
                threshold: c.noise.threshold,
                y_adjust: c.noise.y_adjust,
                f1: c.noise.y_adjust_f1,
                f2: c.noise.y_adjust_f2,
                num_gens: c.noise.num_generators.max(0) as usize,
                generators: GeneratorSet::new(
                    settings.seed,
                    &c.noise,
                    c.y_compression,
                    c.xz_compression,
                ),
            });
        }
        if carvers.is_empty() {
            return None;
        }
        let total_weight: i32 = layer
            .carvers
            .iter()
            .filter(|c| c.spawn_weight != 0)
            .map(|c| c.spawn_weight)
            .sum();
        if total_weight <= 0 {
            return None;
        }
        let max_threshold = (layer.spawn_chance * 0.01 * 2.0 - 1.0) as f32;
        let total_length = max_threshold - (-1.0);
        let mut ranges = Vec::new();
        let mut curr = -1.0f32;
        let mut index = 0usize;
        for c in layer.carvers.iter().filter(|c| c.spawn_weight != 0) {
            let len = (c.spawn_weight as f32 / total_weight as f32) * total_length;
            let top = curr + len;
            ranges.push(NoiseRange::new(curr, top, index));
            curr = top;
            index += 1;
        }
        let mut sampler = FastNoise::new((settings.seed as i32).wrapping_add(222));
        sampler.frequency = layer.region_size as f32;
        sampler.noise_type = NoiseType::Cellular;
        sampler.cellular_distance = CellularDistanceFunction::Natural;
        Some(Self {
            region_sampler: sampler,
            ranges,
            carvers,
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn carve_chunk<B: TerrainBlockStates>(
        &self,
        settings: &Settings,
        chunk: &mut TerrainChunk<'_, B>,
        pos: ChunkPos,
        surfaces: &[[i32; 16]; 16],
        liquid_blocks: &[Option<BlockStateId>; 256],
        liquid_altitude: i32,
        replaceable: &BTreeSet<String>,
        aquifer: &mut dyn TerrainAquifer,
        context: &mut SamplerContext,
        registry: &BlockRegistry,
        debug: bool,
        debug_top: i32,
        override_surface: bool,
    ) {
        for sub_x in 0..4 {
            for sub_z in 0..4 {
                let local_start_x = sub_x * 4;
                let local_start_z = sub_z * 4;
                let start_x = pos.x.wrapping_shl(4).wrapping_add(local_start_x);
                let start_z = pos.z.wrapping_shl(4).wrapping_add(local_start_z);
                let mut max_height = i32::MIN;
                if !debug {
                    if !override_surface {
                        for x in local_start_x..local_start_x + 4 {
                            for z in local_start_z..local_start_z + 4 {
                                max_height = max_height.max(surfaces[x as usize][z as usize]);
                            }
                        }
                    }
                    for r in &self.ranges {
                        max_height = max_height.max(self.carvers[r.carver].top_y);
                    }
                }
                if debug {
                    max_height = debug_top;
                }
                let cubes: Vec<_> = self
                    .ranges
                    .iter()
                    .map(|r| {
                        let c = &self.carvers[r.carver];
                        c.generators
                            .interpolate_cube(start_x, start_z, c.bottom_y, max_height)
                    })
                    .collect();
                for off_x in 0..4 {
                    for off_z in 0..4 {
                        let local_x = local_start_x + off_x;
                        let local_z = local_start_z + off_z;
                        let col_x = pos.x.wrapping_shl(4).wrapping_add(local_x);
                        let col_z = pos.z.wrapping_shl(4).wrapping_add(local_z);
                        let surface = surfaces[local_x as usize][local_z as usize];
                        let region_noise =
                            self.region_sampler.get_noise_2d(col_x as f32, col_z as f32);
                        for range in &self.ranges {
                            if !range.contains(region_noise) {
                                continue;
                            }
                            let carver = &self.carvers[range.carver];
                            let top_y = if debug || override_surface {
                                if debug { debug_top } else { carver.top_y }
                            } else {
                                surface.min(carver.top_y)
                            };
                            let column = &cubes[range.carver][off_x as usize][off_z as usize];
                            self.carve_column(
                                settings,
                                chunk,
                                carver,
                                column,
                                col_x,
                                col_z,
                                top_y,
                                liquid_blocks[(local_x * 16 + local_z) as usize],
                                liquid_altitude,
                                replaceable,
                                aquifer,
                                context,
                                registry,
                            );
                            break;
                        }
                    }
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn carve_column<B: TerrainBlockStates>(
        &self,
        settings: &Settings,
        chunk: &mut TerrainChunk<'_, B>,
        carver: &CaveRuntime,
        column: &[Vec<f64>],
        col_x: i32,
        col_z: i32,
        top_y: i32,
        liquid_block: Option<BlockStateId>,
        liquid_altitude: i32,
        replaceable: &BTreeSet<String>,
        aquifer: &mut dyn TerrainAquifer,
        context: &mut SamplerContext,
        registry: &BlockRegistry,
    ) {
        let bottom_y = carver.bottom_y;
        if top_y < bottom_y {
            return;
        }
        let len = (top_y - bottom_y + 1) as usize;
        if column.len() < len {
            return;
        }
        let transition_boundary = top_y - carver.surface_cutoff;
        let thresholds: Vec<f32> = (bottom_y..=top_y)
            .map(|y| {
                let mut threshold = carver.threshold;
                if y >= transition_boundary && top_y != transition_boundary {
                    threshold *= 1.0
                        + 0.3f32 * ((y - transition_boundary) as f32 / (top_y - transition_boundary) as f32);
                }
                threshold
            })
            .collect();
        let mut noises: Vec<Vec<f32>> = column
            .iter()
            .take(len)
            .map(|row| row.iter().map(|&v| v as f32).collect())
            .collect();
        if carver.y_adjust {
            for yi in (0..len).rev() {
                let y = bottom_y + yi as i32;
                let threshold = thresholds[yi];
                let valid = noises[yi].iter().all(|&n| n >= threshold);
                if !valid {
                    continue;
                }
                let noise_block = noises[yi].clone();
                if yi + 1 < len {
                    for i in 0..carver.num_gens.min(noise_block.len()) {
                        noises[yi + 1][i] =
                            (1.0 - carver.f1) * noises[yi + 1][i] + carver.f1 * noise_block[i];
                    }
                }
                if yi + 2 < len {
                    for i in 0..carver.num_gens.min(noise_block.len()) {
                        noises[yi + 2][i] =
                            (1.0 - carver.f2) * noises[yi + 2][i] + carver.f2 * noise_block[i];
                    }
                }
                let _ = y;
            }
        }
        let local_x = col_x & 15;
        let local_z = col_z & 15;
        for y in (bottom_y..=top_y).rev() {
            if y <= liquid_altitude && liquid_block.is_none() {
                break;
            }
            let yi = (y - bottom_y) as usize;
            let threshold = thresholds[yi];
            let dig = noises[yi].iter().all(|&n| n >= threshold);
            if dig {
                carve_block(
                    settings,
                    chunk,
                    registry,
                    col_x,
                    y,
                    col_z,
                    replaceable,
                    liquid_block,
                    liquid_altitude,
                    aquifer,
                    context,
                );
            }
        }
        let _ = (local_x, local_z);
    }
}

struct CavernLayerRuntime {
    region_sampler: FastNoise,
    ranges: Vec<NoiseRange>,
    carvers: Vec<CavernRuntime>,
}
struct CavernRuntime {
    bottom_y: i32,
    top_y: i32,
    threshold: f32,
    floored: bool,
    num_gens: usize,
    generators: GeneratorSet,
}
impl CavernLayerRuntime {
    fn new(settings: &Settings, layer: &CavernLayerConfig) -> Option<Self> {
        let mut carvers = Vec::new();
        for c in &layer.carvers {
            if c.spawn_weight == 0 {
                continue;
            }
            carvers.push(CavernRuntime {
                bottom_y: c.bottom_y,
                top_y: c.top_y,
                threshold: c.noise.threshold,
                floored: c.floored,
                num_gens: c.noise.num_generators.max(0) as usize,
                generators: GeneratorSet::new(
                    settings.seed,
                    &c.noise,
                    c.y_compression,
                    c.xz_compression,
                ),
            });
        }
        let total_weight: i32 = layer
            .carvers
            .iter()
            .filter(|c| c.spawn_weight != 0)
            .map(|c| c.spawn_weight)
            .sum();
        if carvers.is_empty() || total_weight <= 0 {
            return None;
        }
        let spawn_chance = (layer.spawn_chance / 100.0) as f32;
        let total_deadzone = 1.0 - spawn_chance;
        let deadzone = if carvers.len() > 1 {
            total_deadzone / (carvers.len() - 1) as f32
        } else {
            total_deadzone
        };
        let mut ranges = Vec::new();
        let mut curr = -1.0f32;
        let mut index = 0usize;
        for c in layer.carvers.iter().filter(|c| c.spawn_weight != 0) {
            let range_percent =
                (c.spawn_weight as f32 / total_weight as f32) * spawn_chance;
            let top = simplex_noise_offset_by_percent(curr, range_percent);
            ranges.push(NoiseRange::new(curr, top, index));
            curr = simplex_noise_offset_by_percent(top, deadzone);
            index += 1;
        }
        let mut sampler = FastNoise::new((settings.seed as i32).wrapping_add(333));
        sampler.frequency = layer.region_size as f32;
        Some(Self {
            region_sampler: sampler,
            ranges,
            carvers,
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn carve_chunk<B: TerrainBlockStates>(
        &self,
        settings: &Settings,
        chunk: &mut TerrainChunk<'_, B>,
        pos: ChunkPos,
        surfaces: &[[i32; 16]; 16],
        liquid_blocks: &[Option<BlockStateId>; 256],
        liquid_altitude: i32,
        replaceable: &BTreeSet<String>,
        aquifer: &mut dyn TerrainAquifer,
        context: &mut SamplerContext,
        registry: &BlockRegistry,
        debug: bool,
        debug_top: i32,
        override_surface: bool,
    ) {
        for sub_x in 0..4 {
            for sub_z in 0..4 {
                let local_start_x = sub_x * 4;
                let local_start_z = sub_z * 4;
                let start_x = pos.x.wrapping_shl(4).wrapping_add(local_start_x);
                let start_z = pos.z.wrapping_shl(4).wrapping_add(local_start_z);
                let mut max_height = i32::MIN;
                if !debug {
                    if !override_surface {
                        for x in local_start_x..local_start_x + 4 {
                            for z in local_start_z..local_start_z + 4 {
                                max_height = max_height.max(surfaces[x as usize][z as usize]);
                            }
                        }
                    }
                    for r in &self.ranges {
                        max_height = max_height.max(self.carvers[r.carver].top_y);
                    }
                }
                if debug {
                    max_height = debug_top;
                }
                let cubes: Vec<_> = self
                    .ranges
                    .iter()
                    .map(|r| {
                        let c = &self.carvers[r.carver];
                        c.generators
                            .interpolate_cube(start_x, start_z, c.bottom_y, max_height)
                    })
                    .collect();
                for off_x in 0..4 {
                    for off_z in 0..4 {
                        let local_x = local_start_x + off_x;
                        let local_z = local_start_z + off_z;
                        let col_x = pos.x.wrapping_shl(4).wrapping_add(local_x);
                        let col_z = pos.z.wrapping_shl(4).wrapping_add(local_z);
                        let surface = surfaces[local_x as usize][local_z as usize];
                        let region_noise =
                            self.region_sampler.get_noise_2d(col_x as f32, col_z as f32);
                        for range in &self.ranges {
                            if !range.contains(region_noise) {
                                continue;
                            }
                            let carver = &self.carvers[range.carver];
                            let top_y = if debug || override_surface {
                                carver.top_y
                            } else {
                                surface.min(carver.top_y)
                            };
                            let smooth_amp = range.smooth_amp(region_noise);
                            let column = &cubes[range.carver][off_x as usize][off_z as usize];
                            self.carve_column(
                                settings,
                                chunk,
                                carver,
                                column,
                                col_x,
                                col_z,
                                top_y,
                                smooth_amp,
                                liquid_blocks[(local_x * 16 + local_z) as usize],
                                liquid_altitude,
                                replaceable,
                                aquifer,
                                context,
                                registry,
                            );
                            break;
                        }
                    }
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn carve_column<B: TerrainBlockStates>(
        &self,
        settings: &Settings,
        chunk: &mut TerrainChunk<'_, B>,
        carver: &CavernRuntime,
        column: &[Vec<f64>],
        col_x: i32,
        col_z: i32,
        mut top_y: i32,
        smooth_amp: f32,
        liquid_block: Option<BlockStateId>,
        liquid_altitude: i32,
        replaceable: &BTreeSet<String>,
        aquifer: &mut dyn TerrainAquifer,
        context: &mut SamplerContext,
        registry: &BlockRegistry,
    ) {
        let bottom_y = carver.bottom_y;
        top_y -= 2;
        if top_y < bottom_y {
            return;
        }
        let len = (top_y - bottom_y + 1) as usize;
        if column.len() < len {
            return;
        }
        let top_transition_boundary = top_y - 6;
        let mut bottom_transition_boundary = bottom_y + 3;
        if carver.floored {
            bottom_transition_boundary = if bottom_y < liquid_altitude {
                liquid_altitude + 8
            } else {
                bottom_y + 7
            };
        }
        for y in (bottom_y..=top_y).rev() {
            if y <= liquid_altitude && liquid_block.is_none() {
                break;
            }
            let yi = (y - bottom_y) as usize;
            let mut noise = 1.0f32;
            for &n in &column[yi] {
                noise *= n as f32;
            }
            let mut threshold = carver.threshold;
            if y >= top_transition_boundary && top_y != top_transition_boundary {
                threshold *= (y - top_y) as f32 / (top_transition_boundary - top_y) as f32;
            }
            if y < bottom_transition_boundary && bottom_transition_boundary != bottom_y {
                threshold *= (y - bottom_y) as f32 / (bottom_transition_boundary - bottom_y) as f32;
            }
            if smooth_amp < 1.0 {
                threshold *= smooth_amp;
            }
            if noise < threshold {
                carve_block(
                    settings,
                    chunk,
                    registry,
                    col_x,
                    y,
                    col_z,
                    replaceable,
                    liquid_block,
                    liquid_altitude,
                    aquifer,
                    context,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn carve_block<B: TerrainBlockStates>(
    settings: &Settings,
    chunk: &mut TerrainChunk<'_, B>,
    registry: &BlockRegistry,
    x: i32,
    y: i32,
    z: i32,
    replaceable: &BTreeSet<String>,
    liquid_block: Option<BlockStateId>,
    liquid_altitude: i32,
    aquifer: &mut dyn TerrainAquifer,
    context: &mut SamplerContext,
) {
    let state = chunk.block(x, y, z);
    let name = registry.state(state).map(|s| s.name.as_str()).unwrap_or("");
    if !replaceable.contains(name) {
        return;
    }
    if y <= liquid_altitude {
        if let Some(lb) = liquid_block {
            let _ = chunk.set_block_raw(x, y, z, lb);
        }
        return;
    }
    if let Ok(Some(new_state)) = aquifer.compute_substance(context, [x, y, z], 0.0) {
        let _ = chunk.set_block_raw(x, y, z, new_state);
    }
    let _ = settings;
}

/// Better Caves' liquid regions for one chunk, from the worldgen random state.
pub fn liquid_blocks<P: PositionalRandom>(
    root: &P,
    chunk: ChunkPos,
    registry: &BlockRegistry,
) -> ([Option<BlockStateId>; 256], i32)
where
    P::Source: RandomSource,
{
    let mut random = root.from_hash_of("minecraft:liquid_regions");
    let seed = random.next_long();
    let factory = random.fork_positional();
    let mut at = factory.at(BlockPos::new(
        chunk.x.wrapping_shl(4),
        0,
        chunk.z.wrapping_shl(4),
    ));
    let mut sampler = FastNoise::new((seed as i32).wrapping_add(444));
    sampler.frequency = DEFAULT_LIQUID_REGION_SIZE as f32;
    let threshold = simplex_noise_offset_by_percent(-1.0, (DEFAULT_WATER_CHANCE / 100.0) as f32);
    let water = registry.default_state("minecraft:water").unwrap_or(BlockStateId(0));
    let lava = registry.default_state("minecraft:lava").unwrap_or(BlockStateId(0));
    let mut blocks = [None; 256];
    for x in 0..16i32 {
        for z in 0..16i32 {
            let col_x = chunk.x.wrapping_shl(4).wrapping_add(x);
            let col_z = chunk.z.wrapping_shl(4).wrapping_add(z);
            let noise = sampler.get_noise_2d(col_x as f32, col_z as f32);
            let barrier = at.next_float() * 0.005 + 0.05;
            blocks[(x * 16 + z) as usize] = if noise < threshold - barrier {
                Some(water)
            } else if noise < threshold + barrier {
                None
            } else {
                Some(lava)
            };
        }
    }
    (blocks, DEFAULT_LIQUID_ALTITUDE)
}
