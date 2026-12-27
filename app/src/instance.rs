//! One desktop session per login. The kernel releases the lock even after a crash.
//! The lock file must keep the same inode: never unlink it to recover a "stale" owner.
//! Only the window can be requested here. No arguments, profile data or game commands
//! cross this boundary, and the optional control server is completely independent.

use crate::custom_event::RuffleEvent;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use tokio::runtime::Runtime;
use winit::event_loop::EventLoopProxy;

pub struct Instance {
    _lock: File,
    #[cfg(unix)]
    wake: Wake,
    #[cfg(not(unix))]
    wake: PathBuf,
}

/// The reopen channel is a named pipe (FIFO) in the private session folder: no socket, so
/// nothing here can be reached by another machine. The owner holds both ends so a duplicate
/// closing its write end never turns into end-of-file for the reader.
#[cfg(unix)]
struct Wake {
    read: File,
    _write: File,
}

impl Instance {
    pub fn acquire() -> io::Result<Option<Self>> {
        let instance = Self::claim(&session_dir()?)?;
        // Also respect an already running Mac build from before this lock existed.
        #[cfg(target_os = "macos")]
        if instance.is_some() && activate_previous_build() {
            return Ok(None);
        }
        Ok(instance)
    }

    fn claim(dir: &Path) -> io::Result<Option<Self>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            private_dir(dir)?;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(not(unix))]
        fs::create_dir_all(dir)?;

        let lock = options.open(dir.join("desktop.lock"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = lock.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 || meta.uid() != uid() {
                return Err(io::Error::other("Invalid BeastQuest session lock"));
            }
        }
        let wake = dir.join("reopen");
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                // A simultaneous first launch may still be creating the window. No reader yet,
                // a full pipe or a socket left by an older build never grants permission to
                // start a second game.
                #[cfg(unix)]
                let _ = request_reopen(&wake);
                #[cfg(not(unix))]
                let _ = File::create_new(wake);
                return Ok(None);
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }

        #[cfg(unix)]
        let wake = {
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            // Only the lock holder may replace the pipe left by the previous process, or the
            // socket an older build used for the same purpose. Anything else is refused.
            if let Ok(meta) = wake.symlink_metadata() {
                let kind = meta.file_type();
                if !(kind.is_fifo() || kind.is_socket()) || meta.uid() != uid() {
                    return Err(io::Error::other("Invalid BeastQuest reopen pipe"));
                }
                fs::remove_file(&wake)?;
            }
            make_fifo(&wake)?;
            let read = open_fifo(&wake, false)?;
            let _write = open_fifo(&wake, true)?;
            Wake { read, _write }
        };
        Ok(Some(Self { _lock: lock, wake }))
    }

    pub fn watch_reopen(&self, runtime: &Runtime, proxy: EventLoopProxy<RuffleEvent>) -> io::Result<()> {
        #[cfg(unix)]
        {
            use tokio::io::AsyncReadExt;
            // The pipe was opened at startup, so a request during loading waits for the main
            // event loop. An idle game needs no polling or extra thread.
            let _entered = runtime.enter();
            let mut wake = tokio::net::unix::pipe::Receiver::from_file(self.wake.read.try_clone()?)?;
            runtime.spawn(async move {
                let mut bytes = [0; 64];
                // The owner holds a write end, so a read of 0 bytes cannot happen while it runs.
                while let Ok(size @ 1..) = wake.read(&mut bytes).await {
                    if bytes[..size].contains(&b'1') && proxy.send_event(RuffleEvent::Reopen).is_err() {
                        break;
                    }
                }
            });
        }
        #[cfg(not(unix))]
        {
            let wake = self.wake.clone();
            runtime.spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    if fs::remove_file(&wake).is_ok()
                        && proxy.send_event(RuffleEvent::Reopen).is_err()
                    {
                        break;
                    }
                }
            });
        }
        Ok(())
    }
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn make_fifo(path: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: c is a valid NUL-terminated path for the duration of the call.
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Opens one end of the reopen pipe without following a link or blocking, and refuses
/// anything that is not a pipe owned by this user.
#[cfg(unix)]
fn open_fifo(path: &Path, write: bool) -> io::Result<File> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    let file = OpenOptions::new()
        .read(!write)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_fifo() || meta.uid() != uid() {
        return Err(io::Error::other("Invalid BeastQuest reopen pipe"));
    }
    Ok(file)
}

/// A duplicate launch asks the owner to bring its window forward. Fails quietly when the
/// owner has no pipe yet or an older build left a socket there.
#[cfg(unix)]
fn request_reopen(path: &Path) -> io::Result<()> {
    use std::io::Write;
    open_fifo(path, true)?.write_all(b"1")
}

#[cfg(unix)]
fn private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "BeastQuest needs a private session directory",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn session_dir() -> io::Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    // Darwin's per-login directory is independent of HOME, TMPDIR, sandbox profiles,
    // --config and the location or name of the copy being launched.
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: confstr takes the full capacity including the terminating NUL.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if !(2..=buf.len()).contains(&len) || buf[0] != b'/' {
        return Err(io::Error::other("macOS did not return a session directory"));
    }
    Ok(Path::new(OsStr::from_bytes(&buf[..len - 1])).join("app.beastquest.mac"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn session_dir() -> io::Result<PathBuf> {
    Ok(Path::new("/tmp").join(format!("beastquest-{}", uid())))
}

#[cfg(not(unix))]
fn session_dir() -> io::Result<PathBuf> {
    dirs::data_local_dir()
        .map(|root| root.join("BeastQuest").join("Session"))
        .ok_or_else(|| io::Error::other("No local application data directory"))
}

#[cfg(target_os = "macos")]
fn activate_previous_build() -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::ns_string;
    let running = NSRunningApplication::runningApplicationsWithBundleIdentifier(ns_string!(
        "app.beastquest.mac"
    ));
    for app in &running {
        if app.processIdentifier() != std::process::id() as i32
            && app.isFinishedLaunching()
            && !app.isTerminated()
        {
            app.unhide();
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn duplicate_requests_reopen_and_a_normal_exit_releases_ownership() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("s");
        let owner = Instance::claim(&path)?.expect("first launch");
        assert!(Instance::claim(&path)?.is_none());
        #[cfg(unix)]
        {
            let mut byte = [0; 2];
            assert_eq!((&owner.wake.read).read(&mut byte)?, 1);
            assert_eq!(byte[0], b'1');
        }
        #[cfg(not(unix))]
        assert!(owner.wake.is_file());
        drop(owner);
        assert!(claim_released(&path)?.is_some());
        Ok(())
    }

    /// Claims a folder whose owner just went. A child another test starts holds a copy of the
    /// lock until it runs its own program, so this tries for a second.
    fn claim_released(path: &Path) -> io::Result<Option<Instance>> {
        let give_up = Instant::now() + Duration::from_secs(1);
        let mut next = Instance::claim(path)?;
        while next.is_none() && Instant::now() < give_up {
            std::thread::sleep(Duration::from_millis(10));
            next = Instance::claim(path)?;
        }
        Ok(next)
    }

    #[test]
    fn concurrent_processes_elect_one_owner_and_recover_after_a_crash() -> io::Result<()> {
        const WORK: &str = "BQ_TEST_INSTANCE_RACE";
        if let Some(dir) = std::env::var_os(WORK) {
            let dir = PathBuf::from(dir);
            // Prove that alternate profile paths still resolve to the parent's session
            // address, but only take a lock in this test's private scratch directory.
            assert_eq!(
                session_dir()?,
                PathBuf::from(std::env::var_os("BQ_TEST_ADDRESS").expect("address"))
            );
            let pid = std::process::id();
            File::create_new(dir.join(format!("{pid}.ready")))?;
            let mut input = std::io::stdin().lock();
            input.read_exact(&mut [0])?;
            let claim = Instance::claim(&dir.join("s"))?;
            fs::write(
                dir.join(format!("{pid}.result")),
                if claim.is_some() {
                    "primary"
                } else {
                    "duplicate"
                },
            )?;
            if claim.is_some() {
                // Stay alive until killed by the test. If the parent itself fails,
                // closing the pipe also releases this child.
                let _ = input.read(&mut [0]);
            }
            return Ok(());
        }

        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut children = Vec::new();
        for i in 0..8 {
            let home = dir.join(i.to_string());
            fs::create_dir(&home)?;
            children.push(Command::new(std::env::current_exe()?)
                .args(["--exact", "instance::tests::concurrent_processes_elect_one_owner_and_recover_after_a_crash"])
                .env(WORK, dir)
                .env("BQ_TEST_ADDRESS", session_dir()?)
                .env("HOME", &home)
                .env("TMPDIR", &home)
                .env("BEASTQUEST_CONTROL_DIR", &home)
                .stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?);
        }
        let wait_all = |children: &[std::process::Child], suffix: &str| {
            let start = Instant::now();
            while !children.iter().all(|p| {
                dir.join(format!("{}.{suffix}", p.id()))
                    .metadata()
                    .is_ok_and(|m| m.len() > 0 || suffix == "ready")
            }) {
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "timed out waiting for {suffix}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_all(&children, "ready");
        for child in &mut children {
            child.stdin.as_mut().expect("piped input").write_all(&[1])?;
        }
        wait_all(&children, "result");
        let mut winners = 0;
        for child in &mut children {
            let outcome = fs::read_to_string(dir.join(format!("{}.result", child.id())))?;
            if outcome == "primary" {
                winners += 1;
                child.kill()?;
                assert!(!child.wait()?.success());
            } else {
                assert_eq!(outcome, "duplicate");
                assert!(child.wait()?.success());
            }
        }
        assert_eq!(winners, 1);
        assert!(claim_released(&dir.join("s"))?.is_some());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_or_old_socket_left_behind_never_blocks_the_next_owner() -> io::Result<()> {
        use std::os::unix::fs::FileTypeExt;
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("s");
        private_dir(&dir)?;
        let wake = dir.join("reopen");
        // The socket an older build bound, left by a crash: a duplicate cannot write to it
        // and exits; the next owner replaces it with a pipe.
        let old = std::os::unix::net::UnixDatagram::bind(&wake)?;
        assert!(request_reopen(&wake).is_err());
        drop(old);
        let owner = Instance::claim(&dir)?.expect("owner after an old socket");
        assert!(wake.symlink_metadata()?.file_type().is_fifo());
        // A pipe left by a crashed owner (no reader) is replaced too.
        drop(owner);
        assert!(request_reopen(&wake).is_err(), "nobody reads a pipe whose owner exited");
        let owner = claim_released(&dir)?.expect("owner after a stale pipe");
        // A duplicate closing its end is not end-of-file for the owner, and the next
        // request still arrives.
        assert!(Instance::claim(&dir)?.is_none());
        assert!(Instance::claim(&dir)?.is_none());
        let mut bytes = [0; 4];
        assert_eq!((&owner.wake.read).read(&mut bytes)?, 2);
        assert_eq!(&bytes[..2], b"11");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_duplicate_reaches_the_running_owner_through_its_event_loop() -> io::Result<()> {
        // The async watcher the app runs, without a window: each duplicate becomes one wake.
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("s");
        let owner = Instance::claim(&dir)?.expect("owner");
        let runtime = Runtime::new()?;
        let _entered = runtime.enter();
        let mut rx = tokio::net::unix::pipe::Receiver::from_file(owner.wake.read.try_clone()?)?;
        assert!(Instance::claim(&dir)?.is_none());
        let got = runtime.block_on(async {
            use tokio::io::AsyncReadExt;
            let mut b = [0; 4];
            tokio::time::timeout(Duration::from_secs(5), rx.read(&mut b)).await.map(|r| r.map(|n| b[..n].to_vec()))
        });
        assert_eq!(got.expect("no wake within 5 s")?, b"1");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuse_substituted_directories_locks_or_reopen_files() -> io::Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("s");
        private_dir(&dir)?;
        let linked = tmp.path().join("link");
        symlink(&dir, &linked)?;
        assert!(Instance::claim(&linked).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        assert!(Instance::claim(&dir).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let other = tmp.path().join("keep");
        fs::write(&other, b"intact")?;
        let lock = dir.join("desktop.lock");
        symlink(&other, &lock)?;
        assert!(Instance::claim(&dir).is_err());
        fs::remove_file(&lock)?;
        fs::hard_link(&other, &lock)?;
        assert!(Instance::claim(&dir).is_err());
        fs::remove_file(&lock)?;
        let wake = dir.join("reopen");
        symlink(&other, &wake)?;
        assert!(Instance::claim(&dir).is_err());
        assert!(wake.is_symlink());
        assert_eq!(fs::read(other)?, b"intact");
        Ok(())
    }
}
