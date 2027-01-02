//! Yung's Compendium: a per-world `.smod` turns YUNG's structure modules on and
//! off. Each module is one of YUNG's mods carried into the compendium smod
//! (its own namespace in the worldgen data); the smod sends the switches
//! through `shulk.render.set_yungs_compendium({ ... })`, which sets them here.
//!
//! The switches are read when a world's structure registry is decoded
//! ([`super::start::StructureRegistry::new`], once per world load):
//!
//! - a module that is off takes its own structures out (its namespace's
//!   structures and sets are left out of the registry), so a module turned off
//!   before (re)entering the world adds nothing to new chunks;
//! - a module that is on takes vanilla's structure of the same kind out
//!   (its mixin's `structure.type() == StructureType.SWAMP_HUT` check), so the
//!   mod's version is the only one that generates.
//!
//! Nothing is on until the smod says so (all bits clear): a world without the
//! smod generates vanilla structures only.
use std::sync::atomic::{AtomicU16, Ordering};

/// One bit per module, in the order the smod lists them.
pub const NETHER_FORTRESSES: u16 = 1 << 0;
pub const DUNGEONS: u16 = 1 << 1;
pub const OCEAN_MONUMENTS: u16 = 1 << 2;
pub const MINESHAFTS: u16 = 1 << 3;
pub const JUNGLE_TEMPLES: u16 = 1 << 4;
pub const END_ISLAND: u16 = 1 << 5;
pub const STRONGHOLDS: u16 = 1 << 6;
pub const WITCH_HUTS: u16 = 1 << 7;
pub const DESERT_TEMPLES: u16 = 1 << 8;
pub const BRIDGES: u16 = 1 << 9;
pub const EXTRAS: u16 = 1 << 10;
pub const BETTER_CAVES: u16 = 1 << 11;

/// Every module's bit, in a stable order: `(bit, smod name, namespaces)`.
const MODULES: [(u16, &str, &[&str]); 12] = [
    (NETHER_FORTRESSES, "nether_fortresses", &["betterfortresses"]),
    (DUNGEONS, "dungeons", &["betterdungeons"]),
    (OCEAN_MONUMENTS, "ocean_monuments", &["betteroceanmonuments"]),
    (MINESHAFTS, "mineshafts", &["bettermineshafts"]),
    (JUNGLE_TEMPLES, "jungle_temples", &["betterjungletemples"]),
    (END_ISLAND, "end_island", &["betterendisland"]),
    (STRONGHOLDS, "strongholds", &["betterstrongholds"]),
    (WITCH_HUTS, "witch_huts", &["betterwitchhuts"]),
    (DESERT_TEMPLES, "desert_temples", &["betterdeserttemples"]),
    (BRIDGES, "bridges", &["yungsbridges"]),
    (EXTRAS, "extras", &["yungsextras"]),
    (BETTER_CAVES, "better_caves", &["bettercaves"]),
];

/// Vanilla structures a module replaces: `(bit, vanilla structure id)`.
const REPLACED: [(u16, &str); 8] = [
    (NETHER_FORTRESSES, "minecraft:fortress"),
    (OCEAN_MONUMENTS, "minecraft:ocean_monument"),
    (MINESHAFTS, "minecraft:mineshaft"),
    (MINESHAFTS, "minecraft:mineshaft_mesa"),
    (JUNGLE_TEMPLES, "minecraft:jungle_temple"),
    (STRONGHOLDS, "minecraft:stronghold"),
    (WITCH_HUTS, "minecraft:swamp_hut"),
    (DESERT_TEMPLES, "minecraft:desert_pyramid"),
];

static ON: AtomicU16 = AtomicU16::new(0);

/// Set the modules that are on: their bits OR-ed together. Called from the
/// smod's `shulk.render.set_yungs_compendium`.
pub fn set_modules(mask: u16) {
    ON.store(mask, Ordering::Relaxed);
}

/// The bits currently on.
pub fn modules() -> u16 {
    ON.load(Ordering::Relaxed)
}

/// Whether a module is on.
pub fn on(bit: u16) -> bool {
    modules() & bit != 0
}

/// `shulk.render.set_yungs_compendium`'s object, as bits.
pub fn mask_from(names: &[(&str, bool)]) -> u16 {
    let mut mask = 0;
    for (bit, name, _) in MODULES {
        if names.iter().any(|(n, on)| *n == name && *on) {
            mask |= bit;
        }
    }
    mask
}

/// Whether a structure definition is left out when the registry is decoded:
/// a module's own structure while that module is off, or vanilla's structure
/// while the module that replaces it is on.
pub fn suppresses_structure(id: &str) -> bool {
    let mask = modules();
    for (bit, _, namespaces) in MODULES {
        if mask & bit == 0
            && namespaces
                .iter()
                .any(|ns| id.strip_prefix(ns).is_some_and(|r| r.starts_with(':')))
        {
            return true;
        }
    }
    REPLACED
        .iter()
        .any(|(bit, vanilla)| mask & bit != 0 && *vanilla == id)
}

/// Whether a structure set is left out: a set of a module that is off.
pub fn suppresses_set(id: &str) -> bool {
    let mask = modules();
    MODULES.iter().any(|(bit, _, namespaces)| {
        mask & bit == 0
            && namespaces
                .iter()
                .any(|ns| id.strip_prefix(ns).is_some_and(|r| r.starts_with(':')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switches are process-wide: every test here sets them and puts them
    /// back before returning.
    #[test]
    fn off_modules_leave_their_own_and_vanilla_alone() {
        set_modules(0);
        // Every module off: the mods' own structures are left out, vanilla's stay.
        assert!(suppresses_structure("betterwitchhuts:witch_hut"));
        assert!(suppresses_set("betterwitchhuts:witch_hut"));
        assert!(!suppresses_structure("minecraft:swamp_hut"));
        set_modules(0);
    }

    #[test]
    fn on_modules_replace_vanilla_and_off_ones_do_not() {
        set_modules(WITCH_HUTS);
        assert!(!suppresses_structure("betterwitchhuts:witch_hut"));
        assert!(!suppresses_set("betterwitchhuts:witch_hut"));
        assert!(suppresses_structure("minecraft:swamp_hut"));
        // Another module's content stays out while its switch is off, and its
        // vanilla structure still generates.
        assert!(suppresses_structure("betterstrongholds:stronghold"));
        assert!(suppresses_set("betterstrongholds:stronghold"));
        assert!(!suppresses_structure("minecraft:stronghold"));
        set_modules(0);
    }

    #[test]
    fn mask_from_names() {
        assert_eq!(mask_from(&[("witch_huts", true), ("strongholds", false)]), WITCH_HUTS);
        assert_eq!(mask_from(&[("dungeons", true), ("better_caves", true)]), DUNGEONS | BETTER_CAVES);
    }
}
