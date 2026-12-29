//! The Farm window: one place to pick a goal, run a ready-made script or make one, follow the
//! run, and read why it stopped. Its pages share one title bar, one run bar and one error box.
//! Starting anything goes through [`ScriptsWindow::begin`], so approval works the same on all.
use super::*;
use crate::bot_managers::BotManagerWindow;
use crate::theme::{Palette, Space, Type};
use crate::tools::templates::Make;
use grimlite_bot::script_library::chain::CHAIN_EXTENSION;
use grimlite_bot::script_library::discovery::{Browse, Rating, Standings, load_ratings, ratings_path};
use grimlite_bot::engine::run_record::{RunRecord, RunStore, bot_account_hash};
use std::collections::BTreeSet;

mod goal;
mod home;
mod maker;
mod run;

pub(crate) const WINDOW_ID: &str = "grimlite_bot_manager";

/// One thing to farm for: the goals its list covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tile {
    pub label: &'static str,
    /// Said under the label when the game has nothing better to say.
    note: &'static str,
    pub goal: Goal,
    also: Option<Goal>,
}

const fn tile(label: &'static str, note: &'static str, goal: Goal, also: Option<Goal>) -> Tile {
    Tile { label, note, goal, also }
}

pub(crate) const TILES: [Tile; 9] = [
    tile("Levels", "", Goal::Xp, None),
    tile("Gold", "", Goal::Gold, None),
    tile("Class points", "", Goal::Classes, None),
    tile("Reputation", "", Goal::Reputation, None),
    tile("An item", "Merge shops and drops", Goal::Items, None),
    tile("Quests and story", "", Goal::Storylines, Some(Goal::Quests)),
    tile("Dailies", "", Goal::Dailies, None),
    tile("Ultras and army", "Needs a group", Goal::Ultras, None),
    tile("Seasonal", "", Goal::Seasonal, None),
];

/// How many of [`TILES`] are on the first page. The rest are under More.
const HOME_TILES: usize = 6;

/// Followers and tools, and the scripts no rule could place.
pub(crate) const REST: Tile = tile("Everything else", "", Goal::Other, Some(Goal::Helpers));

impl Tile {
    fn browse(self) -> Browse {
        Browse { goal: self.goal, also: self.also, ..Browse::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Home,
    /// The goals that are not on the first page.
    More,
    Goal(Tile),
    /// A plain list of scripts with a search.
    List(Scope),
    /// What one script does, its options and its versions.
    Details,
    /// The library tools: every filter, collections, suggestions near you, updates.
    Library,
    Make,
    Maker,
    /// The step editor.
    Steps,
}

/// What a list holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    /// The bots, quest chains and scripts the owner made or copied.
    Mine,
    Goal(Tile),
}

impl Scope {
    fn browse(self) -> Browse {
        match self {
            Self::All => Browse::default(),
            Self::Mine => Browse { source: Some(MY_SCRIPTS_SOURCE.into()), ..Browse::default() },
            Self::Goal(tile) => tile.browse(),
        }
    }
}

/// A window the owner asked for from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    SmartCombat,
    FastTravel,
    Logs,
}

/// Runs saved on this Mac and the optional ratings file, read off the drawing thread.
#[derive(Default)]
struct Evidence {
    ratings: Vec<Rating>,
    runs: Vec<RunRecord>,
}

enum Reading {
    Wanted,
    Busy(Arc<Mutex<Option<Evidence>>>),
    Done,
}

/// The simple pages keep to one column this wide, in the middle of the window.
const COLUMN: f32 = 460.0;

/// How far back the run history counts.
const RUNS_READ: usize = 300;

pub(crate) struct Farm {
    maker: maker::Maker,
    page: Page,
    back: Vec<Page>,
    reading: Reading,
    evidence: Evidence,
    /// Opaque hash of the character currently logged in on this tab.
    account: Option<String>,
    /// Recent runs, then pinned scripts, rebuilt when what it depends on changes.
    shelf: Vec<home::Pick>,
    shelf_favorites: Option<BTreeSet<String>>,
    stale: bool,
    /// The offer to download the community library is open on the Search all page.
    offer: bool,
    watch: run::Watch,
    failure: Option<run::Failure>,
    show_log: bool,
    /// The last script started from this window, for Run again.
    pub(super) started: Option<(String, PathBuf, ScriptFormat)>,
    /// The last chain saved from Templates, so pressing Start twice makes one file.
    made: Option<(String, PathBuf)>,
    pub(super) link: Option<Link>,
    /// Tests give a folder and ratings; without them a test reads nothing from this Mac.
    #[cfg(test)]
    pub(crate) test_store: Option<PathBuf>,
}

impl Default for Farm {
    fn default() -> Self {
        Self {
            page: Page::Home,
            maker: maker::Maker::default(),
            back: Vec::new(),
            reading: Reading::Wanted,
            evidence: Evidence::default(),
            account: None,
            shelf: Vec::new(),
            shelf_favorites: None,
            stale: true,
            offer: false,
            watch: run::Watch::default(),
            failure: None,
            show_log: false,
            started: None,
            made: None,
            link: None,
            #[cfg(test)]
            test_store: None,
        }
    }
}

impl Farm {
    pub(crate) fn page(&self) -> Page {
        self.page
    }

    pub(crate) fn go(&mut self, page: Page) {
        if self.page != page {
            self.back.retain(|p| *p != page);
            self.back.push(std::mem::replace(&mut self.page, page));
        }
    }

    pub(super) fn library_changed(&mut self) {
        self.stale = true;
    }
}

impl ScriptsWindow {
    /// Draws the Farm window. Returns another window the owner asked for.
    pub(crate) fn show_farm(
        &mut self,
        ctx: &Context,
        editor: &mut BotManagerWindow,
        open: &mut bool,
    ) -> Option<Link> {
        if std::mem::take(&mut editor.show_steps) {
            self.farm.go(Page::Steps);
        }
        self.open = *open;
        if !*open {
            self.question.close(&self.bot);
            editor.step_window(ctx, false);
            return None;
        }
        self.tick(ctx);
        self.refresh_shelf();
        let steps = self.farm.page == Page::Steps;
        let compact = steps && editor.is_compact();
        let mut toggle = false;
        let (size, min, max_w) = if compact {
            ([275.0, 385.0], Some([240.0, 260.0]), Some(360.0))
        } else if self.farm.page == Page::Maker && !crate::shell::dock::wants(ctx, WINDOW_ID) {
            ([640.0, 560.0], Some([360.0, 380.0]), None)
        } else {
            ([380.0, 560.0], Some([360.0, 380.0]), None)
        };
        crate::show_detached_window_sized_ex(
            ctx,
            WINDOW_ID,
            "Farm",
            size,
            min,
            max_w,
            open,
            |ui| {
                if steps {
                    toggle = BotManagerWindow::compact_button(ui, compact);
                }
            },
            |ui| self.farm_body(ui, editor),
        );
        if toggle {
            editor.toggle_compact();
        }
        editor.step_window(ctx, *open && self.farm.page == Page::Steps);
        self.open = *open;
        if crate::shell::dock::was_replaced(ctx, WINDOW_ID) {
            // Another tool took its place: the question waits, unanswered, for Farm to reopen.
            self.question.clear();
        } else if !*open {
            self.question.close(&self.bot);
        }
        self.farm.link.take()
    }

    fn farm_body(&mut self, ui: &mut Ui, editor: &mut BotManagerWindow) {
        crate::theme::comfortable(ui);
        let page = self.farm.page;
        let wide = matches!(page, Page::Library | Page::Steps | Page::Maker);
        let mut area = ui.available_rect_before_wrap();
        if !wide {
            let spare = (area.width() - COLUMN).max(0.0);
            area = area.shrink2(egui::vec2((spare / 2.0).floor(), 0.0));
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| self.farm_page(ui, editor, page));
        if self.farm.page != page {
            ui.ctx().request_repaint();
        }
    }

    fn farm_page(&mut self, ui: &mut Ui, editor: &mut BotManagerWindow, page: Page) {
        if page != Page::Home {
            self.title_row(ui, page);
        }
        if page != Page::Maker || !self.farm.maker.follows_run() { self.run_bar(ui); }
        self.failure_box(ui);
        self.question(ui);
        self.status_line(ui);
        match page {
            Page::Home => self.home_page(ui),
            Page::More => self.more_page(ui),
            Page::Goal(tile) => self.goal_page(ui, tile),
            Page::List(scope) => self.list_page(ui, scope),
            Page::Details => self.preview_scroll(ui),
            Page::Library => self.library_page(ui),
            Page::Maker => self.maker_page(ui),
            Page::Make => self.make_page(ui),
            Page::Steps => editor.page(ui),
        }
    }

    fn title_row(&mut self, ui: &mut Ui, page: Page) {
        let (title, note) = match page {
            Page::Home => return,
            Page::More => ("More", None),
            Page::Goal(tile) | Page::List(Scope::Goal(tile)) => (tile.label, None),
            Page::List(Scope::All) => ("Search all", None),
            Page::List(Scope::Mine) => ("My files", None),
            Page::Details => ("Details", None),
            Page::Library => ("Library tools", None),
            Page::Maker => ("Bot Maker", None),
            Page::Make => ("Templates", Some(self.templates.step_line())),
            Page::Steps => ("Step editor", Some(self.bot.runner.loaded_name()).filter(|n| !n.is_empty())),
        };
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.step_back();
            }
            ui.label(RichText::new(title).size(Type::SUBHEADING).strong().color(Palette::TEXT_TITLE));
            if let Some(note) = note {
                ui.add(egui::Label::new(RichText::new(note).color(Palette::TEXT_MUTED)).truncate());
            }
        });
    }

    fn step_back(&mut self) {
        let from = self.farm.page;
        if from == Page::Maker && self.farm.maker.back() { return; }
        if from == Page::Make && self.templates.step_back() {
            return;
        }
        let page = self.farm.back.pop().unwrap_or_default();
        self.farm.page = page;
        match page {
            // The details came from this list: its search and place are still right.
            _ if from == Page::Details => {}
            Page::Home => self.browse(Browse::default(), None),
            Page::List(scope) => self.browse(scope.browse(), None),
            Page::Goal(tile) => self.browse(tile.browse(), None),
            _ => {}
        }
    }

    /// Sets what the list holds. The search is cleared unless `query` keeps one.
    fn browse(&mut self, browse: Browse, query: Option<String>) {
        self.filter = Filter { query: query.unwrap_or_default(), ..Filter::default() };
        self.browser.browse = browse;
        self.browser.source_panel = false;
        self.browser.narrow_details = false;
        self.selected = None;
        self.detail = None;
        self.refilter_if_needed();
    }

    fn open_goal(&mut self, tile: Tile) {
        self.farm.go(Page::Goal(tile));
        self.browse(tile.browse(), None);
    }

    fn open_list(&mut self, scope: Scope) {
        self.farm.offer = false;
        self.farm.go(Page::List(scope));
        self.browse(scope.browse(), None);
    }

    /// Opens one script's preview, keeping the list it came from.
    fn open_entry(&mut self, idx: usize) {
        self.farm.go(Page::Details);
        self.select(idx);
    }

    /// Starts a library entry the way its preview does.
    fn run_entry(&mut self, idx: usize) {
        let LoadState::Ready(lib) = &self.load else { return };
        let Some(e) = lib.entries.get(idx) else { return };
        let (path, format) = (lib.file_path(&e.entry), e.entry.format);
        let title = self.browser.catalog.guides[idx].title.clone();
        self.begin(title, path, format);
    }

    /// What the character already has for a goal, from the game and only while logged in.
    fn player_line(&self, tile: Tile) -> Option<String> {
        let p = self.bot.player_snapshot();
        if !p.logged_in {
            return None;
        }
        match tile.goal {
            Goal::Xp if p.level > 0 => Some(format!("You are {}", p.level)),
            Goal::Gold => Some(format!("You have {}", thousands(p.gold))),
            Goal::Classes if !p.class_name.is_empty() && p.class_rank > 0 => {
                Some(format!("{}, rank {}", p.class_name, p.class_rank))
            }
            _ => None,
        }
    }

    fn make_page(&mut self, ui: &mut Ui) {
        self.templates.here = discovery::location(&self.bot);
        let gold = !self.failure_showing() && !skua::cs_running(&self.bot);
        let Some((what, result)) = self.templates.page(ui, gold) else { return };
        if what == Make::Edit {
            self.chain_editor.open_chain(&result.chain, None, result.gaps);
            return;
        }
        let json = result.chain.to_json();
        let path = match self.farm.made.take().filter(|(old, path)| *old == json && path.is_file()) {
            Some((_, path)) => Ok(path),
            None => Library::at(&self.root).write_new_my_script(&result.chain.name, CHAIN_EXTENSION, json.as_bytes()),
        };
        match path {
            Ok(path) => {
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.record_chain_saved(&path, &json);
                self.farm.made = Some((json, path.clone()));
                self.status = Some((true, format!("Saved {file} in {MY_SCRIPTS_DIR}.")));
                self.start_load(ui.ctx());
                if what == Make::Start {
                    self.begin(result.chain.name, path, ScriptFormat::Chain);
                }
            }
            Err(e) => self.status = Some((false, format!("Not saved: {e}"))),
        }
    }

    /// Where this tab's finished runs are saved. A test sees only the folder it gave.
    fn run_store(&self) -> Option<RunStore> {
        #[cfg(test)]
        return self.farm.test_store.clone().map(RunStore::new);
        #[cfg(not(test))]
        self.bot.runner.runs().store()
    }

    /// Run records belonging strictly to the character currently logged in on this tab.
    /// Legacy records without an account hash stay hidden, and logged-out tabs show none.
    pub(super) fn active_account_runs(&self) -> Vec<RunRecord> {
        let Some(account) = bot_account_hash(&self.bot) else {
            return Vec::new();
        };
        self.farm
            .evidence
            .runs
            .iter()
            .filter(|r| r.account.as_deref() == Some(account.as_str()))
            .cloned()
            .collect()
    }

    /// Detects character login/switch/logout and invalidates per-account Farm state.
    pub(super) fn sync_farm_account(&mut self) -> Option<String> {
        let current = bot_account_hash(&self.bot);
        if current != self.farm.account {
            self.farm.account.clone_from(&current);
            self.farm.stale = true;
            self.farm.shelf_favorites = None;
            self.farm.started = None;
        }
        current
    }

    /// Reads the run history and the ratings on a thread, then orders the lists by them.
    pub(super) fn poll_evidence(&mut self, ctx: &Context) {
        self.sync_farm_account();
        match &self.farm.reading {
            Reading::Wanted => {
                let slot = Arc::new(Mutex::new(None));
                let out = slot.clone();
                let store = self.run_store();
                let ratings = (!cfg!(test)).then(ratings_path);
                let ctx = ctx.clone();
                let spawned = std::thread::Builder::new().name("farm-run-history".into()).spawn(move || {
                    let found = Evidence {
                        ratings: ratings.map(|p| load_ratings(&p)).unwrap_or_default(),
                        runs: store.map(|s| s.recent(RUNS_READ)).unwrap_or_default(),
                    };
                    if let Ok(mut g) = out.lock() {
                        *g = Some(found);
                    }
                    ctx.request_repaint();
                });
                self.farm.reading = if spawned.is_ok() { Reading::Busy(slot) } else { Reading::Done };
            }
            Reading::Busy(slot) => {
                let found = slot.lock().ok().and_then(|mut g| g.take());
                if let Some(found) = found {
                    self.farm.evidence = found;
                    self.farm.reading = Reading::Done;
                    self.farm.stale = true;
                }
            }
            Reading::Done => {}
        }
        if self.farm.stale && let LoadState::Ready(lib) = &self.load {
            self.farm.stale = false;
            self.farm.shelf_favorites = None;
            let account_runs = self.active_account_runs();
            self.browser.standings = Standings::now(lib, &self.farm.evidence.ratings, &account_runs);
            self.applied = None;
        }
    }
}

/// A strip `height` tall, filled from the right: buttons first, then the text beside them. A bare
/// right-to-left layout would take all the height that is left in the window.
fn strip(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), add);
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(Space::SM);
    ui.label(RichText::new(text).size(Type::SUBHEADING).strong().color(Palette::TEXT_TITLE));
    ui.add_space(Space::XXS);
}

/// One line about the whole page, such as why Run is off.
fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(Type::NOTE).color(Palette::WARNING)).wrap());
    ui.add_space(Space::XS);
}

fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
impl ScriptsWindow {
    /// Farm over a made-up library with two runs behind it, for pictures.
    pub(crate) fn fixture_farm(&mut self, page: Option<usize>, failed: bool) {
        let started = std::time::Instant::now();
        let ctx = Context::default();
        while self.farm.stale || !matches!(self.farm.reading, Reading::Done) {
            assert!(started.elapsed().as_secs() < 20, "the library did not load");
            self.tick(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.farm.page = Page::Home;
        self.farm.back.clear();
        if let Some(i) = page {
            self.open_goal(TILES[i]);
        }
        if failed {
            self.run_ended(tests::record(9, "GoldTwo.cs", "error", "Stopped by an error in the script: the map did not load after 3 tries."));
            self.farm.reading = Reading::Done;
        }
    }
}
