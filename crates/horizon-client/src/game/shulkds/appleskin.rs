//! Built-in AppleSkin: saturation/exhaustion on the hunger bar, held-food prediction,
//! estimated health restoration and food values in item tooltips. Switched by the
//! `appleskin` client `.smod` through `shulk.render.set_appleskin`.
//!
//! Feature set and behaviour follow squeek502's AppleSkin (The Unlicense); the saturation
//! icon grids are transcribed from Jorungandr's `appleskin_hzn` Horizon port (MIT).
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use horizon_client::hud_layout::{Blend, GuiDraw, HealthInputs};
use horizon_client::items::{ItemInfo, ItemStack};

use super::Game;

/// `GuiDraw` colours are ARGB (`hud_layout::abgr` converts them for the batch).
const fn argb(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub saturation: bool,
    pub tooltip: bool,
    pub held_food: bool,
    pub offhand: bool,
    pub exhaustion: bool,
    pub health: bool,
    pub animations: bool,
    pub flash_alpha: f32,
    pub color: [f32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            saturation: true,
            tooltip: true,
            held_food: true,
            offhand: true,
            exhaustion: true,
            health: true,
            animations: true,
            flash_alpha: 0.65,
            color: [1.0, 0.85, 0.0],
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static SATURATION: AtomicBool = AtomicBool::new(true);
static TOOLTIP: AtomicBool = AtomicBool::new(true);
static HELD_FOOD: AtomicBool = AtomicBool::new(true);
static OFFHAND: AtomicBool = AtomicBool::new(true);
static EXHAUSTION: AtomicBool = AtomicBool::new(true);
static HEALTH: AtomicBool = AtomicBool::new(true);
static ANIMATIONS: AtomicBool = AtomicBool::new(true);
static FLASH_ALPHA: AtomicU32 = AtomicU32::new(0.65_f32.to_bits());
static COLOR: AtomicU32 = AtomicU32::new(0x00FF_D900); // packed 0xRRGGBB

pub fn set_settings(s: Settings) {
    let flash = if s.flash_alpha.is_finite() {
        s.flash_alpha.clamp(0.0, 1.0)
    } else {
        0.65
    };
    ENABLED.store(s.enabled, Ordering::Relaxed);
    SATURATION.store(s.saturation, Ordering::Relaxed);
    TOOLTIP.store(s.tooltip, Ordering::Relaxed);
    HELD_FOOD.store(s.held_food, Ordering::Relaxed);
    OFFHAND.store(s.offhand, Ordering::Relaxed);
    EXHAUSTION.store(s.exhaustion, Ordering::Relaxed);
    HEALTH.store(s.health, Ordering::Relaxed);
    ANIMATIONS.store(s.animations, Ordering::Relaxed);
    FLASH_ALPHA.store(flash.to_bits(), Ordering::Relaxed);
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLOR.store(
        (c(s.color[0]) << 16) | (c(s.color[1]) << 8) | c(s.color[2]),
        Ordering::Relaxed,
    );
}

pub fn current() -> Settings {
    let packed = COLOR.load(Ordering::Relaxed);
    Settings {
        enabled: ENABLED.load(Ordering::Relaxed),
        saturation: SATURATION.load(Ordering::Relaxed),
        tooltip: TOOLTIP.load(Ordering::Relaxed),
        held_food: HELD_FOOD.load(Ordering::Relaxed),
        offhand: OFFHAND.load(Ordering::Relaxed),
        exhaustion: EXHAUSTION.load(Ordering::Relaxed),
        health: HEALTH.load(Ordering::Relaxed),
        animations: ANIMATIONS.load(Ordering::Relaxed),
        flash_alpha: f32::from_bits(FLASH_ALPHA.load(Ordering::Relaxed)),
        color: [
            ((packed >> 16) & 0xFF) as f32 / 255.0,
            ((packed >> 8) & 0xFF) as f32 / 255.0,
            (packed & 0xFF) as f32 / 255.0,
        ],
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Four 9x9 saturation icons, from a bare bone to a full drumstick (AppleSkin icons.png).
const SATURATION_ICONS: [[&str; 9]; 4] = [
    [
        ".........", ".........", ".........", ".........", "......a..", "......a..",
        ".....b.aa", "......b.a", "......bb.",
    ],
    [
        "...c.....", "....d....", ".....a...", "......a..", "......a..", "......a..",
        "....bb.aa", "......b.a", "......bb.",
    ],
    [
        "..cc.....", "....d....", ".....a...", "......a..", "......a..", "..b...a..",
        "...bbb.aa", "......b.a", "......bb.",
    ],
    [
        "..cc.....", ".d..d....", "a....a...", "a.....a..", ".b....a..", "..b...a..",
        "...bbb.aa", "......b.a", "......bb.",
    ],
];

fn palette_argb(ch: u8, alpha: u8, color: [f32; 3]) -> Option<u32> {
    let base = [
        (color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];
    let darken = |f: f32| -> [u8; 3] {
        [
            (base[0] as f32 * f).round() as u8,
            (base[1] as f32 * f).round() as u8,
            (base[2] as f32 * f).round() as u8,
        ]
    };
    let lighten = |f: f32| -> [u8; 3] {
        [
            (base[0] as f32 + (255.0 - base[0] as f32) * f).round() as u8,
            (base[1] as f32 + (255.0 - base[1] as f32) * f).round() as u8,
            (base[2] as f32 + (255.0 - base[2] as f32) * f).round() as u8,
        ]
    };
    let rgb = match ch {
        b'a' => base,
        b'b' => darken(0.82),
        b'c' => lighten(0.45),
        b'd' => lighten(0.30),
        b'e' => [10, 10, 10],
        b'f' => [224, 23, 0],
        b'g' => [251, 25, 0],
        b'h' => [171, 18, 0],
        b'i' => [155, 17, 0],
        b'j' => [40, 40, 40],
        _ => return None,
    };
    Some(argb(rgb[0], rgb[1], rgb[2], alpha))
}

fn saturation_frame(share: f32) -> usize {
    if share >= 1.0 {
        3
    } else if share > 0.5 {
        2
    } else if share > 0.25 {
        1
    } else {
        0
    }
}

/// `(icon index, frame)` right-to-left for the given saturation (0..20 points).
fn saturation_icons(saturation: f32) -> Vec<(usize, usize)> {
    if !saturation.is_finite() {
        return Vec::new();
    }
    let s = saturation.clamp(0.0, 20.0) / 2.0;
    (0..s.ceil() as usize)
        .map(|i| (i, saturation_frame(s - i as f32)))
        .collect()
}

fn draw_saturation_icon(
    out: &mut Vec<GuiDraw>,
    (x, y): (i32, i32),
    frame: usize,
    alpha: u8,
    base_color: [f32; 3],
) {
    for (row, line) in SATURATION_ICONS[frame].iter().enumerate() {
        for (col, ch) in line.bytes().enumerate() {
            if let Some(color) = palette_argb(ch, alpha, base_color) {
                let cx = x + col as i32;
                let cy = y + row as i32;
                out.push(GuiDraw::Fill {
                    x0: cx,
                    y0: cy,
                    x1: cx + 1,
                    y1: cy + 1,
                    color,
                });
            }
        }
    }
}

fn sprite(name: &'static str, (x, y): (i32, i32), alpha: u8) -> GuiDraw {
    GuiDraw::Sprite {
        sprite: Cow::Borrowed(name),
        x,
        y,
        w: 9,
        h: 9,
        region: None,
        color: argb(255, 255, 255, alpha),
        blend: Blend::Textured,
    }
}

/// The ten hunger-icon positions, rightmost first, as vanilla laid them out this frame.
fn food_slots(health_draws: &[GuiDraw]) -> Vec<(i32, i32)> {
    let mut slots: Vec<(i32, i32)> = health_draws
        .iter()
        .filter_map(|d| match d {
            GuiDraw::Sprite { sprite, x, y, .. } if sprite.starts_with("hud/food_empty") => {
                Some((*x, *y))
            }
            _ => None,
        })
        .collect();
    slots.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    slots
}

/// The heart containers bottom row first, left to right (index 0 = bottom-left).
fn heart_slots(health_draws: &[GuiDraw], max_hearts: usize) -> Vec<(i32, i32)> {
    let mut slots: Vec<(i32, i32)> = health_draws
        .iter()
        .filter_map(|d| match d {
            GuiDraw::Sprite { sprite, x, y, .. }
                if sprite.starts_with("hud/heart/container") =>
            {
                Some((*x, *y))
            }
            _ => None,
        })
        .collect();
    slots.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    slots.truncate(max_hearts);
    slots
}

/// AppleSkin's flashing alpha: a triangle wave between -0.5 and 1.5 advancing 0.125 per tick.
fn flash_alpha(tick: i32, max_alpha: f32, animations: bool) -> f32 {
    if !animations {
        return max_alpha.clamp(0.0, 1.0);
    }
    let p = (tick.rem_euclid(32) + 4) % 32;
    let unclamped = if p < 16 {
        -0.5 + p as f32 * 0.125
    } else {
        1.5 - (p - 16) as f32 * 0.125
    };
    unclamped.clamp(0.0, 1.0) * max_alpha.clamp(0.0, 1.0)
}

pub const MAX_EXHAUSTION: f32 = 4.0;
const REGEN_EXHAUSTION_INCREMENT: f32 = 6.0;

/// AppleSkin `FoodHelper.getEstimatedHealthIncrement`: health natural regeneration restores
/// from the food level, saturation and exhaustion after eating.
pub fn estimated_health_increment(
    mut food_level: i32,
    mut saturation_level: f32,
    mut exhaustion_level: f32,
) -> f32 {
    if !exhaustion_level.is_finite() || !saturation_level.is_finite() {
        return 0.0;
    }
    let mut health = 0.0;
    let mut guard = 0;
    while food_level >= 18 && guard < 10_000 {
        guard += 1;
        while exhaustion_level > MAX_EXHAUSTION {
            exhaustion_level -= MAX_EXHAUSTION;
            if saturation_level > 0.0 {
                saturation_level = (saturation_level - 1.0).max(0.0);
            } else {
                food_level -= 1;
            }
        }
        if food_level >= 20 && saturation_level > f32::MIN_POSITIVE {
            let limited = saturation_level.min(REGEN_EXHAUSTION_INCREMENT);
            let until_above = f32::from_bits(MAX_EXHAUSTION.to_bits() + 1) - exhaustion_level;
            let iters = ((until_above / limited).ceil() as i32).max(1);
            health += (limited / REGEN_EXHAUSTION_INCREMENT) * iters as f32;
            exhaustion_level += limited * iters as f32;
        } else if food_level >= 18 {
            health += 1.0;
            exhaustion_level += REGEN_EXHAUSTION_INCREMENT;
        }
    }
    health
}

#[derive(Clone, Copy, Debug)]
pub struct HeldFood {
    pub nutrition: i32,
    pub saturation: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HealthFlags {
    pub poison: bool,
    pub wither: bool,
    pub regeneration: bool,
    pub peaceful: bool,
    pub natural_regeneration: bool,
}

/// Build the underlay (behind the hunger icons) and overlay (on top of the health rows)
/// draw calls for AppleSkin. Positions come from the vanilla layout's own sprites, so the
/// overlay follows the normal HUD, the dual-screen top-corner HUD and the wobble animation.
pub fn hud_draws(
    inputs: &HealthInputs,
    health_draws: &[GuiDraw],
    exhaustion: f32,
    held: Option<HeldFood>,
    flags: HealthFlags,
) -> (Vec<GuiDraw>, Vec<GuiDraw>) {
    let settings = current();
    let mut under = Vec::new();
    let mut over = Vec::new();
    if !settings.enabled {
        return (under, over);
    }
    let food_slots = food_slots(health_draws);
    let (empty_sprite, half_sprite, full_sprite) = if inputs.hunger {
        (
            "hud/food_empty_hunger",
            "hud/food_half_hunger",
            "hud/food_full_hunger",
        )
    } else {
        ("hud/food_empty", "hud/food_half", "hud/food_full")
    };

    // Exhaustion underlay: a translucent bar behind the hunger row, growing from the right.
    if settings.exhaustion
        && let (Some(&(right_x, right_y)), Some(&(left_x, _))) =
            (food_slots.first(), food_slots.last())
    {
        let ratio = (exhaustion / MAX_EXHAUSTION).clamp(0.0, 1.0);
        let width = (ratio * 81.0).round() as i32;
        if width > 0 {
            // AppleSkin's exhaustion strip is a 1px checkerboard of dark 40,40,40 cells
            // (icons.png rows 18..26), aligned to the right edge of the hunger bar.
            let start_col = 81 - width;
            for k in 0..width {
                let tex_col = start_col + k;
                let sx = right_x + 9 - width + k;
                for row in 0..9 {
                    if (tex_col + row) % 2 != 0 {
                        under.push(GuiDraw::Fill {
                            x0: sx,
                            y0: right_y + row,
                            x1: sx + 1,
                            y1: right_y + row + 1,
                            color: argb(40, 40, 40, 191),
                        });
                    }
                }
            }
        }
        let _ = left_x;
    }

    // Current saturation on the hunger bar.
    if settings.saturation {
        for (i, frame) in saturation_icons(inputs.saturation) {
            if let Some(&pos) = food_slots.get(i) {
                draw_saturation_icon(&mut over, pos, frame, 255, settings.color);
            }
        }
    }

    let Some(held) = held else {
        return (under, over);
    };
    let flash = flash_alpha(inputs.tick, settings.flash_alpha, settings.animations);
    let flash_a = (flash * 255.0).round().clamp(0.0, 255.0) as u8;
    let faint_a = (flash * 0.25 * 255.0).round().clamp(0.0, 255.0) as u8;

    // Held food: predicted hunger + saturation gain (and saturation gain overlay).
    if settings.held_food && held.nutrition > 0 {
        let modified_food = (inputs.food + held.nutrition).clamp(0, 20);
        if modified_food > inputs.food {
            let start = (inputs.food / 2).max(0) as usize;
            let end = ((modified_food as f32) / 2.0).ceil() as usize;
            for i in start..end {
                let Some(&pos) = food_slots.get(i) else {
                    continue;
                };
                over.push(sprite(empty_sprite, pos, faint_a));
                let is_half = i * 2 + 1 == modified_food as usize;
                over.push(sprite(
                    if is_half { half_sprite } else { full_sprite },
                    pos,
                    flash_a,
                ));
            }
        }
        if settings.saturation {
            let new_food = inputs.food as f32 + held.nutrition as f32;
            let new_sat = inputs.saturation + held.saturation;
            let gained = if new_sat > new_food {
                new_food - inputs.saturation
            } else {
                held.saturation
            };
            if gained > 0.0 {
                let modified_sat = (inputs.saturation + gained).clamp(0.0, 20.0);
                let start = (inputs.saturation / 2.0).max(0.0).floor() as usize;
                let end = (modified_sat / 2.0).ceil() as usize;
                for i in start..end {
                    if let Some(&pos) = food_slots.get(i) {
                        let share = (modified_sat / 2.0) - i as f32;
                        draw_saturation_icon(
                            &mut over,
                            pos,
                            saturation_frame(share),
                            flash_a,
                            settings.color,
                        );
                    }
                }
            }
        }
    }

    // Estimated health restored on the health bar.
    if settings.health
        && !flags.peaceful
        && inputs.food < 18
        && !flags.poison
        && !flags.wither
        && !flags.regeneration
        && inputs.health < inputs.max_health
    {
        let new_food = (inputs.food + held.nutrition).min(20);
        let mut inc = 0.0;
        if new_food >= 18 && flags.natural_regeneration {
            let new_sat = (inputs.saturation + held.saturation)
                .min(new_food as f32);
            inc = estimated_health_increment(new_food, new_sat, exhaustion);
        }
        if inc > 0.0 {
            let modified = (inputs.health + inc).min(inputs.max_health);
            if modified > inputs.health {
                let max_hearts = ((inputs.max_health) / 2.0).ceil().max(1.0) as usize;
                let hearts = heart_slots(health_draws, max_hearts);
                let start = (inputs.health.ceil() / 2.0).max(0.0) as usize;
                let end = (modified.ceil() / 2.0).max(0.0) as usize;
                let fixed_modified = modified.ceil() as i32;
                let (container, full, half) = if inputs.hardcore {
                    (
                        "hud/heart/container_hardcore",
                        "hud/heart/hardcore_full",
                        "hud/heart/hardcore_half",
                    )
                } else {
                    (
                        "hud/heart/container",
                        "hud/heart/full",
                        "hud/heart/half",
                    )
                };
                for i in start..end {
                    let Some(&pos) = hearts.get(i) else {
                        continue;
                    };
                    over.push(sprite(container, pos, faint_a));
                    let is_half = (i * 2 + 1) as i32 == fixed_modified;
                    over.push(sprite(if is_half { half } else { full }, pos, flash_a));
                }
            }
        }
    }

    (under, over)
}

impl Game<'_> {
    fn appleskin_food_stack(&self, stack: &ItemStack) -> Option<(i32, f32, bool)> {
        let info = self.items().get(&stack.item)?;
        let (nutrition, saturation) =
            horizon_client::item_sync::food(stack, info.food)?;
        if horizon_client::item_sync::consumable(stack, self.items()).is_none() {
            return None;
        }
        let always = horizon_client::item_sync::can_always_eat(stack, info.can_always_eat);
        Some((nutrition as i32, saturation, always))
    }

    /// The food currently held (main hand, else offhand when enabled) that the player can eat.
    pub(in crate::game) fn appleskin_held_food(&self) -> Option<HeldFood> {
        let settings = current();
        if !settings.enabled || !settings.held_food {
            return None;
        }
        let player = self.player.as_ref()?;
        let can_eat = |always: bool| always || self.creative || player.health.food.food < 20;
        let mut chosen = self.held().and_then(|s| {
            let (n, sat, always) = self.appleskin_food_stack(s)?;
            can_eat(always).then_some(HeldFood {
                nutrition: n,
                saturation: sat,
            })
        });
        if chosen.is_none()
            && settings.offhand
            && let Some(stack) = self.offhand.as_ref()
            && let Some((n, sat, always)) = self.appleskin_food_stack(stack)
            && can_eat(always)
        {
            chosen = Some(HeldFood {
                nutrition: n,
                saturation: sat,
            });
        }
        chosen
    }

    /// `Hunger +N` / `Saturation +N.N` lines for a food stack's tooltip.
    pub(in crate::game) fn appleskin_tooltip_lines(
        &self,
        stack: &ItemStack,
        info: Option<&ItemInfo>,
    ) -> Vec<(String, u32)> {
        let settings = current();
        if !settings.enabled || !settings.tooltip {
            return Vec::new();
        }
        let Some(info) = info else {
            return Vec::new();
        };
        let Some((nutrition, saturation)) =
            horizon_client::item_sync::food(stack, info.food)
        else {
            return Vec::new();
        };
        if horizon_client::item_sync::consumable(stack, self.items()).is_none() {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if nutrition != 0 {
            lines.push((
                format!("Hunger +{nutrition}"),
                argb(85, 255, 85, 255),
            ));
        }
        if saturation > 0.0 {
            lines.push((
                format!("Saturation +{saturation:.1}"),
                argb(255, 217, 27, 255),
            ));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturation_icons_count_and_frames() {
        // 5 points = 2.5 icons: two full + one half.
        assert_eq!(saturation_icons(5.0), vec![(0, 3), (1, 3), (2, 1)]);
        assert!(saturation_icons(0.0).is_empty());
        assert_eq!(saturation_icons(20.0).len(), 10);
        assert!(saturation_icons(f32::NAN).is_empty());
    }

    #[test]
    fn health_estimate_matches_appleskin_simple_cases() {
        // 18 food, no saturation: slow regeneration.
        assert_eq!(estimated_health_increment(18, 0.0, 0.0), 1.0);
        // Full food with 6 saturation: fast regeneration until saturation runs out.
        assert!(estimated_health_increment(20, 6.0, 0.0) > 1.0);
    }
}
