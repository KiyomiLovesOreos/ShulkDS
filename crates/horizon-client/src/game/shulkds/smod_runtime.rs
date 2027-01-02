//! ShulkDS `.smod` scripting & WebAssembly runtime bridge (`horizon-smod-runtime`).
//!
//! Coordinates a single process-wide [`SmodHost`] shared cleanly between the
//! integrated server thread (`serving = true`, authoritative world/gameplay events)
//! and the client window thread (`remote = Some(...)`, 60-120fps HUD/screen/bottom-tab
//! rendering and touch/controller input).

use super::{Game, Mapping};
use crate::game::creatures::section_steps;
use horizon_client::{
    effects::EffectInstance,
    items::ItemStack,
    particles::{ParticleOptions, ParticleType},
    text::Text,
};
use horizon_client_core::potions;
use horizon_client_input::gamepad::Rumble;
use horizon_core::geometry::Vec3;
use horizon_gameplay::dim::Dim;
use horizon_smod_runtime::{
    DispatchScope, SmodAction, SmodContext, SmodEvent, SmodRuntime, UiRegistry,
};
use std::time::Instant;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// Owned event queued from the client window thread (UI taps, radial slices, controller
/// bindings) to run on the authoritative server thread.
#[derive(Clone, Debug)]
pub(in crate::game) enum OwnedSmodEvent {
    UiAction {
        mod_id: String,
        action: String,
        value: Option<String>,
    },
    ControllerAction {
        mod_id: String,
        action: String,
    },
}

struct SmodHost {
    runtime: Mutex<SmodRuntime>,
    ui_snapshot: RwLock<UiRegistry>,
    ui_gen: AtomicU64,
    active_world: Mutex<Option<String>>,
    active_smods: Mutex<BTreeSet<String>>,
    /// The active world's `.smod`s as (id, name, version), for the Mods page rows.
    active_world_rows: Mutex<Vec<(String, String, String)>>,
    client_smods: Mutex<BTreeSet<String>>,
    /// When the next client-smod tick runs and the tick number to give it.
    client_tick_next: Mutex<Option<Instant>>,
    client_tick: AtomicU64,
    pending_server_events: Mutex<Vec<OwnedSmodEvent>>,
    pending_server_actions: Mutex<Vec<SmodAction>>,
    pending_client_actions: Mutex<Vec<SmodAction>>,
}

impl Default for SmodHost {
    fn default() -> Self {
        Self {
            runtime: Mutex::new(SmodRuntime::new()),
            ui_snapshot: RwLock::new(UiRegistry::default()),
            ui_gen: AtomicU64::new(0),
            active_world: Mutex::new(None),
            active_smods: Mutex::new(BTreeSet::new()),
            active_world_rows: Mutex::new(Vec::new()),
            client_smods: Mutex::new(BTreeSet::new()),
            client_tick_next: Mutex::new(None),
            client_tick: AtomicU64::new(0),
            pending_server_events: Mutex::new(Vec::new()),
            pending_server_actions: Mutex::new(Vec::new()),
            pending_client_actions: Mutex::new(Vec::new()),
        }
    }
}

fn host() -> &'static SmodHost {
    static HOST: OnceLock<SmodHost> = OnceLock::new();
    HOST.get_or_init(SmodHost::default)
}

fn publish_ui_snapshot(snap: UiRegistry) {
    let h = host();
    *h.ui_snapshot
        .write()
        .unwrap_or_else(PoisonError::into_inner) = snap;
    h.ui_gen.fetch_add(1, Ordering::Relaxed);
}

/// Monotonic revision counter incremented whenever `.smod` UI state changes.
pub(in crate::game) fn ui_generation() -> u64 {
    host().ui_gen.load(Ordering::Relaxed)
}

fn world_storage_dir(game_dir: &Path, world_folder: Option<&str>) -> PathBuf {
    if let Some(folder) = world_folder
        && !folder.is_empty()
    {
        return std::env::current_dir()
            .unwrap_or_else(|_| game_dir.to_path_buf())
            .join("saves")
            .join(folder)
            .join("smod-data");
    }
    game_dir.join("smod-data")
}

/// Snapshot of the live `.smod` UI registry (HUD overlays, bottom-screen tabs,
/// active modal screen, radial entries, controller actions) for client rendering.
pub(in crate::game) fn ui_snapshot() -> UiRegistry {
    host()
        .ui_snapshot
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The `.smod` config pages (from `shulk.ui.set_config`) in the shape the ShulkDS options
/// UI builds config page rows from.
fn flatten_config_widgets(
    widgets: Vec<horizon_smod_runtime::UiWidget>,
    out: &mut Vec<horizon_smod_runtime::UiWidget>,
) {
    use horizon_smod_runtime::UiWidget;
    for widget in widgets {
        match widget {
            UiWidget::Row { widgets } => flatten_config_widgets(widgets, out),
            UiWidget::Spacer { .. } => {}
            other => out.push(other),
        }
    }
}

pub(in crate::game) fn smod_config_pages() -> std::collections::BTreeMap<
    String,
    horizon_client_render::options_ui::SmodConfigPage,
> {
    use horizon_client_render::options_ui::{SmodConfigPage, SmodConfigWidget};
    use horizon_smod_runtime::UiWidget;
    let snap = ui_snapshot();
    snap.config_pages
        .into_iter()
        .map(|(mod_id, def)| {
            let mut flat = Vec::new();
            flatten_config_widgets(def.widgets, &mut flat);
            let widgets = flat
                .into_iter()
                .filter_map(|w| match w {
                    UiWidget::Label { text, .. } => Some(SmodConfigWidget::Label(text)),
                    UiWidget::Toggle {
                        label, action, value, ..
                    } => Some(SmodConfigWidget::Toggle {
                        label,
                        action,
                        value,
                    }),
                    UiWidget::Button {
                        label, action, ..
                    } => Some(SmodConfigWidget::Button { label, action }),
                    UiWidget::Slider {
                        label,
                        action,
                        min,
                        max,
                        step,
                        value,
                        suffix,
                        ..
                    } => Some(SmodConfigWidget::Slider {
                        label,
                        action,
                        min,
                        max,
                        step,
                        value,
                        suffix,
                    }),
                    _ => None,
                })
                .collect();
            (
                mod_id,
                SmodConfigPage {
                    title: def.title,
                    widgets,
                },
            )
        })
        .collect()
}

/// Whether any `.smod` Lua script, Wasm module, or custom UI entry is currently loaded.
pub(in crate::game) fn has_active_mods() -> bool {
    let h = host();
    let active = !h
        .active_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
        || !h
            .client_smods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty();
    if active {
        return true;
    }
    !h.ui_snapshot
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
}

/// Load (or reload) `.smod` Lua scripts, Wasm modules, and declarative UI files for
/// `world_folder` and `smod_ids`.
pub(in crate::game) fn load_for_world(
    game_dir: &Path,
    world_folder: Option<&str>,
    smod_ids: &BTreeSet<String>,
    client_smods: &BTreeSet<String>,
) {
    let h = host();
    *h.active_world
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = world_folder.map(str::to_owned);
    *h.active_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = smod_ids.clone();
    // The world's `.smod`s as the Mods page names them (id, name, version), from the
    // packages installed now. Empty whenever no world is open.
    let rows: Vec<(String, String, String)> = if world_folder.is_some() {
        crate::game::world_smods::installed(game_dir)
            .into_iter()
            .filter(|m| smod_ids.contains(&m.id))
            .map(|m| (m.id, m.name, m.version))
            .collect()
    } else {
        Vec::new()
    };
    *h.active_world_rows
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = rows;
    *h.client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = client_smods.clone();
    h.pending_server_events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.pending_server_actions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.pending_client_actions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    if smod_ids.is_empty() && client_smods.is_empty() {
        crate::game::first_person_model::set_settings(Default::default());
        crate::elytra_slot::set_settings(Default::default());
        crate::carry_on::set_settings(Default::default());
        crate::barrel_roll::set_settings(Default::default());
        crate::contrails::set_settings(Default::default());
        crate::game::appleskin::set_settings(Default::default());
        crate::game::detailarmorbar::set_settings(Default::default());
        horizon_world::worldgen::structure::compendium::set_modules(0);
        let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        rt.unload();
        publish_ui_snapshot(UiRegistry::default());
        return;
    }

    // A client mod's engine feature starts from its default on every runtime load; the mod's
    // own load event re-applies its saved settings.
    crate::game::first_person_model::set_settings(Default::default());
    crate::elytra_slot::set_settings(Default::default());
    crate::carry_on::set_settings(Default::default());
    crate::barrel_roll::set_settings(Default::default());
    crate::contrails::set_settings(Default::default());
    crate::game::appleskin::set_settings(Default::default());
    crate::game::detailarmorbar::set_settings(Default::default());
    let data_dir = world_storage_dir(game_dir, world_folder);
    let client_dir = game_dir.join("smod-data");
    let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
    let actions = rt.load_scoped(
        game_dir,
        smod_ids,
        client_smods,
        Some(data_dir),
        Some(client_dir),
    );
    for err in &rt.errors {
        log::warn!("ShulkDS smod runtime: {err}");
    }
    let snap = rt.ui.clone();
    drop(rt);

    publish_ui_snapshot(snap);
    // Engine feature switches are applied now: the load event runs before the
    // world's worldgen data is decoded, and Yung's Compendium's structure
    // switches must be known by then (its registry is built once per world).
    // Everything else waits for the server tick.
    let mut rest = Vec::with_capacity(actions.len());
    for action in actions {
        if !apply_engine_setting(&action) {
            rest.push(action);
        }
    }
    if !rest.is_empty() {
        h.pending_server_actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(rest);
    }
    log::info!(
        "ShulkDS smod runtime: ready for world {:?} ({} world smod(s), {} client smod(s) selected)",
        world_folder,
        smod_ids.len(),
        client_smods.len()
    );
}

/// Re-read the enabled client `.smod` set and reload the runtime in place: the world's
/// smods (if a world is open) plus the client smods. Used when a client mod is toggled on
/// the Mods page; no world reload is involved.
pub(in crate::game) fn sync_client_mods(game_dir: &Path, enabled: &BTreeSet<String>) {
    let client = super::world_smods::client_smod_ids(game_dir, enabled);
    let h = host();
    let world_folder = h
        .active_world
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let world_ids = h
        .active_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let current = h
        .client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if current == client {
        return;
    }
    load_for_world(game_dir, world_folder.as_deref(), &world_ids, &client);
}

/// Leaving a world: unload its smods but keep the global client smods running.
pub(in crate::game) fn unload_world(game_dir: &Path) {
    let h = host();
    let client = h
        .client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let empty = BTreeSet::new();
    if client.is_empty() {
        unload();
    } else {
        load_for_world(game_dir, None, &empty, &client);
    }
}

/// Load the installed world `.smod`s for the Create/Edit World Mods screen with
/// `storage_dir` as their storage (the world's `smod-data`, or the new-world staging
/// folder) so their config pages can be shown before the world opens. The engine
/// switches the mods send are not applied here: the world's own load applies them.
pub(in crate::game) fn preview_world_mods(
    game_dir: &Path,
    storage_dir: &Path,
    ids: &BTreeSet<String>,
) {
    let h = host();
    let client = h
        .client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let client_dir = game_dir.join("smod-data");
    let _ = std::fs::create_dir_all(storage_dir);
    let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
    let _actions = rt.load_scoped(
        game_dir,
        ids,
        &client,
        Some(storage_dir.to_path_buf()),
        Some(client_dir),
    );
    for err in &rt.errors {
        log::warn!("ShulkDS smod runtime: {err}");
    }
    let snap = rt.ui.clone();
    drop(rt);
    publish_ui_snapshot(snap);
}

/// Leave the Create/Edit World Mods screen: only the client `.smod`s stay loaded.
pub(in crate::game) fn end_world_mod_preview(game_dir: &Path) {
    let h = host();
    let client = h
        .client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let empty = BTreeSet::new();
    load_for_world(game_dir, None, &empty, &client);
}

/// Hot-reload all active `.smod` scripts, Wasm modules, and declarative UI files in place.
pub(in crate::game) fn reload_hot(game_dir: &Path) -> Result<(usize, usize, usize), String> {
    let h = host();
    let world_folder = h
        .active_world
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let smod_ids = h
        .active_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if smod_ids.is_empty()
        && h.client_smods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    {
        return Ok((0, 0, 0));
    }
    let client_smods = h
        .client_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let data_dir = world_storage_dir(game_dir, world_folder.as_deref());
    let client_dir = game_dir.join("smod-data");
    let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
    let actions = rt.load_scoped(
        game_dir,
        &smod_ids,
        &client_smods,
        Some(data_dir),
        Some(client_dir),
    );
    let errors = rt.errors.clone();
    let counts = (
        rt.lua_mod_count(),
        rt.wasm_mod_count(),
        rt.ui.bottom_tabs.len() + rt.ui.huds.len(),
    );
    let snap = rt.ui.clone();
    drop(rt);

    publish_ui_snapshot(snap);
    if !actions.is_empty() {
        h.pending_server_actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(actions);
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(counts)
}

/// Flush storage and unload all `.smod` VMs and custom UI (called on world exit).
pub(in crate::game) fn unload() {
    let h = host();
    *h.active_world
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    h.active_smods
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.active_world_rows
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.pending_server_events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.pending_server_actions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    h.pending_client_actions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
    rt.unload();
    publish_ui_snapshot(UiRegistry::default());
}

/// Flush any dirty `.smod` persistent storage files to disk.
pub(in crate::game) fn flush_storage() {
    let mut rt = host()
        .runtime
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    rt.flush_storage();
}

/// Close the currently open `.smod` modal screen immediately on the UI snapshot.
pub(in crate::game) fn close_active_screen() {
    let h = host();
    {
        let mut rt = h.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        rt.ui.close_screen();
    }
    h.ui_snapshot
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .close_screen();
    h.ui_gen.fetch_add(1, Ordering::Relaxed);
}

/// What the crosshair is on, flattened for `SmodContext`'s target fields.
#[derive(Default)]
struct SmodTargetInfo {
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
    pos: Option<[i32; 3]>,
    distance: Option<f32>,
    health: Option<f32>,
    max_health: Option<f32>,
    properties: Vec<(String, String)>,
}

/// A block or entity's translated name (`block.minecraft.stone`, `entity.minecraft.zombie`),
/// falling back to the registry path with underscores spaced.
fn smod_display_name(category: &str, id: &str) -> String {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let key = format!("{category}.{ns}.{path}");
    let fallback = path.replace('_', " ");
    let name = horizon_client::lang::get_or(&key, &fallback);
    if name == key { fallback } else { name }
}

/// The `.smod` actions that only switch an engine feature on or off: applied the
/// moment the VM's load event returns them, since that runs before a world's
/// worldgen data is decoded and Yung's Compendium's switches must be set before
/// the structure registry is built. Whether `action` was one of them.
fn apply_engine_setting(action: &SmodAction) -> bool {
    match action {
        SmodAction::SetElytraSlot { enabled } => {
            crate::elytra_slot::set_settings(crate::elytra_slot::Settings {
                enabled: *enabled,
            });
        }
        SmodAction::SetCarryOn(options) => {
            crate::carry_on::set_settings(crate::carry_on::Settings {
                enabled: options.enabled,
                blocks: options.blocks,
                mobs: options.mobs,
                slowdown: options.slowdown,
            });
        }
        SmodAction::SetYungsCompendium(options) => {
            use horizon_world::worldgen::structure::compendium as yc;
            let switches = [
                ("nether_fortresses", options.nether_fortresses),
                ("dungeons", options.dungeons),
                ("ocean_monuments", options.ocean_monuments),
                ("mineshafts", options.mineshafts),
                ("jungle_temples", options.jungle_temples),
                ("end_island", options.end_island),
                ("strongholds", options.strongholds),
                ("witch_huts", options.witch_huts),
                ("desert_temples", options.desert_temples),
                ("bridges", options.bridges),
                ("extras", options.extras),
                ("better_caves", options.better_caves),
            ];
            yc::set_modules(yc::mask_from(&switches));
            log::info!("Yungs Compendium: module mask {:#06x}", yc::modules());
        }
        SmodAction::SetFirstPersonBody(options) => {
            crate::game::first_person_model::set_settings(
                crate::game::first_person_model::Settings {
                    enabled: options.enabled,
                    back: options.back,
                    riding: options.riding,
                    lean_back: options.lean_back,
                },
            );
        }
        SmodAction::SetBarrelRoll(options) => {
            crate::barrel_roll::set_settings(crate::barrel_roll::Settings {
                enabled: options.enabled,
                invert_y: options.invert_y,
                turn_scale: options.turn_scale,
                bank_strength: options.bank_strength,
                max_bank: options.max_bank,
            });
        }
        SmodAction::SetContrails(options) => {
            crate::contrails::set_settings(crate::contrails::Settings {
                enabled: options.enabled,
                elytra: options.elytra,
                paraglider: options.paraglider,
                width: options.width,
                lifetime: options.lifetime,
                opacity: options.opacity,
                glow: options.glow,
                rainbow: options.rainbow,
                color: options.color,
            });
        }
        SmodAction::SetAppleSkin(options) => {
            crate::game::appleskin::set_settings(crate::game::appleskin::Settings {
                enabled: options.enabled,
                saturation: options.saturation,
                tooltip: options.tooltip,
                held_food: options.held_food,
                offhand: options.offhand,
                exhaustion: options.exhaustion,
                health: options.health,
                animations: options.animations,
                flash_alpha: options.flash_alpha,
                color: options.color,
            });
        }
        SmodAction::SetDetailArmorBar(options) => {
            crate::game::detailarmorbar::set_settings(
                crate::game::detailarmorbar::Settings {
                    enabled: options.enabled,
                    armor_types: options.armor_types,
                    protection: options.protection,
                    thorns: options.thorns,
                    mending: options.mending,
                    empty_bar: options.empty_bar,
                    hide_without_armor: options.hide_without_armor,
                    overflow: options.overflow,
                    durability_alerts: options.durability_alerts,
                    effect: options.effect,
                },
            );
        }
        _ => return false,
    }
    true
}

impl Game<'_> {
    /// The crosshair target (block or entity) for `shulk.player.target()`: only the window's
    /// game has a crosshair; a server-side or title-screen context reports none.
    fn smod_target_info(&self) -> SmodTargetInfo {
        if !self.native_window() || self.title.is_some() {
            return SmodTargetInfo::default();
        }
        let Some((eye, _)) = self.aim() else {
            return SmodTargetInfo::default();
        };
        let distance_to = |p: [f64; 3]| -> f32 {
            ((p[0] - eye[0]).powi(2) + (p[1] - eye[1]).powi(2) + (p[2] - eye[2]).powi(2)).sqrt()
                as f32
        };
        let Some(target) = self.crosshair_target() else {
            return SmodTargetInfo::default();
        };
        match target {
            mod_api::CrosshairTarget::Block { pos, hit, .. } => {
                let p = [pos.x, pos.y, pos.z];
                let state = self.world.block(p[0], p[1], p[2]);
                let id = self.res.facts().get(state).name.to_string();
                let properties = self
                    .pack
                    .assets
                    .registry
                    .state(state)
                    .map(|s| {
                        s.properties
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                SmodTargetInfo {
                    kind: Some("block".to_owned()),
                    name: Some(smod_display_name("block", &id)),
                    id: Some(id),
                    pos: Some(p),
                    distance: Some(distance_to(hit.point)),
                    properties,
                    ..Default::default()
                }
            }
            mod_api::CrosshairTarget::Entity { entity, point } => {
                let distance = Some(distance_to(point));
                if let Some(mob) = self
                    .mobs
                    .iter()
                    .find(|m| m.id == entity.id() && !m.removed)
                {
                    let id = mob.kind.id.to_string();
                    return SmodTargetInfo {
                        kind: Some("entity".to_owned()),
                        name: Some(smod_display_name("entity", &id)),
                        id: Some(id),
                        distance,
                        health: Some(mob.health),
                        max_health: Some(mob.kind.max_health),
                        ..Default::default()
                    };
                }
                let host: &dyn mod_api::Host = self;
                let id = self
                    .entity_kind(entity)
                    .map(|kind| kind.id(host))
                    .filter(|id| !id.is_empty());
                SmodTargetInfo {
                    kind: Some("entity".to_owned()),
                    name: id.as_deref().map(|id| smod_display_name("entity", id)),
                    id,
                    distance,
                    ..Default::default()
                }
            }
            _ => SmodTargetInfo::default(),
        }
    }

    fn smod_context(&self) -> SmodContext {
        let (pos, health, max_health, food) = match self.player.as_ref() {
            Some(p) => (
                [p.position.x, p.position.y, p.position.z],
                p.health.health(),
                20.0_f32,
                p.health.food.food,
            ),
            None => ([0.0; 3], 20.0, 20.0, 20),
        };
        // The local guest whose record is the real inventory when `self` is the server side.
        let guest = self
            .lan
            .as_ref()
            .and_then(|h| h.hub.guests.iter().find(|g| g.placed && g.loaded));
        // During a guest's swapped-in turn (`as_guest`), `self` holds their real inventory and
        // the guest record holds the outer player's swapped-out copy. Reading the record as a
        // fallback then would see that outer copy: a stale glider after respawn or switching to
        // an empty slot.
        let in_swap = guest.is_some_and(|g| self.lan_guest_swaps.contains(&g.conn));
        let held_stack: Option<horizon_client::items::ItemStack> = match self.held() {
            Some(stack) => Some(stack.clone()),
            None if !in_swap => guest
                .and_then(|g| g.inventory.get(g.selected).and_then(Option::as_ref))
                .cloned(),
            None => None,
        };
        let held = held_stack.as_ref();
        let dimension = match &self.dim {
            Dim::Overworld => "minecraft:overworld".to_owned(),
            Dim::Nether => "minecraft:the_nether".to_owned(),
            Dim::End => "minecraft:the_end".to_owned(),
            Dim::Extra(k) => format!("{k:?}"),
        };
        let world_name = host()
            .active_world
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_default();
        let off_stack: Option<horizon_client::items::ItemStack> = match self.offhand.clone() {
            Some(stack) => Some(stack),
            None if !in_swap => guest.and_then(|g| g.offhand.clone()),
            None => None,
        };
        let enchantments_of = |stack: Option<&horizon_client::items::ItemStack>| -> Vec<(String, u8)> {
            stack
                .map(|s| {
                    s.enchantments()
                        .iter()
                        .map(|(id, level)| {
                            (id.to_string(), (*level).min(u32::from(u8::MAX)) as u8)
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        // The acting player's input flags: a LAN/integrated guest's from its last input
        // packet (the window's own keys are empty on the server side).
        let guest_input: Option<u8> = self.lan.as_ref().and_then(|h| {
            self.lan_acting
                .and_then(|conn| h.hub.guests.iter().find(|g| g.conn == conn))
                .or_else(|| h.hub.guests.iter().find(|g| g.placed && g.loaded))
                .map(|g| g.input)
        });
        let target = self.smod_target_info();
        let loaded_mods = {
            let h = host();
            let mut mods: std::collections::BTreeSet<String> = h
                .active_smods
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            mods.extend(
                h.client_smods
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .cloned(),
            );
            mods.into_iter().collect()
        };
        SmodContext {
            player_pos: pos,
            player_yaw: self.yaw,
            player_pitch: self.pitch,
            player_health: health,
            player_max_health: max_health,
            player_food: food,
            player_sneaking: self.keys.held(Mapping::Sneak),
            player_on_ground: self.player.as_ref().map_or(true, |p| p.ground.on_ground),
            player_fall_flying: self.player.as_ref().is_some_and(|p| p.fall_flying),
            creative: self.creative,
            held_item: held.map(|s| s.item.to_string()),
            offheld_item: off_stack.as_ref().map(|s| s.item.to_string()),
            held_enchantments: enchantments_of(held),
            offheld_enchantments: enchantments_of(off_stack.as_ref()),
            held_count: held.map_or(0, |s| s.count.min(u32::from(u8::MAX)) as u8),
            player_velocity: self
                .player
                .as_ref()
                .map_or([0.0; 3], |p| [p.velocity.x, p.velocity.y, p.velocity.z]),
            player_jumping: guest_input.map_or_else(
                || self.keys.held(Mapping::Jump),
                |input| input & 16 != 0,
            ),
            player_input: guest_input.unwrap_or_else(|| {
                let keys = &self.keys;
                (u8::from(keys.held(Mapping::Forward)))
                    | (u8::from(keys.held(Mapping::Back)) << 1)
                    | (u8::from(keys.held(Mapping::Left)) << 2)
                    | (u8::from(keys.held(Mapping::Right)) << 3)
                    | (u8::from(keys.held(Mapping::Jump)) << 4)
                    | (u8::from(keys.held(Mapping::Sneak)) << 5)
            }),
            dimension,
            biome: String::new(),
            world_name,
            world_time: self.world.game_time,
            day_time: self.world.day_time,
            tick_count: self.world.game_time.max(0) as u64,
            target_kind: target.kind,
            target_id: target.id,
            target_name: target.name,
            target_pos: target.pos,
            target_distance: target.distance,
            target_health: target.health,
            target_max_health: target.max_health,
            target_properties: target.properties,
            loaded_mods,
        }
    }

    fn smod_dispatch_and_apply(&mut self, event: &SmodEvent<'_>, scope: DispatchScope) -> bool {
        if !has_active_mods() {
            return false;
        }
        let ctx = self.smod_context();
        let (handled, actions, snap) = {
            let reader = |x: i32, y: i32, z: i32| -> String {
                let state = self.world.block(x, y, z);
                self.res.facts().get(state).name.to_string()
            };
            let prop_reader = |x: i32, y: i32, z: i32, key: &str| -> Option<String> {
                let state = self.world.block(x, y, z);
                self.pack
                    .assets
                    .registry
                    .state(state)
                    .and_then(|s| s.properties.get(key).cloned())
            };
            let mut rt = host()
                .runtime
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !rt.has_code_mods() && rt.ui.is_empty() {
                return false;
            }
            let (handled, actions) = rt.dispatch_scope(
                event,
                &ctx,
                Some(&reader),
                Some(&prop_reader),
                scope,
            );
            let snap = rt.ui.clone();
            (handled, actions, snap)
        };
        publish_ui_snapshot(snap);
        let acted = handled || !actions.is_empty();
        if !actions.is_empty() {
            self.smod_apply_actions(actions);
        }
        acted
    }

    /// Queue an interactive UI or controller event from the client window thread so it
    /// runs on the authoritative server thread (or inline when not connected remotely).
    pub(in crate::game) fn smod_emit_client_event(&mut self, event: OwnedSmodEvent) {
        if !has_active_mods() {
            return;
        }
        if self.remote.is_some() {
            host()
                .pending_server_events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event);
        } else {
            self.smod_dispatch_owned(&event);
        }
    }

    fn smod_dispatch_owned(&mut self, ev: &OwnedSmodEvent) {
        match ev {
            OwnedSmodEvent::UiAction {
                mod_id,
                action,
                value,
            } => {
                let _ = self.smod_dispatch_and_apply(
                    &SmodEvent::UiAction {
                        mod_id,
                        action,
                        value: value.clone(),
                    },
                    DispatchScope::All,
                );
            }
            OwnedSmodEvent::ControllerAction { mod_id, action } => {
                let _ = self.smod_dispatch_and_apply(
                    &SmodEvent::ControllerAction {
                        mod_id,
                        action,
                    },
                    DispatchScope::All,
                );
            }
        }
    }

    /// Authoritative server-side per-tick update for `.smod` scripts and pending UI events.
    pub(in crate::game) fn smod_tick_server(&mut self) {
        if !has_active_mods() {
            return;
        }
        // On Horizon's integrated server thread (`serving = Some`), the local player lives
        // in `lan.hub.guests` rather than `self.player`. Swap them in via `as_guest` so
        // `shulk.player.*` reads real health/pos/inventory and syncs mutations (heal,
        // give_item, effects, chat, action_bar) straight to the client window.
        let primary_guest = if self.serving.is_some() && self.lan_acting.is_none() {
            self.lan.as_ref().and_then(|h| {
                h.hub
                    .guests
                    .iter()
                    .find(|g| g.placed && g.loaded)
                    .or_else(|| h.hub.guests.first())
                    .map(|g| g.conn)
            })
        } else {
            None
        };
        if let Some(conn) = primary_guest {
            let _ = self.as_guest(conn, |game| game.smod_tick_server_inner());
        } else {
            self.smod_tick_server_inner();
        }
    }

    fn smod_tick_server_inner(&mut self) {
        let h = host();
        let initial_actions: Vec<SmodAction> = {
            let mut q = h
                .pending_server_actions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *q)
        };
        if !initial_actions.is_empty() {
            self.smod_apply_actions(initial_actions);
        }

        let queued_events: Vec<OwnedSmodEvent> = {
            let mut q = h
                .pending_server_events
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *q)
        };
        for ev in queued_events {
            self.smod_dispatch_owned(&ev);
        }

        let tick = self.world.game_time.max(0) as u64;
        let _ = self.smod_dispatch_and_apply(&SmodEvent::Tick { tick }, DispatchScope::World);

        if tick.is_multiple_of(200) {
            flush_storage();
        }
    }

    /// Client-window per-frame drain of hardware/UI actions emitted by server-thread scripts,
    /// client `.smod` UI events and the ~20 Hz client `.smod` tick.
    pub(in crate::game) fn refresh_smod_configs(&mut self) {
        self.ui.options.smod_configs = smod_config_pages();
        self.ui.options.smod_world = host()
            .active_world_rows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
    }

    pub(in crate::game) fn smod_tick_client(&mut self) {
        self.refresh_smod_configs();
        if !has_active_mods() {
            return;
        }
        let client_ids = host()
            .client_smods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if !client_ids.is_empty() {
            // UI events addressed to client smods run here on the window thread; events for
            // the world's smods stay queued for the server thread.
            let mut keep = Vec::new();
            let mine: Vec<OwnedSmodEvent> = {
                let mut q = host()
                    .pending_server_events
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let all = std::mem::take(&mut *q);
                let mut mine = Vec::new();
                for ev in all {
                    let id = match &ev {
                        OwnedSmodEvent::UiAction { mod_id, .. }
                        | OwnedSmodEvent::ControllerAction { mod_id, .. } => mod_id,
                    };
                    if client_ids.contains(id) {
                        mine.push(ev);
                    } else {
                        keep.push(ev);
                    }
                }
                *q = keep;
                mine
            };
            for ev in &mine {
                self.smod_dispatch_owned(ev);
            }
        }
        let actions: Vec<SmodAction> = {
            let mut q = host()
                .pending_client_actions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *q)
        };
        for action in actions {
            match action {
                SmodAction::Rumble {
                    low,
                    high,
                    duration_ms,
                } => {
                    self.pad_rumble(Rumble::Custom {
                        low,
                        high,
                        duration_ms,
                    });
                }
                SmodAction::OpenScreen { .. } => {
                    self.capture(false);
                }
                SmodAction::CloseScreen => {
                    close_active_screen();
                }
                _ => {}
            }
        }
        if !client_ids.is_empty() {
            self.smod_tick_clients();
        }
    }

    /// The ~20 Hz tick of the global client `.smod`s: runs on the window thread, with or
    /// without a world open. Only client mods receive it; only UI/rumble actions are applied.
    fn smod_tick_clients(&mut self) {
        let due = {
            let h = host();
            let mut next = h
                .client_tick_next
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            if next.is_some_and(|n| now < n) {
                false
            } else {
                *next = Some(now + std::time::Duration::from_millis(50));
                true
            }
        };
        if !due {
            return;
        }
        let tick = host().client_tick.fetch_add(1, Ordering::Relaxed) + 1;
        let ctx = self.smod_context();
        let (actions, snap) = {
            let mut rt = host()
                .runtime
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let (_, actions) = rt.dispatch_scope(
                &SmodEvent::Tick { tick },
                &ctx,
                None,
                None,
                DispatchScope::Client,
            );
            (actions, rt.ui.clone())
        };
        publish_ui_snapshot(snap);
        let client_actions: Vec<SmodAction> = actions
            .into_iter()
            .filter(|a| {
                matches!(
                    a,
                    SmodAction::Rumble { .. }
                        | SmodAction::OpenScreen { .. }
                        | SmodAction::CloseScreen
                        | SmodAction::SetConnectedTextures { .. }
                        | SmodAction::SetElytraSlot { .. }
                        | SmodAction::SetCarryOn(..)
                        | SmodAction::SetFirstPersonBody(..)
                        | SmodAction::SetBarrelRoll(..)
                        | SmodAction::SetContrails(..)
                        | SmodAction::SetAppleSkin(..)
                        | SmodAction::SetDetailArmorBar(..)
                        | SmodAction::SetYungsCompendium(..)
                )
            })
            .collect();
        if !client_actions.is_empty() {
            self.smod_apply_actions(client_actions);
        }
    }

    pub(in crate::game) fn smod_on_block_break(
        &mut self,
        pos: [i32; 3],
        block: &str,
        tool: Option<&str>,
    ) {
        if !has_active_mods() {
            return;
        }
        let sneaking = self.keys.held(Mapping::Sneak);
        let _ = self.smod_dispatch_and_apply(
            &SmodEvent::BlockBreak {
                pos,
                block,
                tool,
                sneaking,
            },
            DispatchScope::World,
        );
    }

    pub(in crate::game) fn smod_on_block_place(&mut self, pos: [i32; 3], block: &str) {
        if !has_active_mods() {
            return;
        }
        let _ = self.smod_dispatch_and_apply(&SmodEvent::BlockPlace { pos, block }, DispatchScope::World);
    }

    pub(in crate::game) fn smod_on_item_use(
        &mut self,
        item: &str,
        _target: Option<[i32; 3]>,
    ) -> bool {
        if !has_active_mods() {
            return false;
        }
        let count = self.held().map_or(1, |s| s.count.min(u32::from(u8::MAX)) as u8);
        let sneaking = self.keys.held(Mapping::Sneak);
        self.smod_dispatch_and_apply(
            &SmodEvent::ItemUse {
                item,
                count,
                sneaking,
            },
            DispatchScope::World,
        )
    }

    pub(in crate::game) fn smod_on_entity_hurt(&mut self, entity: &str, amount: f32) {
        if !has_active_mods() {
            return;
        }
        let _ = self.smod_dispatch_and_apply(
            &SmodEvent::EntityHurt {
                entity,
                amount,
                source: "minecraft:player_attack",
            },
            DispatchScope::World,
        );
    }

    /// Handle `/smod reload`, `/smod list`, or any custom command registered by a `.smod`.
    /// Returns `Some(ok)` if handled by the `.smod` system, or `None` to fall through to vanilla.
    pub(in crate::game) fn smod_try_command(&mut self, command: &str) -> Option<bool> {
        let trimmed = command.trim().trim_start_matches('/');
        let mut parts = trimmed.split_whitespace();
        let name = parts.next()?;
        let args: Vec<String> = parts.map(str::to_owned).collect();

        if name.eq_ignore_ascii_case("smod") {
            match args.first().map(String::as_str) {
                Some("reload") => {
                    let game_dir = Self::game_dir();
                    match reload_hot(&game_dir) {
                        Ok((lua_n, wasm_n, ui_n)) => {
                            self.system_message(Text::from(format!(
                                "Reloaded .smod runtime ({lua_n} Lua, {wasm_n} Wasm, {ui_n} UI)."
                            )));
                            return Some(true);
                        }
                        Err(e) => {
                            self.system_message(Text::from(format!("smod reload warning: {e}")));
                            return Some(true);
                        }
                    }
                }
                Some("list") | None => {
                    let active = host()
                        .active_smods
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    if active.is_empty() {
                        self.system_message(Text::from("No .smod mods enabled for this world."));
                    } else {
                        let list = active.into_iter().collect::<Vec<_>>().join(", ");
                        self.system_message(Text::from(format!("Active .smod mods: {list}")));
                    }
                    return Some(true);
                }
                _ => {
                    self.system_message(Text::from("Usage: /smod <reload|list>"));
                    return Some(true);
                }
            }
        }

        if !has_active_mods() {
            return None;
        }
        let handled = self.smod_dispatch_and_apply(
            &SmodEvent::Command {
                command: name,
                args: &args,
            },
            DispatchScope::World,
        );
        handled.then_some(true)
    }

    fn smod_apply_actions(&mut self, actions: Vec<SmodAction>) {
        for action in actions {
            if apply_engine_setting(&action) {
                continue;
            }
            match action {
                SmodAction::ChatMessage { text } => {
                    self.system_message(Text::from(text));
                }
                SmodAction::ActionBar { text } => {
                    self.send_overlay_message(Text::from(text));
                }
                SmodAction::SetBlock { x, y, z, block } => {
                    if let Some(state_id) = self.pack.assets.registry.default_state(&block) {
                        let _ = self.level_set([x, y, z], state_id);
                    }
                }
                SmodAction::BreakBlock { x, y, z, drop_loot } => {
                    if drop_loot {
                        let prev = self.in_chain_break;
                        self.in_chain_break = true;
                        let _ = self.break_block_as_player([x, y, z]);
                        self.in_chain_break = prev;
                    } else {
                        let air = self.res.facts().air;
                        let _ = self.level_set([x, y, z], air);
                    }
                }
                SmodAction::GiveItem { item, count } => {
                    let stack = ItemStack::new(&item, u32::from(count.clamp(1, 64)));
                    if let Some(leftover) = self.add_stack_to_inventory(stack) {
                        let at = self
                            .player
                            .as_ref()
                            .map_or([0.0, 64.0, 0.0], |p| [p.position.x, p.position.y + 0.5, p.position.z]);
                        self.spawn_item(leftover, at, [0.0, 0.2, 0.0], 10);
                    }
                }
                SmodAction::ConsumeHeld { count } => {
                    if !self.creative {
                        for _ in 0..count.min(64) {
                            self.consume_held();
                        }
                    }
                }
                SmodAction::DamageHeld { amount, offhand } => {
                    if !self.creative && amount > 0 {
                        let prev = self.hand;
                        self.hand = if offhand {
                            mod_api::Hand::Off
                        } else {
                            mod_api::Hand::Main
                        };
                        self.damage_held(u32::from(amount));
                        self.hand = prev;
                    }
                }
                SmodAction::ResetFallDistance => {
                    if let Some(p) = self.player.as_mut() {
                        p.fall_distance = 0.0;
                    }
                }
                SmodAction::SetConnectedTextures { enabled } => {
                    horizon_client_render::connected::set_textures_enabled(enabled);
                    if self.renderer.is_some() {
                        self.all_sections_changed();
                    }
                }
                SmodAction::PlaySound {
                    sound,
                    volume,
                    pitch,
                } => {
                    let at = self
                        .player
                        .as_ref()
                        .map(|p| [p.position.x, p.position.y, p.position.z]);
                    self.audio.play(&sound, at, volume, pitch);
                }
                SmodAction::SpawnParticle {
                    particle,
                    x,
                    y,
                    z,
                    count,
                } => {
                    let clean = particle.trim_start_matches("minecraft:");
                    if let Some(ty) = ParticleType::from_name(clean) {
                        let opts = ParticleOptions::simple(ty);
                        self.particles.send_particles(
                            &opts,
                            [x, y, z],
                            [0.35, 0.35, 0.35],
                            0.05,
                            count.clamp(1, 64),
                        );
                    }
                }
                SmodAction::TeleportPlayer { x, y, z } => {
                    section_steps::teleport_player(self, Vec3::new(x, y, z));
                }
                SmodAction::AddPlayerVelocity { vx, vy, vz } => {
                    self.smod_add_player_velocity(vx, vy, vz);
                }
                SmodAction::HealPlayer { amount } => {
                    if let Some(p) = self.player.as_mut() {
                        let next = (p.health.health() + amount.max(0.0)).min(20.0);
                        let _ = p.set_health(next, false);
                    }
                }
                SmodAction::DamagePlayer { amount } => {
                    self.hurt_player_by("minecraft:generic", amount.max(0.0));
                }
                SmodAction::GiveEffect {
                    effect,
                    ticks,
                    amplifier,
                } => {
                    let clean = effect.trim_start_matches("minecraft:");
                    if let Some(def) = potions::effect(clean) {
                        self.add_player_effect(EffectInstance::from_def(
                            def,
                            ticks.max(1) as i32,
                            i32::from(amplifier),
                        ));
                    }
                }
                SmodAction::RunCommand { command } => {
                    let line = command.trim().trim_start_matches('/');
                    if !line.starts_with("smod ") {
                        let _ = self.run_command(line);
                    }
                }
                SmodAction::Rumble {
                    low,
                    high,
                    duration_ms,
                } => {
                    if self.serving.is_some() {
                        host()
                            .pending_client_actions
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(SmodAction::Rumble {
                                low,
                                high,
                                duration_ms,
                            });
                    } else {
                        self.pad_rumble(Rumble::Custom {
                            low,
                            high,
                            duration_ms,
                        });
                    }
                }
                SmodAction::OpenScreen { screen } => {
                    if self.serving.is_some() {
                        host()
                            .pending_client_actions
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(SmodAction::OpenScreen { screen });
                    } else {
                        self.capture(false);
                    }
                }
                SmodAction::CloseScreen => {
                    close_active_screen();
                    if self.serving.is_some() {
                        host()
                            .pending_client_actions
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(SmodAction::CloseScreen);
                    }
                }
                // Engine feature switches were taken by `apply_engine_setting`.
                _ => {}
            }
        }
    }
}
