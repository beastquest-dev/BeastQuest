use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use ruffle_frontend_utils::backends::navigator::NavigatorInterface;
use ruffle_frontend_utils::bundle::info::BUNDLE_INFORMATION_FILENAME;
use ruffle_frontend_utils::content::ContentDescriptor;
use std::fs::{File, Metadata};
use std::future::Future;
use std::io;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use url::Url;
use winit::event_loop::EventLoopProxy;

use crate::cli::{FilesystemAccessMode, OpenUrlMode};
use crate::custom_event::RuffleEvent;
use crate::gui::DialogDescriptor;
use crate::gui::dialogs::filesystem_access_dialog::{
    FilesystemAccessDialogConfiguration, FilesystemAccessDialogResult,
};
use crate::gui::dialogs::network_access_dialog::{
    NetworkAccessDialogConfiguration, NetworkAccessDialogResult,
};
use crate::preferences::GlobalPreferences;
use crate::util::open_url;

/// BeastQuest's own data folder. No movie reads a file in it, except the host movie itself:
/// `refuses` comes before the allow list, the filesystem mode and the question to the user.
///
/// Files and folders are compared by what they are on disk, not by how their path is spelled, so
/// links, `..` and letter case lead to the same answer.
#[derive(Clone)]
pub struct DataFolder {
    dir: PathBuf,
    extra_dirs: Vec<PathBuf>,
    host_movie: PathBuf,
}

impl DataFolder {
    pub fn of_this_app() -> Self {
        let mut extra_dirs = vec![grimlite_bot::options::app_data_dir()];
        if let Some(config_dir) = dirs::home_dir().map(|h| h.join(".config").join("beastquest")) {
            extra_dirs.push(config_dir);
        }
        Self::new_with_extras(crate::grimlite::data_dir(), extra_dirs)
    }

    pub(super) fn new(dir: PathBuf) -> Self {
        Self::new_with_extras(dir, Vec::new())
    }

    pub(super) fn new_with_extras(dir: PathBuf, extra_dirs: Vec<PathBuf>) -> Self {
        let host_movie = dir.join("grimlite.swf");
        Self { dir, extra_dirs, host_movie }
    }

    /// Whether `path` is the host movie's own file.
    fn is_host_file(&self, path: &Path) -> bool {
        // The host movie is a plain file. Were it a link, what it leads to isn't the host movie.
        let host = std::fs::symlink_metadata(&self.host_movie);
        matches!((host, std::fs::metadata(path)), (Ok(host), Ok(file))
            if host.is_file() && same_on_disk((&self.host_movie, &host), (path, &file)))
    }

    /// Whether the movie to play is the host movie, which is what a normal start plays.
    pub fn is_host_movie(&self, content_descriptor: &ContentDescriptor) -> bool {
        content_descriptor
            .url
            .to_file_path()
            .is_ok_and(|path| self.is_host_file(&path))
    }

    /// Whether `path` is any BeastQuest data folder or lies in one. For a path with nothing there
    /// yet, that is whether the closest folder that exists does.
    pub(super) fn holds(&self, path: &Path) -> bool {
        let Some(existing) = path.ancestors().find_map(|path| path.canonicalize().ok()) else {
            return false;
        };
        let dirs: Vec<(PathBuf, Metadata)> = std::iter::once(&self.dir)
            .chain(self.extra_dirs.iter())
            .filter_map(|d| std::fs::metadata(d).ok().map(|m| (d.clone(), m)))
            .collect();
        if dirs.is_empty() {
            return false;
        }
        existing.ancestors().any(|ancestor| {
            std::fs::metadata(ancestor).is_ok_and(|found| {
                dirs.iter()
                    .any(|(d, dm)| same_on_disk((d, dm), (ancestor, &found)))
            })
        })
    }

    /// Whether `path` stays closed to every movie.
    fn refuses(&self, path: &Path) -> bool {
        self.holds(path) && !self.is_host_file(path)
    }

    /// Opens a file the user picked for a movie. Neither the data folder's files nor the host movie
    /// can be picked: a movie may also write to what was picked for it.
    pub(super) fn open_picked(
        &self,
        path: &Path,
        open: impl FnOnce(&Path) -> io::Result<File>,
    ) -> io::Result<File> {
        if self.holds(path) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let file = open(path)?;
        if self.holds(&path_of_open_file(&file, path)?) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(file)
    }

    /// Whether `path` can open as a bundle, whose movie reads the bundle's files unasked: not
    /// from the data folder, and not a folder the data folder is in.
    pub fn allows_bundle(&self, path: &Path) -> bool {
        // (A bundle's folder can also be given by the information file in it.)
        let around = |folder: &Path| Self::new(folder.to_path_buf()).holds(&self.dir);
        let is_information_file = path.file_name() == Some(BUNDLE_INFORMATION_FILENAME.as_ref());
        !self.holds(path)
            && !around(path)
            && !(is_information_file && path.parent().is_some_and(around))
    }
}

#[cfg(unix)]
fn same_on_disk((_, a): (&Path, &Metadata), (_, b): (&Path, &Metadata)) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same_on_disk((a, _): (&Path, &Metadata), (b, _): (&Path, &Metadata)) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Where the open file really is: a path can lead elsewhere by the time it is opened.
fn path_of_open_file(file: &File, path: &Path) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let _ = path;
        let mut buffer = [0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes at most PATH_MAX bytes, ending in a zero, into the buffer.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let length = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..length])))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = path;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = file;
        path.canonicalize()
    }
}

/// Opens `path` for a movie if it may read it. `ask` is the question to the user, put only when
/// neither the data folder rule nor the allow list nor the mode answers it.
async fn open_for_movie(
    path: &Path,
    data_folder: &DataFolder,
    allow_list: &PathAllowList,
    mode: FilesystemAccessMode,
    ask: impl Future<Output = bool>,
    open: impl FnOnce(&Path) -> io::Result<File>,
) -> io::Result<File> {
    if data_folder.refuses(path) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let allow = allow_list.is_path_allowed(path)
        || match mode {
            FilesystemAccessMode::Allow => true,
            FilesystemAccessMode::Deny => false,
            FilesystemAccessMode::Ask => ask.await,
        };
    if !allow {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let file = open(path)?;
    if data_folder.refuses(&path_of_open_file(&file, path)?) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

// TODO Make this more generic, maybe a manager?
#[derive(Clone)]
pub struct PathAllowList {
    allowed_path_prefixes: Arc<Mutex<Vec<PathBuf>>>,
}

impl PathAllowList {
    pub fn new(content_descriptor: &ContentDescriptor, data_folder: &DataFolder) -> Self {
        let mut allowed_path_prefixes = Vec::new();
        // BeastQuest: the host movie is allowed itself, not the folder it is in.
        let is_host_movie = data_folder.is_host_movie(content_descriptor);

        if let Ok(movie_path) = content_descriptor.url.to_file_path() {
            if let Some(parent) = movie_path.parent()
                && !is_host_movie
            {
                // TODO Remove it after integrating recents & bookmarks with
                //   opening a directory.
                allowed_path_prefixes.push(parent.to_path_buf());
            }
            allowed_path_prefixes.push(movie_path);
        }

        if let Some(root_content_path) = &content_descriptor.root_content_path
            && !is_host_movie
        {
            allowed_path_prefixes.push(root_content_path.clone());
        }

        Self {
            allowed_path_prefixes: Arc::new(Mutex::new(allowed_path_prefixes)),
        }
    }

    /// Checks whether the user already allowed access to the file.
    pub fn is_path_allowed(&self, path: &Path) -> bool {
        for path_prefix in self
            .allowed_path_prefixes
            .lock()
            .expect("Non-poisoned lock")
            .as_slice()
        {
            let Ok(path_prefix) = path_prefix.canonicalize() else {
                continue;
            };
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if path.starts_with(path_prefix) {
                return true;
            }
        }
        false
    }

    pub fn add_allowed_path_prefix(&self, path_prefix: PathBuf) {
        self.allowed_path_prefixes
            .lock()
            .expect("Non-poisoned lock")
            .push(path_prefix);
    }
}

#[derive(Clone)]
pub struct DesktopNavigatorInterface {
    preferences: GlobalPreferences,

    // Arc + Mutex due to macOS
    event_loop: Arc<Mutex<EventLoopProxy<RuffleEvent>>>,

    filesystem_access_mode: FilesystemAccessMode,

    allow_list: PathAllowList,

    data_folder: DataFolder,
}

impl DesktopNavigatorInterface {
    pub fn new(
        preferences: GlobalPreferences,
        event_loop: EventLoopProxy<RuffleEvent>,
        initial_allow_list: PathAllowList,
        filesystem_access_mode: FilesystemAccessMode,
        data_folder: DataFolder,
    ) -> Self {
        Self {
            preferences,
            event_loop: Arc::new(Mutex::new(event_loop)),
            allow_list: initial_allow_list,
            filesystem_access_mode,
            data_folder,
        }
    }

    async fn ask_for_filesystem_access(&self, path: &Path) -> bool {
        let (notifier, receiver) = oneshot::channel();
        let _ = self
            .event_loop
            .lock()
            .expect("Non-poisoned event loop")
            .send_event(RuffleEvent::OpenDialog(DialogDescriptor::FilesystemAccess(
                FilesystemAccessDialogConfiguration::new(
                    notifier,
                    self.allow_list.clone(),
                    path.to_path_buf(),
                ),
            )));

        receiver.await == Ok(FilesystemAccessDialogResult::Allow)
    }
}

impl NavigatorInterface for DesktopNavigatorInterface {
    fn navigate_to_website(&self, url: Url) {
        let open_url_mode = self.preferences.open_url_mode();
        if open_url_mode == OpenUrlMode::Deny {
            tracing::warn!("SWF tried to open a website, but opening a website is not allowed");
            return;
        }

        // BeastQuest: with the proxy gate in use, `open_url` opens nothing and the dialog below
        // offers Copy link instead, whatever the open-website setting says.
        if open_url_mode == OpenUrlMode::Allow && open_url(&url) {
            return;
        }

        let _ = self
            .event_loop
            .lock()
            .expect("Non-poisoned event loop")
            .send_event(RuffleEvent::OpenDialog(DialogDescriptor::OpenUrl(url)));
    }

    async fn open_file(&self, path: &Path) -> io::Result<File> {
        let path = &path.canonicalize()?;

        let open = |path: &Path| File::open(path).or_else(|e| {
            if cfg!(feature = "sandbox") {
                use rfd::FileDialog;
                let parent_path = path.parent().unwrap_or(path);

                if e.kind() == ErrorKind::PermissionDenied {
                    let attempt_sandbox_open = MessageDialog::new()
                        .set_level(MessageLevel::Warning)
                        .set_description(format!("The current movie is attempting to read files stored in {parent_path:?}.\n\nTo allow it to do so, click Yes, and then Open to grant read access to that directory.\n\nOtherwise, click No to deny access."))
                        .set_buttons(MessageButtons::YesNo)
                        .show() == MessageDialogResult::Yes;

                    if attempt_sandbox_open {
                        FileDialog::new().set_directory(parent_path).pick_folder();

                        return File::open(path);
                    }
                }
            }

            Err(e)
        });

        open_for_movie(
            path,
            &self.data_folder,
            &self.allow_list,
            self.filesystem_access_mode,
            self.ask_for_filesystem_access(path),
            open,
        )
        .await
    }

    async fn confirm_socket(&self, host: &str, port: u16) -> bool {
        let (notifier, receiver) = oneshot::channel();
        let _ = self
            .event_loop
            .lock()
            .expect("Non-poisoned event loop")
            .send_event(RuffleEvent::OpenDialog(DialogDescriptor::NetworkAccess(
                NetworkAccessDialogConfiguration::new(notifier, host, port),
            )));
        let result = receiver.await;
        result == Ok(NetworkAccessDialogResult::Allow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;

    /// A data folder with the host movie, a private file and a private subfolder, next to a
    /// folder with another movie. All made up, in a temporary folder.
    struct Folders {
        _temp: tempfile::TempDir,
        root: PathBuf,
        data: PathBuf,
        movies: PathBuf,
        folder: DataFolder,
    }

    fn folders() -> Folders {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let (data, movies) = (root.join("BeastQuest"), root.join("Movies"));
        fs::create_dir_all(data.join("control")).unwrap();
        fs::create_dir_all(&movies).unwrap();
        for file in ["grimlite.swf", "proxy.txt", "control/token"] {
            fs::write(data.join(file), file).unwrap();
        }
        for file in ["movie.swf", "level.xml"] {
            fs::write(movies.join(file), file).unwrap();
        }
        let folder = DataFolder::new(data.clone());
        Folders { _temp: temp, root, data, movies, folder }
    }

    fn movie(path: &Path) -> ContentDescriptor {
        ContentDescriptor::new_local(path, None).unwrap()
    }

    /// Opens `path` for `playing` as the player does. Returns whether it opened, and whether the
    /// user was asked (who says yes).
    fn open(
        folders: &Folders,
        playing: &Path,
        path: &Path,
        mode: FilesystemAccessMode,
    ) -> (bool, bool) {
        let allow_list = PathAllowList::new(&movie(playing), &folders.folder);
        open_with(folders, &allow_list, path, mode)
    }

    fn open_with(
        folders: &Folders,
        allow_list: &PathAllowList,
        path: &Path,
        mode: FilesystemAccessMode,
    ) -> (bool, bool) {
        let asked = Cell::new(false);
        let ask = async {
            asked.set(true);
            true
        };
        let path = path.canonicalize().unwrap();
        let opened = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(open_for_movie(&path, &folders.folder, allow_list, mode, ask, |path| {
                File::open(path)
            }));
        (opened.is_ok(), asked.get())
    }

    const MODES: [FilesystemAccessMode; 3] = [
        FilesystemAccessMode::Allow,
        FilesystemAccessMode::Deny,
        FilesystemAccessMode::Ask,
    ];

    #[test]
    fn the_host_movie_is_allowed_without_its_folder() {
        let folders = folders();
        let host = folders.data.join("grimlite.swf");
        let mut descriptor = movie(&host);
        descriptor.root_content_path = Some(folders.data.clone());
        let allow_list = PathAllowList::new(&descriptor, &folders.folder);
        assert!(allow_list.is_path_allowed(&host));
        assert!(!allow_list.is_path_allowed(&folders.data.join("proxy.txt")));
        assert!(!allow_list.is_path_allowed(&folders.data));
        for mode in MODES {
            assert_eq!(open(&folders, &host, &host, mode), (true, false), "{mode:?}");
        }

        // Another movie still reads the files next to it.
        let other = folders.movies.join("movie.swf");
        let level = folders.movies.join("level.xml");
        assert_eq!(open(&folders, &other, &level, FilesystemAccessMode::Deny), (true, false));
        // For the host movie that file is a question.
        assert_eq!(open(&folders, &host, &level, FilesystemAccessMode::Ask), (true, true));
    }

    #[test]
    fn no_movie_reads_the_data_folder_and_nobody_is_asked() {
        let folders = folders();
        let host = folders.data.join("grimlite.swf");
        let next_to_it = folders.root.join("movie.swf");
        let inside = folders.data.join("movie.swf");
        for file in [&next_to_it, &inside] {
            fs::write(file, "movie").unwrap();
        }
        for playing in [&host, &next_to_it, &inside] {
            for file in ["proxy.txt", "control/token"] {
                for mode in MODES {
                    let result = open(&folders, playing, &folders.data.join(file), mode);
                    assert_eq!(result, (false, false), "{playing:?} {file} {mode:?}");
                }
            }
        }

        // Nor once the user has allowed a folder around it in the dialog.
        let allow_list = PathAllowList::new(&movie(&next_to_it), &folders.folder);
        allow_list.add_allowed_path_prefix(folders.data.clone());
        let token = folders.data.join("control/token");
        let result = open_with(&folders, &allow_list, &token, FilesystemAccessMode::Allow);
        assert_eq!(result, (false, false));
    }

    #[test]
    fn other_spellings_of_a_data_folder_path_are_refused() {
        let folders = folders();
        let mut paths = vec![folders.movies.join("../BeastQuest/proxy.txt")];
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let (file, dir) = (folders.movies.join("file.txt"), folders.movies.join("dir"));
            symlink(folders.data.join("proxy.txt"), &file).unwrap();
            symlink(&folders.data, &dir).unwrap();
            paths.extend([file, dir.join("proxy.txt"), dir.join("control/token")]);
        }
        // (Only where the disk ignores letter case, as a Mac's does.)
        let upper = folders.root.join("BEASTQUEST/PROXY.TXT");
        if upper.exists() {
            assert!(folders.folder.refuses(&upper));
            paths.push(upper);
        }
        let playing = folders.movies.join("movie.swf");
        for path in &paths {
            for mode in MODES {
                assert_eq!(open(&folders, &playing, path, mode), (false, false), "{path:?}");
            }
        }

        // A data folder that is given through a link, or in other letters, is the same folder.
        #[cfg(unix)]
        {
            let linked = DataFolder::new(folders.movies.join("dir"));
            assert!(linked.refuses(&folders.data.join("proxy.txt")));
            assert!(!linked.refuses(&folders.data.join("grimlite.swf")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_host_movies_name_opens_nothing_else() {
        let folders = folders();
        let host = folders.data.join("grimlite.swf");
        fs::remove_file(&host).unwrap();
        std::os::unix::fs::symlink(folders.data.join("proxy.txt"), &host).unwrap();
        for mode in MODES {
            assert_eq!(open(&folders, &host, &host, mode), (false, false));
        }
        assert!(!folders.folder.is_host_movie(&movie(&host)));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_picked_path_that_changes_before_it_is_opened_is_refused() {
        let folders = folders();
        let level = folders.movies.join("level.xml");
        assert!(folders.folder.open_picked(&level, |path| File::open(path)).is_ok());
        let opened = folders.folder.open_picked(&level, |path| {
            fs::remove_file(path).unwrap();
            std::os::unix::fs::symlink(folders.data.join("proxy.txt"), path).unwrap();
            File::open(path)
        });
        assert_eq!(opened.err().map(|e| e.kind()), Some(ErrorKind::PermissionDenied));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_path_that_changes_before_it_is_opened_is_refused() {
        let folders = folders();
        let level = folders.movies.join("level.xml").canonicalize().unwrap();
        let allow_list = PathAllowList::new(&movie(&level), &folders.folder);
        let opened = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(
            open_for_movie(
                &level,
                &folders.folder,
                &allow_list,
                FilesystemAccessMode::Deny,
                async { false },
                |path| {
                    fs::remove_file(path).unwrap();
                    std::os::unix::fs::symlink(folders.data.join("proxy.txt"), path).unwrap();
                    File::open(path)
                },
            ),
        );
        assert_eq!(opened.err().map(|e| e.kind()), Some(ErrorKind::PermissionDenied));
    }

    #[test]
    fn a_bundle_does_not_take_in_the_data_folder() {
        let folders = folders();
        let info = |dir: &Path| {
            let file = dir.join("ruffle-bundle.toml");
            fs::write(&file, "").unwrap();
            file
        };
        for dir in [&folders.root, &folders.data, &folders.data.join("control")] {
            assert!(!folders.folder.allows_bundle(dir), "{dir:?}");
            assert!(!folders.folder.allows_bundle(&info(dir)), "{dir:?}");
        }
        assert!(folders.folder.allows_bundle(&folders.movies));
        assert!(folders.folder.allows_bundle(&info(&folders.movies)));
        assert!(folders.folder.allows_bundle(&folders.movies.join("movie.ruf")));
        // A zipped bundle holds only its own files, so it can lie next to the data folder.
        let zipped = folders.root.join("movie.ruf");
        fs::write(&zipped, "").unwrap();
        assert!(folders.folder.allows_bundle(&zipped));
    }

    #[test]
    fn refuses_extra_secret_dirs_too() {
        let folders = folders();
        let cache = folders.root.join("cache_dir");
        let config = folders.root.join("config_dir");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(&config).unwrap();
        let saved = cache.join("saved_accounts.json");
        let home_ip = config.join("home-ip.txt");
        fs::write(&saved, "{}").unwrap();
        fs::write(&home_ip, "127.0.0.1").unwrap();
        let guard = DataFolder::new_with_extras(folders.data.clone(), vec![cache, config]);
        assert!(guard.refuses(&saved));
        assert!(guard.refuses(&home_ip));
        assert!(!guard.refuses(&folders.movies.join("level.xml")));
    }
}
