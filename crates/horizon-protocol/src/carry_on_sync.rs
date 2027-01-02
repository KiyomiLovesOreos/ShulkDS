//! Carry On sync: what the local player is carrying, sent by a Horizon server to that
//! player's Horizon client so the window draws the block or mob in the player's arms.
//!
//! Vanilla carries nothing for it. A payload is one kind byte:
//!
//! * `0` — the hands are empty again (set down, or the carry was dropped).
//! * `1` — a carried block, its block state as network NBT (the same state the player
//!   save keeps): the client draws the block's model from it.
//! * `2` — a carried mob, its saved entity NBT: the client draws the mob's model from it.
//!
//! The channel is an engine declaration in the negotiated payload table
//! (`raw_payloads::engine`): a Horizon server offers it, and only a peer that offers it at
//! [`VERSION`] is sent anything. A vanilla client never does.
use crate::{
    buf::{Reader, Writer},
    Error, Result,
};
use horizon_core::nbt::{self, Tag};

/// The custom payload channel, clientbound only.
pub const CHANNEL: &str = "horizon:carry_on_sync";
/// The channel's exact declaration version in the negotiated table.
pub const VERSION: &str = "1";

/// What the carrying player holds in their arms.
#[derive(Clone, Debug, PartialEq)]
pub enum Carried {
    /// A picked-up block: its state as the client's block-state NBT (`Name` and
    /// `Properties`), the same value the player save's carry field keeps.
    Block { state: Tag },
    /// A picked-up mob: its type id and its saved entity NBT, the whole of what it was.
    Mob { kind: String, data: Tag },
}

/// The longest type id a carried mob's kind may be.
pub const MAX_KIND: usize = 256;

/// Limits on the carried NBT: an entity's saved data with its inventory and gear, nothing
/// remote.
pub fn nbt_limits() -> nbt::Limits {
    nbt::Limits::default()
}

/// A message's payload for `carried` (`None` empties the carrier).
pub fn encode(carried: Option<&Carried>) -> Result<Vec<u8>> {
    let mut w = Writer::new();
    match carried {
        None => w.u8(0),
        Some(Carried::Block { state }) => {
            w.u8(1);
            w.nbt(state);
        }
        Some(Carried::Mob { kind, data }) => {
            w.u8(2);
            w.string(kind);
            w.nbt(data);
        }
    }
    Ok(w.data)
}

/// A payload's carried state; an error for an unknown kind, a cut payload or trailing
/// bytes.
pub fn decode(data: &[u8]) -> Result<Option<Carried>> {
    let mut r = Reader::new(data);
    let carried = match r.u8()? {
        0 => None,
        1 => Some(Carried::Block {
            state: r.nbt_within(nbt_limits())?,
        }),
        2 => Some(Carried::Mob {
            kind: r.string(MAX_KIND)?,
            data: r.nbt_within(nbt_limits())?,
        }),
        kind => return Err(Error::new(format!("carry on sync: kind {kind}"))),
    };
    if r.remaining() > 0 {
        return Err(Error::new("carry on sync: trailing bytes"));
    }
    Ok(carried)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_block_and_mob_round_trip() {
        let block = Carried::Block {
            state: Tag::Compound(
                [
                    ("Name".into(), Tag::String("minecraft:chest".into())),
                    (
                        "Properties".into(),
                        Tag::Compound([("facing".into(), Tag::String("north".into()))].into()),
                    ),
                ]
                .into(),
            ),
        };
        assert_eq!(decode(&encode(Some(&block)).unwrap()).unwrap(), Some(block));
        let mob = Carried::Mob {
            kind: "minecraft:sheep".into(),
            data: Tag::Compound([("id".into(), Tag::String("minecraft:sheep".into()))].into()),
        };
        assert_eq!(decode(&encode(Some(&mob)).unwrap()).unwrap(), Some(mob));
        assert_eq!(decode(&encode(None).unwrap()).unwrap(), None);
    }

    #[test]
    fn a_bad_payload_is_refused() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[3]).is_err());
        assert!(decode(&[0, 0]).is_err());
    }
}
