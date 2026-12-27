//! Stable options storage and sandbox mounts shared by runs and options jobs.

use super::*;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;

pub(super) fn library_path(root: &Path, path: &Path) -> Result<String, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let script = path.canonicalize().map_err(|e| e.to_string())?;
    script.strip_prefix(root).ok().and_then(Path::to_str).map(str::to_owned)
        .ok_or_else(|| "The script must be inside the Scripts library.".into())
}

pub(super) fn path_key(relative: &str) -> String {
    let nfc = icu_normalizer::ComposingNormalizer::new_nfc();
    crate::script_library::sha256_hex(nfc.normalize(&relative.to_lowercase()).as_bytes())
}

impl HelperDirs {
    pub(super) fn profile(&self, command: &HelperCommand, cache: &Path, writable: bool) -> Result<String, String> {
        let mut spec = SandboxSpec {
            command,
            read_only: vec![self.src.clone(), cache.to_owned()],
            read_write: vec![self.data.clone(), self.home.clone(), self.work.clone(), self.tmp.clone()],
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            no_write: vec![self.data.join(HELPER_CACHE_DIR)],
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            no_write: vec![],
        };
        // Only the per-approval cache can be absent. A cold run needs
        // no rule for it, and must never get access to its parent.
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if !cache.try_exists().map_err(|_| "The compile cache could not be checked.")? {
            spec.read_only.pop();
        }
        if writable {
            spec.read_write.push(self.options.clone());
        } else {
            spec.read_only.push(self.options.clone());
            spec.no_write.push(self.options.clone());
        }
        helper_sandbox::profile(&spec)
    }
}

const MAX_OLD_FILE: u64 = 1024 * 1024;
/// How much of the old options folder is looked at and copied. A helper could write there.
const MAX_OLD_ENTRIES: usize = 500;
const MAX_OLD_BYTES: u64 = 8 * MAX_OLD_FILE;

// A helper could have left links, pipes or very large files in its old writable data.
fn copy_config(source: &Path, dest: &Path) -> std::io::Result<u64> {
    use std::io::{Error, Write};
    if !source.symlink_metadata()?.is_file() {
        return Err(Error::other("not a regular file"));
    }
    use std::os::fd::{AsRawFd, FromRawFd};
    // Pin the old directory. macOS refuses O_NOFOLLOW_ANY and O_NOFOLLOW on
    // the same open, so check the parent chain and the leaf separately.
    let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW;
    #[cfg(target_os = "macos")]
    let flags = (flags & !libc::O_NOFOLLOW) | libc::O_NOFOLLOW_ANY;
    let parent = OpenOptions::new().read(true).custom_flags(flags).open(source.parent().unwrap())?;
    let name = std::ffi::CString::new(source.file_name().unwrap().as_encoded_bytes())?;
    // SAFETY: the directory and NUL-terminated basename live across openat.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(),
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 { return Err(Error::last_os_error()); }
    // SAFETY: openat returned a new descriptor, owned only by this File.
    let input = unsafe { fs::File::from_raw_fd(fd) };
    if !input.metadata()?.is_file() {
        return Err(Error::other("not a regular file"));
    }
    const LIMIT: u64 = MAX_OLD_FILE;
    let mut bytes = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(Error::other("options larger than 1 MB"));
    }
    let mut out = OpenOptions::new().create_new(true).write(true).mode(0o600).open(dest)?;
    out.write_all(&bytes)?;
    Ok(bytes.len() as u64)
}

pub(super) fn migrate(data: &Path, options: &Path) -> Result<(), String> {
    static COPYING: Mutex<()> = Mutex::new(());
    let _guard = COPYING.lock();
    if fs::read_dir(options).map_err(|e| e.to_string())?.next().is_some() {
        return Ok(());
    }
    let mut old = data.canonicalize().map_err(|e| e.to_string())?;
    for part in ["Skua", "options"] {
        old.push(part);
        match old.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            _ => {
                tracing::warn!("Skipped old Skua options: expected a real folder.");
                return Ok(());
            }
        }
    }
    let mut copied = 0;
    for (n, entry) in fs::read_dir(old).map_err(|e| e.to_string())?.enumerate() {
        if n >= MAX_OLD_ENTRIES || copied + MAX_OLD_FILE > MAX_OLD_BYTES {
            tracing::warn!("The old Skua options folder is too large. The rest of it was not copied.");
            break;
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cfg")) {
            match copy_config(&path, &options.join(entry.file_name())) {
                Ok(bytes) => copied += bytes,
                Err(e) => tracing::warn!("Skipped old Skua options {}: {e}", path.shown()),
            }
        }
    }
    Ok(())
}

impl HelperLauncher {
    pub(super) fn script_options(
        &self, bot: &Bot, path: &Path, key: &str, set: Option<&skua::OptionValues>,
    ) -> Result<skua::OptionsForm, String> {
        use crate::script_library::{gate, state::ScriptsState};
        let relative = library_path(&self.config.library_root, path)?;
        let (report, approval) = skua::preview_cs(path, &self.config.library_root)?;
        let approved = !gate::asks() || {
            let state = ScriptsState::load(&bot.scripts_state_path())?;
            matches!(gate::check_cs(&state, &approval.record()), gate::CsCheck::Approved { .. })
        };
        if key != approval.key || report.blocked_reason().is_some() || !approved {
            return Err(if gate::asks() {
                "Review this script and its included files again before opening options.".into()
            } else {
                "This script or a file it includes changed, or it cannot run here. Select it again.".into()
            });
        }
        helper_sandbox::available(&self.config.sandbox_exec)?;
        let command = (self.config.resolve)()?;
        if !command.program.is_absolute() {
            return Err("The C# helper needs a full path.".into());
        }
        self.caches.prepare()?;
        let cache = self.caches.dir_for(key);
        let dirs = HelperDirs::prepare(&self.config.base_dir, 0, key, &relative, None)?;
        let result = (|| {
            let script = approval.write_snapshot(&dirs.src)?;
            let mut cmd = dirs.options_command(self, &command, &script, &cache, set)?;
            let mut form = read_form(&self.readers, &mut cmd)?;
            form.saved |= is_storage_saved(&dirs.options, &form.storage);
            Ok(form)
        })();
        dirs.remove_tmp();
        result
    }
}

fn is_storage_saved(options_dir: &Path, storage: &str) -> bool {
    !storage.is_empty()
        && !storage.contains(['/', '\\', '\0'])
        && options_dir.join(format!("{storage}.cfg")).is_file()
}

impl HelperDirs {
    pub(super) fn options_command(
        &self, launcher: &HelperLauncher, command: &HelperCommand, script: &Path, cache: &Path, set: Option<&skua::OptionValues>,
    ) -> Result<Command, String> {
        let profile = self.profile(command, cache, set.is_some())?;
        let mut cmd = launcher.sandboxed(command, &profile, self)?;
        cmd.arg("--options").arg(script)
            .arg("--scripts-root").arg(&self.src)
            .arg("--data-dir").arg(&self.data)
            .arg("--options-dir").arg(&self.options)
            .arg("--cache-dir").arg(cache);
        if let Some(values) = set {
            cmd.arg("--set").arg(serde_json::to_string(values).map_err(|e| e.to_string())?);
        }
        let max_fd = crate::control::server::descriptor_limit();
        // SAFETY: fcntl is async-signal-safe. Like compile-only, inherit no app descriptors.
        unsafe {
            cmd.pre_exec(move || {
                for fd in 3..max_fd {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }
        Ok(cmd)
    }
}

/// The options readers now running, each by its process group, so quitting ends them too: the
/// thread that waits for one ends with the app.
#[derive(Default)]
pub(super) struct Readers(Mutex<ReaderList>);

#[derive(Default)]
struct ReaderList {
    closed: bool,
    groups: HashSet<i32>,
    /// Readers killed or finished but not collected yet.
    ending: usize,
}

impl Readers {
    /// Started and listed under one lock, so `close` sees every reader or refuses it.
    fn spawn(&self, cmd: &mut Command) -> Result<Child, String> {
        let mut list = self.0.lock();
        if list.closed {
            return Err("BeastQuest is closing.".into());
        }
        let child = cmd.spawn().map_err(|e| format!("Could not start the options reader: {e}"))?;
        list.groups.insert(child.id() as i32);
        Ok(child)
    }

    /// Kills the reader's whole group and collects it. It leaves the list before `wait` frees its
    /// id, so `close` never kills another program that got the same id.
    fn end(&self, child: &mut Child) -> std::io::Result<ExitStatus> {
        let pid = child.id() as i32;
        {
            let mut list = self.0.lock();
            // SAFETY: the unreaped leader still reserves the group id.
            unsafe { libc::killpg(pid, libc::SIGKILL); }
            list.groups.remove(&pid);
            list.ending += 1;
        }
        let _ = child.kill();
        let status = child.wait();
        self.0.lock().ending -= 1;
        status
    }

    /// Kills every reader with its group, and refuses new ones.
    pub(super) fn close(&self) {
        let mut list = self.0.lock();
        list.closed = true;
        for group in &list.groups {
            // SAFETY: a listed leader has not been reaped, so the id is still its own.
            unsafe { libc::killpg(*group, libc::SIGKILL); }
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        self.0.lock().closed
    }

    /// Waits until every reader has been collected, at most `limit`.
    pub(super) fn wait_ended(&self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            let list = self.0.lock();
            if list.groups.is_empty() && list.ending == 0 { return; }
            drop(list);
            std::thread::sleep(POLL);
        }
    }
}

// Constructors can loop or print arbitrary text. Bound time and both output streams.
fn read_form(readers: &Readers, cmd: &mut Command) -> Result<skua::OptionsForm, String> {
    read_form_with_timeout(readers, cmd, Duration::from_secs(60))
}

fn read_form_with_timeout(readers: &Readers, cmd: &mut Command, timeout: Duration) -> Result<skua::OptionsForm, String> {
    use std::os::fd::AsRawFd;

    // A descendant could keep a pipe open even after leaving the group.
    // Drain available bytes only, without any reader thread waiting for EOF.
    fn nonblocking(pipe: &impl AsRawFd) -> bool {
        let fd = pipe.as_raw_fd();
        // SAFETY: the borrowed pipe owns this descriptor throughout both calls.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
        }
    }

    let mut child = readers.spawn(cmd)?;
    let pid = child.id() as i32;
    let mut out = child.stdout.take().unwrap().take(4 * 1024 * 1024);
    let mut err = child.stderr.take().unwrap().take(4096);
    let mut bytes = Vec::new();
    let mut errors = Vec::new();
    let ready = nonblocking(out.get_ref()) && nonblocking(err.get_ref());
    let started = Instant::now();
    let finished = loop {
        if exited_unreaped(pid) { break true; }
        if !ready || started.elapsed() >= timeout { break false; }
        let before = bytes.len() + errors.len();
        let _ = out.read_to_end(&mut bytes);
        let _ = err.read_to_end(&mut errors);
        if bytes.len() + errors.len() == before { std::thread::sleep(POLL); }
    };
    // The group is killed on a normal exit too.
    let status = readers.end(&mut child).map_err(|e| format!("Could not wait for the options reader: {e}"))?;
    if !ready || !finished {
        return Err("The options reader stopped responding.".into());
    }
    let _ = out.read_to_end(&mut bytes);
    let _ = err.read_to_end(&mut errors);
    if !status.success() {
        return Err(format!("Could not load options: {}", String::from_utf8_lossy(&errors).trim()));
    }
    serde_json::from_slice(&bytes).map_err(|_| "The C# helper did not return a valid options list.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_reader_closes_descendant_pipes_on_normal_exit() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", r#"sleep 4 & printf '{"storage":"%s","preconfigure":false,"options":[]}' "$!""#])
            .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
        let start = Instant::now();
        let pid = read_form(&Readers::default(), &mut cmd).unwrap().storage.parse().unwrap();
        assert_ended(pid);
        assert!(start.elapsed() < Duration::from_secs(2));

        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 4 & echo $! >&2; exit 1"])
            .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
        let error = read_form(&Readers::default(), &mut cmd).unwrap_err();
        assert_ended(error.strip_prefix("Could not load options: ").unwrap().parse().unwrap());
    }

    #[test]
    fn options_timeout_ends_the_whole_group() {
        let dir = std::env::temp_dir().join(format!("bq-options-timeout-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 5 & echo $! > child; wait"]).current_dir(&dir)
            .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
        let result = read_form_with_timeout(&Readers::default(), &mut cmd, Duration::from_millis(300));
        assert!(result.unwrap_err().contains("stopped responding"));
        let pid: i32 = fs::read_to_string(dir.join("child")).unwrap().trim().parse().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_ended(pid);
    }

    #[test]
    fn closing_ends_a_hanging_reader_and_its_children_and_refuses_new_ones() {
        let dir = std::env::temp_dir().join(format!("bq-options-close-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let readers = Readers::default();
        std::thread::scope(|s| {
            let reading = s.spawn(|| {
                let mut cmd = Command::new("/bin/sh");
                cmd.args(["-c", "sleep 20 & echo $! > child.tmp; mv child.tmp child; wait"]).current_dir(&dir)
                    .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
                read_form(&readers, &mut cmd)
            });
            let start = Instant::now();
            while !dir.join("child").exists() {
                assert!(start.elapsed() < Duration::from_secs(5), "the reader never started");
                std::thread::sleep(POLL);
            }
            let child: i32 = fs::read_to_string(dir.join("child")).unwrap().trim().parse().unwrap();
            let closing = Instant::now();
            readers.close();
            readers.wait_ended(Duration::from_secs(5));
            assert!(closing.elapsed() < Duration::from_secs(2), "the reader was still there");
            assert_ended(child);
            assert!(reading.join().unwrap().is_err());
        });
        let mut late = Command::new("/bin/sh");
        late.args(["-c", "echo ran > late"]).current_dir(&dir)
            .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
        assert_eq!(read_form(&readers, &mut late).unwrap_err(), "BeastQuest is closing.");
        assert!(!dir.join("late").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    fn assert_ended(pid: i32) {
        let start = Instant::now();
        // SAFETY: signal zero only checks whether the child still exists.
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(start.elapsed() < Duration::from_secs(2), "descendant survived options reader");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn a_huge_old_options_folder_is_copied_only_in_part() {
        let base = std::env::temp_dir().join(format!("bq-cfg-cap-{}", std::process::id()));
        let copied = |name: &str, files: usize, size: usize| {
            let old = base.join(name).join("Skua/options");
            let new = base.join(name).join("new");
            fs::create_dir_all(&old).unwrap();
            fs::create_dir_all(&new).unwrap();
            for n in 0..files {
                fs::write(old.join(format!("{n}.cfg")), vec![b'x'; size]).unwrap();
            }
            migrate(&base.join(name), &new).unwrap();
            fs::read_dir(&new).unwrap().count()
        };
        assert_eq!(copied("few", 20, 100), 20);
        assert_eq!(copied("many", MAX_OLD_ENTRIES + 50, 1), MAX_OLD_ENTRIES);
        assert_eq!(copied("large", 12, MAX_OLD_FILE as usize), 8);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn options_survive_helper_updates_and_migrate_once_without_following_links() {
        let base = std::env::temp_dir().join(format!("bq-cfg-{}", std::process::id()));
        let old = base.join("scripts/aaaaaaaaaaaaaaaa/data/Skua/options");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("ok.cfg"), "Options:count=8").unwrap();
        std::os::unix::fs::symlink(old.join("ok.cfg"), old.join("link.cfg")).unwrap();
        let first = HelperDirs::prepare(&base, 0, &"a".repeat(64), "Farm/Café.cs", None).unwrap();
        assert!(!first.options.join("link.cfg").exists());
        assert_eq!(fs::read_to_string(first.options.join("ok.cfg")).unwrap(), "Options:count=8");
        fs::write(old.join("ok.cfg"), "changed").unwrap();
        migrate(&first.data, &first.options).unwrap();
        let second = HelperDirs::prepare(&base, 0, &"b".repeat(64), "farm/cafe\u{301}.cs", None).unwrap();
        assert_ne!(first.data, second.data);
        assert_eq!(first.options, second.options);
        assert_ne!(path_key("other/Café.cs"), path_key("Farm/Café.cs"));
        assert_eq!(fs::read_to_string(second.options.join("ok.cfg")).unwrap(), "Options:count=8");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn is_storage_saved_checks_cfg_file_and_rejects_unsafe_names() {
        let dir = std::env::temp_dir().join(format!("bq-saved-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(!is_storage_saved(&dir, "Farm"));
        assert!(!is_storage_saved(&dir, ""));
        assert!(!is_storage_saved(&dir, "../Farm"));
        fs::write(dir.join("Farm.cfg"), "Options:qty=5\n").unwrap();
        assert!(is_storage_saved(&dir, "Farm"));
        assert!(!is_storage_saved(&dir, "Other"));
        fs::remove_dir_all(dir).unwrap();
    }
}
