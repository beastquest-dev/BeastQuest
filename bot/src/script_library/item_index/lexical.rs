//! The lexical pass of the item index: reads community C# scripts as tokens, with no compiler,
//! no .NET and nothing run, so the app can build the index by itself.
//!
//! What it reads, all from the text alone:
//! - every call in a runnable script's own file, by the parameter names of the helper method it
//!   calls (`item`, `quant`, `map`, `monster`, `questID`, `shopID`, case ignored), looked up in
//!   the script and the files it includes (`//cs_include`); calls on Skua's own `Bot` services by
//!   [`skua_role`], this pass's own reading of how scripts use them;
//! - how each item was found, from the called method's name ([`via_for`]);
//! - merge choices offered as `new Option<..>("12345", "Item name", ..)`;
//! - quest rewards, item ids and merge shop stock through the reference tables ([`Tables`]).
//!
//! A value is kept only when it is static: a literal, a declared value nothing assigns again
//! (a field, a local, the elements of a declared list, a `foreach` over one), or the default of
//! the enclosing method's parameter when that method never assigns it. Anything else counts as
//! unknown and is never guessed. Unlike the C# helper's Roslyn pass it does not follow calls into
//! helpers, so every item it finds is named in the script's own file.
//!
//! Script reads use the library's bounded file helpers.

use super::super::files;
use std::cell::Cell;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(crate) mod routes;

/// Longest name kept (items, maps, monsters, helpers), in characters.
pub const MAX_NAME_CHARS: usize = 100;
/// Files larger than this are not read (the largest community file is well under 1 MB).
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Most files one script may include, counting includes of includes.
const MAX_INCLUDES: usize = 400;
/// How deep a value is followed through declarations.
const MAX_DEPTH: u32 = 8;
const MAX_INTERPOLATIONS: usize = 32;
const MAX_STRING_PREFIX: usize = 3;
const MAX_TOKENS: usize = 500_000;
const MAX_IDENTIFIER_BYTES: usize = 1024;
const MAX_SCAN_STEPS: usize = 32_000_000;
const MAX_EXPRESSIONS: usize = 250_000;
const MAX_VALUE_BYTES: usize = 32 * 1024 * 1024;
const MAX_DIRECTIVES: usize = 8192;
const MAX_DIRECTIVE_BYTES: usize = 1024 * 1024;
const MAX_SIGNATURE_BYTES: usize = 64 * 1024 * 1024;

/// A failed charge invalidates the entire file, including facts already collected.
struct Budget {
    steps: Cell<usize>,
    expressions: Cell<usize>,
    bytes: Cell<usize>,
    failed: Cell<bool>,
}

impl Budget {
    fn new() -> Self {
        Self {
            steps: Cell::new(MAX_SCAN_STEPS),
            expressions: Cell::new(MAX_EXPRESSIONS),
            bytes: Cell::new(MAX_VALUE_BYTES),
            failed: Cell::new(false),
        }
    }

    fn spend(&self, remaining: &Cell<usize>, cost: usize) -> bool {
        if self.failed.get() || cost > remaining.get() {
            self.failed.set(true);
            return false;
        }
        remaining.set(remaining.get() - cost);
        true
    }

    fn scan(&self, count: usize) -> bool {
        self.spend(&self.steps, count)
    }

    fn copy(&self, bytes: usize) -> bool {
        self.spend(&self.bytes, bytes)
    }
}

/// Names the reference tables give to ids. Every lookup may come back empty.
pub trait Tables {
    fn quest_rewards(&self, quest: i64) -> Vec<String>;
    fn item_name(&self, item: i64) -> Option<String>;
    fn shop_items(&self, shop: i64) -> Vec<String>;
}

/// No reference tables: ids stay ids.
pub struct NoTables;

impl Tables for NoTables {
    fn quest_rewards(&self, _: i64) -> Vec<String> {
        Vec::new()
    }
    fn item_name(&self, _: i64) -> Option<String> {
        None
    }
    fn shop_items(&self, _: i64) -> Vec<String> {
        Vec::new()
    }
}

/// How a script was seen to touch an item, in the order the index writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Way {
    Hunt,
    Kill,
    Drop,
    Buy,
    Goal,
    QuestReward,
    MergeOption,
    MergeShop,
    Inventory,
    Bank,
    Sell,
    Equip,
    Other,
}

impl Way {
    /// The index's snake_case name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hunt => "hunt",
            Self::Kill => "kill",
            Self::Drop => "drop",
            Self::Buy => "buy",
            Self::Goal => "goal",
            Self::QuestReward => "quest_reward",
            Self::MergeOption => "merge_option",
            Self::MergeShop => "merge_shop",
            Self::Inventory => "inventory",
            Self::Bank => "bank",
            Self::Sell => "sell",
            Self::Equip => "equip",
            Self::Other => "other",
        }
    }
}

/// Where a kept value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueFrom {
    /// Written in the call.
    Literal,
    /// A declared value nothing assigns again.
    Constant,
    /// The enclosing method's parameter default.
    Default,
    /// One side of a condition: a name the script may use, never a quantity.
    Branch,
}

impl ValueFrom {
    pub fn name(self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::Default => "default",
            Self::Constant | Self::Branch => "constant",
        }
    }
}

/// One item the script names in its own file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexItem {
    pub name: String,
    pub ways: Vec<Way>,
}

/// A fixed quantity asked of one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexQuantity {
    pub item: String,
    pub qty: u64,
    pub from: ValueFrom,
    /// `Type.Method` the call is in.
    pub at: String,
    pub line: u32,
}

/// What the lexical pass found in one script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LexFacts {
    pub class: Option<String>,
    pub items: Vec<LexItem>,
    pub maps: Vec<String>,
    pub monsters: Vec<String>,
    pub quests: Vec<i64>,
    pub shops: Vec<i64>,
    pub merge_shops: Vec<i64>,
    /// Included files, relative to the scripts folder, in the order they were found.
    pub includes: Vec<String>,
    pub quantities: Vec<LexQuantity>,
    /// Arguments in an item, quantity, map, monster, quest or shop place whose value is not static.
    pub unknown: u32,
    /// Parts that could not be read: included files that are missing or over a limit, or the script
    /// itself. Above zero, the facts here may not be all of them.
    pub incomplete: u32,
}

impl LexFacts {
    pub fn names_an_item(&self) -> bool {
        !self.items.is_empty()
    }
}

/// Whether the text declares `public void ScriptMain(`: the runnable scripts the index covers.
pub fn is_runnable(text: &str) -> bool {
    fn spaces(b: &[u8], i: &mut usize) -> bool {
        let s = *i;
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
        *i > s
    }
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(off) = text[from..].find("public") {
        let mut j = from + off + "public".len();
        if spaces(b, &mut j) && b[j..].starts_with(b"void") {
            j += "void".len();
            if spaces(b, &mut j) && b[j..].starts_with(b"ScriptMain") {
                j += "ScriptMain".len();
                spaces(b, &mut j);
                if b.get(j) == Some(&b'(') {
                    return true;
                }
            }
        }
        from += off + "public".len();
    }
    false
}

/// Plain text: whitespace, control and invisible format characters (bidirectional overrides,
/// zero-width marks) fold into single spaces, at most `max` characters, never a trailing space.
pub fn plain(raw: &str, max: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max * 4));
    let mut count = 0usize;
    let mut space = false;
    for c in raw.chars() {
        if c.is_whitespace() || c.is_control() || is_format_char(c) {
            space = !out.is_empty();
            continue;
        }
        let need = if space { 2 } else { 1 };
        if count + need > max {
            break;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        count += need;
    }
    out
}

/// Unicode format characters (category Cf) and the other invisible marks that change how text
/// around them is shown: bidirectional controls, zero-width characters, tag characters.
pub fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{0600}'..='\u{0605}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

// ---------------------------------------------------------------------------------------------
// Tokens

#[derive(Clone, Debug, PartialEq)]
enum K {
    Ident(String),
    Str(String),
    /// An interpolated string with holes, or a raw string: text, but no value this pass knows.
    OtherStr,
    Int(i64),
    /// A float, or an integer too large.
    Num,
    Char,
    P(&'static str),
}

#[derive(Clone, Debug)]
struct Tok {
    k: K,
    line: u32,
}

const PUNCT3: [&str; 1] = ["??="];
const PUNCT2: [&str; 18] = [
    "=>", "==", "!=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "++", "--", "&&", "||", "??",
    "?.", "::",
];
const PUNCT1: &str = "{}()[];,.:?=<>+-*/%!~&|^";

fn punct(s: &str) -> Option<&'static str> {
    PUNCT3
        .iter()
        .chain(PUNCT2.iter())
        .find(|p| **p == s)
        .copied()
        .or_else(|| {
            let mut it = s.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            PUNCT1.find(c).map(|i| &PUNCT1[i..i + 1])
        })
}

struct Lexer<'a> {
    c: &'a [char],
    interpolations: usize,
    failed: bool,
    i: usize,
    line: u32,
}

impl Lexer<'_> {
    fn at(&self, k: usize) -> Option<char> {
        self.c.get(self.i + k).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.c.get(self.i).copied()?;
        self.i += 1;
        if ch == '\n' {
            self.line += 1;
        }
        Some(ch)
    }

    /// A string literal starting here, if one does. Returns its token kind.
    fn string(&mut self) -> Option<K> {
        let start = self.i;
        let mut dollars = 0;
        let mut verbatim = false;
        let mut k = 0;
        loop {
            match self.at(k) {
                Some('$') => dollars += 1,
                Some('@') => verbatim = true,
                _ => break,
            }
            k += 1;
            if k > MAX_STRING_PREFIX {
                return None;
            }
        }
        if self.at(k) != Some('"') {
            return None;
        }
        if self.at(k + 1) == Some('"') && self.at(k + 2) == Some('"') {
            self.i = start + k;
            return Some(self.raw_string());
        }
        self.i = start + k + 1;
        if dollars > 0 {
            if self.interpolations >= MAX_INTERPOLATIONS {
                self.failed = true;
                self.i = self.c.len();
                return Some(K::OtherStr);
            }
            self.interpolations += 1;
            let kind = self.interpolated(verbatim);
            self.interpolations -= 1;
            Some(kind)
        } else if verbatim {
            Some(K::Str(self.verbatim_body()))
        } else {
            Some(K::Str(self.regular_body()))
        }
    }

    fn raw_string(&mut self) -> K {
        let mut n = 0;
        while self.at(0) == Some('"') {
            self.bump();
            n += 1;
        }
        let mut run = 0;
        while let Some(ch) = self.bump() {
            if ch == '"' {
                run += 1;
                if run >= n {
                    while self.at(0) == Some('"') {
                        self.bump();
                    }
                    break;
                }
            } else {
                run = 0;
            }
        }
        K::OtherStr
    }

    fn escape(&mut self, out: &mut String) {
        let Some(e) = self.bump() else { return };
        let hex = |lx: &mut Self, n: usize, exact: bool| -> Option<char> {
            let mut v: u32 = 0;
            let mut got = 0;
            while got < n {
                match lx.at(0).and_then(|c| c.to_digit(16)) {
                    Some(d) => {
                        v = v * 16 + d;
                        lx.bump();
                        got += 1;
                    }
                    None => break,
                }
            }
            if got == 0 || (exact && got != n) {
                return None;
            }
            char::from_u32(v)
        };
        match e {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            'e' => out.push('\u{1b}'),
            'u' => out.push(hex(self, 4, true).unwrap_or('\u{fffd}')),
            'U' => out.push(hex(self, 8, true).unwrap_or('\u{fffd}')),
            'x' => out.push(hex(self, 4, false).unwrap_or('\u{fffd}')),
            other => out.push(other),
        }
    }

    fn regular_body(&mut self) -> String {
        let mut s = String::new();
        while let Some(ch) = self.at(0) {
            match ch {
                '"' => {
                    self.bump();
                    break;
                }
                '\\' => {
                    self.bump();
                    self.escape(&mut s);
                }
                '\n' => break,
                _ => {
                    self.bump();
                    s.push(ch);
                }
            }
        }
        s
    }

    fn verbatim_body(&mut self) -> String {
        let mut s = String::new();
        while let Some(ch) = self.bump() {
            if ch == '"' {
                if self.at(0) == Some('"') {
                    self.bump();
                    s.push('"');
                } else {
                    break;
                }
            } else {
                s.push(ch);
            }
        }
        s
    }

    /// An interpolated string: its text when it has no holes, else [`K::OtherStr`].
    fn interpolated(&mut self, verbatim: bool) -> K {
        let mut s = String::new();
        let mut holes = false;
        while let Some(ch) = self.at(0) {
            match ch {
                '"' if verbatim && self.at(1) == Some('"') => {
                    self.bump();
                    self.bump();
                    s.push('"');
                }
                '"' => {
                    self.bump();
                    break;
                }
                '\\' if !verbatim => {
                    self.bump();
                    self.escape(&mut s);
                }
                '\n' if !verbatim => break,
                '{' if self.at(1) == Some('{') => {
                    self.bump();
                    self.bump();
                    s.push('{');
                }
                '}' if self.at(1) == Some('}') => {
                    self.bump();
                    self.bump();
                    s.push('}');
                }
                '{' => {
                    holes = true;
                    self.bump();
                    self.skip_hole();
                }
                _ => {
                    self.bump();
                    s.push(ch);
                }
            }
        }
        if holes { K::OtherStr } else { K::Str(s) }
    }

    /// Skips an interpolation hole up to its closing brace, stepping over nested strings.
    fn skip_hole(&mut self) {
        let mut depth = 1;
        while let Some(ch) = self.at(0) {
            if (ch == '"' || ((ch == '$' || ch == '@') && matches!(self.at(1), Some('"' | '$' | '@'))))
                && self.string().is_some() {
                    continue;
                }
            if ch == '\'' {
                self.char_literal();
                continue;
            }
            self.bump();
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn char_literal(&mut self) {
        self.bump();
        for _ in 0..12 {
            match self.bump() {
                Some('\\') => {
                    self.bump();
                }
                Some('\'') | Some('\n') | None => return,
                _ => {}
            }
        }
    }

    fn number(&mut self) -> K {
        let mut text = String::new();
        let mut float = false;
        while let Some(ch) = self.at(0) {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                text.push(ch);
                self.bump();
            } else if ch == '.' && self.at(1).is_some_and(|d| d.is_ascii_digit()) && !text.starts_with("0x") {
                float = true;
                text.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        let t = text.replace('_', "").to_ascii_lowercase();
        let (radix, digits) = if let Some(h) = t.strip_prefix("0x") {
            (16, h)
        } else if let Some(b) = t.strip_prefix("0b") {
            (2, b)
        } else {
            (10, t.as_str())
        };
        if radix == 10 && (float || digits.contains('e') || digits.ends_with(['f', 'd', 'm'])) {
            return K::Num;
        }
        let digits = digits.trim_end_matches(['u', 'l']);
        i64::from_str_radix(digits, radix).map(K::Int).unwrap_or(K::Num)
    }
}

#[cfg(test)]
fn tokenize(text: &str) -> Vec<Tok> {
    checked_tokens(text).expect("ordinary input fits the lexer limits")
}

fn checked_tokens(text: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = text.chars().collect();
    let mut lx = Lexer { c: &chars, i: 0, line: 1, interpolations: 0, failed: false };
    let mut out = Vec::new();
    let mut line_start = true;
    while let Some(ch) = lx.at(0) {
        if ch == '\n' {
            lx.bump();
            line_start = true;
            continue;
        }
        if ch.is_whitespace() {
            lx.bump();
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return None;
        }
        let line = lx.line;
        let first_on_line = line_start;
        line_start = false;
        if ch == '/' && lx.at(1) == Some('/') {
            while lx.at(0).is_some_and(|c| c != '\n') {
                lx.bump();
            }
            continue;
        }
        if ch == '/' && lx.at(1) == Some('*') {
            lx.bump();
            lx.bump();
            while let Some(c) = lx.bump() {
                if c == '*' && lx.at(0) == Some('/') {
                    lx.bump();
                    break;
                }
            }
            continue;
        }
        if ch == '#' && first_on_line {
            while lx.at(0).is_some_and(|c| c != '\n') {
                lx.bump();
            }
            continue;
        }
        if matches!(ch, '"' | '$' | '@') {
            let save = (lx.i, lx.line);
            if let Some(k) = lx.string() {
                out.push(Tok { k, line });
                continue;
            }
            (lx.i, lx.line) = save;
        }
        if ch == '\'' {
            lx.char_literal();
            out.push(Tok { k: K::Char, line });
            continue;
        }
        if ch.is_ascii_digit() || (ch == '.' && lx.at(1).is_some_and(|d| d.is_ascii_digit())) {
            let k = lx.number();
            out.push(Tok { k, line });
            continue;
        }
        if ch.is_alphabetic() || ch == '_' || (ch == '@' && lx.at(1).is_some_and(|c| c.is_alphabetic() || c == '_')) {
            if ch == '@' {
                lx.bump();
            }
            let mut name = String::new();
            while let Some(c) = lx.at(0) {
                if c.is_alphanumeric() || c == '_' {
                    name.push(c);
                    if name.len() > MAX_IDENTIFIER_BYTES {
                        return None;
                    }
                    lx.bump();
                } else {
                    break;
                }
            }
            out.push(Tok { k: K::Ident(name), line });
            continue;
        }
        let three: String = chars[lx.i..(lx.i + 3).min(chars.len())].iter().collect();
        let two: String = chars[lx.i..(lx.i + 2).min(chars.len())].iter().collect();
        let (p, n) = if let Some(p) = PUNCT3.iter().find(|p| **p == three) {
            (Some(*p), 3)
        } else if let Some(p) = PUNCT2.iter().find(|p| **p == two) {
            (Some(*p), 2)
        } else {
            (punct(&ch.to_string()), 1)
        };
        for _ in 0..n {
            lx.bump();
        }
        if let Some(p) = p {
            out.push(Tok { k: K::P(p), line });
        }
    }
    (!lx.failed).then_some(out)
}

// ---------------------------------------------------------------------------------------------
// Structure: brackets, types, methods, declarations, assignments

const STATEMENT_WORDS: &[&str] = &[
    "return", "new", "await", "throw", "else", "case", "in", "is", "as", "yield", "goto", "out", "ref",
    "typeof", "nameof", "when", "not", "and", "or", "using", "lock", "if", "while", "for", "foreach",
    "switch", "catch", "do", "try", "finally", "default", "checked", "unchecked", "sizeof", "stackalloc",
    "with", "base", "this", "fixed", "var", "from", "select", "where", "let", "orderby", "join", "on",
    "equals", "by", "into", "group", "operator", "delegate", "event", "null", "true", "false",
];

fn is_statement_word(s: &str) -> bool {
    STATEMENT_WORDS.contains(&s)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Bool,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
enum Lit {
    Str(String),
    Int(i64),
}

#[derive(Clone, Debug)]
struct Param {
    name: String,
    kind: Kind,
    /// An array or a collection (`string[]`, `List<int>`).
    list: bool,
    /// The default's value, when it is a literal. `Some(None)` is a default this pass can't read.
    default: Option<Option<Lit>>,
    variadic: bool,
}

#[derive(Clone, Debug)]
struct Sig {
    params: Vec<Param>,
}

#[derive(Clone, Debug)]
struct Method {
    name: String,
    sig: Sig,
    /// Token range of the whole declaration (parameters and body).
    span: (usize, usize),
    ty: Option<usize>,
}

#[derive(Clone, Debug)]
struct TypeDecl {
    name: String,
    span: (usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeclKind {
    /// `name = value`.
    Value,
    /// `foreach (.. name in value)`: each element.
    Each,
    /// A lambda parameter: shadows, with no value.
    Lambda,
}

#[derive(Clone, Debug)]
struct Decl {
    value: (usize, usize),
    kind: DeclKind,
    /// Index into `methods` of the innermost method it is declared in; `None` for a field.
    method: Option<usize>,
}

/// A file read for its declarations: what a script and its includes need.
struct Parsed {
    budget: Budget,
    type_at: Vec<usize>,
    method_at: Vec<usize>,
    toks: Vec<Tok>,
    pair: Vec<usize>,
    types: Vec<TypeDecl>,
    methods: Vec<Method>,
    by_name: HashMap<String, Vec<usize>>,
    decls: HashMap<String, Vec<Decl>>,
    /// Token indices where a name is assigned after its declaration.
    assigned: HashMap<String, Vec<usize>>,
    /// Token indices of method declaration names (not calls).
    decl_names: HashSet<usize>,
    /// Token ranges of declared parameter lists: their names are parameters, never locals.
    param_lists: Vec<(usize, usize)>,
}

/// The part of an included file kept between scripts: its method signatures.
struct Signatures {
    by_name: HashMap<String, Vec<Sig>>,
    directives: Vec<String>,
    bytes: usize,
}

struct IncludeQueue {
    pending: VecDeque<String>,
    names: HashSet<String>,
    directives_left: usize,
    bytes_left: usize,
    signatures_left: usize,
    /// Includes left out: missing, unreadable or over a limit.
    skipped: u32,
}

impl IncludeQueue {
    fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            names: HashSet::new(),
            directives_left: MAX_DIRECTIVES,
            bytes_left: MAX_DIRECTIVE_BYTES,
            signatures_left: MAX_SIGNATURE_BYTES,
            skipped: 0,
        }
    }
}

const NONE: usize = usize::MAX;

fn ident(t: &Tok) -> Option<&str> {
    match &t.k {
        K::Ident(s) => Some(s.as_str()),
        _ => None,
    }
}

fn is_p(t: Option<&Tok>, p: &str) -> bool {
    matches!(t, Some(Tok { k: K::P(q), .. }) if *q == p)
}

impl Parsed {
    fn new(text: &str, full: bool) -> Option<Self> {
        let toks = checked_tokens(text)?;
        let pair = pairs(&toks);
        let mut p = Self {
            budget: Budget::new(),
            type_at: Vec::new(),
            method_at: Vec::new(),
            toks,
            pair,
            types: Vec::new(),
            methods: Vec::new(),
            by_name: HashMap::new(),
            decls: HashMap::new(),
            assigned: HashMap::new(),
            decl_names: HashSet::new(),
            param_lists: Vec::new(),
        };
        p.find_types();
        p.type_at = p.owners(p.types.iter().map(|t| (t.span.0 + 1, t.span.1)))?;
        p.find_methods();
        p.method_at = p.owners(p.methods.iter().map(|m| m.span))?;
        if full {
            p.find_decls();
        }
        (!p.budget.failed.get()).then_some(p)
    }

    /// Mark each token once per enclosing declaration, with a limit on total overlap.
    /// Shorter spans win. Equal spans keep the first declaration.
    fn owners(&self, spans: impl Iterator<Item = (usize, usize)>) -> Option<Vec<usize>> {
        let mut spans: Vec<_> = spans.enumerate().collect();
        spans.sort_unstable_by_key(|&(id, (a, b))| std::cmp::Reverse((b - a, id)));
        let mut owners = vec![NONE; self.toks.len()];
        for (id, (a, b)) in spans {
            if !self.budget.scan(b - a) {
                return None;
            }
            owners[a..b].fill(id);
        }
        Some(owners)
    }

    fn tok(&self, i: usize) -> Option<&Tok> {
        self.toks.get(i)
    }

    fn id(&self, i: usize) -> Option<&str> {
        self.toks.get(i).and_then(ident)
    }

    fn p(&self, i: usize, p: &str) -> bool {
        is_p(self.toks.get(i), p)
    }

    /// Whether the token before `i` can end a type: a name, `>`, `]` or `?`.
    fn typeish_before(&self, i: usize) -> bool {
        if i == 0 {
            return false;
        }
        match &self.toks[i - 1].k {
            K::Ident(s) => !is_statement_word(s),
            K::P(p) => matches!(*p, ">" | "]" | "?"),
            _ => false,
        }
    }

    fn find_types(&mut self) {
        for i in 0..self.toks.len() {
            let Some(w) = self.id(i) else { continue };
            if !matches!(w, "class" | "struct" | "interface" | "record") {
                continue;
            }
            let Some(name) = self.id(i + 1).map(str::to_string) else { continue };
            let mut j = i + 2;
            while j < self.toks.len() && !self.p(j, "{") && !self.p(j, ";") {
                if !self.budget.scan(1) {
                    return;
                }
                j += 1;
            }
            if self.p(j, "{") && self.pair[j] != NONE {
                self.types.push(TypeDecl { name, span: (j, self.pair[j]) });
            }
        }
    }

    fn innermost_type(&self, at: usize) -> Option<usize> {
        self.type_at.get(at).copied().filter(|&id| id != NONE)
    }

    fn innermost_method(&self, at: usize) -> Option<usize> {
        self.method_at.get(at).copied().filter(|&id| id != NONE)
    }

    /// End (exclusive) of an expression starting at `from`: the first `;` or `,` at its own
    /// depth, or a closer that belongs to an enclosing group.
    fn expr_end(&self, from: usize) -> usize {
        let mut k = from;
        while k < self.toks.len() {
            if !self.budget.scan(1) {
                return self.toks.len();
            }
            match &self.toks[k].k {
                K::P("(" | "[" | "{") => {
                    if self.pair[k] == NONE {
                        return k;
                    }
                    k = self.pair[k] + 1;
                }
                K::P(";" | "," | ")" | "]" | "}") => return k,
                _ => k += 1,
            }
        }
        k
    }

    fn find_methods(&mut self) {
        for i in 0..self.toks.len() {
            let Some(name) = self.id(i).map(str::to_string) else { continue };
            if is_statement_word(&name) || !self.p(i + 1, "(") || !self.typeish_before(i) {
                continue;
            }
            let close = self.pair[i + 1];
            if close == NONE {
                continue;
            }
            let mut after = close + 1;
            if self.p(after, ":") && matches!(self.id(after + 1), Some("base" | "this")) && self.p(after + 2, "(") {
                if self.pair[after + 2] == NONE {
                    continue;
                }
                after = self.pair[after + 2] + 1;
            }
            if self.id(after) == Some("where") {
                while after < self.toks.len() && !self.p(after, "{") && !self.p(after, "=>") && !self.p(after, ";") {
                    if !self.budget.scan(1) {
                        return;
                    }
                    after += 1;
                }
            }
            let end = if self.p(after, "{") && self.pair[after] != NONE {
                self.pair[after] + 1
            } else if self.p(after, "=>") {
                let mut k = after + 1;
                loop {
                    let e = self.expr_end(k);
                    if e >= self.toks.len() || self.p(e, ";") {
                        break e;
                    }
                    if self.p(e, ",") {
                        k = e + 1;
                        continue;
                    }
                    break e;
                }
            } else {
                continue;
            };
            if !self.budget.scan(close - (i + 1)) {
                return;
            }
            let sig = Sig { params: self.params(i + 2, close) };
            let ty = self.innermost_type(i);
            self.decl_names.insert(i);
            self.param_lists.push((i + 2, close));
            self.by_name.entry(name.clone()).or_default().push(self.methods.len());
            self.methods.push(Method { name, sig, span: (i, end), ty });
        }
    }

    /// The parameters between `from` and `to` (exclusive).
    fn params(&self, from: usize, to: usize) -> Vec<Param> {
        let mut out = Vec::new();
        for (a, b) in self.split(from, to, true) {
            let mut k = a;
            while k < b && self.p(k, "[") && self.pair[k] != NONE {
                k = self.pair[k] + 1;
            }
            let mut variadic = false;
            while k < b {
                match self.id(k) {
                    Some("params") => {
                        variadic = true;
                        k += 1;
                    }
                    Some("this" | "ref" | "out" | "in" | "scoped" | "readonly") => k += 1,
                    _ => break,
                }
            }
            let eq = (k..b).find(|&j| self.p(j, "="));
            let name_end = eq.unwrap_or(b);
            let Some(name_at) = (k..name_end).rev().find(|&j| self.id(j).is_some()) else {
                continue;
            };
            let name = self.id(name_at).unwrap_or_default().to_string();
            let (kind, list) = self.kind_of(k, name_at);
            let default = eq.map(|e| self.literal(e + 1, b));
            out.push(Param { name, kind, list, default, variadic });
        }
        out
    }

    /// Splits `from..to` at commas outside any bracket (and outside `<..>` when `angles`).
    fn split(&self, from: usize, to: usize, angles: bool) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if !self.budget.scan(to.saturating_sub(from)) {
            return out;
        }
        let mut start = from;
        let mut angle = 0i32;
        let mut k = from;
        while k < to {
            match &self.toks[k].k {
                K::P("(" | "[" | "{") if self.pair[k] != NONE && self.pair[k] < to => {
                    k = self.pair[k] + 1;
                    continue;
                }
                K::P("<") if angles => angle += 1,
                K::P(">") if angles && angle > 0 => angle -= 1,
                K::P(",") if angle == 0 => {
                    out.push((start, k));
                    start = k + 1;
                }
                _ => {}
            }
            k += 1;
        }
        if start < to {
            out.push((start, to));
        }
        out
    }

    /// Text, number, bool or other, and whether it is a list, from a parameter's type tokens.
    fn kind_of(&self, from: usize, to: usize) -> (Kind, bool) {
        let words: Vec<&str> = (from..to).filter_map(|j| self.id(j)).collect();
        let array = (from..to).any(|j| self.p(j, "["));
        let scalar = |w: &str| -> Kind {
            match w {
                "string" | "String" => Kind::Text,
                "int" | "long" | "short" | "uint" | "ulong" | "ushort" | "byte" | "Int32" | "Int64" | "Int16"
                | "UInt32" | "UInt64" | "UInt16" | "Byte" => Kind::Number,
                "bool" | "Boolean" => Kind::Bool,
                _ => Kind::Other,
            }
        };
        match words.as_slice() {
            [w] => (scalar(w), array),
            [wrapper, w] if *wrapper == "Nullable" => (scalar(w), array),
            [coll, w] if matches!(
                *coll,
                "List" | "IEnumerable" | "IList" | "ICollection" | "IReadOnlyList" | "IReadOnlyCollection" | "HashSet"
            ) =>
            {
                (scalar(w), true)
            }
            _ => (Kind::Other, array),
        }
    }

    /// A literal in `from..to`: a string, an integer (with an optional minus), or `null`.
    fn literal(&self, from: usize, to: usize) -> Option<Lit> {
        let toks = &self.toks[from.min(to)..to];
        match toks {
            [Tok { k: K::Str(s), .. }] if self.budget.copy(s.len()) => Some(Lit::Str(s.clone())),
            [Tok { k: K::Int(n), .. }] => Some(Lit::Int(*n)),
            [Tok { k: K::P("-"), .. }, Tok { k: K::Int(n), .. }] => Some(Lit::Int(-*n)),
            _ => None,
        }
    }

    fn find_decls(&mut self) {
        let n = self.toks.len();
        let mut decl_at: HashSet<usize> = HashSet::new();
        let mut in_params = vec![false; n];
        for &(a, b) in &self.param_lists {
            in_params[a..b].fill(true);
        }
        for (i, &parameter) in in_params.iter().enumerate() {
            let Some(name) = self.id(i).map(str::to_string) else { continue };
            if is_statement_word(&name) || parameter {
                continue;
            }
            let typed = self.typeish_before(i) || (i > 0 && self.id(i - 1) == Some("var"));
            // `Type name = value` and `Type name => value` (a field or a local; a getter in a type).
            let eq = self.p(i + 1, "=");
            let arrow = self.p(i + 1, "=>");
            if (eq || arrow) && typed {
                let method = self.innermost_method(i);
                if arrow && method.is_some() {
                    // Inside a method `x => ..` is a lambda.
                } else {
                    let end = self.expr_end(i + 2);
                    self.push_decl(&name, Decl { value: (i + 2, end), kind: DeclKind::Value, method });
                    decl_at.insert(i);
                    continue;
                }
            }
            // `Type Name { get; set; } = value;`
            if self.p(i + 1, "{") && self.typeish_before(i) && self.pair[i + 1] != NONE && self.p(self.pair[i + 1] + 1, "=") {
                let v = self.pair[i + 1] + 2;
                let end = self.expr_end(v);
                let method = self.innermost_method(i);
                if method.is_none() {
                    self.push_decl(&name, Decl { value: (v, end), kind: DeclKind::Value, method });
                    decl_at.insert(i);
                    continue;
                }
            }
            // `foreach (Type name in value)`.
            if self.id(i + 1) == Some("in") && i >= 2 {
                let mut k = i;
                while k > 0 && !self.p(k, "(") {
                    if !self.budget.scan(1) {
                        return;
                    }
                    k -= 1;
                }
                if k >= 1 && self.id(k - 1) == Some("foreach") && self.pair[k] != NONE {
                    let end = self.pair[k];
                    let method = self.innermost_method(i);
                    self.push_decl(&name, Decl { value: (i + 2, end), kind: DeclKind::Each, method });
                    decl_at.insert(i);
                    continue;
                }
            }
            // A lambda parameter: `x => ..` or `(a, b) => ..`.
            if arrow || (self.p(i + 1, ",") || self.p(i + 1, ")")) && self.lambda_param(i) {
                let method = self.innermost_method(i);
                if method.is_some() {
                    self.push_decl(&name, Decl { value: (i, i), kind: DeclKind::Lambda, method });
                    decl_at.insert(i);
                }
            }
        }
        let mut writes: Vec<(String, usize)> = Vec::new();
        for (i, &parameter) in in_params.iter().enumerate() {
            let Some(name) = self.id(i) else { continue };
            if decl_at.contains(&i) || parameter {
                continue;
            }
            let after = match self.tok(i + 1).map(|t| &t.k) {
                Some(K::P("[")) if self.pair[i + 1] != NONE => self.tok(self.pair[i + 1] + 1),
                _ => self.tok(i + 1),
            };
            let written_after = matches!(
                after.map(|t| &t.k),
                Some(K::P("=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "??=" | "++" | "--"))
            );
            let written_before = i > 0
                && match &self.toks[i - 1].k {
                    K::P(p) => matches!(*p, "++" | "--"),
                    K::Ident(w) => matches!(w.as_str(), "ref" | "out"),
                    _ => false,
                };
            // `obj.name = ..` writes another object's member, not this name.
            let member = i > 0 && (self.p(i - 1, ".") || self.p(i - 1, "?."));
            let member_is_this = i > 1 && member && self.id(i - 2) == Some("this");
            if (written_after || written_before) && (!member || member_is_this) {
                writes.push((name.to_string(), i));
            }
        }
        for (name, i) in writes {
            self.assigned.entry(name).or_default().push(i);
        }
    }

    /// Whether the name at `i` sits in a parenthesized list followed by `=>`.
    fn lambda_param(&self, i: usize) -> bool {
        let mut k = i;
        while k > 0 {
            if !self.budget.scan(1) {
                return false;
            }
            k -= 1;
            match &self.toks[k].k {
                K::P("(") => {
                    let close = self.pair[k];
                    let declared = k > 0 && self.decl_names.contains(&(k - 1));
                    return !declared && close != NONE && close > i && self.p(close + 1, "=>");
                }
                K::P(",") | K::Ident(_) => {}
                _ => return false,
            }
        }
        false
    }

    fn push_decl(&mut self, name: &str, d: Decl) {
        self.decls.entry(name.to_string()).or_default().push(d);
    }

    /// Whether `name` is assigned anywhere in `span`.
    fn written_in(&self, name: &str, span: (usize, usize)) -> bool {
        self.assigned
            .get(name)
            .is_some_and(|v| v.get(v.partition_point(|&j| j < span.0)).is_some_and(|&j| j < span.1))
    }

    /// `Type.Method` of the member the token sits in.
    fn label(&self, at: usize) -> Label<'_> {
        let method = self.innermost_method(at);
        let ty = method.and_then(|m| self.methods[m].ty).or_else(|| self.innermost_type(at));
        Label {
            class: ty.map(|t| self.types[t].name.as_str()),
            method: method.map(|m| self.methods[m].name.as_str()),
        }
    }

    fn signatures(self, directives: Vec<String>) -> Signatures {
        let mut by_name: HashMap<String, Vec<Sig>> = HashMap::new();
        let mut bytes = size_of::<Signatures>() + directives.capacity() * size_of::<String>();
        bytes += directives.iter().map(String::len).sum::<usize>();
        for m in self.methods {
            bytes += size_of::<Method>() + m.name.len() + m.sig.params.capacity() * size_of::<Param>();
            for param in &m.sig.params {
                bytes += param.name.len();
                if let Some(Some(Lit::Str(s))) = &param.default {
                    bytes += s.len();
                }
            }
            by_name.entry(m.name).or_default().push(m.sig);
        }
        Signatures { by_name, directives, bytes }
    }
}

fn pairs(toks: &[Tok]) -> Vec<usize> {
    let mut pair = vec![NONE; toks.len()];
    // Each opener is pushed and removed at most once, even for mismatched closers.
    let mut stack = Vec::new();
    let mut counts = [0usize; 3];
    for (i, t) in toks.iter().enumerate() {
        let K::P(p) = &t.k else { continue };
        let kind = match *p {
            "(" | ")" => 0,
            "[" | "]" => 1,
            "{" | "}" => 2,
            _ => continue,
        };
        if matches!(*p, "(" | "[" | "{") {
            counts[kind] += 1;
            stack.push((i, kind));
        } else if counts[kind] > 0 {
            while let Some((open, popped)) = stack.pop() {
                counts[popped] -= 1;
                if popped == kind {
                    pair[open] = i;
                    pair[i] = open;
                    break;
                }
            }
        }
    }
    pair
}

// ---------------------------------------------------------------------------------------------
// Rules: what an argument stands for, and how an item was found

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Role {
    Item,
    ItemId,
    Quantity,
    Map,
    Monster,
    Quest,
    Shop,
}

/// The role of a helper parameter, from its name and type (the same names the C# helper reads).
fn param_role(p: &Param) -> Option<Role> {
    let n = p.name.to_ascii_lowercase();
    let n = n.as_str();
    match p.kind {
        Kind::Text => match n {
            "item" | "itemname" | "items" | "itemnames" | "itemlist" | "buyonlythis" => Some(Role::Item),
            "map" | "mapname" => Some(Role::Map),
            "monster" | "monstername" | "monsters" | "monsternames" => Some(Role::Monster),
            _ => None,
        },
        Kind::Number => match n {
            "itemid" | "itemids" => Some(Role::ItemId),
            "quant" | "quantity" => Some(Role::Quantity),
            "questid" | "questids" => Some(Role::Quest),
            "shopid" => Some(Role::Shop),
            _ => None,
        },
        Kind::Bool | Kind::Other => None,
    }
}

/// How the items of a call to `method` were found. `area` is the Skua service name (`Kill`,
/// `Drops`) for calls on `Bot`, else empty.
pub fn via_for(area: &str, method: &str) -> Way {
    let m = method.to_ascii_lowercase();
    let has = |s: &str| m.contains(s);
    if has("merge") {
        Way::MergeShop
    } else if has("hunt") || area.contains("Hunt") {
        Way::Hunt
    } else if has("kill") || area.contains("Kill") {
        Way::Kill
    } else if area.contains("Drop") || has("drop") || has("pickup") {
        Way::Drop
    } else if has("farminglogger") {
        Way::Goal
    } else if has("buy") {
        Way::Buy
    } else if has("sell") {
        Way::Sell
    } else if has("bank") || has("toinv") {
        Way::Bank
    } else if has("equip") {
        Way::Equip
    } else if has("complete") && does_quest(method) {
        Way::QuestReward
    } else if has("inventory") || has("contains") || m.starts_with("check") || m.starts_with("has") || m.starts_with("getquantity") {
        Way::Inventory
    } else {
        Way::Other
    }
}

/// A call that takes a quest on (accepts, completes, registers or runs it): only these count the
/// quest's rewards as what the script works for.
pub fn does_quest(method: &str) -> bool {
    let m = method.to_ascii_lowercase();
    if m.starts_with("is") || m.starts_with("has") || m.starts_with("can") || m.contains("completedbefore") || m.contains("unregister") {
        return false;
    }
    ["accept", "complete", "registerquest", "killquest", "mapitemquest", "chainquest", "questreward"]
        .iter()
        .any(|w| m.contains(w))
}

/// Whether quantities passed to this kind of call are amounts the script wants to hold.
pub fn counts_quantity(way: Way) -> bool {
    !matches!(way, Way::Sell | Way::Bank | Way::Equip | Way::Other)
}

/// This pass's own reading of calls on Skua's `Bot` services: the role of argument `index`
/// (`text` when the argument is a string). `None` leaves it out.
fn skua_role(area: &str, method: &str, index: usize, text: bool, count: usize) -> Option<Role> {
    let inventory = area.contains("Inv") || area == "Bank" || area == "House";
    match area {
        "Drops" if method.starts_with("Add") || method.starts_with("Pickup") => {
            Some(if text { Role::Item } else { Role::ItemId })
        }
        "Wait" if method.contains("Drop") || method.contains("Pickup") => (index == 0 && text).then_some(Role::Item),
        "Quests" => {
            if text {
                None
            } else if method.contains("Complete") || count == 1 {
                (index == 0).then_some(Role::Quest)
            } else {
                Some(Role::Quest)
            }
        }
        "Map" if method.starts_with("Join") => (index == 0 && text).then_some(Role::Map),
        "Kill" | "Hunt" => match (method, index, text) {
            ("Monster" | "Monsters", _, true) => Some(Role::Monster),
            (m, 0, true) if m.starts_with("For") => Some(Role::Monster),
            (m, 1, true) if m.starts_with("For") => Some(Role::Item),
            (m, 2, false) if m.starts_with("For") => Some(Role::Quantity),
            _ => None,
        },
        "Shops" => match (method, index, text) {
            ("Load", 0, false) => Some(Role::Shop),
            // Numbers here may be a shop, an item or a count depending on the overload: left out.
            (m, 0, true) if m.starts_with("Buy") || m.starts_with("Sell") => Some(Role::Item),
            _ => None,
        },
        _ if inventory => match (index, text) {
            (0, true) => Some(Role::Item),
            (0, false) => Some(Role::ItemId),
            (1, false) if method.starts_with("Contains") || method.starts_with("To") => Some(Role::Quantity),
            _ => None,
        },
        _ => None,
    }
}

/// Method names of the standard library that helper files may also declare; a call to one of
/// these on anything but `Bot` is never read as a helper call.
const LIBRARY_METHODS: &[&str] = &[
    "Add", "AddRange", "Remove", "RemoveAll", "RemoveAt", "Contains", "Insert", "IndexOf", "Equals",
    "ToString", "GetHashCode", "Any", "All", "First", "FirstOrDefault", "Last", "LastOrDefault", "Where",
    "Select", "Count", "Sum", "Min", "Max", "Format", "Concat", "Split", "Replace", "StartsWith",
    "EndsWith", "Substring", "Trim", "ToLower", "ToUpper", "Parse", "TryParse", "Sleep", "Delay", "Run",
    "Invoke", "WriteLine", "TryGetValue", "ContainsKey", "Clear", "ToArray", "ToList", "Distinct",
    "OrderBy", "Except", "Intersect", "Union", "Exists", "Find", "FindAll", "ForEach", "Sort", "Reverse",
];

/// Receivers that are library types, never helpers.
const LIBRARY_TYPES: &[&str] = &[
    "string", "String", "Math", "Convert", "Array", "Enumerable", "Task", "Thread", "Console", "File",
    "Path", "Directory", "Regex", "Environment", "DateTime", "TimeSpan", "int", "Int32", "long", "Int64",
    "char", "Char", "double", "Encoding", "Guid", "Random", "Interlocked", "Monitor", "Enum", "Debug",
    "JsonConvert", "Process", "Uri", "Stopwatch", "Activator", "Type", "Marshal", "BitConverter",
];

// ---------------------------------------------------------------------------------------------
// The reader

/// A value with where it came from.
#[derive(Clone, Debug)]
struct Val {
    lit: Lit,
    from: ValueFrom,
}

#[derive(Clone, Debug, Default)]
struct Given {
    vals: Vec<Val>,
    unknown: bool,
    /// The values are the elements of a list.
    list: bool,
}

impl Given {
    fn unknown() -> Self {
        Self { vals: Vec::new(), unknown: true, list: false }
    }
    fn none() -> Self {
        Self::default()
    }
    fn one(lit: Lit, from: ValueFrom) -> Self {
        Self { vals: vec![Val { lit, from }], unknown: false, list: false }
    }
    fn with_from(mut self, from: ValueFrom) -> Self {
        for v in &mut self.vals {
            if v.from != ValueFrom::Branch {
                v.from = from;
            }
        }
        self
    }
    fn merge(&mut self, other: Given) {
        self.vals.extend(other.vals);
        self.unknown |= other.unknown;
    }
}

/// Reads scripts under one scripts folder. Included files are read once and kept as signatures.
pub struct Reader<'t> {
    root: PathBuf,
    /// Lowercase relative path to the real relative path, for every `.cs` file under the root.
    files: HashMap<String, String>,
    signatures: HashMap<String, Rc<Signatures>>,
    cached_bytes: usize,
    tables: &'t dyn Tables,
}

/// Keep full names borrowed for comparison. Only the displayed label is shortened.
#[derive(PartialEq, Eq, Hash)]
struct Label<'a> {
    class: Option<&'a str>,
    method: Option<&'a str>,
}

impl Label<'_> {
    fn display(&self) -> String {
        match (self.class, self.method) {
            (Some(t), Some(m)) => t.chars().chain(['.']).chain(m.chars()).take(MAX_NAME_CHARS).collect(),
            (Some(t), None) | (None, Some(t)) => t.chars().take(MAX_NAME_CHARS).collect(),
            (None, None) => "?".to_string(),
        }
    }
}

/// Facts for one script, built as calls are read.
#[derive(Default)]
struct Found<'a> {
    items: BTreeMap<String, (String, BTreeSet<Way>)>,
    maps: BTreeSet<String>,
    monsters: BTreeMap<String, String>,
    quests: BTreeSet<i64>,
    shops: BTreeSet<i64>,
    merge_shops: BTreeSet<i64>,
    quantities: Vec<LexQuantity>,
    seen_quantities: HashSet<(Label<'a>, u64, String)>,
    unknown: u32,
}

impl Found<'_> {
    fn add_item(&mut self, raw: &str, way: Way) {
        let name = plain(raw, MAX_NAME_CHARS);
        if name.chars().count() < 2 || name.chars().all(|c| c.is_ascii_digit()) || name == "*" {
            return;
        }
        let key = name.to_lowercase();
        self.items.entry(key).or_insert_with(|| (name, BTreeSet::new())).1.insert(way);
    }
}

/// A map name, lower case, without a room number ("ultra-12345" is "ultra").
pub fn clean_map(raw: &str) -> Option<String> {
    let s = plain(raw, MAX_NAME_CHARS).to_lowercase();
    let s = s.split('-').next().unwrap_or_default().to_string();
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some(s)
}

fn clean_monster(raw: &str) -> Option<String> {
    let s = plain(raw, MAX_NAME_CHARS);
    if s.is_empty() || s == "*" {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    // Skua picks a monster by its map id with "id.N" or "id'N"; that is not a name.
    if s.len() > 2 && lower.starts_with("id") && !s[2..].starts_with(|c: char| c.is_alphabetic()) {
        return None;
    }
    Some(s)
}

/// One argument of a call.
struct Arg {
    name: Option<String>,
    position: usize,
    span: (usize, usize),
    /// `ref`, `out` or `in`: never read as a value.
    by_ref: bool,
}

impl<'t> Reader<'t> {
    /// A reader for the `.cs` files under `root`.
    pub fn new(root: &Path, tables: &'t dyn Tables) -> Self {
        let mut files = HashMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for item in rd.flatten() {
                let Ok(ft) = item.file_type() else { continue };
                let path = item.path();
                if ft.is_dir() {
                    if item.file_name() != ".git" {
                        stack.push(path);
                    }
                } else if ft.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cs")) {
                    let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) else { continue };
                    #[cfg(windows)]
                    let rel = rel.replace('\\', "/");
                    #[cfg(windows)]
                    let rel = rel.as_str();
                    if super::is_safe_file(rel) && rel.len() <= super::MAX_PATH_BYTES {
                        files.entry(rel.to_lowercase()).or_insert_with(|| rel.to_string());
                    }
                }
            }
        }
        Self { root: root.to_path_buf(), files, signatures: HashMap::new(), cached_bytes: 0, tables }
    }

    /// Every `.cs` file under the root, relative and sorted.
    pub fn files(&self) -> Vec<String> {
        let mut v: Vec<String> = self.files.values().cloned().collect();
        v.sort();
        v
    }

    /// Only open a name enumerated under this root. A parent may have changed since then.
    pub(super) fn read_bytes(&self, rel: &str) -> Option<Vec<u8>> {
        if self.files.get(&rel.to_lowercase())? != rel {
            return None;
        }
        let path = self.root.join(rel);
        if std::fs::symlink_metadata(&path).ok()?.file_type().is_symlink() {
            return None;
        }
        let real = files::real_path_inside(&self.root, &path)?;
        files::read_limited(&real, MAX_FILE_BYTES).ok()
    }

    /// Finds an include the way Skua does: under the root with every "Scripts/" removed, then
    /// beside the including file. Case is ignored (the scripts were written on Windows).
    fn locate(&self, from: &str, arg: &str) -> Option<String> {
        let norm = arg.trim().replace('\\', "/");
        let under = norm.replace("Scripts/", "");
        let clean = |p: &str| -> Option<String> {
            let mut parts: Vec<&str> = Vec::new();
            for part in p.split('/') {
                match part {
                    "" | "." => {}
                    ".." => {
                        parts.pop()?;
                    }
                    x => parts.push(x),
                }
            }
            Some(parts.join("/").to_lowercase())
        };
        if let Some(found) = clean(&under).and_then(|k| self.files.get(&k)) {
            return Some(found.clone());
        }
        let dir = from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        clean(&format!("{dir}/{norm}")).and_then(|k| self.files.get(&k)).cloned()
    }

    /// `//cs_include` arguments: every such line in a script; in an included file only the lines
    /// before its first `using` line.
    fn directives(text: &str, main: bool) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let mut bytes = MAX_DIRECTIVE_BYTES;
        for line in text.lines() {
            let t = line.trim();
            if !main && t.starts_with("using") {
                break;
            }
            if let Some(rest) = t.strip_prefix("//cs_include") {
                let arg = rest.trim();
                if !arg.is_empty() {
                    if out.len() >= MAX_DIRECTIVES {
                        return None;
                    }
                    bytes = bytes.checked_sub(arg.len())?;
                    out.push(arg.to_string());
                }
            }
        }
        Some(out)
    }

    fn signatures_of(&mut self, rel: &str) -> Option<Rc<Signatures>> {
        if let Some(s) = self.signatures.get(rel) {
            return Some(Rc::clone(s));
        }
        let bytes = self.read_bytes(rel)?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\u{feff}');
        let directives = Self::directives(text, false)?;
        let sigs = Rc::new(Parsed::new(text, false)?.signatures(directives));
        if sigs.bytes > MAX_SIGNATURE_BYTES {
            return None;
        }
        if self.cached_bytes + sigs.bytes > MAX_SIGNATURE_BYTES {
            self.signatures.clear();
            self.cached_bytes = 0;
        }
        self.cached_bytes += sigs.bytes;
        self.signatures.insert(rel.to_string(), Rc::clone(&sigs));
        Some(sigs)
    }

    /// Resolve in breadth-first order. Only unique targets enter the queue. `None` when a limit
    /// stopped it; targets queued before that stay queued.
    fn enqueue(&self, queue: &mut IncludeQueue, root: &str, from: &str, args: &[String]) -> Option<()> {
        queue.directives_left = queue.directives_left.checked_sub(args.len())?;
        for arg in args {
            queue.bytes_left = queue.bytes_left.checked_sub(arg.len())?;
            let Some(found) = self.locate(from, arg) else {
                queue.skipped += 1;
                continue;
            };
            let file_name = found.rsplit('/').next().unwrap_or(&found).to_lowercase();
            if found.eq_ignore_ascii_case(root) || !queue.names.insert(file_name) {
                continue;
            }
            if queue.names.len() > MAX_INCLUDES {
                return None;
            }
            queue.pending.push_back(found);
        }
        Some(())
    }

    /// The included files that could be read, and how many could not. One that can't be read, or
    /// that goes over a limit, is left out; the rest still count.
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    fn includes(&mut self, rel: &str, text: &str) -> Option<(Vec<(String, Rc<Signatures>)>, u32)> {
        let mut out = Vec::new();
        let mut queue = IncludeQueue::new();
        let own = Self::directives(text, true)?;
        if self.enqueue(&mut queue, rel, rel, &own).is_none() {
            queue.skipped += 1;
        }
        while let Some(found) = queue.pending.pop_front() {
            let Some(sigs) = self.signatures_of(&found) else {
                queue.skipped += 1;
                continue;
            };
            let Some(left) = queue.signatures_left.checked_sub(sigs.bytes) else {
                queue.skipped += 1;
                continue;
            };
            queue.signatures_left = left;
            if self.enqueue(&mut queue, rel, &found, &sigs.directives).is_none() {
                queue.skipped += 1;
            }
            out.push((found, sigs));
        }
        Some((out, queue.skipped))
    }

    /// Reads the runnable script at `rel` (relative to the root) whose bytes are `bytes`.
    pub fn read(&mut self, rel: &str, bytes: &[u8]) -> LexFacts {
        self.read_checked(rel, bytes).unwrap_or_else(|| LexFacts { unknown: 1, incomplete: 1, ..LexFacts::default() })
    }

    fn read_checked(&mut self, rel: &str, bytes: &[u8]) -> Option<LexFacts> {
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return None;
        }
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_start_matches('\u{feff}');
        let p = Parsed::new(text, true)?;
        let (includes, incomplete) = self.includes(rel, text)?;
        let mut found = Found::default();
        let cx = Cx { p: &p, includes: &includes, tables: self.tables };
        cx.read_calls(&mut found);
        drop(found.seen_quantities);
        if p.budget.failed.get() {
            return None;
        }
        let class = p
            .methods
            .iter()
            .find(|m| m.name == "ScriptMain")
            .and_then(|m| m.ty)
            .map(|t| plain(&p.types[t].name, MAX_NAME_CHARS));
        let mut items: Vec<LexItem> = found
            .items
            .into_values()
            .map(|(name, ways)| {
                let mut ways: Vec<Way> = ways.into_iter().collect();
                if ways.len() > 1 {
                    ways.retain(|w| *w != Way::Other);
                }
                LexItem { name, ways }
            })
            .collect();
        items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
        found.quantities.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.item.cmp(&b.item)));
        Some(LexFacts {
            class,
            items,
            maps: found.maps.into_iter().collect(),
            monsters: found.monsters.into_values().collect(),
            quests: found.quests.into_iter().collect(),
            shops: found.shops.into_iter().collect(),
            merge_shops: found.merge_shops.into_iter().collect(),
            includes: includes.iter().map(|(rel, _)| rel.clone()).collect(),
            quantities: found.quantities,
            unknown: found.unknown,
            incomplete,
        })
    }
}

/// One script being read: its tokens and the signatures of what it includes.
struct Cx<'a> {
    p: &'a Parsed,
    includes: &'a [(String, Rc<Signatures>)],
    tables: &'a dyn Tables,
}

impl<'a> Cx<'a> {
    fn read_calls(&self, found: &mut Found<'a>) {
        let p = self.p;
        for i in 0..p.toks.len() {
            if p.budget.failed.get() {
                return;
            }
            let Some(name) = p.id(i) else { continue };
            if !p.p(i + 1, "(") || p.pair[i + 1] == NONE || p.decl_names.contains(&i) || is_statement_word(name) {
                continue;
            }
            if name == "Option" || (i >= 1 && p.id(i - 1) == Some("new")) {
                continue;
            }
            let args = self.args(i + 1);
            let chain = self.chain(i);
            self.call(i, name, &chain, &args, found);
        }
        // Merge choices: `new Option<..>("12345", "Item name", ..)`.
        for i in 0..p.toks.len() {
            if p.id(i) != Some("new") || p.id(i + 1) != Some("Option") || !p.p(i + 2, "<") {
                continue;
            }
            let mut k = i + 3;
            let mut depth = 1;
            while k < p.toks.len() && depth > 0 {
                if !p.budget.scan(1) {
                    return;
                }
                if p.p(k, "<") {
                    depth += 1;
                } else if p.p(k, ">") {
                    depth -= 1;
                }
                k += 1;
            }
            if !p.p(k, "(") || p.pair[k] == NONE {
                continue;
            }
            let args = self.args(k);
            let text_at = |args: &[Arg], pos: usize, named: &str| -> Option<String> {
                let a = args.iter().find(|a| a.name.as_deref() == Some(named)).or_else(|| {
                    args.iter().filter(|a| a.name.is_none()).nth(pos)
                })?;
                match p.literal(a.span.0, a.span.1) {
                    Some(Lit::Str(s)) => Some(s),
                    _ => None,
                }
            };
            let (Some(id), Some(display)) = (text_at(&args, 0, "name"), text_at(&args, 1, "displayName")) else {
                continue;
            };
            if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
                found.add_item(&display, Way::MergeOption);
            }
        }
    }

    /// The arguments inside the parentheses that open at `open`.
    fn args(&self, open: usize) -> Vec<Arg> {
        let p = self.p;
        let close = p.pair[open];
        let mut position = 0;
        p.split(open + 1, close, false)
            .into_iter()
            .map(|(a, b)| {
                let mut a = a;
                let mut name = None;
                if b > a + 1 && p.id(a).is_some() && p.p(a + 1, ":") {
                    name = p.id(a).map(str::to_string);
                    a += 2;
                }
                let by_ref = matches!(p.id(a), Some("ref" | "out" | "in"));
                let arg = Arg { name, position, span: (a, b), by_ref };
                position += usize::from(arg.name.is_none());
                arg
            })
            .collect()
    }

    /// The receiver names before the call at `i`: `Bot.Drops.Add` gives `["Bot", "Drops"]`.
    fn chain(&self, i: usize) -> Vec<String> {
        let p = self.p;
        let mut out = Vec::new();
        let mut k = i;
        while k >= 2 && (p.p(k - 1, ".") || p.p(k - 1, "?.")) {
            match p.id(k - 2) {
                Some(w) => {
                    out.push(w.to_string());
                    k -= 2;
                }
                None => {
                    out.push(String::new());
                    break;
                }
            }
        }
        out.reverse();
        out
    }

    fn call(&self, at: usize, method: &str, chain: &[String], args: &[Arg], found: &mut Found<'a>) {
        let bot = match chain {
            [b, ..] if b == "Bot" || b == "bot" => Some(1),
            [c, b, ..] if (c == "Core" || c == "this") && b == "Bot" => Some(2),
            _ => None,
        };
        let mut roles: Vec<Option<Role>> = vec![None; args.len()];
        let way;
        if let Some(b) = bot {
            let area = chain.get(b).map(String::as_str).unwrap_or("");
            way = via_for(area, method);
            let count = args.len();
            for (n, a) in args.iter().enumerate() {
                let text = self.looks_text(a);
                roles[n] = skua_role(area, method, n, text, count);
            }
        } else {
            if LIBRARY_METHODS.contains(&method) || chain.first().is_some_and(|c| LIBRARY_TYPES.contains(&c.as_str()) || c.is_empty()) {
                return;
            }
            let sigs = self.candidates(method);
            if sigs.is_empty() {
                return;
            }
            let named = args.iter().filter(|a| a.name.is_some()).count();
            for sig in &sigs {
                let cost = sig.params.len().saturating_mul(named + 1).saturating_add(args.len());
                if !self.p.budget.scan(cost) {
                    return;
                }
            }
            let shapes: Vec<Option<(Kind, bool)>> = args.iter().map(|a| self.shape(a)).collect();
            let fitting: Vec<&Sig> = sigs.iter().copied().filter(|s| fits(s, args, &shapes)).collect();
            if fitting.is_empty() {
                return;
            }
            for (n, a) in args.iter().enumerate() {
                let mut agreed: Option<Option<Role>> = None;
                for s in &fitting {
                    let r = param_for(s, a).and_then(param_role);
                    agreed = match agreed {
                        None => Some(r),
                        Some(prev) if prev == r => Some(prev),
                        Some(_) => Some(None),
                    };
                }
                roles[n] = agreed.flatten();
            }
            way = via_for("", method);
        }
        self.apply(at, method, way, args, &roles, found);
    }

    /// The kind of an argument and whether it is a list, when its value tells.
    fn shape(&self, a: &Arg) -> Option<(Kind, bool)> {
        if a.by_ref {
            return None;
        }
        let p = self.p;
        if a.span.1 == a.span.0 + 1 {
            match &p.toks[a.span.0].k {
                K::OtherStr => return Some((Kind::Text, false)),
                K::Ident(w) if w == "true" || w == "false" => return Some((Kind::Bool, false)),
                K::Ident(w) if w == "null" => return None,
                _ => {}
            }
        }
        let g = self.eval(a.span.0, a.span.1, a.span.0, 0);
        let first = g.vals.first()?;
        let kind = match first.lit {
            Lit::Str(_) => Kind::Text,
            Lit::Int(_) => Kind::Number,
        };
        if g.vals.iter().any(|v| matches!(v.lit, Lit::Str(_)) != (kind == Kind::Text)) {
            return None;
        }
        Some((kind, g.list))
    }

    /// Whether an argument is text: a string literal, or a name declared with text.
    fn looks_text(&self, a: &Arg) -> bool {
        let g = self.eval(a.span.0, a.span.1, at_of(a), 0);
        g.vals.first().is_some_and(|v| matches!(v.lit, Lit::Str(_)))
            || matches!(self.p.tok(a.span.0).map(|t| &t.k), Some(K::OtherStr))
    }

    /// Method signatures named `name` in the script and the files it includes.
    fn candidates(&self, name: &str) -> Vec<&Sig> {
        let mut out: Vec<&Sig> = Vec::new();
        if !self.p.budget.scan(self.includes.len()) {
            return out;
        }
        if let Some(idx) = self.p.by_name.get(name) {
            if !self.p.budget.scan(idx.len()) {
                return out;
            }
            out.extend(idx.iter().map(|&i| &self.p.methods[i].sig));
        }
        for (_, sigs) in self.includes {
            if let Some(v) = sigs.by_name.get(name) {
                if !self.p.budget.scan(v.len()) {
                    return Vec::new();
                }
                out.extend(v.iter());
            }
        }
        out
    }

    fn apply(&self, at: usize, method: &str, way: Way, args: &[Arg], roles: &[Option<Role>], found: &mut Found<'a>) {
        let mut by_role: BTreeMap<Role, Vec<Val>> = BTreeMap::new();
        let mut quantity_unknown = false;
        for (a, role) in args.iter().zip(roles) {
            let Some(role) = *role else { continue };
            let given = if a.by_ref { Given::unknown() } else { self.eval(a.span.0, a.span.1, a.span.0, 0) };
            if given.unknown {
                found.unknown += 1;
                if role == Role::Quantity {
                    quantity_unknown = true;
                }
            }
            by_role.entry(role).or_default().extend(given.vals);
        }
        if by_role.is_empty() {
            return;
        }
        let mut names: Vec<String> = Vec::new();
        for v in by_role.get(&Role::Item).into_iter().flatten() {
            if let Lit::Str(s) = &v.lit {
                if !self.p.budget.copy(s.len()) {
                    return;
                }
                names.push(s.clone());
            }
        }
        for v in by_role.get(&Role::ItemId).into_iter().flatten() {
            if let Lit::Int(id) = v.lit
                && id > 0
                && let Some(name) = self.tables.item_name(id)
            {
                if !self.p.budget.copy(name.len()) {
                    return;
                }
                names.push(name);
            }
        }
        for n in &names {
            found.add_item(n, way);
        }
        let takes_quest = does_quest(method);
        for v in by_role.get(&Role::Quest).into_iter().flatten() {
            let Lit::Int(q) = v.lit else { continue };
            if q <= 0 {
                continue;
            }
            found.quests.insert(q);
            if takes_quest {
                for r in self.tables.quest_rewards(q) {
                    found.add_item(&r, Way::QuestReward);
                }
            }
        }
        for v in by_role.get(&Role::Shop).into_iter().flatten() {
            let Lit::Int(s) = v.lit else { continue };
            if s <= 0 {
                continue;
            }
            if way == Way::MergeShop {
                found.merge_shops.insert(s);
                for item in self.tables.shop_items(s) {
                    if !item.starts_with('#') {
                        found.add_item(&item, Way::MergeShop);
                    }
                }
            } else {
                found.shops.insert(s);
            }
        }
        for v in by_role.get(&Role::Map).into_iter().flatten() {
            if let Lit::Str(s) = &v.lit
                && let Some(m) = clean_map(s)
            {
                found.maps.insert(m);
            }
        }
        for v in by_role.get(&Role::Monster).into_iter().flatten() {
            if let Lit::Str(s) = &v.lit
                && let Some(m) = clean_monster(s)
            {
                found.monsters.entry(m.to_lowercase()).or_insert(m);
            }
        }
        let quantities = by_role.get(&Role::Quantity).map(Vec::as_slice).unwrap_or(&[]);
        if counts_quantity(way)
            && names.len() == 1
            && !quantity_unknown
            && let [Val { lit: Lit::Int(q), from }] = quantities
            && *from != ValueFrom::Branch
            && *q > 1
        {
            let item = plain(&names[0], MAX_NAME_CHARS);
            let line = self.p.toks[at].line;
            let q = *q as u64;
            if !item.is_empty() && found.seen_quantities.insert((self.p.label(at), q, item.to_ascii_lowercase())) {
                if found.quantities.len() >= super::MAX_LIST {
                    self.p.budget.failed.set(true);
                    return;
                }
                let label = self.p.label(at).display();
                found.quantities.push(LexQuantity { item, qty: q, from: *from, at: label, line });
            }
        }
    }

    /// The static values of the expression `from..to`, read at token `at`.
    fn eval(&self, from: usize, to: usize, at: usize, depth: u32) -> Given {
        let p = self.p;
        // Each value comes from one leaf. Merging moves those values without cloning.
        if !p.budget.spend(&p.budget.expressions, 1) || !p.budget.scan(to.saturating_sub(from))
            || depth > MAX_DEPTH || from >= to
        {
            return Given::unknown();
        }
        let (mut a, mut b) = (from, to);
        while p.p(a, "(") && p.pair[a] == b - 1 {
            a += 1;
            b -= 1;
        }
        if a >= b {
            return Given::unknown();
        }
        let toks = &p.toks[a..b];
        // Literals.
        match toks {
            [Tok { k: K::Str(s), .. }] => {
                if !p.budget.copy(s.len()) {
                    return Given::unknown();
                }
                return Given::one(Lit::Str(s.clone()), ValueFrom::Literal);
            }
            [Tok { k: K::Int(n), .. }] => return Given::one(Lit::Int(*n), ValueFrom::Literal),
            [Tok { k: K::P("-"), .. }, Tok { k: K::Int(n), .. }] => return Given::one(Lit::Int(-*n), ValueFrom::Literal),
            [Tok { k: K::Ident(w), .. }] if matches!(w.as_str(), "null" | "true" | "false" | "default") => {
                return Given::none();
            }
            _ => {}
        }
        // "a" + "b": one constant.
        if toks.len() >= 3 && toks.len() % 2 == 1 {
            let mut text = String::new();
            let mut all = true;
            for (n, t) in toks.iter().enumerate() {
                match (&t.k, n % 2) {
                    (K::Str(s), 0) => {
                        if !p.budget.copy(s.len()) {
                            return Given::unknown();
                        }
                        text.push_str(s);
                    }
                    (K::P("+"), 1) => {}
                    _ => {
                        all = false;
                        break;
                    }
                }
            }
            if all {
                return Given::one(Lit::Str(text), ValueFrom::Constant);
            }
        }
        // cond ? x : y, and x ?? y.
        if let Some((q, c)) = self.ternary(a, b) {
            let mut g = self.eval(q + 1, c, at, depth + 1);
            g.merge(self.eval(c + 1, b, at, depth + 1));
            for v in &mut g.vals {
                v.from = ValueFrom::Branch;
            }
            return g;
        }
        if let Some(k) = self.coalesce(a, b) {
            let mut g = self.eval(a, k, at, depth + 1);
            g.merge(self.eval(k + 1, b, at, depth + 1));
            for v in &mut g.vals {
                v.from = ValueFrom::Branch;
            }
            return g;
        }
        // x.ToArray(), x.ToList(): the same elements.
        let mut end = b;
        if end - a >= 5
            && p.p(end - 1, ")")
            && p.p(end - 2, "(")
            && matches!(p.id(end - 3), Some("ToArray" | "ToList" | "ToHashSet"))
            && p.p(end - 4, ".")
        {
            end -= 4;
        }
        // Collections: `{ .. }`, `[ .. ]`, `new[] { .. }`, `new List<string> { .. }`, `new() { .. }`.
        if (p.p(a, "{") || p.p(a, "[")) && p.pair[a] == end - 1 {
            return self.elements(a + 1, end - 1, at, depth);
        }
        if p.id(a) == Some("new") {
            if p.p(end - 1, "}") && p.pair[end - 1] != NONE && p.pair[end - 1] > a {
                let open = p.pair[end - 1];
                return self.elements(open + 1, end - 1, at, depth);
            }
            return Given::unknown();
        }
        let name_at = match end - a {
            1 => Some(a),
            3 if p.id(a) == Some("this") && p.p(a + 1, ".") => Some(a + 2),
            _ => None,
        };
        if let Some(n) = name_at
            && let Some(name) = p.id(n)
            && !is_statement_word(name)
        {
            return self.resolve(name, at, n > a, depth);
        }
        Given::unknown()
    }

    fn coalesce(&self, a: usize, b: usize) -> Option<usize> {
        let p = self.p;
        let mut j = a;
        while j < b {
            if p.p(j, "??") {
                return Some(j);
            }
            if matches!(p.toks[j].k, K::P("(" | "[" | "{")) && p.pair[j] != NONE {
                j = p.pair[j] + 1;
            } else {
                j += 1;
            }
        }
        None
    }

    /// The `?` and `:` of a conditional at the top of `a..b`.
    fn ternary(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let p = self.p;
        let mut j = a;
        let mut q = None;
        let mut nested = 0;
        while j < b {
            match &p.toks[j].k {
                K::P("(" | "[" | "{") if p.pair[j] != NONE && p.pair[j] < b => {
                    j = p.pair[j] + 1;
                    continue;
                }
                K::P("?") => {
                    if q.is_none() {
                        q = Some(j);
                    } else {
                        nested += 1;
                    }
                }
                K::P(":") if q.is_some() => {
                    if nested == 0 {
                        return q.map(|q| (q, j));
                    }
                    nested -= 1;
                }
                _ => {}
            }
            j += 1;
        }
        None
    }

    fn elements(&self, from: usize, to: usize, at: usize, depth: u32) -> Given {
        let mut g = Given::none();
        for (a, b) in self.p.split(from, to, false) {
            g.merge(self.eval(a, b, at, depth + 1));
            if self.p.budget.failed.get() {
                return Given::unknown();
            }
        }
        g.list = true;
        g
    }

    /// The value of a name read at token `at`: a local or `foreach` variable of the enclosing
    /// method, its parameter's default, or a field of the file, when nothing assigns it again.
    fn resolve(&self, name: &str, at: usize, member: bool, depth: u32) -> Given {
        let p = self.p;
        let decls = p.decls.get(name).map(Vec::as_slice).unwrap_or(&[]);
        if !p.budget.scan(decls.len()) {
            return Given::unknown();
        }
        if !member {
            if !p.budget.scan(p.methods.len()) {
                return Given::unknown();
            }
            // Methods enclosing `at`, innermost first (a local function sees its parent's names).
            let mut enclosing: Vec<usize> =
                (0..p.methods.len()).filter(|&m| p.methods[m].span.0 <= at && at < p.methods[m].span.1).collect();
            enclosing.sort_by_key(|&m| p.methods[m].span.1 - p.methods[m].span.0);
            for &m in &enclosing {
                if !p.budget.scan(decls.len() + p.methods[m].sig.params.len()) {
                    return Given::unknown();
                }
                let span = p.methods[m].span;
                let locals: Vec<&Decl> = decls.iter().filter(|d| d.method == Some(m)).collect();
                if !locals.is_empty() {
                    if locals.len() > 1 || locals[0].kind == DeclKind::Lambda || p.written_in(name, span) {
                        return Given::unknown();
                    }
                    let d = locals[0];
                    let mut g = self.eval(d.value.0, d.value.1, d.value.0, depth + 1);
                    if d.kind == DeclKind::Each {
                        g.list = false;
                    }
                    return g.with_from(ValueFrom::Constant);
                }
                if let Some(param) = p.methods[m].sig.params.iter().find(|x| x.name == name) {
                    return match &param.default {
                        Some(Some(lit)) if !p.written_in(name, span) => {
                            if let Lit::Str(s) = lit && !p.budget.copy(s.len()) {
                                return Given::unknown();
                            }
                            Given::one(lit.clone(), ValueFrom::Default)
                        }
                        Some(None) | Some(Some(_)) | None => Given::unknown(),
                    };
                }
            }
        }
        let fields: Vec<&Decl> = decls.iter().filter(|d| d.method.is_none()).collect();
        if fields.len() != 1 || p.written_in(name, (0, p.toks.len())) {
            return Given::unknown();
        }
        let d = fields[0];
        self.eval(d.value.0, d.value.1, d.value.0, depth + 1).with_from(ValueFrom::Constant)
    }
}

fn at_of(a: &Arg) -> usize {
    a.span.0
}

/// Whether an argument of `shape` can be passed to `p`: text never to a number, a single
/// value to a list only through `params`, a list never to a single value.
fn accepts(p: &Param, shape: Option<(Kind, bool)>, through_params: bool) -> bool {
    let Some((kind, list)) = shape else { return true };
    let kind_ok = p.kind == Kind::Other || p.kind == kind || (kind == Kind::Number && p.kind == Kind::Other);
    let list_ok = if p.list { list || (through_params && p.variadic) } else { !list };
    kind_ok && (list_ok || p.kind == Kind::Other)
}

/// Whether a call with `args` can bind to `sig`.
fn fits(sig: &Sig, args: &[Arg], shapes: &[Option<(Kind, bool)>]) -> bool {
    for (n, a) in args.iter().enumerate() {
        let Some(p) = param_for(sig, a) else { return false };
        let positional = a.position;
        let through_params = p.variadic && (a.name.is_none() && positional + 1 >= sig.params.len());
        if !accepts(p, shapes[n], through_params) {
            return false;
        }
    }
    let positional = args.iter().filter(|a| a.name.is_none()).count();
    let variadic = sig.params.last().is_some_and(|p| p.variadic);
    let fixed = if variadic { sig.params.len() - 1 } else { sig.params.len() };
    if positional > fixed && !variadic {
        return false;
    }
    let mut covered = vec![false; sig.params.len()];
    for c in covered.iter_mut().take(positional.min(sig.params.len())) {
        *c = true;
    }
    for a in args.iter().filter_map(|a| a.name.as_deref()) {
        match sig.params.iter().position(|p| p.name == a) {
            Some(i) => covered[i] = true,
            None => return false,
        }
    }
    sig.params
        .iter()
        .zip(&covered)
        .all(|(p, c)| *c || p.default.is_some() || p.variadic)
}

/// The parameter this argument binds to.
fn param_for<'s>(sig: &'s Sig, a: &Arg) -> Option<&'s Param> {
    if let Some(name) = &a.name {
        return sig.params.iter().find(|p| &p.name == name);
    }
    sig.params.get(a.position).or_else(|| sig.params.last().filter(|p| p.variadic))
}

#[cfg(test)]
mod tests;
