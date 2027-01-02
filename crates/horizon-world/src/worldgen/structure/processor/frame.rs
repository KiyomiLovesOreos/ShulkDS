//! `horizon:yung_item_frame`: YUNG's ItemFrameProcessor. An item frame entity's
//! placeholder item chooses a weighted pool; the frame is given a random item
//! from it (the entity is dropped when the draw is `minecraft:air`), and a
//! random rotation. Enchanted books get a random stored enchantment.

use {
    super::*,
    horizon_core::nbt::{compound_field, JavaString, Tag},
};

#[derive(Clone, Debug)]
struct Pool {
    default: String,
    /// `(item, probability)` in file order, shares of `[0, 1)`.
    entries: Vec<(String, f32)>,
}

#[derive(Clone, Debug)]
pub struct YungItemFrame {
    /// By the frame's placeholder item id.
    pools: std::collections::BTreeMap<String, Pool>,
    /// A placeholder not in `pools` drops the frame instead of keeping it
    /// (Better Strongholds' ItemFrameProcessor).
    drop_unlisted: bool,
}

fn text(compound: &Compound, key: &str) -> Option<String> {
    match compound_field(compound, key)? {
        Tag::String(s) => s.to_string().ok(),
        _ => None,
    }
}

/// What a frame's draw came to.
enum Draw {
    Unchanged,
    Drop,
    /// The new item, the rotation, and a stored enchantment for an enchanted
    /// book: `(enchantment, level)`.
    Item(String, i32, Option<(&'static str, i32)>),
}

impl YungItemFrame {
    pub(super) fn decode(v: &Value) -> Result<Self, DecodeError> {
        let mut pools = std::collections::BTreeMap::new();
        let object = v["pools"]
            .as_object()
            .ok_or(DecodeError::Field("item_frame_processor pools"))?;
        for (placeholder, pool) in object {
            let default = pool["default"]
                .as_str()
                .ok_or(DecodeError::Field("item_frame_processor default"))?
                .to_owned();
            let entries = pool["entries"]
                .as_array()
                .ok_or(DecodeError::Field("item_frame_processor entries"))?
                .iter()
                .map(|e| {
                    Ok((
                        e["item"]
                            .as_str()
                            .ok_or(DecodeError::Field("item_frame_processor item"))?
                            .to_owned(),
                        e["probability"]
                            .as_f64()
                            .ok_or(DecodeError::Field("item_frame_processor probability"))?
                            as f32,
                    ))
                })
                .collect::<Result<Vec<_>, DecodeError>>()?;
            pools.insert(placeholder.clone(), Pool { default, entries });
        }
        Ok(Self {
            pools,
            drop_unlisted: v["drop_unlisted"].as_bool().unwrap_or(false),
        })
    }

    /// Returns whether the entity is kept: dropped when the pool rolls air.
    pub(super) fn process(
        &self,
        nbt: &mut Compound,
        pos: [i32; 3],
        settings: &mut PlaceSettings<'_>,
    ) -> bool {
        if text(nbt, "id").as_deref() != Some("minecraft:item_frame") {
            return true;
        }
        let Some(Tag::Compound(mut item)) = nbt.remove(&JavaString::from("Item")) else {
            return true;
        };
        let placeholder = text(&item, "id").unwrap_or_default();
        let draw = settings.with_random(pos, |random| {
            let drawn = if placeholder == "minecraft:glowstone_dust" {
                // In the alchemy room: half the time blaze powder, else nothing.
                random
                    .next_boolean()
                    .then(|| "minecraft:blaze_powder".to_owned())
            } else if let Some(pool) = self.pools.get(&placeholder) {
                let target = random.float();
                let mut bottom = 0f32;
                let mut drawn = pool.default.clone();
                for (item, p) in &pool.entries {
                    if bottom <= target && target < bottom + p {
                        drawn = item.clone();
                        break;
                    }
                    bottom += p;
                }
                (drawn != "minecraft:air").then_some(drawn)
            } else {
                // Not a placeholder of this mod: the frame stays as written,
                // unless this mod's processor drops unlisted placeholders.
                return if self.drop_unlisted {
                    Draw::Drop
                } else {
                    Draw::Unchanged
                };
            };
            let Some(new_item) = drawn else {
                return Draw::Drop;
            };
            let mut enchanted = None;
            if new_item == "minecraft:enchanted_book" {
                let f = random.float();
                let enchantment = if f < 0.2 {
                    "minecraft:fire_aspect"
                } else if f < 0.4 {
                    "minecraft:fire_protection"
                } else if f < 0.6 {
                    "minecraft:flame"
                } else if f < 0.8 {
                    "minecraft:smite"
                } else {
                    "minecraft:binding_curse"
                };
                let level = if enchantment == "minecraft:flame"
                    || enchantment == "minecraft:binding_curse"
                {
                    1
                } else if random.float() < 0.75 {
                    1
                } else {
                    2
                };
                enchanted = Some((enchantment, level));
            }
            Draw::Item(new_item, random.int(8), enchanted)
        });
        let (new_item, rotation, enchanted) = match draw {
            Draw::Unchanged => {
                nbt.insert(JavaString::from("Item"), Tag::Compound(item));
                return true;
            }
            Draw::Drop => return false,
            Draw::Item(item, rotation, enchanted) => (item, rotation, enchanted),
        };
        item.insert(
            JavaString::from("id"),
            Tag::String(JavaString::from(new_item.as_str())),
        );
        if let Some((enchantment, level)) = enchanted {
            let mut stored = Compound::new();
            stored.insert(JavaString::from(enchantment), Tag::Int(level));
            let mut components = match item.remove(&JavaString::from("components")) {
                Some(Tag::Compound(c)) => c,
                _ => Compound::new(),
            };
            components.insert(
                JavaString::from("minecraft:stored_enchantments"),
                Tag::Compound(stored),
            );
            item.insert(
                JavaString::from("components"),
                Tag::Compound(components),
            );
        }
        nbt.insert(JavaString::from("Item"), Tag::Compound(item));
        nbt.insert(JavaString::from("ItemRotation"), Tag::Byte(rotation as i8));
        true
    }
}
