//! The per-slot resolver (RF design 7.3, EN2): walk a slot's priority list and return one target
//! or a skip with its reason. It never downgrades: a piece that holds an earlier entry of its own
//! list, or a Forge or Awe enhancement its list does not name, is not given a lower one. Pure:
//! it reads the facts, the player, the unlock table and the last shop listings it is handed, and
//! sends nothing.

use super::model::{
    EnhancePicks, Facts, Holds, Kind, Pick, Piece, Pieces, Player, QUOTE_CAP, Slot, plain,
};
use super::shops::{self, Reach, Refusal};
use super::unlocks::{UnlockState, UnlockTable};
use crate::game::state::ShopItem;
use std::collections::{BTreeMap, BTreeSet};

/// Longest class name kept in a conflict note (class names are text from the setup file).
const CLASS_NAME_CAP: usize = QUOTE_CAP;

static NO_ITEMS: BTreeSet<i32> = BTreeSet::new();

/// What asked for the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Class equip, level-up or a run's end: only confirmed classes, never an item an automatic
    /// trigger changed in the last 24 hours, never an item confirmed classes disagree on.
    Automatic,
    /// The owner's "Enhance now": the current class's picks, as shown in the preview.
    Manual,
}

/// Everything the resolver reads.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub facts: &'a Facts,
    pub player: Player,
    pub unlocks: &'a UnlockTable,
    /// The listings the game last sent, by shop id. A shop not in it has not been read yet.
    pub listings: &'a BTreeMap<i32, Vec<ShopItem>>,
    /// Shop homes learned on this install (shop id to the map it is opened from).
    pub homes: &'a BTreeMap<i32, String>,
    pub trigger: Trigger,
    /// CharItemIDs whose enhancement an automatic trigger or a script changed in the last 24
    /// hours (from the enhanced-items record).
    pub changed_recently: &'a BTreeSet<i32>,
}

/// The enhancement to put on a piece.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Its position in the slot's list.
    pub index: usize,
    pub pick: Pick,
    pub shop_id: i32,
    pub reach: Reach,
    /// The listing to buy, from that shop's last listings; `None` until the shop has been read
    /// (resolve again once it has: the listing can also show the piece is already done).
    pub listing: Option<ShopItem>,
}

/// Why a slot is left as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// The class has no picks at all. Nothing is bought, never a default.
    NoPicksForClass,
    NoPicksForSlot,
    /// An automatic trigger and the owner has not confirmed this class's picks.
    NotConfirmed,
    /// The owner set "keep what is on it" for this slot.
    Keep,
    NothingEquipped,
    /// An automatic trigger or a script changed this item in the last 24 hours.
    ChangedRecently,
    /// The piece holds ids the facts do not explain.
    Unreadable {
        pattern: i32,
        proc_id: i32,
    },
    /// No entry of the list is unlocked, sold and listed for the player now.
    NothingAvailable,
    /// The piece holds this entry of its list, earlier than anything that can be bought now.
    HoldsEarlierPick {
        index: usize,
    },
    /// The piece holds the target at the best level a listing offers.
    Done {
        level: i32,
    },
    /// The piece holds a Forge or Awe enhancement its list does not name, and the target is a
    /// lower kind (allowed only for a slot in `replace_unlisted`).
    WouldDowngrade {
        held: Pick,
        target: Pick,
    },
    /// Confirmed classes want different enhancements on this shared piece (EN17).
    Conflict {
        wants: Vec<(String, Pick)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Target(Target),
    Skip(Skip),
}

/// Why an entry of the list was passed over on the way to the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassedOver {
    /// The entry does not make sense for this slot (an unknown name, Awe on a cape).
    Invalid(String),
    /// No known shop sells it.
    NotSold,
    Locked {
        unlock: String,
    },
    /// Neither the game state nor a hand tick says whether it is unlocked.
    UnlockUnknown {
        unlock: String,
    },
    /// The shop was read and no listing of it may be bought (empty: the shop does not list it).
    NoListing {
        shop_id: i32,
        refused: Vec<Refusal>,
    },
    /// The map this shop is opened from is not known yet (D2 option A): the shop is shown in
    /// the plan and never opened, so a later entry whose shop can be reached is taken instead.
    ShopMapUnknown {
        shop_id: i32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tried {
    pub index: usize,
    pub why: PassedOver,
}

/// The resolver's answer for one slot.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub slot: Slot,
    /// What the piece holds now (`Nothing` when no piece is equipped).
    pub holds: Holds,
    pub outcome: Outcome,
    /// Entries passed over before the target, in list order.
    pub passed_over: Vec<Tried>,
}

impl Resolution {
    pub fn target(&self) -> Option<&Target> {
        match &self.outcome {
            Outcome::Target(t) => Some(t),
            Outcome::Skip(_) => None,
        }
    }

    pub fn skip(&self) -> Option<&Skip> {
        match &self.outcome {
            Outcome::Skip(s) => Some(s),
            Outcome::Target(_) => None,
        }
    }

    /// The enhancement this class wants on the piece: the target, or what it holds when the
    /// class is content with it (done, an earlier entry, kept, or kept from a downgrade).
    pub fn wants(&self) -> Option<&Pick> {
        match &self.outcome {
            Outcome::Target(t) => Some(&t.pick),
            Outcome::Skip(
                Skip::Done { .. }
                | Skip::HoldsEarlierPick { .. }
                | Skip::Keep
                | Skip::WouldDowngrade { .. },
            ) => self.holds.pick(),
            Outcome::Skip(_) => None,
        }
    }

    /// The outcome in plain words, for the plan.
    pub fn text(&self, facts: &Facts) -> String {
        let name = |p: &Pick| facts.describe(self.slot, p);
        match &self.outcome {
            Outcome::Target(t) => {
                let reach = match &t.reach {
                    Reach::Map(m) => format!("in {m}"),
                    Reach::PreviewOnly => {
                        "preview only: the map this shop opens from is not known yet".into()
                    }
                };
                let listing = t.listing.as_ref().map_or_else(
                    || "price known once the shop is read".to_string(),
                    |l| format!("level {}, {} gold", l.level, l.cost),
                );
                format!(
                    "{} from shop {} ({reach}), {listing}",
                    name(&t.pick),
                    t.shop_id
                )
            }
            Outcome::Skip(s) => match s {
                Skip::NoPicksForClass => "no picks for this class".into(),
                Skip::NoPicksForSlot => "no picks for this slot".into(),
                Skip::NotConfirmed => "picks not confirmed for this class".into(),
                Skip::Keep => "set to keep what is on it".into(),
                Skip::NothingEquipped => "nothing equipped".into(),
                Skip::ChangedRecently => "changed in the last 24 hours".into(),
                Skip::Unreadable { pattern, proc_id } => {
                    format!(
                        "holds an enhancement BeastQuest cannot read (pattern {pattern}, proc {proc_id}), left as it is"
                    )
                }
                Skip::NothingAvailable => "nothing in the list can be bought now".into(),
                Skip::HoldsEarlierPick { .. } => match self.holds.pick() {
                    Some(p) => format!("already holds {}, earlier in the list", name(p)),
                    None => "already holds an earlier entry of the list".into(),
                },
                Skip::Done { level } => match self.holds.pick() {
                    Some(p) => format!("already holds {} at level {level}", name(p)),
                    None => format!("already done at level {level}"),
                },
                Skip::WouldDowngrade { held, target } => format!(
                    "holds {}, which the list does not name; {} would be a lower kind",
                    name(held),
                    name(target)
                ),
                Skip::Conflict { wants } => {
                    let each: Vec<String> = wants
                        .iter()
                        .map(|(c, p)| format!("{c} wants {}", name(p)))
                        .collect();
                    format!("classes disagree: {}", each.join(", "))
                }
            },
        }
    }
}

/// Resolves one slot of a class's picks for the piece equipped there.
pub fn resolve_slot(
    ctx: &Context,
    picks: Option<&EnhancePicks>,
    slot: Slot,
    piece: Option<&Piece>,
) -> Resolution {
    let facts = ctx.facts;
    let holds = piece.map_or(Holds::Nothing, |p| {
        facts.read_holds(slot, p.pattern, p.proc_id)
    });
    let mut passed_over = Vec::new();
    let outcome = walk(ctx, picks, slot, piece, &holds, &mut passed_over);
    Resolution {
        slot,
        holds,
        outcome,
        passed_over,
    }
}

fn walk(
    ctx: &Context,
    picks: Option<&EnhancePicks>,
    slot: Slot,
    piece: Option<&Piece>,
    holds: &Holds,
    passed_over: &mut Vec<Tried>,
) -> Outcome {
    let skip = Outcome::Skip;
    let Some(picks) = picks.filter(|p| !p.is_empty()) else {
        return skip(Skip::NoPicksForClass);
    };
    if ctx.trigger == Trigger::Automatic && !picks.confirmed {
        return skip(Skip::NotConfirmed);
    }
    let list = picks.list(slot);
    if list.is_empty() {
        return skip(Skip::NoPicksForSlot);
    }
    if picks.keeps(slot) {
        return skip(Skip::Keep);
    }
    let Some(piece) = piece else {
        return skip(Skip::NothingEquipped);
    };
    if ctx.trigger == Trigger::Automatic && ctx.changed_recently.contains(&piece.char_item_id) {
        return skip(Skip::ChangedRecently);
    }
    if let Holds::Unknown { pattern, proc_id } = *holds {
        return skip(Skip::Unreadable { pattern, proc_id });
    }
    let entries: Vec<Result<Pick, String>> = list
        .iter()
        .map(|e| ctx.facts.pick_of(slot, e, list))
        .collect();
    let held = holds.pick();
    let held_index = held.and_then(|h| entries.iter().position(|p| p.as_ref().ok() == Some(h)));

    // The target is the first entry that is unlocked, sold, listed for the player and whose shop
    // can be reached under D2 (RF design 7.3). An entry whose shop's map is not known yet is
    // passed over like a locked one; when no entry can be reached, the first of those is the
    // target, preview only, so the plan still shows what the list asks for and the executor
    // opens nothing.
    let mut target = None;
    let mut preview: Option<Target> = None;
    for (index, entry) in entries.iter().enumerate() {
        let pick = match entry {
            Ok(p) => p,
            Err(why) => {
                passed_over.push(Tried {
                    index,
                    why: PassedOver::Invalid(why.clone()),
                });
                continue;
            }
        };
        match available(ctx, slot, pick) {
            Ok((shop_id, listing)) => {
                let reach = shops::reach(ctx.facts, shop_id, ctx.homes);
                let found = Target {
                    index,
                    pick: pick.clone(),
                    shop_id,
                    reach,
                    listing,
                };
                if found.reach == Reach::PreviewOnly {
                    passed_over.push(Tried {
                        index,
                        why: PassedOver::ShopMapUnknown { shop_id },
                    });
                    preview.get_or_insert(found);
                    continue;
                }
                target = Some(found);
                break;
            }
            Err(why) => passed_over.push(Tried { index, why }),
        }
    }
    let target = match (target, preview) {
        (Some(t), _) => t,
        (None, Some(p)) => {
            passed_over.retain(|t| t.index < p.index);
            p
        }
        (None, None) => return skip(Skip::NothingAvailable),
    };

    match held_index {
        Some(h) if h < target.index => return skip(Skip::HoldsEarlierPick { index: h }),
        Some(h) if h == target.index => {
            // Done means the best level a listing offers, not the player's level (so a level-up
            // does not re-buy everything). With the shop not read yet, the player's level bounds
            // every listing, so a piece at that level is done too.
            let best = target
                .listing
                .as_ref()
                .map_or(ctx.player.level, |l| l.level);
            if piece.level >= best {
                return skip(Skip::Done { level: piece.level });
            }
        }
        _ => {}
    }
    if let Some(held) = held {
        let named = entries.iter().flatten().any(|p| p.same_special(held));
        if !named
            && held.kind() > Kind::Normal
            && target.pick.kind() < held.kind()
            && !picks.replaces_unlisted(slot)
        {
            return skip(Skip::WouldDowngrade {
                held: held.clone(),
                target: target.pick,
            });
        }
    }
    Outcome::Target(target)
}

/// The shop and listing for `pick`, or why it cannot be bought now.
fn available(
    ctx: &Context,
    slot: Slot,
    pick: &Pick,
) -> Result<(i32, Option<ShopItem>), PassedOver> {
    let facts = ctx.facts;
    let unlock = match pick {
        Pick::Normal { .. } => None,
        Pick::ForgePlain => facts.forge.slot(slot).map(|f| f.unlock.clone()),
        Pick::Awe { proc_id: id, .. } | Pick::ForgeSpecial { id } => {
            let special = facts
                .special_by_id(slot, *id)
                .filter(|s| s.buyable)
                .ok_or(PassedOver::NotSold)?;
            Some(special.unlock.clone().ok_or(PassedOver::NotSold)?)
        }
    };
    let shop_id =
        shops::shop_for(facts, slot, pick, ctx.player.level).ok_or(PassedOver::NotSold)?;
    if let Some(unlock) = unlock {
        match ctx.unlocks.state(&unlock) {
            UnlockState::Unlocked => {}
            UnlockState::Locked => return Err(PassedOver::Locked { unlock }),
            UnlockState::Unknown => return Err(PassedOver::UnlockUnknown { unlock }),
        }
    }
    let listing = match ctx.listings.get(&shop_id) {
        None => None,
        Some(items) => {
            let best = shops::best_listing(facts, slot, pick, items, ctx.player);
            Some(best.map_err(|refused| PassedOver::NoListing { shop_id, refused })?)
        }
    };
    Ok((shop_id, listing))
}

/// A class and its picks.
#[derive(Clone, Copy, Debug)]
pub struct ClassPicks<'a> {
    pub name: &'a str,
    pub picks: &'a EnhancePicks,
}

/// Confirmed classes that want different enhancements on one shared piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub slot: Slot,
    pub wants: Vec<(String, Pick)>,
}

/// The plan for the current class: one resolution per slot, plus the shared pieces confirmed
/// classes disagree on.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub slots: Vec<Resolution>,
    pub conflicts: Vec<Conflict>,
}

impl Plan {
    pub fn get(&self, slot: Slot) -> Option<&Resolution> {
        self.slots.iter().find(|r| r.slot == slot)
    }

    pub fn targets(&self) -> impl Iterator<Item = (Slot, &Target)> {
        self.slots
            .iter()
            .filter_map(|r| Some((r.slot, r.target()?)))
    }
}

/// Plans every slot of `current` for the equipped `pieces`. The weapon, cape and helm are shared
/// by every class (RF design EN17, inferred): when `current` and any confirmed class in `others`
/// want different enhancements on one, the plan names the conflict, and for an automatic trigger
/// that piece is left as it is. "Enhance now" keeps the current class's target. A slot the
/// current class wants nothing on has no conflict in its plan, whatever other classes want
/// there: this plan changes nothing on that piece, and each class's own plan names the
/// conflicts it is part of.
pub fn plan(ctx: &Context, current: ClassPicks, others: &[ClassPicks], pieces: &Pieces) -> Plan {
    let mut slots: Vec<Resolution> = Slot::ALL
        .iter()
        .map(|&s| resolve_slot(ctx, Some(current.picks), s, pieces.get(s)))
        .collect();
    // What another class wants is read without the automatic-only gates, which say when to act,
    // not what the class wants.
    let wants_ctx = Context {
        trigger: Trigger::Manual,
        changed_recently: &NO_ITEMS,
        ..*ctx
    };
    let mut conflicts = Vec::new();
    for slot in Slot::SHARED {
        let Some(mine) = slots.iter_mut().find(|r| r.slot == slot) else {
            continue;
        };
        let Some(my_pick) = mine.wants() else {
            continue;
        };
        let cap = |n: &str| plain(n, CLASS_NAME_CAP);
        let mut wants: Vec<(String, Pick)> = vec![(cap(current.name), my_pick.clone())];
        for other in others.iter().filter(|o| {
            o.picks.confirmed && !o.name.trim().eq_ignore_ascii_case(current.name.trim())
        }) {
            let theirs = resolve_slot(&wants_ctx, Some(other.picks), slot, pieces.get(slot));
            if let Some(p) = theirs.wants() {
                wants.push((cap(other.name), p.clone()));
            }
        }
        if wants.iter().all(|(_, p)| p == &wants[0].1) {
            continue;
        }
        if ctx.trigger == Trigger::Automatic && mine.target().is_some() {
            mine.outcome = Outcome::Skip(Skip::Conflict {
                wants: wants.clone(),
            });
        }
        conflicts.push(Conflict { slot, wants });
    }
    Plan { slots, conflicts }
}

/// Whether a script may put `requested` on the piece in `slot` (RF design 7.3, EN14). Refused
/// when the slot is kept, when the item was changed in the last 24 hours, when the piece holds
/// an entry of the class's own list and `requested` is not an earlier entry, or when it would
/// replace a Forge or Awe enhancement the list does not name with a lower kind.
pub fn check_requested(
    ctx: &Context,
    picks: Option<&EnhancePicks>,
    slot: Slot,
    piece: &Piece,
    requested: &Pick,
) -> Result<(), Skip> {
    let facts = ctx.facts;
    let empty = EnhancePicks::default();
    let picks = picks.unwrap_or(&empty);
    if picks.keeps(slot) {
        return Err(Skip::Keep);
    }
    if ctx.changed_recently.contains(&piece.char_item_id) {
        return Err(Skip::ChangedRecently);
    }
    let held = match facts.read_holds(slot, piece.pattern, piece.proc_id) {
        Holds::Unknown { pattern, proc_id } => return Err(Skip::Unreadable { pattern, proc_id }),
        Holds::Nothing => return Ok(()),
        Holds::Pick(p) => p,
    };
    if &held == requested {
        return Ok(());
    }
    let list = picks.list(slot);
    let entries: Vec<Pick> = list
        .iter()
        .filter_map(|e| facts.pick_of(slot, e, list).ok())
        .collect();
    if let Some(h) = entries.iter().position(|p| p == &held) {
        return match entries.iter().position(|p| p == requested) {
            Some(r) if r < h => Ok(()),
            _ => Err(Skip::HoldsEarlierPick { index: h }),
        };
    }
    let named = entries.iter().any(|p| p.same_special(&held));
    if !named
        && held.kind() > Kind::Normal
        && requested.kind() < held.kind()
        && !picks.replaces_unlisted(slot)
    {
        return Err(Skip::WouldDowngrade {
            held,
            target: requested.clone(),
        });
    }
    Ok(())
}
