//! Built-in first-person body (First Person Model / First Person Body): the engine's own
//! answer to `render_first_person_body`, switched by a client `.smod` through
//! `shulk.render.set_first_person_body`. Same behaviour as selfmonoraque5's MIT
//! first-person-body mod: the own player model shows in first person, the head and what sits
//! at the camera hide, the body moves back along the view, and the model's own arms replace the
//! vanilla first-person hand.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The settings, as the client mod sends them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// How far back the body stands, in blocks.
    pub back: f32,
    /// Show the body while riding.
    pub riding: bool,
    /// Move further back when looking down.
    pub lean_back: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // Off until a client mod asks for it: the hook defaults to no body.
            enabled: false,
            back: 0.25,
            riding: true,
            lean_back: true,
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static BACK: AtomicU32 = AtomicU32::new(0.25_f32.to_bits());
static RIDING: AtomicBool = AtomicBool::new(true);
static LEAN_BACK: AtomicBool = AtomicBool::new(true);
/// Whether the built-in body showed when the frame asked (`render_first_person_body`).
static SHOWN: AtomicBool = AtomicBool::new(false);
/// The body is forced on without a client mod asking (Carry On: its carry pose shows the
/// arms in first person). Set each tick by the window that carries something.
static FORCED: AtomicBool = AtomicBool::new(false);

pub fn set_settings(settings: Settings) {
    let back = if settings.back.is_finite() {
        settings.back.clamp(0.0, 2.0)
    } else {
        0.0
    };
    ENABLED.store(settings.enabled, Ordering::Relaxed);
    BACK.store(back.to_bits(), Ordering::Relaxed);
    RIDING.store(settings.riding, Ordering::Relaxed);
    LEAN_BACK.store(settings.lean_back, Ordering::Relaxed);
}

pub fn current() -> Settings {
    Settings {
        enabled: ENABLED.load(Ordering::Relaxed),
        back: f32::from_bits(BACK.load(Ordering::Relaxed)),
        riding: RIDING.load(Ordering::Relaxed),
        lean_back: LEAN_BACK.load(Ordering::Relaxed),
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Force the first-person body on (Carry On's carry pose shows its arms this way).
pub fn set_forced(forced: bool) {
    FORCED.store(forced, Ordering::Relaxed);
}

pub fn forced() -> bool {
    FORCED.load(Ordering::Relaxed)
}

pub fn set_shown(shown: bool) {
    SHOWN.store(shown, Ordering::Relaxed);
}

/// Whether the vanilla first-person hand is left out: the model's own arms draw on the body.
pub fn cancels_hand() -> bool {
    SHOWN.load(Ordering::Relaxed) && (ENABLED.load(Ordering::Relaxed) || FORCED.load(Ordering::Relaxed))
}

/// Fills `body` for the own first-person model when the built-in feature asks for it.
/// Returns whether the body is shown.
pub fn apply(
    player: &mod_api::EntityRenderState,
    riding: bool,
    body: &mut mod_api::FirstPersonBody,
) -> bool {
    let mut settings = current();
    // Forced (Carry On) without the first-person mod on: only the arms show, at the
    // shoulders, out in front holding the carried thing.
    let arms_only = !settings.enabled && forced();
    if !settings.enabled {
        if !forced() {
            return false;
        }
        settings = Settings {
            enabled: true,
            back: 0.0,
            riding: true,
            lean_back: false,
        };
    }
    let pose = player.living.map(|l| l.pose);
    let upright = matches!(pose, Some(mod_api::Pose::Standing | mod_api::Pose::Crouching));
    let gliding = matches!(pose, Some(mod_api::Pose::FallFlying));
    if !upright || gliding || (riding && !settings.riding) {
        return false;
    }
    let crouching = matches!(pose, Some(mod_api::Pose::Crouching));
    body.show = true;
    let mut back = settings.back;
    if back == 0.0 {
        body.offset = [0.0; 3];
    } else {
        if settings.lean_back {
            back += (player.pitch.max(0.0) / 90.0) * 0.15;
        }
        if crouching {
            back += 0.05;
        }
        // Facing (-sin yaw, 0, cos yaw); back is the opposite.
        let (s, c) = player.yaw.to_radians().sin_cos();
        body.offset = [s * back, 0.0, -c * back];
    }
    body.hidden.hide(mod_api::HumanoidPart::Head);
    body.hide_layer(mod_api::FirstPersonBodyLayer::HeadItem);
    body.hide_layer(mod_api::FirstPersonBodyLayer::Ears);
    body.hide_layer(mod_api::FirstPersonBodyLayer::Cosmetics);
    body.hide_layer(mod_api::FirstPersonBodyLayer::Helmet);
    if arms_only {
        // Only the arms: everything else on the body is left out (a first-person mod
        // that is on itself gets the whole body, as it always does).
        for part in [
            mod_api::HumanoidPart::Hat,
            mod_api::HumanoidPart::Body,
            mod_api::HumanoidPart::Jacket,
            mod_api::HumanoidPart::RightLeg,
            mod_api::HumanoidPart::RightPants,
            mod_api::HumanoidPart::LeftLeg,
            mod_api::HumanoidPart::LeftPants,
        ] {
            body.hidden.hide(part);
        }
        for layer in [
            mod_api::FirstPersonBodyLayer::HeldItems,
            mod_api::FirstPersonBodyLayer::StuckItems,
            mod_api::FirstPersonBodyLayer::Elytra,
            mod_api::FirstPersonBodyLayer::CustomLayers,
        ] {
            body.hide_layer(layer);
        }
    }
    // The model's own arms and held items show; the vanilla first-person hand is cancelled.
    true
}
