//! The game options loaded plugins changed, so that a plugin's end puts them back.

use crate::Bot;
use crate::engine::options::{BotOptions, OptionField};
use parking_lot::Mutex;
use std::sync::{Arc, Weak};

/// What one setter changes. `LowResource` is kept apart from the tab's options.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Fields(&'static [OptionField]),
    LowResource,
}

struct Change {
    /// The plugin load that made it.
    load: u64,
    bot: Weak<Bot>,
    target: Target,
    before: Vec<i32>,
    set: Vec<i32>,
}

/// Oldest change first.
static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());

fn read(bot: &Bot, target: Target) -> Vec<i32> {
    match target {
        Target::Fields(fields) => {
            let own = bot.options.own();
            fields.iter().map(|field| field.read(&own)).collect()
        }
        Target::LowResource => vec![i32::from(bot.options.is_low_resource_mode())],
    }
}

fn record(load: u64, bot: &Arc<Bot>, target: Target, before: Vec<i32>, changes: &mut Vec<Change>) {
    let set = read(bot, target);
    let mine = changes
        .iter()
        .position(|c| c.load == load && c.target == target)
        .map(|at| changes.remove(at))
        // One the owner changed since is the owner's: what counts is what was there just now.
        .filter(|c| c.set == before);
    let before = mine.map_or(before, |c| c.before);
    if before != set {
        changes.push(Change { load, bot: Arc::downgrade(bot), target, before, set });
    }
}

/// Changes `fields` of the tab's options for the plugin load `load`, unless `open` says it is over.
pub(super) fn set(
    load: u64,
    open: impl Fn() -> bool,
    bot: &Arc<Bot>,
    fields: &'static [OptionField],
    change: impl FnOnce(&mut BotOptions),
) {
    let mut changes = CHANGES.lock();
    if !open() {
        return;
    }
    let target = Target::Fields(fields);
    let before = read(bot, target);
    let options = bot.options.update(change);
    record(load, bot, target, before, &mut changes);
    bot.apply_live_options(options);
}

pub(super) fn set_low_resource(load: u64, open: impl Fn() -> bool, bot: &Arc<Bot>, enabled: bool) {
    let mut changes = CHANGES.lock();
    if !open() {
        return;
    }
    let before = read(bot, Target::LowResource);
    bot.set_low_resource_mode(enabled);
    record(load, bot, Target::LowResource, before, &mut changes);
}

/// Puts back what the plugin load `load` changed and nobody has changed since.
pub(super) fn restore(load: u64) {
    let mut changes = CHANGES.lock();
    let mut at = 0;
    while at < changes.len() {
        if changes[at].load != load {
            at += 1;
            continue;
        }
        let mine = changes.remove(at);
        let Some(bot) = mine.bot.upgrade() else {
            continue;
        };
        // A plugin that changed it later goes back to what this one found, not to what it set.
        for later in &mut changes[at..] {
            if later.target == mine.target && later.bot.ptr_eq(&mine.bot) && later.before == mine.set {
                later.before.clone_from(&mine.before);
            }
        }
        if read(&bot, mine.target) != mine.set {
            continue;
        }
        match mine.target {
            Target::Fields(fields) => bot.change_options(|options| {
                for (field, value) in fields.iter().zip(&mine.before) {
                    field.write(options, *value);
                }
            }),
            Target::LowResource => bot.set_low_resource_mode(mine.before[0] != 0),
        }
    }
}
