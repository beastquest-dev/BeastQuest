//! The AIO Beast commands: `aio.state`, `aio.goals.set`, `aio.start` and `aio.stop`. Every run
//! the plan starts for an agent goes through the same checks as `bot.start`, asked again each
//! time.

use super::caps::{Cap, Role};
use super::exec::{self, ControlHost, Session};
use super::permit::Rights;
use super::protocol::{ControlError, ErrorCode, Params};
use crate::Bot;
use crate::aio::goals::{Goal, GoalBook, Goals};
use crate::aio::run::{Caller, login_of};
use crate::script_library::skua::SkuaStart;
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

fn refused(why: impl Into<String>) -> ControlError {
    ControlError::new(ErrorCode::Refused, why)
}

/// The names in the answer that come from the game or its files.
const UNTRUSTED: [&str; 10] = [
    "/why",
    "/options/approved_purchases/*",
    "/step/title",
    "/step/spot",
    "/next/*",
    "/skipped/*/title",
    "/skipped/*/reason",
    "/done/*",
    "/goals/*/name",
    "/goals/*/names/*",
];

pub(super) fn state(bot: &Bot) -> Result<Value, ControlError> {
    let mut answer = serde_json::to_value(bot.aio.snapshot())
        .map_err(|e| ControlError::new(ErrorCode::Internal, e.to_string()))?;
    let book = login_of(bot).map(|login| GoalBook::of_login(&login)).transpose().map_err(refused)?;
    let goals = book.as_ref().map(|book| &book.goals);
    answer["goals"] = json!(goals.map(Goals::list));
    answer["own_order"] = json!(goals.map(Goals::own_order));
    answer["options"] = json!(goals.map(|goals| &goals.options));
    answer["goals_note"] = json!(book.as_ref().and_then(|book| book.note.as_deref()));
    answer["untrusted_paths"] = json!(UNTRUSTED);
    Ok(answer)
}

/// One goal of the list. A name that is not one of its fields is refused, so a typing mistake
/// never saves a goal other than the one meant.
fn goal(at: usize, value: &Value) -> Result<Goal, ControlError> {
    let bad = |why: String| ControlError::bad_request(format!("goal {}: {why}", at + 1));
    let goal: Goal = serde_json::from_value(value.clone()).map_err(|e| bad(e.to_string()))?;
    let known = serde_json::to_value(&goal).map_err(|e| bad(e.to_string()))?;
    let extra = value.as_object().and_then(|fields| fields.keys().find(|name| known.get(name).is_none()));
    match extra {
        Some(name) => Err(bad(format!("unknown field `{name}`"))),
        None => Ok(goal),
    }
}

pub(super) fn set_goals(bot: &Bot, p: &Params<'_>) -> Result<Value, ControlError> {
    let Some(Value::Array(wanted)) = p.get("goals") else {
        return Err(ControlError::bad_request("`goals` must be a list of goals"));
    };
    let mut goals = Goals::default();
    for (at, value) in wanted.iter().enumerate() {
        let Goal { kind, paused } = goal(at, value)?;
        goals.add(kind).map_err(|why| ControlError::bad_request(format!("goal {}: {why}", at + 1)))?;
        goals.pause(at, paused);
    }
    if p.bool_or("own_order", false)? {
        goals.use_own_order();
    }
    let (rank_classes, use_boosts) = (p.opt_bool("rank_classes")?, p.opt_bool("use_boosts")?);

    exec::need_login(bot)?;
    if bot.aio.is_active() {
        return Err(refused("AIO Beast is running. Stop it first, then change the goals."));
    }
    let login = login_of(bot).ok_or_else(|| ControlError::new(ErrorCode::NotLoggedIn, "log in first (in the app)"))?;
    let mut book = GoalBook::of_login(&login).map_err(refused)?;
    if book.read_only {
        return Err(refused(book.note.unwrap_or_else(|| "Your saved goals can't be changed.".into())));
    }
    goals.options = book.goals.options.clone();
    if let Some(on) = rank_classes {
        goals.options.rank_classes = on;
    }
    if use_boosts.is_some() {
        goals.options.use_boosts = use_boosts;
    }
    book.goals = goals;
    book.save().map_err(refused)?;
    crate::aio::goals::changed_by_command();
    state(bot)
}

/// The control session that pressed Start. Each run of the plan asks what the session may do
/// then, not what it could do when the plan began.
pub(super) struct ControlCaller {
    pub host: Weak<ControlHost>,
    pub session: Session,
}

/// The player approves library scripts for his own starts, so an agent's plan leaves them out.
const OWNER_ONLY: &str = "start AIO Beast yourself for this story";

impl Caller for ControlCaller {
    fn start(&self, bot: &Arc<Bot>, hold_back: Rights) -> Result<(), String> {
        self.start_class(bot, hold_back, None)
    }

    fn start_class(&self, bot: &Arc<Bot>, hold_back: Rights, class: Option<&crate::aio::classes::ClassStart>) -> Result<(), String> {
        let host = self.host.upgrade().ok_or("BeastQuest is closing.")?;
        if class.is_some() {
            // A script helper never plays a class route; only the owner or an assistant does.
            if self.session.role != Role::Agent {
                return Err("A script helper cannot start a class route. Start AIO Beast yourself for this class.".into());
            }
            let released = !hold_back.has(super::permit::Right::Bank) || !hold_back.has(super::permit::Right::Shop);
            if released && !host.risky_for_agents() {
                return Err("Class purchases and bank moves need Allow risky actions.".into());
            }
        }
        exec::start_checked_without(&host, &self.session, bot, hold_back, class).map_err(|e| e.message)
    }

    fn script(&self, _: &Arc<Bot>, _: &SkuaStart, _: &dyn Fn() -> bool) -> Result<(), String> {
        Err(OWNER_ONLY.into())
    }

    fn no_scripts(&self) -> Option<&'static str> {
        Some(OWNER_ONLY)
    }

    /// The same right as `shop.buy`, looked up each time.
    fn may_enhance(&self) -> bool {
        self.host.upgrade().is_some_and(|host| {
            host.effective_caps(&self.session).has(Cap::Shop)
                && !(self.session.role == Role::Agent && host.agents_are_off())
        })
    }
}

pub(super) fn start(host: &ControlHost, session: &Session, bot: &Arc<Bot>) -> Result<Value, ControlError> {
    exec::need_login(bot)?;
    if bot.aio.is_active() {
        return state(bot);
    }
    exec::refuse_while_cs_runs(bot)?;
    if host.agents_are_off() {
        return Err(refused("AI Control was turned off"));
    }
    let host = host
        .handle()
        .ok_or_else(|| ControlError::new(ErrorCode::Internal, "the control host has no owner"))?;
    bot.aio
        .start(bot, Box::new(ControlCaller { host, session: session.clone() }))
        .map_err(refused)?;
    state(bot)
}

pub(super) fn stop(bot: &Bot) -> Result<Value, ControlError> {
    bot.aio.stop(bot);
    state(bot)
}
