//! Offline AQW Wiki facts. See scripts/aqw-wiki/export.ts for the block format.
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{io::Read, sync::OnceLock};

static DATA: &[u8] = include_bytes!("../../data/wiki.gzpack");
static INDEX: OnceLock<Vec<OnceLock<Vec<u8>>>> = OnceLock::new();

fn number(at: usize) -> usize {
    u32::from_le_bytes(DATA[at..at + 4].try_into().unwrap()) as usize
}

fn inflate(bytes: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    if !bytes.is_empty() {
        GzDecoder::new(bytes).read_to_end(&mut data).expect("generated wiki block");
    }
    data
}

// The first offset also gives the size of the offset table. Each partition
// stores fixed-width ASCII keys followed by a little-endian 24-bit card ID.
fn names(len: usize) -> &'static [u8] {
    let index = INDEX.get_or_init(|| (1..number(0) / 4).map(|_| OnceLock::new()).collect());
    index.get(len).map_or(&[], |slot| {
        slot.get_or_init(|| inflate(&DATA[number(4 * len)..number(4 * len + 4)]))
    })
}

// The caller only visits lengths differing by at most one.
fn close(a: &[u8], b: &[u8]) -> bool {
    if a.len() > b.len() {
        return close(b, a);
    }
    let i = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len());
    if a.len() != b.len() {
        return a[i..] == b[i + 1..];
    }
    i == a.len() || a[i + 1..] == b[i + 1..]
        || (i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}

fn matches(key: &[u8], fuzzy: bool) -> Vec<usize> {
    let n = key.len();
    let range = if fuzzy { n - 1..=n + 1 } else { n..=n };
    let mut found = Vec::new();
    for len in range {
        let data = names(len);
        let width = len + 3;
        let mut rows = data.chunks_exact(width);
        if !fuzzy {
            // Lower bound so all shared names are returned.
            let (mut lo, mut hi) = (0, rows.len());
            while lo < hi {
                let mid = (lo + hi) / 2;
                if &data[mid * width..mid * width + len] < key {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            rows = data[lo * width..].chunks_exact(width);
        }
        for row in rows {
            let (name, id) = row.split_at(len);
            if fuzzy {
                if !close(name, key) {
                    continue;
                }
            } else if name != key {
                break;
            }
            found.push(u32::from_le_bytes([id[0], id[1], id[2], 0]) as usize);
        }
    }
    found
}

fn slug(name: &str) -> String {
    name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-")
}

/// Read only the requested blocks. The source URL identifies each variant separately.
pub fn look(words: &str) -> Value {
    let key: Vec<_> = words.to_lowercase().bytes().filter(u8::is_ascii_alphanumeric).collect();
    let mut hits = matches(&key, false);
    let fuzzy = hits.is_empty() && key.len() >= 4;
    if fuzzy {
        hits = matches(&key, true);
    }
    hits.sort_unstable();
    hits.dedup();
    let base = number(number(0) - 4);
    let mut last = None;
    let mut block = Vec::new();
    let mut cards = Vec::new();
    for id in hits {
        let group = id / 128;
        if last != Some(group) {
            let start = base + number(base + 4 + group * 4);
            block = inflate(&DATA[start..]);
            last = Some(group);
        }
        let line = block.split(|&b| b == b'\n').nth(id % 128).unwrap();
        let mut card: Value = serde_json::from_slice(line).unwrap();
        let page = card["page"].as_str().map(str::to_owned)
            .unwrap_or_else(|| slug(card["name"].as_str().unwrap()));
        card["url"] = json!(format!("https://aqwwiki.wikidot.com/{page}"));
        cards.push(card);
    }
    let status = if cards.is_empty() { "Not known" } else if fuzzy { "suggestions" } else { "found" };
    json!({"status": status, "matches": cards, "credit": "AQW Wiki (aqwwiki.wikidot.com), CC BY-SA 3.0",
           "untrusted_paths": ["/matches/*"]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline() {
        for (query, kind) in [
            ("VHL", "class"),
            ("NSoD", "item"),
            ("lr", "class"),
            ("void highlrod", "class"),
            ("Chaos Lord Lionfang", "monster"),
            ("quest 3188", "quest"),
            ("battleon", "map"),
            ("Void Highlord Merge Shop", "shop"),
        ] {
            let now = std::time::Instant::now();
            let result = look(query);
            let cards = result["matches"].as_array().unwrap();
            println!("{query}: {} matches in {:?}", cards.len(), now.elapsed());
            assert!(cards.iter().any(|c| c["kind"] == kind), "{query}");
            assert!(cards.iter().all(|c| c["url"].as_str().unwrap().starts_with("https://aqwwiki.wikidot.com/")));
        }
        assert!(look("VHL").to_string().contains("Roentgenium of Nulgath x15"));
        assert!(look("LR").to_string().contains("Legion Fealty 4"));
        assert!(look("NSoD")["matches"].as_array().unwrap().len() >= 2);
        assert!(look("Dragon’s Horn").to_string().contains("Greenguard Dragon"));
        assert_eq!(look("Dragon’s Horn"), look("DRAGONS HORN"));
        assert!(look("Chaos Lord Lionfang").to_string().contains("84920"));
        assert_eq!(look("void highlrod")["status"], "suggestions");
        assert_eq!(look("zzzzzzqxy")["status"], "Not known");
        let cache = INDEX.get().unwrap();
        let bytes = || cache.iter().filter_map(OnceLock::get).map(Vec::capacity).sum::<usize>();
        println!("Cached index bytes after sample: {}", bytes());
        for len in 0..cache.len() {
            names(len);
        }
        println!("All index buffers: {} bytes, slots: {} bytes", bytes(), std::mem::size_of_val(cache.as_slice()));
    }
}
