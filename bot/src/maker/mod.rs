//! Offline goal reader and planner. Only declarative chains cross the run boundary.
use crate::gbot::{BoostEntry, BotCommand, BotConfig, SkillEntry, StatementKind as S};
use crate::script_library::chain::{ChainStep, FarmSection, QuestChain};
use serde::{Deserialize, Serialize};
mod reader;
mod routes;
mod share;
pub use reader::*;
pub use routes::*;
pub use share::*;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Until {
    Level(u32),
    Gold(u32),
    Reputation(String, u32),
    Reward(String, u32),
}
impl Until {
    pub fn check(&self) -> Result<BotCommand, String> {
        let valid =
            |s: &str| !s.is_empty() && s.len() <= 128 && !s.contains(['{', '[', '%', '\n', '\r']);
        let (kind, value1, value2) = match self {
            Self::Level(n @ 1..=100) => (S::LevelGreaterThan, (n - 1).to_string(), String::new()),
            Self::Gold(n @ 1..=2_000_000_000) => {
                (S::GoldGreaterThan, (n - 1).to_string(), String::new())
            }
            Self::Reputation(name, n @ 1..=10) if valid(name) => {
                (S::FactionRankGreaterThan, name.clone(), (n - 1).to_string())
            }
            Self::Reward(name, n @ 1..=100000) if valid(name) => {
                (S::InInventory, name.clone(), n.to_string())
            }
            _ => return Err("Check the target name and amount.".into()),
        };
        Ok(BotCommand::Statement {
            kind,
            value1,
            value2,
        })
    }
    pub fn label(&self) -> String {
        match self {
            Self::Level(n) => format!("level {n}"),
            Self::Gold(n) => format!("{n} gold"),
            Self::Reputation(s, n) => format!("{s} rank {n}"),
            Self::Reward(s, n) => format!("{n} {s}"),
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub rest: u8,
    pub skills: Vec<u8>,
    pub boosts: Vec<(i32, String)>,
    pub reconnect: bool,
    pub pickup_all: bool,
    pub stop_at: String,
    pub bank: bool,
    pub retry: bool,
}
impl Settings {
    pub fn apply(&self, c: &mut BotConfig) -> Result<(), String> {
        if self.rest > 100
            || self.skills.len() > 12
            || self.skills.iter().any(|s| !(1..=4).contains(s))
            || self.boosts.len() > 16
            || self
                .boosts
                .iter()
                .any(|(id, s)| *id <= 0 || s.len() > 100 || !s.to_lowercase().contains("boost"))
        {
            return Err("Check the health, boosts and skill order.".into());
        }
        if !self.stop_at.is_empty() {
            self.deadline()?;
        }
        c.rest_below = self.rest;
        c.auto_relogin = self.reconnect;
        c.enable_pickup_all = self.pickup_all;
        c.enable_pickup |= self.pickup_all;
        c.skills = self
            .skills
            .iter()
            .map(|s| SkillEntry {
                index: s.to_string(),
                text: s.to_string(),
                ..Default::default()
            })
            .collect();
        c.boosts = self
            .boosts
            .iter()
            .map(|(id, name)| BoostEntry {
                id: *id,
                name: name.clone(),
            })
            .collect();
        Ok(())
    }
    pub fn deadline(&self) -> Result<i64, String> {
        use chrono::{Local, NaiveTime};
        let now = Local::now();
        let t = NaiveTime::parse_from_str(&self.stop_at, "%H:%M")
            .map_err(|_| "Enter a stop time like 21:30.")?;
        let day = now.date_naive() + chrono::Days::new(u64::from(t <= now.time()));
        day.and_time(t)
            .and_local_timezone(Local)
            .earliest()
            .map(|x| x.timestamp())
            .ok_or_else(|| "That time does not exist today.".into())
    }
}

pub fn sentence(s: &ChainStep) -> String {
    if let Some(a) = &s.action {
        return format!(
            "{} {}",
            a.describe(),
            if s.map.is_empty() {
                String::new()
            } else {
                format!("in /join {}", s.map)
            }
        );
    }
    let mut text = format!(
        "Fight {} in /join {} ({})",
        s.monsters.join(" or "),
        s.map,
        s.cell
    );
    if s.monsters.is_empty() {
        text = format!("Go to /join {}", s.map)
    }
    if s.monsters == ["*"] {
        text = format!("Fight in /join {}, room {}", s.map, s.cell)
    }
    if s.cell.is_empty() || s.cell.eq_ignore_ascii_case("Enter") {
        text = if s.monsters.is_empty() {
            format!("Go to /join {}", s.map)
        } else if s.monsters == ["*"] {
            format!("Fight in /join {}", s.map)
        } else {
            format!("Fight {} in /join {}", s.monsters.join(" or "), s.map)
        };
    }
    if s.click > 0 {
        text = format!("Collect map item {} in /join {}", s.click, s.map)
    }
    if !s.item.is_empty() {
        text += &format!(" for {} {}", s.count, s.item)
    }
    if s.quest > 0 {
        text += &format!(" for quest {}", s.quest);
        if !s.note.is_empty() {
            text += &format!(" ({})", s.note)
        }
    }
    if let Some(u) = &s.until {
        let verb = if matches!(u, Until::Gold(_) | Until::Reward(..)) { "have" } else { "reach" };
        text += &format!(" until you {verb} {}", u.label())
    }
    if s.rank > 0 {
        text += &format!(" until class rank {}", s.rank)
    }
    text
}
pub fn build(name: &str, steps: Vec<ChainStep>, settings: Settings) -> Result<QuestChain, String> {
    let mut c = QuestChain::new(name);
    c.version = 3;
    c.settings = Some(settings);
    c.farm = Some(FarmSection { steps, passes: 1 });
    c.compile()?;
    Ok(c)
}
