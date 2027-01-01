//! Elytra Contrails: two ribbon trails from the wingtips of a gliding player (elytra), and
//! optionally the paraglider's canopy tips when the Paraglider mod is flying. Switched and
//! shaped by a client `.smod` through `shulk.render.set_contrails`. Trail mechanics follow
//! Elytra Contrails by dbrighthd (MPL-2.0) / OrangeRosee's Horizon port.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use glam::{DVec3, Mat4, Vec3};
use horizon_client_render::gfx::TRANSLUCENT_PARTICLE_OVERLAY;
use horizon_client_render::hud::Rect;
use horizon_client_render::mesher::{BRIGHT, Vertex};

use crate::mobs::Mob;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub elytra: bool,
    pub paraglider: bool,
    /// Trail half-width or full width in blocks; use as half width for the ribbon.
    pub width: f32,
    /// Trail lifetime in seconds.
    pub lifetime: f32,
    pub opacity: f32,
    pub glow: bool,
    pub rainbow: bool,
    /// RGB 0..1 when not rainbow.
    pub color: [f32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            elytra: true,
            paraglider: true,
            width: 0.08,
            lifetime: 2.5,
            opacity: 0.85,
            glow: false,
            rainbow: false,
            color: [1.0, 1.0, 1.0],
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static ELYTRA: AtomicBool = AtomicBool::new(true);
static PARAGLIDER: AtomicBool = AtomicBool::new(true);
static GLOW: AtomicBool = AtomicBool::new(false);
static RAINBOW: AtomicBool = AtomicBool::new(false);
static WIDTH: AtomicU32 = AtomicU32::new(0.08_f32.to_bits());
static LIFETIME: AtomicU32 = AtomicU32::new(2.5_f32.to_bits());
static OPACITY: AtomicU32 = AtomicU32::new(0.85_f32.to_bits());
static COLOR: AtomicU32 = AtomicU32::new(0x00FF_FFFF); // packed 0xRRGGBB

pub fn set_settings(s: Settings) {
    let finite = |v: f32, d: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
    ENABLED.store(s.enabled, Ordering::Relaxed);
    ELYTRA.store(s.elytra, Ordering::Relaxed);
    PARAGLIDER.store(s.paraglider, Ordering::Relaxed);
    GLOW.store(s.glow, Ordering::Relaxed);
    RAINBOW.store(s.rainbow, Ordering::Relaxed);
    WIDTH.store(finite(s.width, 0.08, 0.005, 2.0).to_bits(), Ordering::Relaxed);
    LIFETIME.store(finite(s.lifetime, 2.5, 0.2, 30.0).to_bits(), Ordering::Relaxed);
    OPACITY.store(finite(s.opacity, 0.85, 0.0, 1.0).to_bits(), Ordering::Relaxed);
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let packed = (c(s.color[0]) << 16) | (c(s.color[1]) << 8) | c(s.color[2]);
    COLOR.store(packed, Ordering::Relaxed);
    if !s.enabled {
        clear();
    }
}

pub fn current() -> Settings {
    let c = COLOR.load(Ordering::Relaxed);
    Settings {
        enabled: ENABLED.load(Ordering::Relaxed),
        elytra: ELYTRA.load(Ordering::Relaxed),
        paraglider: PARAGLIDER.load(Ordering::Relaxed),
        width: f32::from_bits(WIDTH.load(Ordering::Relaxed)),
        lifetime: f32::from_bits(LIFETIME.load(Ordering::Relaxed)),
        opacity: f32::from_bits(OPACITY.load(Ordering::Relaxed)),
        glow: GLOW.load(Ordering::Relaxed),
        rainbow: RAINBOW.load(Ordering::Relaxed),
        color: [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
        ],
    }
}

pub fn active() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// One wingtip this frame: key is `(entity id, source, side)` with source 0 = elytra,
/// 1 = paraglider and side 0 = left, 1 = right.
#[derive(Clone, Copy, Debug)]
pub struct Emitter {
    pub id: u32,
    pub source: u8,
    pub side: u8,
    pub pos: [f64; 3],
}

#[derive(Clone, Copy)]
struct Point {
    pos: [f64; 3],
    time: f64,
}

#[derive(Default)]
struct State {
    clock: f64,
    real: Option<Instant>,
    trails: HashMap<(u32, u8, u8), Vec<Point>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(State::default);
    f(state)
}

pub fn clear() {
    with_state(|s| {
        s.trails.clear();
        s.real = None;
    });
}

/// Both elytra wingtips of `m` in world space at `partial`, following the rendered wing pose.
/// Uses the same `base_transform` the avatar draws with (camera offset + Do a Barrel Roll's
/// upright-when-screen-rolled correction), so the tips stay on the wings while spinning.
pub fn elytra_tips(m: &Mob, partial: f32, camera: DVec3) -> [[f64; 3]; 2] {
    let base = crate::mobs::render::base_transform(m, partial, camera)
        * Mat4::from_translation(Vec3::new(0.0, 0.0, 0.125));
    let wings = m.extra.elytra.angles(partial);
    [true, false].map(|left| {
        let tip_side = if left { -1.0 } else { 1.0 };
        let pivot_side = if left { 1.0 } else { -1.0 };
        let pivot = Vec3::new(
            pivot_side * 5.0 / 16.0,
            if m.extra.crouching { 3.0 / 16.0 } else { 0.0 },
            0.0,
        );
        let part = Mat4::from_translation(pivot)
            * Mat4::from_rotation_z(pivot_side * wings[2])
            * Mat4::from_rotation_y(pivot_side * wings[1])
            * Mat4::from_rotation_x(wings[0]);
        let local = Vec3::new(tip_side * 11.0 / 16.0, 21.0 / 16.0, 3.0 / 16.0);
        let p = (base * part).transform_point3(local);
        [
            camera.x + f64::from(p.x),
            camera.y + f64::from(p.y),
            camera.z + f64::from(p.z),
        ]
    })
}

/// The two canopy tips of a held paraglider above the player's raised hands, in world space.
/// Model-space y is negative up after the avatar's flip, so -0.733125 lands about 2.23 blocks over
/// the feet, 9.2 pixels inward from the centre (canopy tips inside the wing edges).
pub fn paraglider_tips(m: &Mob, partial: f32, camera: DVec3) -> [[f64; 3]; 2] {
    let base = crate::mobs::render::base_transform(m, partial, camera);
    [-1.0f32, 1.0].map(|side| {
        let local = Vec3::new(side * 0.575, -0.733125, 0.15);
        let p = base.transform_point3(local);
        [
            camera.x + f64::from(p.x),
            camera.y + f64::from(p.y),
            camera.z + f64::from(p.z),
        ]
    })
}

fn wrap_hue(h: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = h - h.floor();
    let (r, g, b) = match h.floor() as i32 {
        0 => (1.0, f, 0.0),
        1 => (1.0 - f, 1.0, 0.0),
        2 => (0.0, 1.0, f),
        3 => (0.0, 1.0 - f, 1.0),
        4 => (f, 0.0, 1.0),
        _ => (1.0, 0.0, 1.0 - f),
    };
    [r, g, b]
}

fn pack_color(rgb: [f32; 3], alpha: f32) -> u32 {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (c(alpha) << 24) | (c(rgb[2]) << 16) | (c(rgb[1]) << 8) | c(rgb[0])
}

/// Record this frame's wingtips, prune expired trail points and append the ribbon quads to
/// the entity vertex stream (camera-relative coordinates, like every entity vertex).
pub fn frame(
    camera: DVec3,
    _alpha: f32,
    emitters: &[Emitter],
    sprite: Rect,
    settings: &Settings,
    out: &mut Vec<Vertex>,
) {
    if !settings.enabled {
        clear();
        return;
    }
    let now = Instant::now();
    with_state(|state| {
        let dt = state.real.map_or(0.0, |prev| now.duration_since(prev).as_secs_f64());
        state.real = Some(now);
        let dt = dt.clamp(0.0, 0.25);
        state.clock += dt;
        let clock = state.clock;
        let lifetime = f64::from(settings.lifetime);

        // Record active tips (sample at ~80 Hz or when moved enough, so a hovering player does
        // not pile duplicate points on one spot).
        let mut active: Vec<(u32, u8, u8)> = Vec::with_capacity(emitters.len());
        for e in emitters {
            if (e.source == 0 && !settings.elytra) || (e.source == 1 && !settings.paraglider) {
                continue;
            }
            let key = (e.id, e.source, e.side);
            active.push(key);
            let trail = state.trails.entry(key).or_default();
            let add = match trail.last() {
                None => true,
                Some(last) => {
                    let dx = e.pos[0] - last.pos[0];
                    let dy = e.pos[1] - last.pos[1];
                    let dz = e.pos[2] - last.pos[2];
                    let moved = (dx * dx + dy * dy + dz * dz).sqrt();
                    moved > 0.004 || clock - last.time > 1.0 / 80.0
                }
            };
            if add {
                trail.push(Point { pos: e.pos, time: clock });
            }
            let cutoff = clock - lifetime;
            let first_live = trail.iter().position(|p| p.time >= cutoff).unwrap_or(trail.len());
            if first_live > 0 {
                trail.drain(..first_live);
            }
            // Keep the storage bounded even at low frame rates.
            let cap = (lifetime * 90.0).ceil() as usize + 8;
            if trail.len() > cap {
                let remove = trail.len() - cap;
                trail.drain(..remove);
            }
        }
        state.trails.retain(|key, trail| {
            trail.retain(|p| clock - p.time <= lifetime);
            active.contains(key) || !trail.is_empty()
        });

        let width = f64::from(settings.width) * 0.5;
        let opacity = f64::from(settings.opacity);
        let layer_base = TRANSLUCENT_PARTICLE_OVERLAY
            | if settings.glow { u32::from(BRIGHT) << 16 } else { 0 };
        let v_mid = (sprite.v0 + sprite.v1) * 0.5;
        let light = 240 | (240 << 8);
        let base_rgb = if settings.rainbow {
            wrap_hue((clock as f32) * 0.12)
        } else {
            settings.color
        };
        // Draw oldest first; clips to the current tip so the ribbon meets the wing.
        for (&(id, source, side), trail) in &state.trails {
            if (source == 0 && !settings.elytra) || (source == 1 && !settings.paraglider) {
                continue;
            }
            if trail.len() < 2 {
                continue;
            }
            let tip = emitters
                .iter()
                .find(|e| e.id == id && e.source == source && e.side == side)
                .map(|e| e.pos);
            let mut pts: Vec<Point> = trail.clone();
            if let Some(tip) = tip
                && pts.last().is_some_and(|p| {
                    let d = [tip[0] - p.pos[0], tip[1] - p.pos[1], tip[2] - p.pos[2]];
                    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > 0.005
                })
            {
                pts.push(Point { pos: tip, time: clock });
            }
            for i in 0..pts.len() - 1 {
                let (a, b) = (DVec3::from_array(pts[i].pos), DVec3::from_array(pts[i + 1].pos));
                let age = (clock - pts[i].time).max(0.0) / lifetime;
                let age_b = (clock - pts[i + 1].time).max(0.0) / lifetime;
                let fade = |t: f64| (1.0 - t).clamp(0.0, 1.0).powf(0.6);
                let alpha_a = opacity * fade(age);
                let alpha_b = opacity * fade(age_b);
                if alpha_a <= 0.01 && alpha_b <= 0.01 {
                    continue;
                }
                let ta = pts[i.saturating_sub(1)].pos;
                let tb = pts[(i + 2).min(pts.len() - 1)].pos;
                let tangent = (DVec3::from_array(tb) - DVec3::from_array(ta)).normalize_or_zero();
                let center = (a + b) * 0.5;
                let to_cam = (camera - center).normalize_or_zero();
                let mut side_vec = tangent.cross(to_cam);
                if side_vec.length_squared() < 1e-6 {
                    side_vec = tangent.cross(DVec3::Y);
                    if side_vec.length_squared() < 1e-6 {
                        side_vec = tangent.cross(DVec3::X);
                    }
                }
                let side_vec = side_vec.normalize_or_zero();
                let w_a = width * (0.45 + 0.55 * fade(age));
                let w_b = width * (0.45 + 0.55 * fade(age_b));
                let sa = side_vec * w_a;
                let sb = side_vec * w_b;
                let ca = (a - camera).as_vec3();
                let cb = (b - camera).as_vec3();
                let sa = sa.as_vec3();
                let sb = sb.as_vec3();
                let rgb = if settings.rainbow {
                    wrap_hue((clock as f32) * 0.12 + side as f32 * 0.03)
                } else {
                    base_rgb
                };
                let va = Vertex {
                    pos: (ca + sa).to_array(),
                    uv: [sprite.u1, v_mid],
                    layer: layer_base,
                    color: pack_color(rgb, alpha_a as f32),
                    light,
                    normal: [0; 4],
                    glint_uv: [0.0, 0.0],
                };
                let vb = Vertex {
                    pos: (cb + sb).to_array(),
                    uv: [sprite.u1, v_mid],
                    layer: layer_base,
                    color: pack_color(rgb, alpha_b as f32),
                    light,
                    normal: [0; 4],
                    glint_uv: [0.0, 0.0],
                };
                let vc = Vertex {
                    pos: (cb - sb).to_array(),
                    uv: [sprite.u0, v_mid],
                    layer: layer_base,
                    color: pack_color(rgb, alpha_b as f32),
                    light,
                    normal: [0; 4],
                    glint_uv: [0.0, 0.0],
                };
                let vd = Vertex {
                    pos: (ca - sa).to_array(),
                    uv: [sprite.u0, v_mid],
                    layer: layer_base,
                    color: pack_color(rgb, alpha_a as f32),
                    light,
                    normal: [0; 4],
                    glint_uv: [0.0, 0.0],
                };
                out.extend_from_slice(&[va, vb, vc, vd]);
            }
        }
    });
}
