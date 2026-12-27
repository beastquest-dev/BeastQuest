//! The C# helper's compile cache, owned by the app.
//!
//! A run gets `--cache-dir <support>/skua-runner/cache/<approval key>` read only, so script code
//! can never plant a compiled script for a later run. The cache is filled by a step of its own
//! after a run ends: the helper started with `--compile-only` (it compiles and runs no script
//! code), sandboxed, with no control connection, reading the run's snapshot of the approved
//! files and writing only a staging folder. The staging folder becomes the cache folder only when
//! that step exits 0, so a half-written cache is never read.

use super::helper_sandbox::{self, SandboxSpec};
use crate::script_library::skua::HelperCommand;
use crate::Bot;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// The longest a compile step may take before it is ended.
const COMPILE_LIMIT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// What the compile step needs from the run that just ended.
pub(crate) struct CompileStep {
    pub key: String,
    pub sandbox_exec: PathBuf,
    pub command: HelperCommand,
    /// The run's snapshot of the approved main file, and the folder holding it and its includes.
    pub script: PathBuf,
    pub src: PathBuf,
    /// The run's own temp folder (`tmp/<run>`): removed when the step ends.
    pub run_dir: PathBuf,
    pub bot: Weak<Bot>,
}

/// The cache folders and the compile steps in flight.
pub(crate) struct CompileCaches {
    root: PathBuf,
    /// Approval key to the run folder its compile step is using.
    in_flight: Mutex<HashMap<String, PathBuf>>,
    closing: AtomicBool,
}

impl CompileCaches {
    pub fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root,
            in_flight: Mutex::new(HashMap::new()),
            closing: AtomicBool::new(false),
        })
    }

    /// The cache folder for one approval. It may not exist yet.
    pub fn dir_for(&self, key: &str) -> PathBuf {
        self.root.join(key.to_ascii_lowercase())
    }

    /// Makes the cache root (0700) and removes staging folders a crash left behind.
    pub fn prepare(&self) -> Result<(), String> {
        super::launcher::private_dir(&self.root)?;
        let busy: Vec<String> = self.in_flight.lock().keys().cloned().collect();
        if let Ok(rd) = std::fs::read_dir(&self.root) {
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                let staging_of = name.strip_prefix('.').and_then(|n| n.split('.').next());
                if staging_of.is_some_and(|k| !busy.iter().any(|b| b == k)) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        Ok(())
    }

    /// Run folders a compile step is still using (the stale sweep leaves them alone).
    pub fn held_run_dirs(&self) -> Vec<PathBuf> {
        self.in_flight.lock().values().cloned().collect()
    }

    /// Fills the cache for `step.key` on a thread of its own, unless it is filled or being
    /// filled already, or the app is closing. The run folder is removed either way.
    pub fn fill(self: &Arc<Self>, step: CompileStep) {
        let key = step.key.to_ascii_lowercase();
        let skip = self.closing.load(Ordering::Acquire) || !is_key(&key) || self.dir_for(&key).is_dir() || {
            let mut busy = self.in_flight.lock();
            if busy.contains_key(&key) {
                true
            } else {
                busy.insert(key.clone(), step.run_dir.clone());
                false
            }
        };
        if skip {
            let _ = std::fs::remove_dir_all(&step.run_dir);
            return;
        }
        let me = Arc::clone(self);
        let (key_after, run_dir_after) = (key.clone(), step.run_dir.clone());
        let spawned = std::thread::Builder::new().name("skua-compile-cache".into()).spawn(move || {
            let outcome = me.compile(&key, &step);
            if let (Err(why), Some(bot)) = (outcome, step.bot.upgrade()) {
                bot.logs.push_debug(format!("[C# helper] compile cache not filled: {why}"));
            }
            let _ = std::fs::remove_dir_all(&step.run_dir);
            me.in_flight.lock().remove(&key);
        });
        if spawned.is_err() {
            let _ = std::fs::remove_dir_all(&run_dir_after);
            self.in_flight.lock().remove(&key_after);
        }
    }

    /// Ends compile steps in flight and starts no new ones. Waits up to `wait` for them.
    pub fn shutdown(&self, wait: Duration) {
        self.closing.store(true, Ordering::Release);
        let until = Instant::now() + wait;
        while !self.in_flight.lock().is_empty() && Instant::now() < until {
            std::thread::sleep(POLL);
        }
    }

    fn compile(&self, key: &str, step: &CompileStep) -> Result<(), String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let staging = self.root.join(format!(".{key}.{nanos}"));
        let tmp = step.run_dir.join("compile-tmp");
        for d in [&staging, &tmp] {
            super::launcher::private_dir(d)?;
        }
        let result = self.run_step(step, &staging, &tmp);
        let result = result.and_then(|()| {
            std::fs::rename(&staging, self.dir_for(key)).map_err(|e| format!("could not keep the compiled script ({e})"))
        });
        if result.is_err() || staging.exists() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        if let Ok(()) = result {
            let _ = std::fs::set_permissions(self.dir_for(key), std::fs::Permissions::from_mode(0o700));
        }
        result
    }

    fn run_step(&self, step: &CompileStep, staging: &Path, tmp: &Path) -> Result<(), String> {
        let profile = helper_sandbox::profile(&SandboxSpec {
            command: &step.command,
            read_only: vec![step.src.clone()],
            read_write: vec![staging.to_path_buf(), tmp.to_path_buf()],
            no_write: vec![],
        })?;
        let mut cmd = Command::new(&step.sandbox_exec);
        cmd.stdin(Stdio::null());
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        cmd.arg("-p")
            .arg(&profile)
            .arg(&step.command.program)
            .args(&step.command.args);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        helper_sandbox::configure(&mut cmd, &profile, &step.command)?;
        cmd.arg(&step.script)
            .arg("--scripts-root")
            .arg(&step.src)
            .arg("--cache-dir")
            .arg(staging)
            .arg("--compile-only");
        super::launcher::helper_env(&mut cmd, tmp, tmp, &step.command);
        cmd.current_dir(tmp)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let max_fd = super::server::descriptor_limit();
        // SAFETY: only fcntl, which is async-signal-safe, runs between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                // No descriptor of the app's crosses the exec (the step has no control socket).
                for fd in 3..max_fd {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| format!("the compile step could not start ({e})"))?;
        let pid = i32::try_from(child.id()).unwrap_or(0);
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return match status.code() {
                        Some(0) => Ok(()),
                        other => Err(format!("the compile step ended with {other:?}")),
                    };
                }
                Ok(None) => {}
                Err(e) => return Err(format!("the compile step could not be watched ({e})")),
            }
            if self.closing.load(Ordering::Acquire) || started.elapsed() > COMPILE_LIMIT {
                if pid > 0 {
                    // SAFETY: the child is not reaped yet, so its id still names its own group.
                    unsafe {
                        libc::killpg(pid, libc::SIGKILL);
                    }
                }
                let _ = child.wait();
                return Err("the compile step was ended (too slow, or BeastQuest is closing)".into());
            }
            std::thread::sleep(POLL);
        }
    }
}

/// A 64-character hex approval key (anything else never names a folder).
fn is_key(key: &str) -> bool {
    key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit())
}
