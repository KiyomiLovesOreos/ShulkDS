//! Sandboxed Lua 5.4 script VM for ShulkDS `.smod` packages (`scripts/*.lua`).
//!
//! Security and stability guarantees:
//! - Strips `os`, `io`, `package`, `debug`, `dofile`, `loadfile`, and `load` from `_G`.
//! - Caps Lua heap allocations to `16 MiB` per mod VM.
//! - Installs an instruction hook that aborts any callback exceeding `500_000` VM instructions,
//!   preventing infinite loops from freezing the game loop.

use crate::{
    actions::{
        AppleSkinOptions, BarrelRollOptions, BlockPropertyReader, BlockReader, CarryOnOptions,
        ContrailOptions,
        DetailArmorBarOptions, FirstPersonBodyOptions, MAX_ACTIONS_PER_CALL, SmodAction, SmodContext,
        SmodEvent, YungsCompendiumOptions,
    },
    storage::ModStorage,
    ui::{
        BottomTabDef, ControllerActionDef, HudOverlayDef, ModScreenDef, RadialEntryDef, UiRegistry,
    },
};
use mlua::{HookTriggers, Lua, LuaSerdeExt, RegistryKey, StdLib, Table, Value as LuaValue};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum heap memory a single Lua `.smod` VM may allocate (16 MiB).
pub const LUA_MEMORY_LIMIT_BYTES: usize = 16 << 20;
/// Maximum Lua VM instructions allowed per event callback before trapping cleanly.
pub const LUA_INSTRUCTION_BUDGET: u64 = 500_000;
const HOOK_STEP: u32 = 10_000;

struct CallBridge {
    mod_id: String,
    ctx: SmodContext,
    actions: Vec<SmodAction>,
    storage: ModStorage,
    ui: UiRegistry,
    block_lookup: Option<*const dyn Fn(i32, i32, i32) -> String>,
    property_lookup: Option<*const dyn Fn(i32, i32, i32, &str) -> Option<String>>,
}

// SAFETY: `block_lookup` is only set synchronously inside `LuaModVm::dispatch` while
// holding exclusive access to the VM and is always cleared to `None` before returning.
unsafe impl Send for CallBridge {}

impl CallBridge {
    fn push_action(&mut self, action: SmodAction) {
        if self.actions.len() < MAX_ACTIONS_PER_CALL {
            self.actions.push(action);
        }
    }

    fn read_block(&self, x: i32, y: i32, z: i32) -> String {
        if let Some(ptr) = self.block_lookup {
            // SAFETY: `block_lookup` is only installed for the synchronous duration of `dispatch`
            // and immediately cleared before returning.
            unsafe { (*ptr)(x, y, z) }
        } else {
            "minecraft:air".to_owned()
        }
    }

    fn read_block_property(&self, x: i32, y: i32, z: i32, key: &str) -> Option<String> {
        let ptr = self.property_lookup?;
        // SAFETY: as `read_block`.
        unsafe { (*ptr)(x, y, z, key) }
    }
}

pub struct LuaModVm {
    pub mod_id: String,
    /// Loaded globally as a client `.smod` (`side = "client"`): only gets client events.
    pub client: bool,
    lua: Lua,
    bridge: Arc<Mutex<CallBridge>>,
    handlers: Arc<Mutex<HashMap<String, Vec<RegistryKey>>>>,
    budget_remaining: Arc<AtomicU64>,
}

impl LuaModVm {
    /// Create a sandboxed Lua 5.4 VM for `mod_id` and execute its `scripts` in sorted order.
    pub fn new(
        mod_id: String,
        scripts: &[(String, String)],
        storage: ModStorage,
    ) -> Result<Self, String> {
        let libs = StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
        let lua = Lua::new_with(libs, mlua::LuaOptions::default())
            .map_err(|e| format!("lua init failed: {e}"))?;
        let _ = lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES);

        // Strip any remaining unsafe globals defensively.
        let globals = lua.globals();
        for forbidden in [
            "dofile", "loadfile", "load", "os", "io", "package", "debug", "require",
        ] {
            let _ = globals.set(forbidden, LuaValue::Nil);
        }

        let budget_remaining = Arc::new(AtomicU64::new(LUA_INSTRUCTION_BUDGET));
        let hook_budget = Arc::clone(&budget_remaining);
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(HOOK_STEP),
            move |_lua, _debug| {
                let prev = hook_budget.fetch_sub(u64::from(HOOK_STEP), Ordering::Relaxed);
                if prev <= u64::from(HOOK_STEP) {
                    return Err(mlua::Error::RuntimeError(
                        "script exceeded instruction budget".into(),
                    ));
                }
                Ok(mlua::VmState::Continue)
            },
        )
        .map_err(|e| format!("lua instruction hook failed: {e}"))?;

        let bridge = Arc::new(Mutex::new(CallBridge {
            mod_id: mod_id.clone(),
            ctx: SmodContext::default(),
            actions: Vec::new(),
            storage,
            ui: UiRegistry::default(),
            block_lookup: None,
            property_lookup: None,
        }));
        let handlers: Arc<Mutex<HashMap<String, Vec<RegistryKey>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        install_shulk_api(&lua, &bridge, &handlers)?;

        for (name, source) in scripts {
            budget_remaining.store(LUA_INSTRUCTION_BUDGET, Ordering::Relaxed);
            lua.load(source)
                .set_name(name)
                .exec()
                .map_err(|e| format!("{mod_id}/{name}: {e}"))?;
        }

        Ok(Self {
            mod_id,
            client: false,
            lua,
            bridge,
            handlers,
            budget_remaining,
        })
    }

    /// Dispatch `event` to any registered Lua listeners and return `(handled, actions)`.
    pub fn dispatch(
        &mut self,
        event: &SmodEvent<'_>,
        ctx: &SmodContext,
        ui: &mut UiRegistry,
        blocks: Option<BlockReader<'_>>,
        properties: Option<BlockPropertyReader<'_>>,
    ) -> Result<(bool, Vec<SmodAction>), String> {
        let event_name = match event {
            SmodEvent::Load => "load",
            SmodEvent::Tick { .. } => "tick",
            SmodEvent::BlockBreak { .. } => "block_break",
            SmodEvent::BlockPlace { .. } => "block_place",
            SmodEvent::ItemUse { .. } => "item_use",
            SmodEvent::EntityHurt { .. } => "entity_hurt",
            SmodEvent::Command { .. } => "command",
            SmodEvent::UiAction { mod_id, .. } => {
                if *mod_id != self.mod_id {
                    return Ok((false, Vec::new()));
                }
                "ui_action"
            }
            SmodEvent::ControllerAction { mod_id, .. } => {
                if *mod_id != self.mod_id {
                    return Ok((false, Vec::new()));
                }
                "controller_action"
            }
        };

        let keys_len = self
            .handlers
            .lock().unwrap_or_else(PoisonError::into_inner)
            .get(event_name)
            .map_or(0, Vec::len);
        if keys_len == 0 {
            return Ok((false, Vec::new()));
        }

        // Move shared UI state into the bridge for the call duration.
        {
            let mut b = self.bridge.lock().unwrap_or_else(PoisonError::into_inner);
            b.ctx = ctx.clone();
            b.actions.clear();
            std::mem::swap(&mut b.ui, ui);
            b.block_lookup = blocks.map(|f| {
                // SAFETY: Erasing lifetime only for the synchronous scope of this function;
                // cleared unconditionally below before returning.
                unsafe {
                    std::mem::transmute::<
                        *const (dyn Fn(i32, i32, i32) -> String + '_),
                        *const (dyn Fn(i32, i32, i32) -> String + 'static),
                    >(f as *const _)
                }
            });
            b.property_lookup = properties.map(|f| {
                // SAFETY: as `block_lookup`.
                unsafe {
                    std::mem::transmute::<
                        *const (dyn Fn(i32, i32, i32, &str) -> Option<String> + '_),
                        *const (dyn Fn(i32, i32, i32, &str) -> Option<String> + 'static),
                    >(f as *const _)
                }
            });
        }

        let mut handled = false;
        let mut first_err: Option<String> = None;

        for idx in 0..keys_len {
            let func: mlua::Function = {
                let map = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(key) = map.get(event_name).and_then(|v| v.get(idx)) else {
                    continue;
                };
                match self.lua.registry_value(key) {
                    Ok(f) => f,
                    Err(e) => {
                        first_err = Some(e.to_string());
                        continue;
                    }
                }
            };
            self.budget_remaining
                .store(LUA_INSTRUCTION_BUDGET, Ordering::Relaxed);
            let arg = build_event_table(&self.lua, event);
            match arg.and_then(|tbl| func.call::<LuaValue>(tbl)) {
                Ok(LuaValue::Boolean(true)) => handled = true,
                Ok(_) => {}
                Err(e) => {
                    first_err = Some(format!("{}:{event_name}: {e}", self.mod_id));
                }
            }
        }

        let actions = {
            let mut b = self.bridge.lock().unwrap_or_else(PoisonError::into_inner);
            b.block_lookup = None;
            b.property_lookup = None;
            std::mem::swap(&mut b.ui, ui);
            std::mem::take(&mut b.actions)
        };

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok((handled, actions))
    }

    pub fn flush_storage(&mut self) -> Result<(), String> {
        self.bridge.lock().unwrap_or_else(PoisonError::into_inner).storage.flush()
    }
}

fn build_event_table(lua: &Lua, event: &SmodEvent<'_>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    match event {
        SmodEvent::Load => {
            t.set("event", "load")?;
        }
        SmodEvent::Tick { tick } => {
            t.set("event", "tick")?;
            t.set("tick", *tick)?;
        }
        SmodEvent::BlockBreak {
            pos,
            block,
            tool,
            sneaking,
        } => {
            t.set("event", "block_break")?;
            t.set("x", pos[0])?;
            t.set("y", pos[1])?;
            t.set("z", pos[2])?;
            t.set("block", *block)?;
            t.set("tool", *tool)?;
            t.set("sneaking", *sneaking)?;
        }
        SmodEvent::BlockPlace { pos, block } => {
            t.set("event", "block_place")?;
            t.set("x", pos[0])?;
            t.set("y", pos[1])?;
            t.set("z", pos[2])?;
            t.set("block", *block)?;
        }
        SmodEvent::ItemUse {
            item,
            count,
            sneaking,
        } => {
            t.set("event", "item_use")?;
            t.set("item", *item)?;
            t.set("count", *count)?;
            t.set("sneaking", *sneaking)?;
        }
        SmodEvent::EntityHurt {
            entity,
            amount,
            source,
        } => {
            t.set("event", "entity_hurt")?;
            t.set("entity", *entity)?;
            t.set("amount", *amount)?;
            t.set("source", *source)?;
        }
        SmodEvent::Command { command, args } => {
            t.set("event", "command")?;
            t.set("command", *command)?;
            let arr = lua.create_table()?;
            for (i, a) in args.iter().enumerate() {
                arr.set(i + 1, a.as_str())?;
            }
            t.set("args", arr)?;
        }
        SmodEvent::UiAction {
            mod_id,
            action,
            value,
        } => {
            t.set("event", "ui_action")?;
            t.set("mod_id", *mod_id)?;
            t.set("action", *action)?;
            t.set("value", value.as_deref())?;
        }
        SmodEvent::ControllerAction { mod_id, action } => {
            t.set("event", "controller_action")?;
            t.set("mod_id", *mod_id)?;
            t.set("action", *action)?;
        }
    }
    Ok(t)
}

fn install_shulk_api(
    lua: &Lua,
    bridge: &Arc<Mutex<CallBridge>>,
    handlers: &Arc<Mutex<HashMap<String, Vec<RegistryKey>>>>,
) -> Result<(), String> {
    let shulk = lua.create_table().map_err(|e| e.to_string())?;

    // shulk.log(msg)
    {
        let b = Arc::clone(bridge);
        shulk
            .set(
                "log",
                lua.create_function(move |_, msg: String| {
                    log::info!("[smod:{}] {msg}", b.lock().unwrap_or_else(PoisonError::into_inner).mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }

    // shulk.on(event_name, fn)
    {
        let h = Arc::clone(handlers);
        shulk
            .set(
                "on",
                lua.create_function(move |lua, (name, func): (String, mlua::Function)| {
                    let key = lua.create_registry_value(func)?;
                    h.lock().unwrap_or_else(PoisonError::into_inner).entry(name).or_default().push(key);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }

    // shulk.chat(text), shulk.action_bar(text)
    {
        let b = Arc::clone(bridge);
        shulk
            .set(
                "chat",
                lua.create_function(move |_, text: String| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::ChatMessage { text });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        shulk
            .set(
                "action_bar",
                lua.create_function(move |_, text: String| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::ActionBar { text });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }

    // shulk.player.*
    let player = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "pos",
                lua.create_function(move |lua, ()| {
                    let p = b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_pos;
                    let tbl = lua.create_table()?;
                    tbl.set("x", p[0])?;
                    tbl.set("y", p[1])?;
                    tbl.set("z", p[2])?;
                    Ok(tbl)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "health",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_health))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "food",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_food))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "held",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.held_item.clone()))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "velocity",
                lua.create_function(move |lua, ()| {
                    let v = b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_velocity;
                    let tbl = lua.create_table()?;
                    tbl.set("x", v[0])?;
                    tbl.set("y", v[1])?;
                    tbl.set("z", v[2])?;
                    Ok(tbl)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "yaw",
                lua.create_function(move |_, ()| {
                    Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_yaw)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "is_jumping",
                lua.create_function(move |_, ()| {
                    Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_jumping)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "input",
                lua.create_function(move |_, ()| {
                    Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_input)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "enchantment",
                lua.create_function(move |_, (id, hand): (String, Option<String>)| {
                    let offhand = matches!(hand.as_deref(), Some("off" | "offhand"));
                    let b = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let list = if offhand {
                        &b.ctx.offheld_enchantments
                    } else {
                        &b.ctx.held_enchantments
                    };
                    Ok(list
                        .iter()
                        .find(|(name, _)| name == &id)
                        .map_or(0, |(_, level)| *level))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "reset_fall_distance",
                lua.create_function(move |_, ()| {
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::ResetFallDistance);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "offheld",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.offheld_item.clone()))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "is_sneaking",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_sneaking))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "is_on_ground",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.player_on_ground))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "is_fall_flying",
                lua.create_function(move |_, ()| {
                    Ok(b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .ctx
                        .player_fall_flying)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "target",
                lua.create_function(move |lua, ()| {
                    let ctx = b.lock().unwrap_or_else(PoisonError::into_inner).ctx.clone();
                    let Some(kind) = ctx.target_kind else {
                        return Ok(mlua::Value::Nil);
                    };
                    let t = lua.create_table()?;
                    t.set("type", kind)?;
                    if let Some(id) = ctx.target_id {
                        t.set("id", id)?;
                    }
                    if let Some(name) = ctx.target_name {
                        t.set("name", name)?;
                    }
                    if let Some([x, y, z]) = ctx.target_pos {
                        t.set("x", x)?;
                        t.set("y", y)?;
                        t.set("z", z)?;
                    }
                    if let Some(d) = ctx.target_distance {
                        t.set("distance", f64::from(d))?;
                    }
                    if let Some(h) = ctx.target_health {
                        t.set("health", f64::from(h))?;
                    }
                    if let Some(m) = ctx.target_max_health {
                        t.set("max_health", f64::from(m))?;
                    }
                    if !ctx.target_properties.is_empty() {
                        let props = lua.create_table()?;
                        for (key, value) in ctx.target_properties {
                            props.set(key, value)?;
                        }
                        t.set("properties", props)?;
                    }
                    Ok(mlua::Value::Table(t))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "is_creative",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.creative))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "teleport",
                lua.create_function(move |_, (x, y, z): (f64, f64, f64)| {
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::TeleportPlayer { x, y, z });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "add_velocity",
                lua.create_function(move |_, (vx, vy, vz): (f64, f64, f64)| {
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::AddPlayerVelocity { vx, vy, vz });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "heal",
                lua.create_function(move |_, amount: f32| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::HealPlayer { amount });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "damage",
                lua.create_function(move |_, amount: f32| {
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::DamagePlayer { amount });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "give_item",
                lua.create_function(move |_, (item, count): (String, Option<u8>)| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::GiveItem {
                        item,
                        count: count.unwrap_or(1).max(1),
                    });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "consume_held",
                lua.create_function(move |_, count: Option<u8>| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::ConsumeHeld {
                        count: count.unwrap_or(1).max(1),
                    });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "damage_held",
                lua.create_function(move |_, (amount, hand): (Option<u8>, Option<String>)| {
                    let offhand = matches!(hand.as_deref(), Some("off" | "offhand"));
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::DamageHeld {
                        amount: amount.unwrap_or(1).max(1),
                        offhand,
                    });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        player
            .set(
                "give_effect",
                lua.create_function(
                    move |_, (effect, ticks, amplifier): (String, u32, Option<u8>)| {
                        b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::GiveEffect {
                            effect,
                            ticks,
                            amplifier: amplifier.unwrap_or(0),
                        });
                        Ok(())
                    },
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("player", player).map_err(|e| e.to_string())?;

    // shulk.world.*
    let world = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "time",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.world_time))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "day_time",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.day_time))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "dimension",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.dimension.clone()))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "biome",
                lua.create_function(move |_, ()| Ok(b.lock().unwrap_or_else(PoisonError::into_inner).ctx.biome.clone()))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "get_block",
                lua.create_function(move |_, (x, y, z): (i32, i32, i32)| {
                    Ok(b.lock().unwrap_or_else(PoisonError::into_inner).read_block(x, y, z))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "get_block_property",
                lua.create_function(move |_, (x, y, z, key): (i32, i32, i32, String)| {
                    Ok(b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .read_block_property(x, y, z, &key))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "set_block",
                lua.create_function(move |_, (x, y, z, block): (i32, i32, i32, String)| {
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetBlock { x, y, z, block });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "break_block",
                lua.create_function(
                    move |_, (x, y, z, drop_loot): (i32, i32, i32, Option<bool>)| {
                        b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::BreakBlock {
                            x,
                            y,
                            z,
                            drop_loot: drop_loot.unwrap_or(true),
                        });
                        Ok(())
                    },
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "play_sound",
                lua.create_function(
                    move |_, (sound, volume, pitch): (String, Option<f32>, Option<f32>)| {
                        b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::PlaySound {
                            sound,
                            volume: volume.unwrap_or(1.0),
                            pitch: pitch.unwrap_or(1.0),
                        });
                        Ok(())
                    },
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "particle",
                lua.create_function(
                    move |_, (particle, x, y, z, count): (String, f64, f64, f64, Option<u32>)| {
                        b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::SpawnParticle {
                            particle,
                            x,
                            y,
                            z,
                            count: count.unwrap_or(1).clamp(1, 64),
                        });
                        Ok(())
                    },
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        world
            .set(
                "command",
                lua.create_function(move |_, command: String| {
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::RunCommand { command });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("world", world).map_err(|e| e.to_string())?;

    // shulk.storage.*
    let storage = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        storage
            .set(
                "get",
                lua.create_function(move |lua, key: String| {
                    let guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    match guard.storage.get(&key) {
                        Some(val) => lua.to_value(val),
                        None => Ok(LuaValue::Nil),
                    }
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        storage
            .set(
                "set",
                lua.create_function(move |lua, (key, val): (String, LuaValue)| {
                    let json: serde_json::Value = lua.from_value(val)?;
                    b.lock().unwrap_or_else(PoisonError::into_inner)
                        .storage
                        .set(key, json)
                        .map_err(mlua::Error::RuntimeError)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        storage
            .set(
                "remove",
                lua.create_function(move |_, key: String| {
                    Ok(b.lock().unwrap_or_else(PoisonError::into_inner).storage.remove(&key))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("storage", storage).map_err(|e| e.to_string())?;

    // shulk.mods.*
    let mods_tbl = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        mods_tbl
            .set(
                "has",
                lua.create_function(move |_, id: String| {
                    let ctx = b.lock().unwrap_or_else(PoisonError::into_inner).ctx.clone();
                    Ok(ctx.loaded_mods.iter().any(|m| *m == id))
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        mods_tbl
            .set(
                "list",
                lua.create_function(move |lua, ()| {
                    let ctx = b.lock().unwrap_or_else(PoisonError::into_inner).ctx.clone();
                    let list = lua.create_table()?;
                    for (i, id) in ctx.loaded_mods.iter().enumerate() {
                        list.set(i + 1, id.clone())?;
                    }
                    Ok(list)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("mods", mods_tbl).map_err(|e| e.to_string())?;

    // shulk.ui.*
    let ui_tbl = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "set_hud",
                lua.create_function(move |lua, val: LuaValue| {
                    let def: HudOverlayDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.upsert_hud(def, &mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "remove_hud",
                lua.create_function(move |_, id: String| {
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.remove_hud(&mod_id, &id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "set_tab",
                lua.create_function(move |lua, val: LuaValue| {
                    let def: BottomTabDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.upsert_bottom_tab(def, &mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "remove_tab",
                lua.create_function(move |_, id: String| {
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.remove_bottom_tab(&mod_id, &id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "set_config",
                lua.create_function(move |lua, val: LuaValue| {
                    let def: ModScreenDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.set_config_page(def, &mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "remove_config",
                lua.create_function(move |_, ()| {
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.remove_config_page(&mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "open_screen",
                lua.create_function(move |lua, val: LuaValue| {
                    let mut def: ModScreenDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    if def.mod_id.is_empty() {
                        def.mod_id = guard.mod_id.clone();
                    }
                    let mod_id = guard.mod_id.clone();
                    guard.ui.open_screen(def.clone(), &mod_id);
                    guard.push_action(SmodAction::OpenScreen { screen: def });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "close_screen",
                lua.create_function(move |_, ()| {
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.ui.close_screen();
                    guard.push_action(SmodAction::CloseScreen);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        ui_tbl
            .set(
                "register_radial",
                lua.create_function(move |lua, val: LuaValue| {
                    let def: RadialEntryDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.upsert_radial(def, &mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("ui", ui_tbl).map_err(|e| e.to_string())?;

    // shulk.input.*
    let input = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        input
            .set(
                "register_action",
                lua.create_function(move |lua, val: LuaValue| {
                    let def: ControllerActionDef = lua.from_value(val)?;
                    let mut guard = b.lock().unwrap_or_else(PoisonError::into_inner);
                    let mod_id = guard.mod_id.clone();
                    guard.ui.upsert_controller_action(def, &mod_id);
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        input
            .set(
                "rumble",
                lua.create_function(move |_, (low, high, duration_ms): (f32, f32, u32)| {
                    b.lock().unwrap_or_else(PoisonError::into_inner).push_action(SmodAction::Rumble {
                        low: low.clamp(0.0, 1.0),
                        high: high.clamp(0.0, 1.0),
                        duration_ms: duration_ms.clamp(10, 2000),
                    });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("input", input).map_err(|e| e.to_string())?;

    // shulk.render.*
    let render = lua.create_table().map_err(|e| e.to_string())?;
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_connected_textures",
                lua.create_function(move |_, enabled: bool| {
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetConnectedTextures { enabled });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_elytra_slot",
                lua.create_function(move |_, enabled: bool| {
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetElytraSlot { enabled });
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_first_person_body",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: FirstPersonBodyOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetFirstPersonBody(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_barrel_roll",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: BarrelRollOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetBarrelRoll(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_contrails",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: ContrailOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetContrails(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_appleskin",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: AppleSkinOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetAppleSkin(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_detail_armor_bar",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: DetailArmorBarOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetDetailArmorBar(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_carry_on",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: CarryOnOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetCarryOn(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    {
        let b = Arc::clone(bridge);
        render
            .set(
                "set_yungs_compendium",
                lua.create_function(move |lua, val: LuaValue| {
                    let options: YungsCompendiumOptions = lua.from_value(val)?;
                    b.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_action(SmodAction::SetYungsCompendium(options));
                    Ok(())
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    shulk.set("render", render).map_err(|e| e.to_string())?;

    lua.globals()
        .set("shulk", shulk)
        .map_err(|e| e.to_string())?;
    Ok(())
}
