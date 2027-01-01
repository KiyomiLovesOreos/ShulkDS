//! Built-in Detail Armor Bar Reconstructed: recolors the armor bar by equipped material, draws
//! protection/thorns/mending overlays and low-durability warnings. Switched by the
//! `detailarmorbar` client `.smod` through `shulk.render.set_detail_armor_bar`.
//!
//! Follows coredex-source's MIT DetailArmorBarReconstructed (a fork of RedLime's Detail Armor
//! Bar); the bar is drawn with the vanilla armor sprites tinted per material, positioned from
//! the layout's own armor slots so it follows the normal and dual-screen top-corner HUDs.
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use horizon_client::hud_layout::{Blend, GuiDraw, HealthInputs};

use super::Game;

/// `GuiDraw` colours are ARGB (`hud_layout::abgr` converts them for the batch).
const fn argb(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub armor_types: bool,
    pub protection: bool,
    pub thorns: bool,
    pub mending: bool,
    pub empty_bar: bool,
    pub hide_without_armor: bool,
    pub overflow: bool,
    pub durability_alerts: bool,
    /// 0 none, 1 aura, 2 outline, 3 static.
    pub effect: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            armor_types: true,
            protection: true,
            thorns: true,
            mending: true,
            empty_bar: true,
            hide_without_armor: true,
            overflow: true,
            durability_alerts: true,
            effect: 1,
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static ARMOR_TYPES: AtomicBool = AtomicBool::new(true);
static PROTECTION: AtomicBool = AtomicBool::new(true);
static THORNS: AtomicBool = AtomicBool::new(true);
static MENDING: AtomicBool = AtomicBool::new(true);
static EMPTY_BAR: AtomicBool = AtomicBool::new(true);
static HIDE_WITHOUT: AtomicBool = AtomicBool::new(true);
static OVERFLOW: AtomicBool = AtomicBool::new(true);
static DURABILITY: AtomicBool = AtomicBool::new(true);
static EFFECT: AtomicU32 = AtomicU32::new(1);

pub fn set_settings(s: Settings) {
    ENABLED.store(s.enabled, Ordering::Relaxed);
    ARMOR_TYPES.store(s.armor_types, Ordering::Relaxed);
    PROTECTION.store(s.protection, Ordering::Relaxed);
    THORNS.store(s.thorns, Ordering::Relaxed);
    MENDING.store(s.mending, Ordering::Relaxed);
    EMPTY_BAR.store(s.empty_bar, Ordering::Relaxed);
    HIDE_WITHOUT.store(s.hide_without_armor, Ordering::Relaxed);
    OVERFLOW.store(s.overflow, Ordering::Relaxed);
    DURABILITY.store(s.durability_alerts, Ordering::Relaxed);
    EFFECT.store(u32::from(s.effect.min(3)), Ordering::Relaxed);
}

pub fn current() -> Settings {
    Settings {
        enabled: ENABLED.load(Ordering::Relaxed),
        armor_types: ARMOR_TYPES.load(Ordering::Relaxed),
        protection: PROTECTION.load(Ordering::Relaxed),
        thorns: THORNS.load(Ordering::Relaxed),
        mending: MENDING.load(Ordering::Relaxed),
        empty_bar: EMPTY_BAR.load(Ordering::Relaxed),
        hide_without_armor: HIDE_WITHOUT.load(Ordering::Relaxed),
        overflow: OVERFLOW.load(Ordering::Relaxed),
        durability_alerts: DURABILITY.load(Ordering::Relaxed),
        effect: EFFECT.load(Ordering::Relaxed) as u8,
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Netherite,
    Diamond,
    Gold,
    Chainmail,
    Copper,
    Turtle,
    Leather,
    Iron,
    Default,
}

impl Material {
    fn of(item: &str) -> Self {
        if item.contains("netherite_") {
            Self::Netherite
        } else if item.contains("diamond_") {
            Self::Diamond
        } else if item.contains("golden_") || item.contains("gold_") {
            Self::Gold
        } else if item.contains("chainmail_") {
            Self::Chainmail
        } else if item.contains("copper_") {
            Self::Copper
        } else if item.contains("turtle_helmet") {
            Self::Turtle
        } else if item.contains("leather_") {
            Self::Leather
        } else if item.contains("iron_") {
            Self::Iron
        } else {
            Self::Default
        }
    }

    /// `(r, g, b)` tint for the armor bar icon.
    pub fn color(self, dyed: Option<i32>) -> (u8, u8, u8) {
        match self {
            Self::Netherite => (150, 130, 145),
            Self::Diamond => (86, 232, 222),
            Self::Gold => (250, 238, 110),
            Self::Chainmail => (166, 166, 170),
            Self::Copper => (199, 111, 73),
            Self::Turtle => (94, 190, 94),
            Self::Iron => (220, 220, 220),
            Self::Leather => {
                let raw = dyed.unwrap_or(-6265536) as u32;
                (((raw >> 16) & 0xFF) as u8, ((raw >> 8) & 0xFF) as u8, (raw & 0xFF) as u8)
            }
            Self::Default => (190, 190, 190),
        }
    }
}

/// The material's 9×9 icon from the client smod's DABR sheet (`full_<material>.png`),
/// matching Detail Armor Bar's vanilla-style row (leather is grayscale and gets dyed).
fn full_sprite(material: Material) -> &'static str {
    match material {
        Material::Netherite => "detail_armor_bar:armor/full_netherite",
        Material::Diamond => "detail_armor_bar:armor/full_diamond",
        Material::Gold => "detail_armor_bar:armor/full_gold",
        Material::Chainmail => "detail_armor_bar:armor/full_chain",
        Material::Copper => "detail_armor_bar:armor/full_copper",
        Material::Turtle => "detail_armor_bar:armor/full_turtle",
        Material::Leather => "detail_armor_bar:armor/full_leather",
        Material::Iron | Material::Default => "detail_armor_bar:armor/full_iron",
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ArmorPoint {
    pub piece: usize,
    pub material: Material,
    pub color: (u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ArmorPiece {
    pub defense: u32,
    pub material: Material,
    pub color: (u8, u8, u8),
    pub protection: (u16, u16, u16, u16),
    pub thorns: bool,
    pub mending: bool,
    pub durability_pct: Option<f32>,
}

impl Default for Material {
    fn default() -> Self {
        Self::Default
    }
}

#[derive(Clone, Debug, Default)]
pub struct ArmorData {
    pub pieces: Vec<ArmorPiece>,
    pub points: Vec<ArmorPoint>,
}

impl Game<'_> {
    /// Read the four equipped armor pieces: defense points, material colour, protection
    /// enchantment levels, thorns/mending and durability percentage.
    pub(in crate::game) fn detail_armor_data(&self) -> ArmorData {
        let mut data = ArmorData::default();
        let slots = ["head", "chest", "legs", "feet"];
        for (i, stack) in self.armor.iter().enumerate() {
            let Some(stack) = stack else {
                continue;
            };
            let piece_idx = data.pieces.len();
            let mods = horizon_client::item_attributes::attribute_modifiers(stack, self.items());
            let defense: u32 = mods
                .iter()
                .filter(|r| {
                    r.attribute == "minecraft:armor"
                        && (r.operation == "add_value" || r.operation.is_empty())
                        && (r.slot == "any"
                            || r.slot == "armor"
                            || r.slot == slots[i])
                })
                .map(|r| r.amount as i64)
                .filter(|&n| n > 0)
                .sum::<i64>() as u32;
            let material = Material::of(&stack.item);
            let dyed = stack.data().and_then(|d| d.dyed_color);
            let protection = (
                stack.enchantment_level("minecraft:protection") as u16,
                stack.enchantment_level("minecraft:projectile_protection") as u16,
                stack.enchantment_level("minecraft:blast_protection") as u16,
                stack.enchantment_level("minecraft:fire_protection") as u16,
            );
            let max_damage = self.items().stack_max_damage(stack);
            let durability_pct = (max_damage > 0).then(|| {
                (1.0 - (stack.damage as f32 / max_damage as f32)) * 100.0
            });
            data.pieces.push(ArmorPiece {
                defense,
                material,
                color: material.color(dyed),
                protection,
                thorns: stack.enchantment_level("minecraft:thorns") > 0,
                mending: stack.enchantment_level("minecraft:mending") > 0,
                durability_pct,
            });
            for _ in 0..defense {
                data.points.push(ArmorPoint {
                    piece: piece_idx,
                    material,
                    color: data.pieces[piece_idx].color,
                });
            }
        }
        data
    }
}

fn sprite(name: &'static str, x: i32, y: i32, color: u32) -> GuiDraw {
    GuiDraw::Sprite {
        sprite: Cow::Borrowed(name),
        x,
        y,
        w: 9,
        h: 9,
        region: None,
        color,
        blend: Blend::Textured,
    }
}

/// The left 5 px of a full armor icon, drawn as an independent half (vanilla's own
/// `armor_half` is a whole silhouette with its right side darkened, not a cropped half).
fn half_left(out: &mut Vec<GuiDraw>, sprite_name: &'static str, x: i32, y: i32, color: u32) {
    out.push(GuiDraw::Sprite {
        sprite: Cow::Borrowed(sprite_name),
        x,
        y,
        w: 5,
        h: 9,
        region: Some([9, 9, 0, 0]),
        color,
        blend: Blend::Textured,
    });
}

/// The right 5 px of a full armor icon (overlaps the centre column with `half_left`).
fn half_right(out: &mut Vec<GuiDraw>, sprite_name: &'static str, x: i32, y: i32, color: u32) {
    out.push(GuiDraw::Sprite {
        sprite: Cow::Borrowed(sprite_name),
        x: x + 4,
        y,
        w: 5,
        h: 9,
        region: Some([9, 9, 4, 0]),
        color,
        blend: Blend::Textured,
    });
}

fn outline(out: &mut Vec<GuiDraw>, x: i32, y: i32, color: u32) {
    out.push(GuiDraw::Fill { x0: x, y0: y, x1: x + 9, y1: y + 1, color });
    out.push(GuiDraw::Fill { x0: x, y0: y + 8, x1: x + 9, y1: y + 9, color });
    out.push(GuiDraw::Fill { x0: x, y0: y, x1: x + 1, y1: y + 9, color });
    out.push(GuiDraw::Fill { x0: x + 8, y0: y, x1: x + 9, y1: y + 9, color });
}

fn armor_slots(health_draws: &[GuiDraw]) -> Vec<(i32, i32)> {
    let mut slots: Vec<(i32, i32)> = Vec::new();
    for d in health_draws {
        if let GuiDraw::Sprite { sprite, x, y, .. } = d
            && sprite.starts_with("hud/armor_")
            && !slots.iter().any(|&(sx, _)| sx == *x)
        {
            slots.push((*x, *y));
        }
    }
    slots.sort_by_key(|&(x, _)| x);
    slots.truncate(10);
    slots
}

fn pulsing_alpha(ticks: i64, speed: i64, peak: f32) -> u8 {
    if speed <= 1 {
        return (peak * 255.0).round() as u8;
    }
    let phase = ticks.rem_euclid(speed * 4);
    if phase < speed * 2 {
        return 0;
    }
    let progress = (ticks.rem_euclid(speed) as f32) / (speed - 1) as f32;
    let value = if ticks.rem_euclid(speed * 2) < speed {
        progress * peak
    } else {
        peak * (1.0 - progress)
    };
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn effect_alpha(effect: u8, ticks: i64) -> u8 {
    match effect {
        1 => 80, // aura: constant soft aura
        2 => pulsing_alpha(ticks, 30, 0.65),
        3 => (0.65_f32 * 255.0).round() as u8,
        _ => 0,
    }
}

fn protection_color(piece: &ArmorPiece) -> Option<(u8, u8, u8)> {
    let (g, p, b, f) = piece.protection;
    if g > 0 {
        Some((153, 255, 255))
    } else if p > 0 {
        Some((112, 51, 173))
    } else if b > 0 {
        Some((255, 255, 0))
    } else if f > 0 {
        Some((210, 56, 0))
    } else {
        None
    }
}

fn durability_color(piece: &ArmorPiece) -> Option<(u8, u8, u8)> {
    let pct = piece.durability_pct?;
    if pct <= 5.0 {
        Some((255, 0, 0))
    } else if pct <= 10.0 {
        Some((255, 100, 0))
    } else if pct <= 25.0 {
        Some((255, 165, 0))
    } else {
        None
    }
}

/// Draw the Detail Armor Bar over the vanilla armor row.
pub fn hud_draws(
    inputs: &HealthInputs,
    health_draws: &[GuiDraw],
    data: &ArmorData,
    ticks: i64,
) -> Vec<GuiDraw> {
    let settings = current();
    let mut out = Vec::new();
    if !settings.enabled {
        return out;
    }
    if data.points.is_empty() && settings.hide_without_armor {
        return out;
    }
    let slots = armor_slots(health_draws);
    if slots.is_empty() {
        return out;
    }
    let total = data.points.len();
    let slots_to_draw = if settings.overflow { 10 } else { 10.min((total + 1) / 2) };

    if data.points.is_empty() {
        if settings.empty_bar {
            for &(x, y) in slots.iter().take(10) {
                out.push(sprite("hud/armor_empty", x, y, argb(255, 255, 255, 255)));
            }
        }
        return out;
    }

    let durability_pulse = pulsing_alpha(ticks, 30, 0.85);
    let prot_alpha = effect_alpha(settings.effect, ticks);

    for slot in 0..slots_to_draw {
        let (x, y) = slots[slot];
        let a = data.points.get(slot * 2);
        let b = data.points.get(slot * 2 + 1);
        let tint = |p: &ArmorPoint| -> u32 {
            if settings.armor_types && p.material == Material::Leather {
                argb(p.color.0, p.color.1, p.color.2, 255)
            } else {
                argb(255, 255, 255, 255)
            }
        };
        let sprite_for = |p: &ArmorPoint| -> &'static str {
            if settings.armor_types {
                full_sprite(p.material)
            } else {
                full_sprite(Material::Default)
            }
        };
        match (a, b) {
            (None, None) => {
                // Leave the vanilla empty slot as the HUD drew it.
                continue;
            }
            (Some(a), None) => {
                // An odd final point fills the left half.
                half_left(&mut out, sprite_for(a), x, y, tint(a));
            }
            (None, Some(b)) => {
                half_right(&mut out, sprite_for(b), x, y, tint(b));
            }
            (Some(a), Some(b)) => {
                if !settings.armor_types
                    || (a.material == b.material && a.color == b.color)
                {
                    out.push(sprite(sprite_for(a), x, y, tint(a)));
                } else {
                    // Mixed pieces: right half = later point (lower on the body), left half =
                    // earlier point (helmet-ward); crops avoid relying on sprite mirroring.
                    half_right(&mut out, sprite_for(b), x, y, tint(b));
                    half_left(&mut out, sprite_for(a), x, y, tint(a));
                }
            }
        }

        let pieces: Vec<&ArmorPiece> = match (a, b) {
            (Some(a), Some(b)) if a.piece != b.piece => {
                vec![&data.pieces[a.piece], &data.pieces[b.piece]]
            }
            (Some(a), _) => vec![&data.pieces[a.piece]],
            (None, Some(b)) => vec![&data.pieces[b.piece]],
            _ => Vec::new(),
        };
        if pieces.is_empty() {
            continue;
        }

        // Protection enchantment aura / outline.
        let mixed = settings.armor_types
            && matches!((a, b), (Some(a), Some(b)) if a.material != b.material || a.color != b.color);
        if settings.protection && settings.effect != 0 && prot_alpha > 0 {
            if let Some((r, g, bl)) = pieces.iter().find_map(|p| protection_color(p)) {
                // Tinted icon overlay gives the aura body; a 1px border keeps it readable on
                // all armor colours and at the softer aura alpha. Mixed slots keep only the
                // border so neither half gets the other piece's colour washed over it.
                let both = matches!((a, b), (Some(_), Some(_)));
                if !mixed && both {
                    let base = match (a, b) {
                        (Some(a), _) => sprite_for(a),
                        (_, Some(b)) => sprite_for(b),
                        _ => "detail_armor_bar:armor/full_iron",
                    };
                    out.push(sprite(base, x, y, argb(r, g, bl, prot_alpha)));
                }
                let border_a = prot_alpha.max(70);
                outline(&mut out, x, y, argb(r, g, bl, border_a));
            }
        }

        // Thorns overlay (red aura; the original flashes on thorns hits).
        if settings.thorns && pieces.iter().any(|p| p.thorns) {
            outline(&mut out, x, y, argb(255, 80, 80, 150));
            for (dx, dy) in [(4, 1), (7, 4), (2, 6)] {
                out.push(GuiDraw::Fill {
                    x0: x + dx,
                    y0: y + dy,
                    x1: x + dx + 1,
                    y1: y + dy + 1,
                    color: argb(255, 210, 210, 210),
                });
            }
        }

        // Mending sparkles: three little twinkling dots.
        if settings.mending && pieces.iter().any(|p| p.mending) {
            let t = ticks.rem_euclid(24);
            let star_a = |offset: i64| -> u8 {
                match (t + offset).rem_euclid(12) {
                    0 => 100,
                    1 => 200,
                    2..=5 => 255,
                    _ => 0,
                }
            };
            for (dx, dy, offset) in [(1, 1, 0), (6, 3, 4), (2, 6, 8)] {
                let a = star_a(offset);
                if a > 0 {
                    out.push(GuiDraw::Fill {
                        x0: x + dx,
                        y0: y + dy,
                        x1: x + dx + 2,
                        y1: y + dy + 2,
                        color: argb(255, 255, 255, a),
                    });
                }
            }
        }

        // Low durability warning outline.
        if settings.durability_alerts && durability_pulse > 0 {
            if let Some((r, g, bl)) = pieces.iter().find_map(|p| durability_color(p)) {
                outline(&mut out, x, y, argb(r, g, bl, durability_pulse));
            }
        }
    }

    // Armor overflow markers left of the bar (one icon per extra 20 points).
    if settings.overflow && total > 20 {
        let extra = (total - 1) / 20;
        let (left_x, y) = slots[0];
        for i in 0..extra {
            let ox = left_x - 7 - ((extra - i) as i32) * 3;
            out.push(sprite("hud/armor_full", ox, y, argb(200, 200, 200, 255)));
        }
    }
    let _ = inputs;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materials_map_to_colors_and_defaults() {
        assert_eq!(Material::of("minecraft:diamond_chestplate"), Material::Diamond);
        assert_eq!(Material::of("minecraft:netherite_boots"), Material::Netherite);
        assert_eq!(Material::of("minecraft:leather_helmet"), Material::Leather);
        assert_eq!(Material::Diamond.color(None), (86, 232, 222));
    }

    #[test]
    fn durability_thresholds_pick_severest() {
        let mut p = ArmorPiece { defense: 1, durability_pct: Some(4.0), ..Default::default() };
        assert_eq!(durability_color(&p), Some((255, 0, 0)));
        p.durability_pct = Some(20.0);
        assert_eq!(durability_color(&p), Some((255, 165, 0)));
        p.durability_pct = Some(80.0);
        assert_eq!(durability_color(&p), None);
    }
}
