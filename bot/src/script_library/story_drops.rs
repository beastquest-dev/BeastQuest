//! Which monster on which map drops what a story quest asks for, from the AQW Wiki. The app comes
//! with this table; it only answers for items the player's own tables don't place.
//! `scripts/aio-facts/story-drops.ts` writes it, and `bot/data/aio/CREDITS.md` says what was taken.

use super::data::{DropRow, key};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::LazyLock;

const SHIPPED: &str = include_str!("../../data/aio/story-drops.json");

#[derive(Deserialize)]
struct File {
    drops: Vec<Row>,
}

/// One drop, with the wiki page that says so and the day it was read.
#[derive(Deserialize)]
struct Row {
    item: String,
    map: String,
    monster: String,
    url: String,
    read: String,
}

type Drops = HashMap<String, Vec<DropRow>>;

fn parse(raw: &str) -> Result<Drops, String> {
    let file: File = serde_json::from_str(raw).map_err(|e| format!("The story drop table can't be read: {e}"))?;
    let mut drops = Drops::new();
    for r in file.drops {
        if [&r.item, &r.map, &r.monster, &r.url, &r.read].iter().any(|s| s.trim().is_empty()) {
            return Err(format!("A story drop of {:?} has an empty field.", r.item));
        }
        let row = DropRow { map: key(&r.map), monster: r.monster, item: r.item };
        drops.entry(key(&row.item)).or_default().push(row);
    }
    Ok(drops)
}

/// The wiki's sources of `item`, or none. A table that can't be read answers nothing.
pub(super) fn sources(item: &str) -> &'static [DropRow] {
    static DROPS: LazyLock<Drops> = LazyLock::new(|| parse(SHIPPED).unwrap_or_default());
    DROPS.get(&key(item)).map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_table_reads_and_every_row_says_where_it_is_from() {
        let file: File = serde_json::from_str(SHIPPED).unwrap();
        assert!(file.drops.len() > 100, "{}", file.drops.len());
        for r in &file.drops {
            assert!(r.url.starts_with("https://aqwwiki.wikidot.com/"), "{}", r.url);
            assert!(chrono::NaiveDate::parse_from_str(&r.read, "%Y-%m-%d").is_ok(), "{}", r.read);
            assert!(sources(&r.item).iter().any(|s| s.map == r.map && s.monster == r.monster), "{}", r.item);
        }
    }

    #[test]
    fn an_unknown_item_has_no_source_and_a_bad_row_is_refused() {
        assert!(sources("No Such Item Anywhere").is_empty());
        let bad = r#"{"drops":[{"item":"Gem","map":"","monster":"Rat","url":"u","read":"d"}]}"#;
        assert!(parse(bad).unwrap_err().contains("Gem"));
    }
}
