//! Built-in Do a Barrel Roll (gyro): elytra flight on the mouse, with the camera banking into
//! turns and rolling all the way around on a held turn. Switched by a client `.smod` through
//! `shulk.render.set_barrel_roll`. Mirrors the MIT gyro mod's flight logic: mouse X turns you
//! (fly where you look), mouse Y pitches through your bank so a pull-up carves; the bank is
//! measured from the heading change each frame and levels out when the turn stops or on ground.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// The game's own look sensitivity: 0.15 degrees per unit of mouse.
const DEG_PER_UNIT: f32 = 0.15;
/// How fast the world levels itself when you stop turning, degrees a second.
const LEVEL_RATE: f32 = 50.0;
/// How fast the world levels itself on the ground, degrees a second.
const GROUND_LEVEL_RATE: f32 = 270.0;

/// The settings a client mod sends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Invert mouse Y in flight (pull up becomes pitch down).
    pub invert_y: bool,
    /// Mouse sensitivity multiplier for flight turning (1 = vanilla look speed).
    pub turn_scale: f32,
    /// How much the world banks per degree turned.
    pub bank_strength: f32,
    /// Largest bank allowed, degrees (0 = unlimited, so a held turn rolls right around).
    pub max_bank: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            invert_y: false,
            turn_scale: 0.5,
            bank_strength: 1.0,
            max_bank: 360.0,
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static INVERT_Y: AtomicBool = AtomicBool::new(false);
/// Whether the camera has crossed straight up/down into the opposite hemisphere (yaw + 180).
static LOOP_FLIPPED: AtomicBool = AtomicBool::new(false);
/// Set by the look handler when the player actually steered left/right this frame, so the
/// frame tick knows to hold the bank instead of levelling it.
static TURN_FRAME: AtomicBool = AtomicBool::new(false);
static TURN_SCALE: AtomicU32 = AtomicU32::new(0.5_f32.to_bits());
static BANK_STRENGTH: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static MAX_BANK: AtomicU32 = AtomicU32::new(360.0_f32.to_bits());

/// Current camera bank, in degrees. Signed: positive is banked right.
static ROLL_DEGREES: AtomicU32 = AtomicU32::new(0);
/// The heading the last frame saw.
static LAST_YAW: AtomicU32 = AtomicU32::new(0);

/// The render camera's yaw in degrees, captured each frame from the view the level is drawn with.
pub static VIEW_YAW: AtomicU32 = AtomicU32::new(0);
/// The render camera's pitch in degrees.
pub static VIEW_PITCH: AtomicU32 = AtomicU32::new(0);
/// Entity id of the camera's own player model: only that avatar locks upright against the roll.
pub static LOCK_MOB: AtomicU32 = AtomicU32::new(u32::MAX);

pub fn set_settings(settings: Settings) {
    let finite = |v: f32, default: f32, lo: f32, hi: f32| {
        if v.is_finite() { v.clamp(lo, hi) } else { default }
    };
    ENABLED.store(settings.enabled, Ordering::Relaxed);
    INVERT_Y.store(settings.invert_y, Ordering::Relaxed);
    TURN_SCALE.store(finite(settings.turn_scale, 0.5, 0.05, 4.0).to_bits(), Ordering::Relaxed);
    BANK_STRENGTH.store(finite(settings.bank_strength, 1.0, 0.0, 10.0).to_bits(), Ordering::Relaxed);
    MAX_BANK.store(finite(settings.max_bank, 360.0, 0.0, 720.0).to_bits(), Ordering::Relaxed);
}

pub fn current() -> Settings {
    Settings {
        enabled: ENABLED.load(Ordering::Relaxed),
        invert_y: INVERT_Y.load(Ordering::Relaxed),
        turn_scale: f32::from_bits(TURN_SCALE.load(Ordering::Relaxed)),
        bank_strength: f32::from_bits(BANK_STRENGTH.load(Ordering::Relaxed)),
        max_bank: f32::from_bits(MAX_BANK.load(Ordering::Relaxed)),
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// True while pitched past straight up/down (the yaw has been turned 180° for the loop).
pub fn loop_flipped() -> bool {
    LOOP_FLIPPED.load(Ordering::Relaxed)
}

pub fn set_loop_flipped(flipped: bool) {
    LOOP_FLIPPED.store(flipped, Ordering::Relaxed);
}

/// The horizontal look input in degrees, scaled by the turn speed setting.
pub fn yaw_input_degrees(xo: f64, turn_scale: f32) -> f32 {
    let scale = if turn_scale.is_finite() { turn_scale } else { 1.0 };
    (xo as f32) * DEG_PER_UNIT * scale
}

/// Add to the turn bank (only follows steering input; pitching/carving and loop flips do
/// not feed back into it, so a loop always comes out upright).
pub fn add_bank(deg: f32) {
    set_bank(get_bank() + deg);
}

/// The look handler saw steering input this frame.
pub fn note_turn_input() {
    TURN_FRAME.store(true, Ordering::Relaxed);
}

/// Camera roll: the turn bank plus a half turn while looped past straight up/down (so the
/// inverted view keeps flying the loop the same way instead of falling back into the pole).
pub fn get_roll() -> f32 {
    let bank = get_bank();
    let total = if loop_flipped() { bank + 180.0 } else { bank };
    wrap_degrees(total)
}

/// Bank only (what levels out when the turn stops).
fn get_bank() -> f32 {
    f32::from_bits(ROLL_DEGREES.load(Ordering::Relaxed))
}

fn set_bank(deg: f32) {
    ROLL_DEGREES.store(wrap_degrees(deg).to_bits(), Ordering::Relaxed);
}

fn wrap_degrees(deg: f32) -> f32 {
    ((deg + 180.0).rem_euclid(360.0)) - 180.0
}

pub fn set_roll(deg: f32) {
    set_bank(deg);
}

pub fn add_roll(deg: f32) {
    set_bank(get_bank() + deg);
}

/// Flip the view over for crossing straight up/down (pitch past ±90). Does not touch the
/// bank, so the bank keeps levelling independently of the loop's inverted orientation.
pub fn flip_roll() {
    set_loop_flipped(!loop_flipped());
}

pub fn get_last_yaw() -> f32 {
    f32::from_bits(LAST_YAW.load(Ordering::Relaxed))
}

pub fn set_last_yaw(yaw: f32) {
    LAST_YAW.store(yaw.to_bits(), Ordering::Relaxed);
}

pub fn set_view(yaw: f32, pitch: f32) {
    VIEW_YAW.store(yaw.to_bits(), Ordering::Relaxed);
    VIEW_PITCH.store(pitch.to_bits(), Ordering::Relaxed);
}

pub fn get_view() -> (f32, f32) {
    (
        f32::from_bits(VIEW_YAW.load(Ordering::Relaxed)),
        f32::from_bits(VIEW_PITCH.load(Ordering::Relaxed)),
    )
}

pub fn set_lock_mob(id: u32) {
    LOCK_MOB.store(id, Ordering::Relaxed);
}

pub fn get_lock_mob() -> u32 {
    LOCK_MOB.load(Ordering::Relaxed)
}

/// Transform mouse movement `(xo, yo)` into flight updates while gliding:
/// - `xo` turns you (yaw), at the game's own look sensitivity.
/// - `yo` pitches you, in body coordinates, so a banked pull-up carves a turn.
/// Returns `(pitch_delta, yaw_delta)`.
pub fn calculate_flight_turn(
    xo: f64,
    yo: f64,
    current_roll: f32,
    invert_y: bool,
    turn_scale: f32,
) -> (f32, f32) {
    let scale = if turn_scale.is_finite() { turn_scale } else { 1.0 };
    let yaw_input = yaw_input_degrees(xo, turn_scale);
    let mut pitch_input = (yo as f32) * DEG_PER_UNIT * scale;
    if invert_y {
        pitch_input = -pitch_input;
    }
    let phi = current_roll.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let pitch_delta = pitch_input * cos_phi;
    let carve_yaw = -pitch_input * sin_phi;
    (pitch_delta, yaw_input + carve_yaw)
}

/// Advance the flight state per frame: the world banks into the turn, and levels itself when
/// you stop turning (or when not gliding). Returns the current bank in degrees.
pub fn tick(gliding: bool, elapsed: Duration, yaw: f32) -> f32 {
    if !enabled() {
        // Drop any bank when the mod is off so turning it on later starts level.
        if get_roll() != 0.0 {
            set_roll(0.0);
        }
        set_last_yaw(yaw);
        set_loop_flipped(false);
        TURN_FRAME.store(false, Ordering::Relaxed);
        return 0.0;
    }
    let dt = elapsed.as_secs_f32().clamp(0.0, 0.5);
    set_last_yaw(yaw);
    let turning = TURN_FRAME.swap(false, Ordering::Relaxed);

    let settings = current();
    if gliding {
        if turning {
            let mut roll = get_bank();
            if settings.max_bank > 0.0 && settings.max_bank < 180.0 {
                roll = roll.clamp(-settings.max_bank, settings.max_bank);
            }
            set_bank(roll);
        } else {
            // Level the whole camera roll (bank + any loop inversion) to upright, always the
            // short way around from the wrapped angle (so 350° rolls +10°, not -350°).
            let total = get_roll();
            let step = LEVEL_RATE * dt;
            let new_total = if total.abs() <= step {
                0.0
            } else {
                total - total.signum() * step
            };
            if loop_flipped() {
                if new_total.abs() < 0.001 {
                    // Fully upright: drop the loop inversion and its half-turn bank offset.
                    set_loop_flipped(false);
                    set_bank(0.0);
                } else {
                    set_bank(wrap_degrees(new_total - 180.0));
                }
            } else {
                set_bank(new_total);
            }
        }
    } else {
        set_loop_flipped(false);
        TURN_FRAME.store(false, Ordering::Relaxed);
        let mut roll = get_bank();
        let step = GROUND_LEVEL_RATE * dt;
        if roll.abs() <= step {
            roll = 0.0;
        } else {
            roll -= roll.signum() * step;
        }
        set_bank(roll);
    }
    get_roll()
}
