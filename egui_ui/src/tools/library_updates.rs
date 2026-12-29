//! Get scripts (Farm > Search all > Get new scripts, or Library tools > Tools > Updates): lists the
//! public repositories scripts can come from, with each one's link and licence, and downloads one
//! when the owner presses its button. Sources already in the library are checked for a newer
//! commit once at launch, through the proxy only, and show a badge. Nothing downloads without a
//! press, the window says first whether that goes through the proxy or straight to GitHub, and a failed download leaves the library as it was. Whether a
//! downloaded script asks before its first run is the gate's call (`gate::asks`).

use crate::system::{THIS_COMPUTER, this_computer};
use crate::{show_detached_window_sized, theme};
use egui::{Context, RichText, Ui};
use grimlite_bot::script_library::update::{
    self, FaultPoint, OfferedSource, PressWay, ProxyNet, SourceStatus, UpdateNet, UpdateReport,
};
use grimlite_bot::script_library::{Library, LoadError, SourceRepo, default_library_root};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug)]
pub enum CheckState {
    NotStarted,
    Checking,
    /// The check did not run, and why (no proxy, proxy down, no library).
    NotRun(String),
    Done(Vec<SourceStatus>),
}

#[derive(Clone, Debug)]
pub enum ApplyState {
    Idle,
    Working(String),
    Done(Result<UpdateReport, String>),
}

pub struct Updates {
    pub check: CheckState,
    pub apply: ApplyState,
}

/// One check per launch, shared by every tab.
fn shared() -> &'static Arc<Mutex<Updates>> {
    static SHARED: OnceLock<Arc<Mutex<Updates>>> = OnceLock::new();
    SHARED.get_or_init(|| {
        Arc::new(Mutex::new(Updates {
            check: CheckState::NotStarted,
            apply: ApplyState::Idle,
        }))
    })
}

fn set_check(s: CheckState) {
    if let Ok(mut g) = shared().lock() {
        g.check = s;
    }
}

fn set_apply(s: ApplyState) {
    if let Ok(mut g) = shared().lock() {
        g.apply = s;
    }
}

pub fn check_state() -> CheckState {
    shared().lock().map(|g| g.check.clone()).unwrap_or(CheckState::NotStarted)
}

fn apply_state() -> ApplyState {
    shared().lock().map(|g| g.apply.clone()).unwrap_or(ApplyState::Idle)
}

/// Whether the last update the owner started has finished (either way).
pub fn update_finished() -> bool {
    matches!(apply_state(), ApplyState::Done(_))
}

/// Sources with a newer commit, for the badge.
pub fn update_count() -> usize {
    match check_state() {
        CheckState::Done(list) => list.iter().filter(|s| s.has_update()).count(),
        _ => 0,
    }
}

/// Runs the launch check once, in the background. Puts back any update a crash left half done
/// first (no network for that).
pub fn start_launch_check(ctx: &Context) {
    {
        let Ok(mut g) = shared().lock() else {
            return;
        };
        if !matches!(g.check, CheckState::NotStarted) {
            return;
        }
        g.check = CheckState::Checking;
    }
    let ctx = ctx.clone();
    let root = default_library_root();
    let spawned = std::thread::Builder::new()
        .name("beastquest-library-check".into())
        .spawn(move || {
            set_check(run_check(&root, ProxyNet::from_saved));
            ctx.request_repaint();
        });
    if spawned.is_err() {
        set_check(CheckState::NotRun("could not start the check".into()));
    }
}

fn run_check<N: UpdateNet>(root: &Path, route: impl FnOnce() -> Result<N, String>) -> CheckState {
    if let Err(e) = update::recover(root) {
        return CheckState::NotRun(format!("A half-done update could not be put back: {e}"));
    }
    let lib = match Library::load(root) {
        Ok(l) => l,
        // Nothing downloaded yet, so nothing to check.
        Err(LoadError::Missing { .. }) => return CheckState::Done(Vec::new()),
        Err(e) => return CheckState::NotRun(format!("The library could not be read: {e}")),
    };
    match update::check_for_updates(&lib.sources, route) {
        Ok(list) => CheckState::Done(list),
        Err(why) => CheckState::NotRun(why),
    }
}

fn short(c: &str) -> &str {
    c.get(..10).unwrap_or(c)
}

/// Opens the network for a pressed download, or says why it can't.
type Route = Arc<dyn Fn() -> Result<Box<dyn UpdateNet>, String> + Send + Sync>;

pub struct UpdatesWindow {
    pub open: bool,
    root: PathBuf,
    /// Where approvals are saved: new or changed C# scripts end "Don't ask again" there.
    state_path: PathBuf,
    route: Route,
    /// Which way a press would go now.
    way: fn() -> PressWay,
    /// The sources in the library now, as the script screen last read them.
    pub installed: Vec<SourceRepo>,
    /// Set after a download started, for the library to reload once it has finished.
    pub changed: bool,
}

/// What a source's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Download,
    Update,
}

impl UpdatesWindow {
    pub fn new(root: PathBuf, state_path: PathBuf) -> Self {
        Self {
            open: false,
            root,
            state_path,
            route: Arc::new(|| ProxyNet::for_press().map(|n| Box::new(n) as Box<dyn UpdateNet>)),
            way: update::press_way,
            installed: Vec::new(),
            changed: false,
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "library_updates_window",
            "Get scripts",
            [580.0, 520.0],
            Some([420.0, 300.0]),
            &mut open,
            |ui| self.body(ui),
        );
        self.open = open;
    }

    fn body(&mut self, ui: &mut Ui) {
        let apply = apply_state();
        show_apply(ui, &apply);
        let busy = matches!(apply, ApplyState::Working(_));
        let check = check_state();
        let way = (self.way)();
        let ready = !busy && !matches!(way, PressWay::Refused(_));
        let mut pressed = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            muted(ui, "These public GitHub repositories hold scripts written by other players. Nothing downloads until you press a button. A script starts as soon as you press Run; open it in Farm first to see what it does.");
            ui.add_space(theme::Space::XS);
            match &way {
                PressWay::Direct => ui.label(this_computer!("No proxy is set, so a download goes straight from ", " to GitHub.")),
                PressWay::Proxy => ui.label("Downloads go through your proxy."),
                PressWay::Refused(why) => ui.label(RichText::new(why).color(theme::Palette::WARNING)),
            };
            ui.add_space(theme::Space::SM);
            for source in update::OFFERED {
                let here = self.installed.iter().find(|s| s.repo.eq_ignore_ascii_case(source.repo));
                if let Some(press) = source_card(ui, source.repo, &source.url(), Some(source), here, &check, ready) {
                    pressed = Some((source.repo.to_string(), press));
                }
            }
            for here in self.installed.iter().filter(|s| update::offered(&s.repo).is_none()) {
                let url = format!("https://github.com/{}", here.repo);
                if let Some(press) = source_card(ui, &here.repo, &url, None, Some(here), &check, ready) {
                    pressed = Some((here.repo.clone(), press));
                }
            }
            muted(ui, &format!(
                "Repositories and licenses checked on {}. \"{}\" means the authors have not said how their scripts may be used. An update never touches files you edited or My scripts.",
                update::CHECKED_ON,
                capital(update::NO_LICENCE),
            ));
            if !self.installed.is_empty() {
                ui.add_space(theme::Space::SM);
                check_line(ui, &check);
            }
        });
        if let Some((repo, press)) = pressed {
            self.start(ui.ctx(), repo, press);
        }
    }

    /// Runs one pressed download in the background.
    fn start(&mut self, ctx: &Context, repo: String, press: Press) {
        set_apply(ApplyState::Working(format!("Downloading {repo}...")));
        let (root, state, route, ctx) = (self.root.clone(), self.state_path.clone(), self.route.clone(), ctx.clone());
        self.changed = true;
        let spawned = std::thread::Builder::new()
            .name("beastquest-library-update".into())
            .spawn(move || {
                let result = route().and_then(|net| fetch(&root, &state, &repo, press, net.as_ref()));
                if let Ok(report) = &result {
                    record_download(&repo, &report.to);
                }
                set_apply(ApplyState::Done(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            set_apply(ApplyState::Done(Err("could not start the download".into())));
        }
    }
}

fn fetch(root: &Path, state: &Path, repo: &str, press: Press, net: &dyn UpdateNet) -> Result<UpdateReport, String> {
    match press {
        Press::Download => update::download_source(root, repo, net, state),
        Press::Update => {
            let commit = net.latest_commit(repo)?;
            let zip = net.download_archive(repo, &commit)?;
            update::apply_update(root, repo, &commit, &zip, state, FaultPoint::default())
        }
    }
}

/// The library now holds the newest commit of `repo`: show it as up to date.
fn record_download(repo: &str, commit: &str) {
    if let Ok(mut g) = shared().lock()
        && let CheckState::Done(list) = &mut g.check
    {
        let now = SourceStatus {
            repo: repo.to_string(),
            pinned: commit.to_string(),
            latest: Some(commit.to_string()),
            error: None,
        };
        match list.iter_mut().find(|s| s.repo.eq_ignore_ascii_case(repo)) {
            Some(s) => *s = now,
            None => list.push(now),
        }
    }
}

fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::Palette::TEXT_MUTED));
}

fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// One source: its link, what it holds, its licence, and the button that fits its state.
fn source_card(
    ui: &mut Ui,
    repo: &str,
    url: &str,
    offer: Option<&OfferedSource>,
    here: Option<&SourceRepo>,
    check: &CheckState,
    enabled: bool,
) -> Option<Press> {
    let status = match check {
        CheckState::Done(list) => list.iter().find(|s| s.repo.eq_ignore_ascii_case(repo)),
        _ => None,
    };
    let mut pressed = None;
    egui::Frame::new()
        .fill(theme::Palette::BG_SURFACE)
        .stroke(egui::Stroke::new(theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
        .corner_radius(theme::Radius::CARD)
        .inner_margin(theme::Pad::BANNER)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.hyperlink_to(repo, url).on_hover_text(url);
            match offer {
                Some(s) => {
                    ui.label(format!("{}, {}", capital(s.holds), s.size_label()));
                    ui.label(format!("License: {}", s.licence_label()));
                }
                None => {
                    ui.label("License: see the repository's page");
                }
            }
            ui.add_space(theme::Space::XS);
            let size = [96.0, theme::Space::CONTROL_H_COMPACT];
            ui.horizontal_wrapped(|ui| match (here, status) {
                (None, _) => {
                    if theme::secondary_button_enabled(ui, enabled, "Download", size)
                        .on_hover_text(format!("Download the newest scripts from {repo}"))
                        .clicked()
                    {
                        pressed = Some(Press::Download);
                    }
                }
                (Some(here), Some(s)) if s.has_update() => {
                    if theme::secondary_button_enabled(ui, enabled, "Update", size)
                        .on_hover_text(format!("Download the newest scripts from {repo}"))
                        .clicked()
                    {
                        pressed = Some(Press::Update);
                    }
                    muted(ui, &format!("You have {}, the newest is {}", short(&here.commit), short(s.latest.as_deref().unwrap_or(""))));
                }
                (Some(_), Some(s)) if s.latest.is_some() => {
                    ui.label(RichText::new("In your library, up to date").small().color(theme::Palette::SUCCESS));
                }
                (Some(_), s) => {
                    // The launch check needs a proxy; a press can still fetch the newest.
                    if theme::secondary_button_enabled(ui, enabled, "Update", size)
                        .on_hover_text(format!("Download the newest scripts from {repo}"))
                        .clicked()
                    {
                        pressed = Some(Press::Update);
                    }
                    let label = ui.label(RichText::new("In your library, not checked for updates").small().color(theme::Palette::TEXT_MUTED));
                    if let Some(why) = s.and_then(|s| s.error.as_deref()) {
                        label.on_hover_text(why);
                    }
                }
            });
        });
    ui.add_space(theme::Space::SM);
    pressed
}

/// How the check for newer scripts went, and a way to run it again.
fn check_line(ui: &mut Ui, check: &CheckState) {
    let again = match check {
        CheckState::NotStarted => ui.button("Check for updates").clicked(),
        CheckState::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking for updates...");
            });
            false
        }
        CheckState::NotRun(why) => {
            ui.label(RichText::new(why).color(theme::Palette::WARNING));
            ui.button("Check again").clicked()
        }
        CheckState::Done(_) => ui.button("Check again").clicked(),
    };
    if again {
        set_check(CheckState::NotStarted);
        start_launch_check(ui.ctx());
    }
}

/// The running download, or how the last one went, above the list so it is always in view.
fn show_apply(ui: &mut Ui, apply: &ApplyState) {
    match apply {
        ApplyState::Idle => return,
        ApplyState::Working(what) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(what);
            });
        }
        ApplyState::Done(Ok(r)) => {
            ui.label(RichText::new(done_text(r)).color(theme::Palette::SUCCESS));
        }
        ApplyState::Done(Err(e)) => {
            ui.label(RichText::new(format!("Nothing was downloaded into your library: {e}")).color(theme::Palette::DANGER));
        }
    }
    ui.add_space(theme::Space::SM);
}

fn done_text(r: &UpdateReport) -> String {
    let mut msg = if r.is_first() {
        let mut m = format!("{} downloaded: {} script{} added.", r.repo, r.added, if r.added == 1 { "" } else { "s" });
        if r.unchanged > 0 {
            m.push_str(&format!(" {} more are copies of scripts you already have.", r.unchanged));
        }
        m
    } else {
        format!("{} updated: {} changed, {} added, {} unchanged.", r.repo, r.updated, r.added, r.unchanged)
    };
    if !r.kept_edited.is_empty() {
        msg.push_str(&format!(" {} file(s) already on {THIS_COMPUTER} were different and were kept as they are.", r.kept_edited.len()));
    }
    if r.gone_upstream > 0 {
        msg.push_str(&format!(" {} file(s) are gone from the source and were kept.", r.gone_upstream));
    }
    if let Some(old) = &r.old_index {
        msg.push_str(&format!(" The old list could not be read; a copy is kept as {old}."));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoNet;
    impl UpdateNet for NoNet {
        fn latest_commit(&self, _: &str) -> Result<String, String> {
            panic!("no network in tests")
        }
        fn download_archive(&self, _: &str, _: &str) -> Result<Vec<u8>, String> {
            panic!("no network in tests")
        }
    }

    /// A stored zip with one bot in it, named for commit 2222...: what GitHub would send.
    struct OneBot;
    impl UpdateNet for OneBot {
        fn latest_commit(&self, _: &str) -> Result<String, String> {
            Ok("2".repeat(40))
        }
        fn download_archive(&self, _: &str, commit: &str) -> Result<Vec<u8>, String> {
            Ok(stored_zip("repo-x/bots/Lancer.gbot", br#"{"Author":"one","Commands":{"$values":[]}}"#, commit))
        }
    }

    /// One uncompressed file and an archive comment, written by hand (this crate has no zip writer).
    fn stored_zip(name: &str, data: &[u8], comment: &str) -> Vec<u8> {
        let crc = !data.iter().fold(!0u32, |c, b| {
            (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })
        });
        let len = data.len() as u32;
        let mut both = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        for v in [crc, len, len] {
            both.extend(v.to_le_bytes());
        }
        both.extend((name.len() as u16).to_le_bytes());
        both.extend([0, 0]);
        let mut out = b"PK\x03\x04".to_vec();
        out.extend(&both);
        out.extend(name.as_bytes());
        out.extend(data);
        let at = out.len() as u32;
        out.extend(b"PK\x01\x02\x14\x00");
        out.extend(&both);
        out.extend([0; 14]);
        out.extend(name.as_bytes());
        let size = out.len() as u32 - at;
        out.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        out.extend(size.to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend((comment.len() as u16).to_le_bytes());
        out.extend(comment.as_bytes());
        out
    }

    /// The whole path for a new user, with no network: the list shows each source's link and
    /// licence, looking asks nothing of the network, a broken download says so and leaves
    /// nothing, and a good one puts the scripts in a library that did not exist.
    #[test]
    fn a_new_user_sees_the_sources_and_downloads_one_with_a_press() {
        use egui_kittest::kittest::{NodeT, Queryable};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("bq-get-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("BeastQuest/Scripts");
        let opened = Arc::new(AtomicUsize::new(0));
        let mut w = UpdatesWindow::new(root.clone(), dir.with_extension("state.json"));
        w.way = || PressWay::Refused("a proxy is needed".into());
        let count = opened.clone();
        w.route = Arc::new(move || {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err("the connection was lost".into());
            }
            Ok(Box::new(OneBot) as Box<dyn UpdateNet>)
        });
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(580.0, 900.0))
            .build_ui_state(|ui, w: &mut UpdatesWindow| w.body(ui), w);
        h.run_steps(3);
        for s in update::OFFERED {
            h.get_by_label(s.repo);
        }
        h.get_by_label("License: GPL-3.0");
        assert_eq!(h.get_all_by_label("License: no license stated").count(), update::OFFERED.iter().filter(|s| s.licence.is_none()).count());
        // With no way out, that is said and nothing can be pressed.
        h.get_by_label("a proxy is needed");
        assert!(h.get_all_by_label("Download").all(|b| b.accesskit_node().is_disabled()));
        h.state_mut().way = || PressWay::Proxy;
        h.run_steps(2);
        h.get_by_label("Downloads go through your proxy.");
        h.state_mut().way = || PressWay::Direct;
        h.run_steps(2);
        h.get_by_label_contains(this_computer!("straight from ", " to GitHub"));
        assert_eq!(opened.load(Ordering::SeqCst), 0, "looking opened the network");
        assert!(!root.exists());

        let press = |h: &mut egui_kittest::Harness<'_, UpdatesWindow>| {
            h.get_all_by_label("Download").next().unwrap().click();
            h.run_steps(1);
            let start = std::time::Instant::now();
            while !update_finished() {
                assert!(start.elapsed() < std::time::Duration::from_secs(20), "the download never finished");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            h.run_steps(3);
        };
        press(&mut h);
        h.get_by_label_contains("the connection was lost");
        assert!(!dir.exists(), "a failed download left something behind");

        press(&mut h);
        h.get_by_label_contains("1 script added");
        let lib = Library::load_from(&root, None).unwrap();
        assert_eq!((lib.entries.len(), lib.sources[0].repo.as_str()), (1, update::OFFERED[0].repo));
        assert!(h.state().changed, "the library reloads");
        h.state_mut().installed = lib.sources;
        h.run_steps(2);
        assert_eq!(h.get_all_by_label("Download").count(), update::OFFERED.len() - 1);
        h.get_by_label_contains("In your library");
        assert!(!h.get_all_by_label("Download").next().unwrap().accesskit_node().is_disabled());

        // A source nothing has checked can still be updated with a press.
        h.get_by_label("Update").click();
        h.run_steps(1);
        let start = std::time::Instant::now();
        while !update_finished() {
            assert!(start.elapsed() < std::time::Duration::from_secs(20), "the update never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run_steps(2);
        h.get_by_label_contains("0 changed, 0 added, 1 unchanged");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_says_why_it_did_not_run_and_never_opens_a_route_without_a_library() {
        let dir = std::env::temp_dir().join(format!("bq-upd-ui-{}", std::process::id()));
        let opened = std::cell::Cell::new(false);
        let s = run_check(&dir.join("missing"), || {
            opened.set(true);
            Ok(NoNet)
        });
        assert!(matches!(s, CheckState::Done(ref list) if list.is_empty()), "{s:?}");
        let damaged = dir.join("damaged");
        std::fs::create_dir_all(&damaged).unwrap();
        std::fs::write(damaged.join("index.json"), "{").unwrap();
        let s = run_check(&damaged, || {
            opened.set(true);
            Ok(NoNet)
        });
        assert!(matches!(s, CheckState::NotRun(ref why) if why.contains("could not be read")), "{s:?}");
        assert!(!opened.get());
        // No proxy: the route refuses before any connection.
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(
            lib.join("index.json"),
            r#"{"version":1,"generated":"","sources":[{"repo":"a/b","commit":"1111111111111111111111111111111111111111"}],"entries":[]}"#,
        )
        .unwrap();
        let s = run_check(&lib, || {
            update::open_route(&grimlite_bot::privacy::SavedProxy::Off, |_| panic!("no route"), |_| Ok(NoNet))
        });
        assert!(matches!(s, CheckState::NotRun(ref why) if why.contains("No proxy")), "{s:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
