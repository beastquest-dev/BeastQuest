//! AIO Beast: reads a character (`scan`), compares it with what the player wants (`goals`) and
//! suggests an order (`plan`). What the game needs for each goal comes through `facts`. `run`
//! plays the steps it can, as normal quest chain runs at the farm spots in `spots`, including listed class purchases and bank moves.

pub mod classes;
pub mod facts;
pub mod gear;
pub mod goals;
pub mod plan;
pub mod run;
pub mod scan;
pub mod spots;
pub mod strength;
pub mod stories;
pub mod times;
pub mod ways;
pub mod wiki;

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;

/// A value the game may not have sent. An unknown value says why, and is never read as zero or
/// as "not done".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading<T> {
    Known(T),
    Unknown(String),
}

impl<T> Reading<T> {
    pub fn unknown(why: impl Into<String>) -> Self {
        Self::Unknown(why.into())
    }

    pub const fn known(&self) -> Option<&T> {
        match self {
            Self::Known(v) => Some(v),
            Self::Unknown(_) => None,
        }
    }

    /// Why the value is unknown.
    pub fn why(&self) -> Option<&str> {
        match self {
            Self::Known(_) => None,
            Self::Unknown(why) => Some(why),
        }
    }
}

/// The highest rank of a class or a reputation.
pub const TOP_RANK: u32 = 10;

/// Points at which `rank` starts. Both classes and reputations use these: 0, 900, 3,600, 10,000,
/// 22,500, 44,100, 78,400, 129,600, 202,500 and 302,500.
pub const fn rank_starts_at(rank: u32) -> i64 {
    if rank <= 1 {
        return 0;
    }
    let r = if rank > TOP_RANK { TOP_RANK } else { rank } as i64;
    let sum = r * (r + 1) / 2;
    sum * sum * 100
}

/// The rank that `points` reach, 1 to 10.
pub fn rank_of_points(points: i64) -> u32 {
    (1..=TOP_RANK)
        .rev()
        .find(|r| points >= rank_starts_at(*r))
        .unwrap_or(1)
}

/// The lowest rank whose start covers a needed number of points.
pub fn rank_for_needed_points(points: i64) -> u32 {
    (1..=TOP_RANK)
        .find(|r| rank_starts_at(*r) >= points)
        .unwrap_or(TOP_RANK)
}
