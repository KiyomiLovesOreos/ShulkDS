//! Elytra Slot (port of illusivesoulworks/elytraslot): an extra inventory slot beside the
//! armour column that holds a glider, so a chestplate and an elytra can be worn together.
//! The engine's own built-in slot, switched on by a client `.smod` through
//! `shulk.render.set_elytra_slot` (same pattern as First Person Model and AppleSkin).
//!
//! Kept in the shared client library (`client_lib.rs`) so the menu engine, the LAN hub and
//! the game loop all read the same flag.
//!
//! What the engine changes when it is on: the survival inventory menu gains slot 46 (the
//! player container's 42nd entry) with its own position, icon and rule (glider items only);
//! the slot counts as a worn glider for `LivingEntity.canGlide` and its wear; and the own
//! player model shows the elytra wings from it while the chest keeps the chestplate layer.
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// The settings, as the client mod sends them.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Settings {
    pub enabled: bool,
}

pub fn set_settings(settings: Settings) {
    ENABLED.store(settings.enabled, Ordering::Relaxed);
}

/// Whether the built-in elytra slot is on (`shulk.render.set_elytra_slot(true)`).
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether `stack` may sit in the elytra slot (ElytraSlot's `isElytra`): the item is a
/// glider (the `minecraft:glider` component, as vanilla's elytra and any item a server or
/// command patches carry it).
pub fn is_glider(items: &crate::items::Items, stack: &crate::items::ItemStack) -> bool {
    crate::item_sync::has_glider(stack, items)
}
