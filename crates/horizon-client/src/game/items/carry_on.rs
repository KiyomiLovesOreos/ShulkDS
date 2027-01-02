//! Carry On gameplay: pick a block entity or a mob up and set it down again.
//!
//! The engine's own built-in feature, toggled by the per-world `carryon` `.smod`
//! (`shulk.render.set_carry_on`). Picking up is a sneak right-click with empty hands: a
//! block with a block entity (chest, furnace, hopper, ...) comes off the world with its
//! contents; a mob comes off with its entity data. Setting it down is a plain right-click
//! while carrying: the block goes onto the clicked face and gets its block entity back
//! (items, pending loot table, custom name), the mob spawns on that face. The payload is
//! kept in the player save (`ShulkDS:carry_on` in `player_extra`), so leaving the world
//! keeps it in your arms.
use super::*;
use crate::carry_on::{Carried, CarriedBlock, CarriedMob};
use horizon_client::save::PendingContainerLoot;
use horizon_client::world::BlockEntityExtras;
use horizon_core::nbt::Tag;

/// A carried mob drawn in the player's arms: the render-only copy built from the carried
/// mob's saved NBT, kept until that NBT changes.
pub(in crate::game) struct CarriedMobPreview {
    kind: String,
    tag: Tag,
    pub(in crate::game) mob: horizon_client::mobs::Mob,
}

impl Game<'_> {
    /// Carry On's right-click: pick a block entity up, or set the carried thing down.
    /// Runs before the clicked block's own use, so a chest does not open while it is
    /// being grabbed. True when the click was consumed.
    pub(in crate::game) fn carry_on_use(
        &mut self,
        block_hit: Option<&crate::game::hit::Hit>,
    ) -> bool {
        if !crate::carry_on::enabled() {
            return false;
        }
        // The window of a server (its own integrated one included) only asks: the server's
        // guest runs Carry On and syncs the outcome, so the click must reach it as an
        // ordinary use request.
        if self.carry_on_window() {
            return false;
        }
        // A guest's item-use request is not a Carry On click: only a block click picks a
        // block up or sets the carried thing down.
        if matches!(self.guest_use, Some(crate::game::GuestUse::Item(_))) {
            return false;
        }
        if let Some(carried) = self.carry_on.take() {
            if self.carry_on_place(&carried, block_hit) {
                // Set down: the player's hands are free again.
                return true;
            }
            self.carry_on = Some(carried);
            // Still carried: the click belongs to Carry On either way — a carrying player
            // never uses the item in either hand (no eating, placing, throwing, block use).
            return true;
        }
        let Some(hit) = block_hit else {
            return false;
        };
        if !self.carry_can_pick() {
            return false;
        }
        self.carry_on_pick_block(hit.pos)
    }

    /// Whether this copy of the game is the window of a server rather than the server's
    /// own authoritative copy (where a guest's turn holds the carried state).
    pub(in crate::game) fn carry_on_window(&self) -> bool {
        self.remote.is_some() && self.lan_acting.is_none()
    }

    /// While carrying, whether this hand's click is refused outright: no block use, no
    /// item from either hand, nothing predicted and nothing sent. The authoritative copy's
    /// main hand is not — its click is the Carry On click itself; and on a server's window
    /// the main hand's click on a block is the request the server answers as that click.
    pub(in crate::game) fn carry_hand_blocked(
        &self,
        block_hit: Option<&crate::game::hit::Hit>,
    ) -> bool {
        if !(crate::carry_on::enabled() && self.carry_on.is_some()) {
            return false;
        }
        if !self.carry_on_window() {
            // The guest's own item-use request (not a block click) is refused as well:
            // the Carry On action is the block click.
            if self.hand == Hand::Main {
                return matches!(self.guest_use, Some(crate::game::GuestUse::Item(_)));
            }
            return true;
        }
        self.hand != Hand::Main || block_hit.is_none()
    }

    /// Sneaking with both hands empty: Carry On's pickup gesture.
    pub(in crate::game) fn carry_can_pick(&self) -> bool {
        crate::carry_on::enabled()
            && self.carry_on.is_none()
            && self.keys.held(Mapping::Sneak)
            && self.stack_in(self.selected).is_none()
            && self.offhand.is_none()
    }

    /// Take the block entity at `pos` off the world, contents and all.
    fn carry_on_pick_block(&mut self, pos: [i32; 3]) -> bool {
        if !crate::carry_on::blocks() {
            return false;
        }
        let raw = (pos[0], pos[1], pos[2]);
        let key = self.world.block_entities.stored(raw);
        let state = self.world.block(pos[0], pos[1], pos[2]);
        if self.res.facts().is_air(state) || self.world.block_entities.get(&key).is_none() {
            return false;
        }
        let block_name = self.data_block_name(pos);
        let Some(entity) = self.world.block_entities.get(&key) else {
            return false;
        };
        let mut entity_tag =
            horizon_client::save::block_entity_encode::encode(raw, entity, &block_name);
        // An unopened container's loot table rides along, as the box it was.
        if let Some(pending) = &self.world.block_entity_extras(key).pending_loot
            && let Tag::Compound(map) = &mut entity_tag
        {
            pending.write_tags(map);
        }
        let block_state =
            horizon_client::entity_nbt::state_to_nbt(self.pack.assets.registry, state);
        let name = self.world.block_name(key).cloned();
        // Air in its place: the block goes, and its entity, name and extras with it.
        let Some(air) = self.pack.assets.registry.default_state("minecraft:air") else {
            return false;
        };
        let _ = self.place_state(pos, air, false, false);
        self.world.block_entities.remove(&key);
        self.world.set_block_name(key, None);
        self.world.set_block_entity_extras(key, BlockEntityExtras::default());
        self.world.forget_block_entity_source(key);
        self.carry_on = Some(Carried::Block(Box::new(CarriedBlock {
            state: block_state,
            entity: Some(entity_tag),
            name,
        })));
        self.swing_arm();
        true
    }

    /// Set the carried thing down at the clicked face.
    fn carry_on_place(
        &mut self,
        carried: &Carried,
        block_hit: Option<&crate::game::hit::Hit>,
    ) -> bool {
        match carried {
            Carried::Block(block) => self.carry_on_place_block(block, block_hit),
            Carried::Mob(mob) => self.carry_on_place_mob(mob, block_hit),
        }
    }

    fn carry_on_place_block(
        &mut self,
        block: &CarriedBlock,
        block_hit: Option<&crate::game::hit::Hit>,
    ) -> bool {
        let pos = match block_hit {
            Some(hit) => hit.beside(),
            None => {
                // Looking at nothing: the block in front of the feet.
                let Some(p) = self.player.as_ref().map(|p| p.position) else {
                    return false;
                };
                let yaw = f64::from(self.yaw).to_radians();
                [
                    (p.x - yaw.sin() * 1.5).floor() as i32,
                    p.y.floor() as i32,
                    (p.z + yaw.cos() * 1.5).floor() as i32,
                ]
            }
        };
        let existing = self.world.block(pos[0], pos[1], pos[2]);
        if !self.res.facts().is_air(existing) || self.carry_block_hits_player(pos) {
            return false;
        }
        let Some(state) =
            horizon_client::entity_nbt::state_from_nbt(self.pack.assets.registry, &block.state)
        else {
            return false;
        };
        let _ = self.place_state(pos, state, false, false);
        if let Some(tag) = &block.entity {
            self.carry_on_restore_block_entity(pos, tag);
        }
        if let Some(name) = &block.name {
            self.world.set_block_name((pos[0], pos[1], pos[2]), Some(name.clone()));
        }
        self.swing_arm();
        true
    }

    /// Put the saved block entity compound back on the block at `pos`, contents and
    /// pending loot table included. The saved `x`/`y`/`z` move to the new position.
    fn carry_on_restore_block_entity(&mut self, pos: [i32; 3], tag: &Tag) {
        let pending = PendingContainerLoot::from_tag(tag);
        let mut data = tag.clone();
        if let Tag::Compound(map) = &mut data {
            for (key, value) in [("x", pos[0]), ("y", pos[1]), ("z", pos[2])] {
                map.insert(key.into(), Tag::Int(value));
            }
            if pending.is_some() {
                PendingContainerLoot::clear_tags(map);
            }
        }
        self.load_block_entity_tag(pos, data);
        if let Some(pending) = pending {
            let key = self.world.block_entities.stored((pos[0], pos[1], pos[2]));
            self.world.with_chunk_extras(key, |extras| {
                extras.pending_loot.remove(&key);
                extras.pending_loot.insert(key, pending);
            });
        }
    }

    fn carry_on_place_mob(
        &mut self,
        mob: &CarriedMob,
        block_hit: Option<&crate::game::hit::Hit>,
    ) -> bool {
        let pos = match block_hit {
            Some(hit) => {
                let at = hit.beside();
                [
                    f64::from(at[0]) + 0.5,
                    f64::from(at[1]),
                    f64::from(at[2]) + 0.5,
                ]
            }
            None => {
                // Looking at nothing: a step ahead of the feet.
                let Some(p) = self.player.as_ref().map(|p| p.position) else {
                    return false;
                };
                let yaw = f64::from(self.yaw).to_radians();
                [p.x - yaw.sin() * 1.5, p.y, p.z + yaw.cos() * 1.5]
            }
        };
        let mut tag = mob.tag.clone();
        commands::place_summoned(&mut tag, pos);
        if self.spawn_entity_from_nbt(tag).is_none() {
            return false;
        }
        self.swing_arm();
        true
    }

    /// Carry On's sneak right-click on a mob: it comes off the world with its data.
    pub(in crate::game) fn carry_on_pick_mob(&mut self, entity_id: i32) -> bool {
        if !crate::carry_on::mobs() || !self.carry_can_pick() {
            return false;
        }
        let Some(commands::Target::Mob(id)) = self.level_entity(entity_id) else {
            return false;
        };
        let Some(index) = self.mobs.iter().position(|m| m.id == id && !m.removed) else {
            return false;
        };
        if !self.mobs[index].alive() {
            return false;
        }
        let uuid = self.uuid_for(id);
        let kind = self.mobs[index].kind.id.clone();
        let tag = horizon_client::entity_nbt::mob_to_nbt(
            &self.mobs[index],
            uuid,
            None,
            Some(self.pack.assets.registry),
            |_| None,
        );
        self.remove_mob_now(id, false);
        self.carry_on = Some(Carried::Mob(Box::new(CarriedMob { kind, tag })));
        self.swing_arm();
        true
    }

    /// The server's carry sync (`horizon:carry_on_sync`): the window's copy of what the
    /// local player is carrying, which is what the first- and third-person draw reads.
    pub(in crate::game) fn apply_carry_on_sync(
        &mut self,
        carried: Option<horizon_protocol::carry_on_sync::Carried>,
    ) {
        use horizon_protocol::carry_on_sync as sync;
        self.carry_on = match carried {
            None => None,
            Some(sync::Carried::Block { state }) => Some(Carried::Block(Box::new(CarriedBlock {
                state,
                entity: None,
                name: None,
            }))),
            Some(sync::Carried::Mob { kind, data }) => Some(Carried::Mob(Box::new(CarriedMob {
                kind,
                tag: data,
            }))),
        };
    }

    /// The carried payload for the copy of the game that draws. A remote world's window
    /// keeps it in its own field; on a host the local player's authoritative state is the
    /// hub's guest record (the window copy is only swapped in for its own turn), so the
    /// owner's record is read when the local field is empty.
    pub(in crate::game) fn carried_for_render(&self) -> Option<&Carried> {
        if let Some(carried) = self.carry_on.as_ref() {
            return Some(carried);
        }
        let owner = self.serving.as_ref().map(|s| s.owner);
        let Some(hub) = self.lan.as_ref().map(|l| &l.hub) else {
            return None;
        };
        let owner = owner.or(hub.singleplayer_owner)?;
        hub.guests
            .iter()
            .find(|g| g.placed && g.uuid == owner)
            .and_then(|g| g.carry_on.as_ref())
    }

    /// Per-tick Carry On effects on the acting player: the carry slowdown as a movement
    /// speed modifier (removed the moment nothing is carried). Runs with the player's
    /// other per-tick server work, for the window's player and every guest alike.
    pub(in crate::game) fn carry_on_tick(&mut self) {
        const ID: &str = "shulkds:carry_on";
        let carrying = crate::carry_on::enabled() && self.carry_on.is_some();
        let slowdown = if carrying {
            f64::from(crate::carry_on::slowdown()).clamp(0.0, 0.95)
        } else {
            0.0
        };
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let Some(key) = player.attributes.key("minecraft:movement_speed") else {
            return;
        };
        let has = player.attributes.has_modifier(Some(key.clone()), ID).unwrap_or(false);
        let want = slowdown > 0.0;
        if has == want {
            return;
        }
        let _ = player.set_modifier(
            "minecraft:movement_speed",
            ID,
            -slowdown,
            "add_multiplied_base",
            want,
        );
    }

    /// Where the carry point is for this frame: the player model's OWN interpolated
    /// transform at `alpha` — the same position and body yaw the arms are drawn with — and
    /// the carry point ahead of the body on the ground plane (it never follows the look).
    /// Attaching to that (rather than keeping our own tick-by-tick copy) is what keeps the
    /// carried thing fixed between the hands while walking and turning.
    fn carry_attach(&self, alpha: f64) -> Option<([f64; 3], f32)> {
        if !crate::carry_on::enabled() || self.carried_for_render().is_none() {
            return None;
        }
        let m = self.player_model.as_ref()?;
        let a = alpha.clamp(0.0, 1.0) as f32;
        let yaw = horizon_client::mobs::anim::body_rot(m, a);
        let lerp = |from: f64, to: f64| from + (to - from) * alpha.clamp(0.0, 1.0);
        let (x, y, z) = (
            lerp(m.previous.x, m.position.x),
            lerp(m.previous.y, m.position.y),
            lerp(m.previous.z, m.position.z),
        );
        let eye = self
            .player
            .as_ref()
            .map_or_else(|| m.eye_height(), |p| f64::from(p.dimensions.eye_height));
        let r = f64::from(yaw).to_radians();
        Some((
            [
                x - r.sin() * CARRY_REACH,
                y + eye - CARRY_DROP,
                z + r.cos() * CARRY_REACH,
            ],
            yaw,
        ))
    }

    /// Carry On: draw the carried block as its own block model, held between the arms
    /// (first and third person alike) — the block's real model with its special
    /// block-entity model (a chest's lid, a skull, a banner) on top, the way a block
    /// display draws one. Its front faces the way the player faces (away from them).
    pub(in crate::game) fn carried_block_geometry(
        &self,
        camera: glam::DVec3,
        out: &mut Vec<super::Vertex>,
    ) {
        if self.spectator() {
            return;
        }
        let Some(Carried::Block(block)) = self.carried_for_render() else {
            return;
        };
        let Some(state) = horizon_client::entity_nbt::state_from_nbt(
            self.pack.assets.registry,
            &block.state,
        ) else {
            return;
        };
        let first_person = self.camera_type.is_first_person();
        if first_person && self.ui.hand_hidden() {
            return;
        }
        let Some((anchor, yaw)) = self.carry_attach(self.own_player_alpha()) else {
            return;
        };
        let center = glam::Vec3::new(
            (anchor[0] - camera.x) as f32,
            (anchor[1] - camera.y) as f32,
            (anchor[2] - camera.z) as f32,
        );
        let (bx, by, bz) = (
            anchor[0].floor() as i32,
            anchor[1].floor() as i32,
            anchor[2].floor() as i32,
        );
        let light = self.world.light(bx, by, bz);
        let packed = (u32::from(light >> 4) * 16) | ((u32::from(light & 15) * 16) << 8);
        // The block's own front (its `facing`, north for a chest's default model) goes the
        // way the player faces: rotation = front base - facing yaw.
        let front = self
            .pack
            .assets
            .registry
            .state(state)
            .and_then(|s| s.properties.get("facing"))
            .map_or(180.0_f32, |f| match f.as_str() {
                "south" => 0.0,
                "east" => -90.0,
                "west" => 90.0,
                _ => 180.0,
            });
        let scale = (if first_person { 0.75 } else { 0.60 }) * CARRY_MODEL_SCALE;
        let matrix = glam::Mat4::from_translation(center)
            * glam::Mat4::from_rotation_y((front - yaw).to_radians())
            * glam::Mat4::from_scale(glam::Vec3::splat(scale))
            * glam::Mat4::from_translation(glam::Vec3::splat(-0.5));
        let start = out.len();
        self.block_model_vertices(state, 42, matrix, packed, true, out);
        // A chest, head, banner and the like draws its special model on top.
        if self
            .res
            .facts()
            .get(state)
            .name
            .strip_prefix("minecraft:")
            .is_some_and(super::text_displays::has_special_model)
        {
            self.special_block_model(state, matrix, super::minecarts::special_light(packed), out);
        }
        self.lit_entity(start..out.len());
    }

    /// Carry On: keep the carried mob's render-only copy. Built from the mob's saved NBT
    /// once (rebuilt when that changes); its size and its place between the arms are set
    /// at the frame (`pose_carried_mob_preview`).
    pub(in crate::game) fn carry_on_preview_tick(&mut self) {
        let carrying = crate::carry_on::enabled() && self.carried_for_render().is_some();
        // The carry pose shows both arms out in front: in first person that means the
        // player's own arms are drawn (the engine's built-in first-person body) while
        // carrying, whatever client mod would otherwise decide it.
        crate::game::first_person_model::set_forced(carrying);
        let mob = match self.carried_for_render() {
            Some(Carried::Mob(mob)) => Some((**mob).clone()),
            _ => None,
        };
        let Some(mob) = mob.filter(|_| !self.spectator()) else {
            self.carried_mob_preview = None;
            return;
        };
        let first_person = self.camera_type.is_first_person();
        if first_person && self.ui.hand_hidden() {
            self.carried_mob_preview = None;
            return;
        }
        let stale = self
            .carried_mob_preview
            .as_ref()
            .is_none_or(|p| p.kind != mob.kind || p.tag != mob.tag);
        if stale {
            let built = horizon_client::entity_nbt::mob_from_nbt_remote(
                &mob.tag,
                self.res.mob_types(),
                u32::MAX,
                Some(self.pack.assets.registry),
            );
            self.carried_mob_preview = built.map(|model| {
                Box::new(CarriedMobPreview {
                    kind: mob.kind.clone(),
                    tag: mob.tag.clone(),
                    mob: model,
                })
            });
        }
    }

    /// Carry On: stand the carried mob's render-only copy on this frame's carry point —
    /// the arms' own interpolated transform — at carry size, facing the way the body
    /// faces, so it stays attached between the hands like the block.
    pub(in crate::game) fn pose_carried_mob_preview(&mut self) {
        let Some((anchor, yaw)) = self.carry_attach(self.own_player_alpha()) else {
            return;
        };
        let Some(preview) = self.carried_mob_preview.as_deref_mut() else {
            return;
        };
        let m = &mut preview.mob;
        m.extra.model_scale = CARRY_MODEL_SCALE;
        let height = f64::from(m.kind.height) * f64::from(CARRY_MODEL_SCALE);
        let at = horizon_core::geometry::Vec3::new(anchor[0], anchor[1] - height * 0.5, anchor[2]);
        m.previous = at;
        m.position = at;
        m.yaw = yaw;
        m.previous_yaw = yaw;
        m.body_yaw = yaw;
        m.previous_body_yaw = yaw;
        m.head_yaw = yaw;
        m.previous_head_yaw = yaw;
        m.head_pitch = 0.0;
        m.previous_head_pitch = 0.0;
        m.hurt_time = 0;
        m.death_time = 0;
    }

    /// The item that stands in for a carried thing: the block's own item, or a mob's
    /// spawn egg. Also the item dropped when a carrying player dies.
    pub(in crate::game) fn carried_item_for(&self, carried: &Carried) -> Option<ItemStack> {
        let item = match carried {
            Carried::Block(block) => {
                let state = horizon_client::entity_nbt::state_from_nbt(
                    self.pack.assets.registry,
                    &block.state,
                )?;
                let item = self.res.facts().get(state).item.clone();
                if item.is_empty() || &*item == "minecraft:air" {
                    return None;
                }
                item
            }
            Carried::Mob(mob) => {
                let egg = format!("{}_spawn_egg", mob.kind);
                if self.res.items().get(&egg).is_none() {
                    return None;
                }
                egg.into()
            }
        };
        Some(ItemStack::new(&item, 1))
    }

    /// Would a block at `pos` land on the acting player (who stands in the way)?
    fn carry_block_hits_player(&self, pos: [i32; 3]) -> bool {
        let Some(p) = self.player.as_ref().map(|p| p.position) else {
            return false;
        };
        let (px, py, pz) = (p.x, p.y, p.z);
        // The player's box: 0.6 wide, 1.8 tall.
        let (x0, x1) = (px - 0.3, px + 0.3);
        let (z0, z1) = (pz - 0.3, pz + 0.3);
        let (bx, by, bz) = (f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2]));
        x0 < bx + 1.0
            && x1 > bx
            && py < by + 1.0
            && py + 1.8 > by
            && z0 < bz + 1.0
            && z1 > bz
    }
}

/// How far ahead of the player's eyes the carry point sits, horizontally.
const CARRY_REACH: f64 = 0.555;
/// How far below the eyes the carry point sits (between the arms, in front of the chest).
const CARRY_DROP: f64 = 0.45;
/// Carry On's carry size for the carried models: everything drawn in the arms (block or
/// mob, first or third person) is shrunk by this factor.
const CARRY_MODEL_SCALE: f32 = 0.67;
