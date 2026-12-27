//! The quests a script runs through the story file it includes. A story script often names no
//! quest itself: it calls a method of that file, so the calls are followed from `ScriptMain`.
//! Files are only read for names and quest ids.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::lexical::{Reader, does_quest};

/// Parses each story file once however many scripts include it.
#[derive(Default)]
pub(super) struct StoryFiles(HashMap<String, Rc<Methods>>);

impl StoryFiles {
    fn methods(&mut self, reader: &Reader<'_>, file: &str) -> Rc<Methods> {
        self.0
            .entry(file.to_string())
            .or_insert_with(|| {
                Rc::new(reader.read_bytes(file).map_or_else(Methods::default, |b| read_methods(&String::from_utf8_lossy(&b))))
            })
            .clone()
    }

    pub(super) fn quests(
        &mut self,
        reader: &Reader<'_>,
        script: &[u8],
        includes: &[String],
    ) -> Vec<i64> {
        let mut files = vec![Rc::new(read_methods(&String::from_utf8_lossy(script)))];
        // Story files sit in folders; the ones at the top serve every script.
        files.extend(includes.iter().filter(|i| i.contains('/')).map(|i| self.methods(reader, i)));
        quests_run(&files).into_iter().collect()
    }
}

#[derive(Clone, Debug, Default)]
struct Body {
    quests: Vec<i64>,
    calls: Vec<String>,
}

/// The methods of one file by name; overloads are joined.
type Methods = HashMap<String, Body>;

/// Every quest reached from `ScriptMain` of the first file.
fn quests_run(files: &[Rc<Methods>]) -> BTreeSet<i64> {
    let mut quests = BTreeSet::new();
    let Some(main) = files.first().and_then(|m| m.get("ScriptMain")) else { return quests };
    let mut seen: BTreeSet<&str> = BTreeSet::from(["ScriptMain"]);
    let mut todo = vec![main];
    while let Some(body) = todo.pop() {
        quests.extend(body.quests.iter().copied());
        for call in &body.calls {
            if seen.insert(call) {
                todo.extend(files.iter().filter_map(|m| m.get(call)));
            }
        }
    }
    quests
}

/// Words and single marks of C#, with comments, strings and characters left out.
fn tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rest) = text.get(i..).filter(|r| !r.is_empty()) {
        let first = bytes[i];
        let skip = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |p| p + 2)
        } else if let Some(verbatim) = rest.strip_prefix("@\"") {
            // A doubled quote inside reads as two strings side by side, which drops the same text.
            verbatim.find('"').map_or(rest.len(), |p| p + 3)
        } else if first == b'"' || first == b'\'' {
            quoted(rest.as_bytes(), first)
        } else {
            0
        };
        if skip > 0 {
            i += skip;
            continue;
        }
        let len = if word(first) {
            rest.bytes().position(|b| !word(b)).unwrap_or(rest.len())
        } else if rest.starts_with("=>") {
            2
        } else {
            rest.chars().next().map_or(1, char::len_utf8)
        };
        if !first.is_ascii_whitespace() {
            out.push(&rest[..len]);
        }
        i += len;
    }
    out
}

/// The length of the string or character starting here, up to its closing mark or the line's end.
fn quoted(bytes: &[u8], mark: u8) -> usize {
    let mut i = 1;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\\' => i += 2,
            b'\n' => return i,
            _ if b == mark => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The index of the mark that closes the one at `open`.
fn closing(t: &[&str], open: usize, pair: (&str, &str)) -> Option<usize> {
    let mut depth = 0usize;
    for (i, w) in t.iter().enumerate().skip(open) {
        if *w == pair.0 {
            depth += 1;
        } else if *w == pair.1 {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

fn is_word(w: &str) -> bool {
    w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

/// A call that takes a quest on or turns it in. A check such as `isCompletedBefore`, a reward
/// list and `AcceptDrop` are not.
fn turns_in(t: &[&str], k: usize) -> bool {
    let name = t[k];
    let on_quests = k >= 2 && t[k - 1] == "." && t[k - 2] == "Quests";
    (does_quest(name) || name == "BuyQuest")
        && !name.contains("Reward")
        && !name.contains("Drop")
        && (on_quests || ["Quest", "Ensure", "Chain"].iter().any(|w| name.contains(w)))
}

fn read_methods(text: &str) -> Methods {
    let t = tokens(text);
    let mut out = Methods::default();
    let mut i = 1;
    while i + 1 < t.len() {
        // A definition is `Type Name(..) {` or `Type Name(..) =>`.
        let returns = is_word(t[i - 1]) && !matches!(t[i - 1], "new" | "return" | "await" | "else") || matches!(t[i - 1], ">" | "]" | "?");
        if !(returns && is_word(t[i]) && t[i + 1] == "(") {
            i += 1;
            continue;
        }
        let Some(close) = closing(&t, i + 1, ("(", ")")) else { break };
        let end = match t.get(close + 1) {
            Some(&"{") => closing(&t, close + 1, ("{", "}")),
            Some(&"=>") => t.iter().skip(close + 1).position(|w| *w == ";").map(|p| close + 1 + p),
            _ => None,
        };
        let Some(end) = end else {
            i += 1;
            continue;
        };
        let body = out.entry(t[i].to_string()).or_default();
        for k in close + 1..end {
            if is_word(t[k]) && t.get(k + 1) == Some(&"(") {
                body.calls.push(t[k].to_string());
                if turns_in(&t, k) {
                    // `RegisterQuests` takes several; elsewhere the quest comes first.
                    let several = t[k].starts_with("Register");
                    let args = t[k + 2..].iter().take_while(|w| **w != ")").step_by(2);
                    let take = if several { usize::MAX } else { 1 };
                    body.quests.extend(args.take(take).map_while(|n| n.parse::<i64>().ok()));
                }
            }
        }
        i = end + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_call_that_does_a_quest_counts_its_number() {
        let script = r#"class Do { public void ScriptMain() {
            if (Core.isCompletedBefore(1)) return; Story.QuestProgression(2); Core.QuestRewards(3);
            Core.AcceptDrop(4); Core.EquipItem(5); // Story.ChainQuest(6);
            Core.RegisterQuests(7, 8); Core.EnsureComplete(9, 10); Bot.Quests.Accept(11); Story.BuyQuest(12, "a", 13); } }"#;
        assert_eq!(quests_run(&[Rc::new(read_methods(script))]), BTreeSet::from([7, 8, 9, 11, 12]));
    }

    #[test]
    fn a_script_runs_the_quests_of_the_story_methods_it_calls() {
        let script = r#"class Do { CoreEight Eight = new(); // Eight.Unused();
            public void ScriptMain(IScriptInterface bot) { Core.SetOptions(); Eight.DoAll(); Log("Eight.Unused()"); } }"#;
        let story = r#"class CoreEight {
            public void DoAll() { First(); Story.KillQuest(202, "forest", "Wolf"); Farm(999); }
            void First() => Story.ChainQuest(201);
            public void Unused() { Story.KillQuest(555, "x", "y"); } }"#;
        let files = [Rc::new(read_methods(script)), Rc::new(read_methods(story))];
        assert_eq!(quests_run(&files), BTreeSet::from([201, 202]));
    }
}
