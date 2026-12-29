//! BeastQuest's own folders, and the one-time copy of the game's saved data from the folders the
//! player used before BeastQuest had folders of its own.
//!
//! On macOS:
//!
//! - settings: `~/Library/Application Support/BeastQuest/Settings`
//! - the game's saved data (Flash SharedObjects): `~/Library/Application Support/BeastQuest/SharedObjects`
//! - the player's cache (game files, the video decoder): `~/Library/Caches/BeastQuest/Player`
//! - logs and crash files: `~/Library/Logs/BeastQuest`
//!
//! The old folders were the player's own: `ruffle` under Application Support (settings and
//! SharedObjects) and under Caches. At the first start with these folders, BeastQuest copies
//! once (see `copy_from_old_once`): the game's own SharedObjects (`game_saved_data_roots`),
//! without any that can hold a login, and BeastQuest's own setting files by name. It never deletes or
//! overwrites anything, and after that one copy it never reads the old folders again.

#[cfg(unix)]
use std::ffi::CString;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

/// The game's site.
pub const GAME_HOST: &str = "game.aq.com";

/// Where the game's own saved objects are, under a SharedObjects folder: the only ones copied.
///
/// The player keys a saved object by its root movie (`ruffle_core`'s `local_shared_object_key`:
/// `<host>/<movie path>/<name>`). BeastQuest's root movie is its local host movie
/// (`host_movie`), so the game's objects are under `localhost/<that movie's path>`; a launcher
/// that ran the game's own loader as the root movie kept them under `game.aq.com`. Every other
/// site, and every other local movie, is left behind. Read from the game (Game4000r10.swf and
/// charselect.swf, 20261229): `AQWChars`, `AQWUserPref`, `AQLite_Data` and `ignoreList` pass the
/// local path `/`, so they are kept as `localhost/<name>` and are not copied; only `AQW_GUID`,
/// `FBT` and `FBTSA` pass none and are kept under the host movie's path. A folder in that path
/// may start with a dot (`~/.local/share` on Linux), as the player keys it so.
pub fn game_saved_data_roots(host_movie: &Path) -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from(GAME_HOST)];
    if let Ok(url) = url::Url::from_file_path(host_movie) {
        let path = url.path().trim_matches('/');
        let parts: Vec<&str> = path.split('/').collect();
        if !path.is_empty() && !parts.iter().any(|part| part.is_empty() || *part == "." || *part == "..") {
            let mut root = PathBuf::from("localhost");
            root.extend(parts);
            roots.push(root);
        }
    }
    roots
}

/// BeastQuest's host movie, as the player is given it (`grimlite::ensure_host_swf`, then the
/// command line's `canonicalize`).
fn host_movie() -> PathBuf {
    let path = crate::grimlite::data_dir().join("grimlite.swf");
    fs::canonicalize(&path).unwrap_or(path)
}

/// Written in the new settings folder once the copy has been made (or tried). While it is there
/// the copy never runs again.
pub const COPY_MARKER: &str = "copied-from-old-folders.json";

/// BeastQuest's own setting files in the old settings folder, copied by exact name. Ruffle's
/// own files there (`preferences.toml`, `bookmarks.toml`, `recents.toml`) are not copied:
/// they name other movies and sites, and `preferences.toml` holds the video decoder download
/// switch, which starts off again rather than carrying over unseen. Crash records are not
/// copied either (they name driver files on another system).
pub const OWN_SETTING_FILES: &[&str] = &[
    "mugetsu-graphics.txt",
    "mugetsu-interpolation.txt",
    "mugetsu-memory-limit.txt",
    "mugetsu-performance.txt",
    "mugetsu-show-fps.txt",
    "mugetsu-uncapped.txt",
    "mugetsu-fps-limit.txt",
    grimlite_egui::perf::SETTINGS_FILE,
];

/// Words that mark a saved object as one that can hold a login: matched, ignoring case, in its
/// file name and anywhere in its bytes (SharedObject keys are stored as plain text). The game's
/// login object, which keeps a typed username and password when the login form's Save boxes are
/// ticked, has a key for each even when they are unticked, so it is always caught. Which object
/// that is in the live game is unconfirmed against the live game; this rule does not depend on
/// its name. A harmless object that happens to hold one of these words is left behind too.
pub const LOGIN_WORDS: &[&str] = &["pass", "pwd", "user", "login", "token", "secret", "email"];

/// A saved object larger than this is not copied (Flash's own limit per site is 100 KB).
pub const MAX_SAVED_OBJECT_BYTES: u64 = 1024 * 1024;

/// A setting file larger than this is not copied (they are a line each).
pub const MAX_SETTING_FILE_BYTES: u64 = 64 * 1024;

fn data_dir() -> PathBuf {
    grimlite_bot::privacy::data_dir()
}

/// Ruffle's settings, and BeastQuest's player settings (graphics, frame pacing, performance).
pub fn settings_dir() -> PathBuf {
    data_dir().join("Settings")
}

/// The game's saved data (Flash SharedObjects).
pub fn saved_data_dir() -> PathBuf {
    data_dir().join("SharedObjects")
}

/// Files the player can fetch again: the game files it keeps, the video decoder.
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("BeastQuest")
        .join("Player")
}

/// Session logs and crash files.
pub fn logs_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Logs")
            .join("BeastQuest")
    }
    // Linux keeps logs in the state folder, `~/.local/state`; other systems have none.
    #[cfg(not(target_os = "macos"))]
    {
        dirs::state_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("BeastQuest")
            .join("Logs")
    }
}

/// `path` for showing to a person: the home folder as `~`.
pub fn shown(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// The folders the copy reads.
#[derive(Clone, Debug)]
pub struct OldFolders {
    pub settings: PathBuf,
    pub shared_objects: PathBuf,
    /// The game's saved data under `shared_objects` (see `game_saved_data_roots`).
    pub game_roots: Vec<PathBuf>,
}

impl OldFolders {
    /// Where the player kept its settings and saved data before BeastQuest had its own folders.
    pub fn standard() -> Option<Self> {
        Some(Self {
            settings: dirs::config_local_dir()?.join("ruffle"),
            shared_objects: dirs::data_local_dir()?.join("ruffle").join("SharedObjects"),
            game_roots: game_saved_data_roots(&host_movie()),
        })
    }
}

/// The folders the copy writes.
#[derive(Clone, Debug)]
pub struct NewFolders {
    pub settings: PathBuf,
    pub shared_objects: PathBuf,
}

impl NewFolders {
    pub fn standard() -> Self {
        Self {
            settings: settings_dir(),
            shared_objects: saved_data_dir(),
        }
    }
}

/// What one copy did, in counts only (no names).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyReport {
    /// The copy was made before (the marker is there): nothing was read.
    pub already_done: bool,
    pub setting_files: usize,
    pub saved_objects: usize,
    /// Saved objects left behind because they can hold a login.
    pub left_login: usize,
    /// Files left behind because the new folder already has one of that name.
    pub left_existing: usize,
    /// Anything else left behind: links, other kinds of files, files too large or unreadable.
    pub left_other: usize,
}

/// The one-time copy from the old folders into BeastQuest's own (see the module text). Every
/// file is created new (an existing file is never replaced), nothing is deleted or changed in
/// either place, links are never followed, and only the game's saved objects are read.
pub fn copy_from_old_once(old: &OldFolders, new: &NewFolders) -> io::Result<CopyReport> {
    let marker = new.settings.join(COPY_MARKER);
    if fs::symlink_metadata(&marker).is_ok() {
        return Ok(CopyReport {
            already_done: true,
            ..CopyReport::default()
        });
    }
    create_private_dir(&new.settings)?;
    let settings = Dir::open(&new.settings)?;
    let mut report = CopyReport::default();

    if let Ok(old_settings) = Dir::open(&old.settings) {
        for name in OWN_SETTING_FILES {
            match fs::symlink_metadata(old.settings.join(name)) {
                Err(_) => continue,
                Ok(meta) if !meta.is_file() => {
                    report.left_other += 1;
                    continue;
                }
                Ok(_) => {}
            }
            let copied = old_settings
                .read(OsStr::new(name), MAX_SETTING_FILE_BYTES)
                .and_then(|bytes| settings.write_new(OsStr::new(name), &bytes));
            match copied {
                Ok(Copied::Yes) => report.setting_files += 1,
                Ok(Copied::Exists) => report.left_existing += 1,
                Ok(Copied::No) | Err(_) => report.left_other += 1,
            }
        }
    }

    if let Ok(shared) = Dir::open(&old.shared_objects) {
        for root in &old.game_roots {
            if root.is_absolute() || root.components().any(|part| !matches!(part, Component::Normal(_))) {
                continue;
            }
            // A link anywhere below the old folder leaves this root out.
            if shared.walk(root).is_ok() {
                copy_saved_objects(&shared, &old.shared_objects, root, &new.shared_objects, &mut report)?;
            }
        }
    }

    // Counts only: no file or account names.
    let text = format!(
        "{{\n  \"version\": 1,\n  \"setting_files\": {},\n  \"saved_objects\": {},\n  \"left_login\": {},\n  \"left_existing\": {},\n  \"left_other\": {}\n}}\n",
        report.setting_files, report.saved_objects, report.left_login, report.left_existing, report.left_other
    );
    if !matches!(settings.write_new(OsStr::new(COPY_MARKER), text.as_bytes())?, Copied::Yes) {
        return Err(io::Error::other("could not write the copy marker"));
    }
    Ok(report)
}

/// Far more than a real settings folder holds: a folder built to never end is left behind.
const MAX_COPY_ENTRIES: usize = 20_000;

/// Copies the saved objects under `root` (one of the game's roots) of the old folder to the same
/// place under `to`. Every file is opened and created from a directory handle reached without
/// following a link, so a folder swapped for a link during the copy cannot move it elsewhere.
/// Names are listed by path (`from_path`); what is opened is always inside `from`.
fn copy_saved_objects(from: &Dir, from_path: &Path, root: &Path, to: &Path, report: &mut CopyReport) -> io::Result<()> {
    let mut target_root = None;
    let mut stack = vec![root.to_path_buf()];
    let mut budget = MAX_COPY_ENTRIES;
    while let Some(folder) = stack.pop() {
        let (Ok(source), Ok(entries)) = (from.walk(&folder), fs::read_dir(from_path.join(&folder))) else {
            report.left_other += 1;
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                report.left_other += 1;
                return Ok(());
            }
            budget -= 1;
            let name = entry.file_name();
            let Some(name_text) = name.to_str() else {
                report.left_other += 1;
                continue;
            };
            if name_text.starts_with('.') {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(folder.join(&name));
                continue;
            }
            let is_saved_object = Path::new(name_text)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sol"));
            if !is_saved_object {
                report.left_other += 1;
                continue;
            }
            let Ok(bytes) = source.read(&name, MAX_SAVED_OBJECT_BYTES) else {
                report.left_other += 1;
                continue;
            };
            if can_hold_login(name_text, &bytes) {
                report.left_login += 1;
                continue;
            }
            if target_root.is_none() {
                create_private_dir(to)?;
                target_root = Some(Dir::open(to)?);
            }
            let copied = target_root
                .as_ref()
                .map(|target| target.create_walk(&folder).and_then(|dir| dir.write_new(&name, &bytes)));
            match copied {
                Some(Ok(Copied::Yes)) => report.saved_objects += 1,
                Some(Ok(Copied::Exists)) => report.left_existing += 1,
                _ => report.left_other += 1,
            }
        }
    }
    Ok(())
}

/// Whether a saved object named `name` with these bytes can hold a login (see `LOGIN_WORDS`).
pub fn can_hold_login(name: &str, bytes: &[u8]) -> bool {
    let name = name.to_ascii_lowercase();
    let lower: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    LOGIN_WORDS.iter().any(|word| {
        name.contains(word) || lower.windows(word.len()).any(|window| window == word.as_bytes())
    })
}

enum Copied {
    Yes,
    /// The target was there already and is left as it is.
    Exists,
    No,
}

/// A folder held open. Everything below it is reached one name at a time and links are refused.
#[cfg(unix)]
struct Dir(File);

#[cfg(unix)]
impl Dir {
    /// Opens one of the four folders the copy is given (the only paths it resolves as text).
    fn open(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(path)?;
        Ok(Self(file))
    }

    fn open_at(&self, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        let name = CString::new(name.as_bytes())?;
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: the folder handle is open and `name` is a terminated string.
        let fd = unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), flags, 0o600 as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `openat` just returned this handle and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn child(&self, name: &OsStr) -> io::Result<Self> {
        self.open_at(name, libc::O_RDONLY | libc::O_DIRECTORY).map(Self)
    }

    fn make_child(&self, name: &OsStr) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let text = CString::new(name.as_bytes())?;
        // SAFETY: the folder handle is open and `text` is a terminated string.
        if unsafe { libc::mkdirat(self.0.as_raw_fd(), text.as_ptr(), 0o700) } != 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::AlreadyExists {
                return Err(err);
            }
        }
        self.child(name)
    }

    /// The bytes of a plain file of at most `limit` bytes. `O_NONBLOCK`: a pipe in its place
    /// must not hang the launch.
    fn read(&self, name: &OsStr, limit: u64) -> io::Result<Vec<u8>> {
        let file = self.open_at(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        read_plain(file, limit)
    }

    /// Writes a new file; an existing one (or a link in its place) is left untouched.
    fn write_new(&self, name: &OsStr, bytes: &[u8]) -> io::Result<Copied> {
        written(self.open_at(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL), bytes)
    }
}

/// Without directory handles, each step is checked by path.
#[cfg(not(unix))]
struct Dir(PathBuf);

#[cfg(not(unix))]
impl Dir {
    fn open(path: &Path) -> io::Result<Self> {
        if fs::metadata(path)?.is_dir() {
            Ok(Self(path.to_path_buf()))
        } else {
            Err(io::Error::other("not a folder"))
        }
    }

    fn child(&self, name: &OsStr) -> io::Result<Self> {
        let path = self.0.join(name);
        if fs::symlink_metadata(&path)?.is_dir() {
            Ok(Self(path))
        } else {
            Err(io::Error::other("not a folder"))
        }
    }

    fn make_child(&self, name: &OsStr) -> io::Result<Self> {
        let _ = fs::create_dir(self.0.join(name));
        self.child(name)
    }

    fn read(&self, name: &OsStr, limit: u64) -> io::Result<Vec<u8>> {
        let path = self.0.join(name);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(io::Error::other("not a file"));
        }
        read_plain(File::open(path)?, limit)
    }

    fn write_new(&self, name: &OsStr, bytes: &[u8]) -> io::Result<Copied> {
        let file = OpenOptions::new().write(true).create_new(true).open(self.0.join(name));
        written(file, bytes)
    }
}

impl Dir {
    fn walk(&self, relative: &Path) -> io::Result<Self> {
        self.follow_names(relative, Self::child)
    }

    fn create_walk(&self, relative: &Path) -> io::Result<Self> {
        self.follow_names(relative, Self::make_child)
    }

    fn follow_names(&self, relative: &Path, step: fn(&Self, &OsStr) -> io::Result<Self>) -> io::Result<Self> {
        let mut names = relative.components().map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(io::Error::other("not a plain path")),
        });
        let first = names.next().ok_or_else(|| io::Error::other("empty path"))??;
        let mut dir = step(self, first)?;
        for name in names {
            dir = step(&dir, name?)?;
        }
        Ok(dir)
    }
}

fn read_plain(file: File, limit: u64) -> io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("too large"));
    }
    Ok(bytes)
}

fn written(file: io::Result<File>, bytes: &[u8]) -> io::Result<Copied> {
    match file {
        Ok(mut file) => {
            file.write_all(bytes)?;
            Ok(Copied::Yes)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(Copied::Exists),
        Err(_) => Ok(Copied::No),
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// The copy at launch, with the standard folders, once per Mac user. Runs before anything
/// reads the new folders (settings are read before the command line is parsed).
pub fn copy_at_launch() -> Option<io::Result<CopyReport>> {
    let old = OldFolders::standard()?;
    Some(copy_from_old_once(&old, &NewFolders::standard()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the system's temporary folder, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "bq-folders-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Layout {
        _root: TempDir,
        old: OldFolders,
        new: NewFolders,
    }

    /// The host movie's root in these tests, as `game_saved_data_roots` gives it for a movie
    /// at `/Library Folder/BeastQuest/grimlite.swf`.
    const HOST_ROOT: &str = "localhost/Library%20Folder/BeastQuest/grimlite.swf";

    fn layout(name: &str) -> Layout {
        let root = TempDir::new(name);
        let old = OldFolders {
            settings: root.0.join("old/ruffle"),
            shared_objects: root.0.join("old/ruffle/SharedObjects"),
            game_roots: game_saved_data_roots(Path::new("/Library Folder/BeastQuest/grimlite.swf")),
        };
        let new = NewFolders {
            settings: root.0.join("new/BeastQuest/Settings"),
            shared_objects: root.0.join("new/BeastQuest/SharedObjects"),
        };
        Layout { _root: root, old, new }
    }

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// A saved object as the player writes one: a small header, then keys and values as text.
    fn sol(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut bytes = b"\x00\xbf\x00\x00\x00\x40TCSO\x00\x04\x00\x00\x00\x00".to_vec();
        for (key, value) in pairs {
            bytes.extend_from_slice(&(key.len() as u16).to_be_bytes());
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(0x02);
            bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn the_copy_takes_the_games_own_saved_data_and_never_a_login_or_another_site() {
        let l = layout("copy");
        let game = l.old.shared_objects.join(GAME_HOST);
        let prefs = sol(&[("quality", "LOW"), ("music", "0")]);
        put(&game.join("game/gamefiles/Game.swf/Prefs.sol"), &prefs);
        put(&game.join("Settings.sol"), &sol(&[("zoom", "1")]));
        // The login object, with a typed username and password saved.
        put(
            &game.join("Store.sol"),
            &sol(&[("strUsername", "seeded-user"), ("strPassword", "seeded-secret-7")]),
        );
        // The same object with the Save boxes unticked: still the login object.
        put(&game.join("Keep.sol"), &sol(&[("bitCheckedPassword", "false")]));
        put(&game.join("Login.sol"), &sol(&[("a", "b")]));
        // The game as BeastQuest runs it, inside its host movie: its objects are the host
        // movie's, and the login object there is left behind just the same.
        let host = l.old.shared_objects.join(HOST_ROOT);
        put(&host.join("Prefs.sol"), &sol(&[("quality", "MEDIUM")]));
        put(&host.join("Store.sol"), &sol(&[("strPassword", "seeded-secret-7")]));
        // Another site's data, another local movie's, and an object under a shorter local path.
        put(&l.old.shared_objects.join("example.org/x.swf/Prefs.sol"), &sol(&[("a", "b")]));
        put(&l.old.shared_objects.join("localhost/Other/x.swf/Prefs.sol"), &sol(&[("a", "b")]));
        put(&l.old.shared_objects.join("localhost/Prefs.sol"), &sol(&[("a", "b")]));
        // Not a saved object.
        put(&game.join("notes.txt"), b"hello");
        // A link to a file elsewhere is never followed.
        #[cfg(unix)]
        std::os::unix::fs::symlink(l.old.settings.join("elsewhere.sol"), game.join("Linked.sol")).unwrap();
        put(&l.old.settings.join("elsewhere.sol"), &sol(&[("a", "b")]));
        // Settings: BeastQuest's own by name; Ruffle's own files stay.
        put(&l.old.settings.join("mugetsu-memory-limit.txt"), b"2048\n");
        put(&l.old.settings.join(grimlite_egui::perf::SETTINGS_FILE), b"fps_cap=24\n");
        put(&l.old.settings.join("preferences.toml"), b"enable_openh264 = true\n");
        put(&l.old.settings.join("recents.toml"), b"[[recent]]\nurl = \"https://example.org/x.swf\"\n");

        let report = copy_from_old_once(&l.old, &l.new).unwrap();
        assert!(!report.already_done);
        assert_eq!(report.saved_objects, 3, "{report:?}");
        assert_eq!(report.left_login, 4, "{report:?}");
        assert_eq!(report.setting_files, 2, "{report:?}");

        let copied = l.new.shared_objects.join(GAME_HOST);
        assert_eq!(fs::read(copied.join("game/gamefiles/Game.swf/Prefs.sol")).unwrap(), prefs);
        assert!(copied.join("Settings.sol").is_file());
        for login in ["Store.sol", "Keep.sol", "Login.sol"] {
            assert!(!copied.join(login).exists(), "{login} was copied");
        }
        assert!(!copied.join("notes.txt").exists());
        assert!(!copied.join("Linked.sol").exists());
        assert!(!l.new.shared_objects.join("example.org").exists());
        let host_copy = l.new.shared_objects.join(HOST_ROOT);
        assert!(host_copy.join("Prefs.sol").is_file());
        assert!(!host_copy.join("Store.sol").exists());
        assert!(!l.new.shared_objects.join("localhost/Other").exists());
        assert!(!l.new.shared_objects.join("localhost/Prefs.sol").exists());
        assert_eq!(fs::read(l.new.settings.join("mugetsu-memory-limit.txt")).unwrap(), b"2048\n");
        assert!(!l.new.settings.join("preferences.toml").exists());
        assert!(!l.new.settings.join("recents.toml").exists());

        // Nothing in the new folders holds the seeded password, anywhere.
        let mut stack = vec![l.new.settings.parent().unwrap().to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    let text = String::from_utf8_lossy(&bytes);
                    assert!(!text.contains("seeded-secret-7"), "{}", path.display());
                    assert!(!text.contains("seeded-user"), "{}", path.display());
                }
            }
        }

        // The originals stay as they were.
        assert!(game.join("Store.sol").is_file());
        assert_eq!(fs::read(game.join("game/gamefiles/Game.swf/Prefs.sol")).unwrap(), prefs);
        assert!(l.old.settings.join("preferences.toml").is_file());
    }

    #[test]
    fn the_copy_never_replaces_a_file_and_never_runs_twice() {
        let l = layout("once");
        let game = l.old.shared_objects.join(GAME_HOST);
        put(&game.join("Prefs.sol"), &sol(&[("quality", "LOW")]));
        put(&l.old.settings.join("mugetsu-show-fps.txt"), b"");
        // BeastQuest already has its own copy of one of them.
        let mine = sol(&[("quality", "BEST")]);
        put(&l.new.shared_objects.join(GAME_HOST).join("Prefs.sol"), &mine);

        let first = copy_from_old_once(&l.old, &l.new).unwrap();
        assert_eq!(first.left_existing, 1, "{first:?}");
        assert_eq!(fs::read(l.new.shared_objects.join(GAME_HOST).join("Prefs.sol")).unwrap(), mine);
        assert!(l.new.settings.join(COPY_MARKER).is_file());

        // A later change in the old folders reaches nothing: the copy does not run again.
        put(&game.join("New.sol"), &sol(&[("a", "b")]));
        put(&l.old.settings.join("mugetsu-memory-limit.txt"), b"1024\n");
        fs::remove_file(l.new.settings.join("mugetsu-show-fps.txt")).unwrap();
        let second = copy_from_old_once(&l.old, &l.new).unwrap();
        assert!(second.already_done);
        assert!(!l.new.shared_objects.join(GAME_HOST).join("New.sol").exists());
        assert!(!l.new.settings.join("mugetsu-memory-limit.txt").exists());
        assert!(!l.new.settings.join("mugetsu-show-fps.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_middle_of_either_tree_is_never_followed() {
        use std::os::unix::fs::symlink;
        // The source: the site folder under the old saved data is a link to another tree.
        let source = layout("linked-source");
        let outside = source._root.0.join("outside");
        put(&outside.join(HOST_ROOT.trim_start_matches("localhost/")).join("plain.sol"), &sol(&[("zoom", "1")]));
        fs::create_dir_all(&source.old.shared_objects).unwrap();
        symlink(&outside, source.old.shared_objects.join("localhost")).unwrap();
        let report = copy_from_old_once(&source.old, &source.new).unwrap();
        assert_eq!(report.saved_objects, 0);
        assert!(!source.new.shared_objects.join(HOST_ROOT).join("plain.sol").exists());

        // The target: the site folder under the new saved data is a link to another tree.
        let target = layout("linked-target");
        put(&target.old.shared_objects.join(HOST_ROOT).join("plain.sol"), &sol(&[("zoom", "1")]));
        let elsewhere = target._root.0.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(&target.new.shared_objects).unwrap();
        symlink(&elsewhere, target.new.shared_objects.join("localhost")).unwrap();
        let report = copy_from_old_once(&target.old, &target.new).unwrap();
        assert_eq!((report.saved_objects, report.left_other), (0, 1));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_old_folder_still_marks_the_copy_done() {
        let l = layout("empty");
        let report = copy_from_old_once(&l.old, &l.new).unwrap();
        assert_eq!(report, CopyReport::default());
        assert!(l.new.settings.join(COPY_MARKER).is_file());
        assert!(!l.old.settings.exists(), "the copy created an old folder");
    }

    #[test]
    fn the_games_roots_are_its_site_and_the_host_movie_only() {
        let roots = game_saved_data_roots(Path::new("/Library Folder/BeastQuest/grimlite.swf"));
        assert_eq!(roots, [PathBuf::from(GAME_HOST), PathBuf::from(HOST_ROOT)]);
        // A path the player could not have keyed gives the site only.
        assert_eq!(game_saved_data_roots(Path::new("relative/grimlite.swf")), [PathBuf::from(GAME_HOST)]);
        assert_eq!(game_saved_data_roots(Path::new("/a/../grimlite.swf")), [PathBuf::from(GAME_HOST)]);
        // Linux keeps the host movie under `~/.local/share`, and the player keys that path as is.
        assert_eq!(
            game_saved_data_roots(Path::new("/home/p/.local/share/BeastQuest/grimlite.swf")),
            [PathBuf::from(GAME_HOST), PathBuf::from("localhost/home/p/.local/share/BeastQuest/grimlite.swf")]
        );
        // A root that climbs out of the folder is never used.
        let l = layout("climb");
        put(&l.old.settings.join("x/Prefs.sol"), &sol(&[("a", "b")]));
        let old = OldFolders { game_roots: vec![PathBuf::from("../x")], ..l.old.clone() };
        assert_eq!(copy_from_old_once(&old, &l.new).unwrap().saved_objects, 0);
    }

    #[test]
    fn the_login_rule_catches_any_case_and_leaves_plain_settings() {
        assert!(can_hold_login("Prefs.sol", b"..STRPASSWORD.."));
        assert!(can_hold_login("Prefs.sol", b"..strUsername.."));
        assert!(can_hold_login("UserData.sol", b"quality"));
        assert!(!can_hold_login("Prefs.sol", b"quality LOW music 0"));
    }

    /// BeastQuest's folders are named BeastQuest, and no code outside this module reads the old
    /// ones (the switch files and logs moved too).
    #[test]
    fn every_folder_is_beastquests_own() {
        for dir in [settings_dir(), saved_data_dir(), cache_dir(), logs_dir()] {
            assert!(
                dir.components().any(|c| c.as_os_str() == "BeastQuest"),
                "{}",
                dir.display()
            );
            assert!(!dir.components().any(|c| c.as_os_str() == "ruffle"), "{}", dir.display());
        }
        #[cfg(target_os = "macos")]
        assert!(logs_dir().ends_with("Library/Logs/BeastQuest"));
        #[cfg(target_os = "linux")]
        assert_eq!(logs_dir(), dirs::state_dir().unwrap().join("BeastQuest/Logs"));

        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src];
        let mut offenders = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("folders.rs") {
                    let text = fs::read_to_string(&path).unwrap();
                    if text.contains(concat!("join(\"", "ruffle\")")) {
                        offenders.push(path.display().to_string());
                    }
                }
            }
        }
        assert!(offenders.is_empty(), "{offenders:?}");
    }
}
