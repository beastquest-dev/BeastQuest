//! Linux x86-64. Only the freshly exec'd, single-threaded app installs policy.
use crate::script_library::skua::HelperCommand;
use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "helper_sandbox/filter.rs"]
mod filter;

pub const SANDBOX_EXEC: &str = "/proc/self/exe";
const MODE: &str = "--linux-helper-box";
const BAD_PLAN: &str = "The C# helper's folder permissions could not be verified.";
const OLD: &str = "C# scripts need Linux with Landlock version 3 or newer enabled.";
const SETUP: &str = "Linux could not apply all the C# helper's safety settings.";
const TOO_WIDE: &str =
    "C# scripts are off: .NET sits right in your home folder, so scripts could read all of it. Move .NET into a folder of its own.";
const LIMIT: u64 = 4096;

/// `path` with every link in it followed, as far as it exists.
pub(super) fn resolved(path: &Path) -> PathBuf {
    match (path.canonicalize(), path.parent(), path.file_name()) {
        (Ok(real), ..) => real,
        (Err(_), Some(parent), Some(name)) => resolved(parent).join(name),
        _ => path.to_owned(),
    }
}

pub struct SandboxSpec<'a> {
    pub command: &'a HelperCommand,
    pub read_only: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    pub no_write: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    parent: u32,
    program: PathBuf,
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
}

pub fn available(exe: &Path) -> Result<(), String> {
    if exe != Path::new(SANDBOX_EXEC) || !exe.is_file() {
        return Err("The Linux safety box is missing.".into());
    }
    require_abi(abi()).map_err(String::from)
}

fn abi() -> i64 {
    // SAFETY: VERSION takes a null pointer and zero size.
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0usize, 0usize, 1) }
}

fn require_abi(version: i64) -> Result<(), &'static str> {
    if version < 3 {
        return Err(OLD);
    }
    Ok(())
}

pub fn profile(spec: &SandboxSpec<'_>) -> Result<String, String> {
    let command = spec.command;
    if command.allow_fork || command.exec_allow != [command.program.clone()] {
        return Err(BAD_PLAN.into());
    }
    let mut plan = Plan {
        parent: std::process::id(),
        program: command.program.clone(),
        read: command.read_allow.clone(),
        write: spec.read_write.clone(),
    };
    plan.read.extend(spec.read_only.iter().chain(&spec.no_write).cloned());
    plan.validate()?;
    // A .NET unpacked straight into the home folder would open all of it to the script.
    let own = [std::env::home_dir(), Some(crate::privacy::data_dir())];
    for own in own.into_iter().flatten().map(|p| resolved(&p)) {
        if plan.read.iter().chain(&plan.write).any(|p| own.starts_with(p)) {
            return Err(TOO_WIDE.into());
        }
    }
    serde_json::to_string(&plan).map_err(|_| BAD_PLAN.into())
}

impl Plan {
    fn validate(&self) -> Result<(), &'static str> {
        for p in self.read.iter().chain(&self.write).chain([&self.program]) {
            if p.parent().is_none() || p.canonicalize().as_ref().ok() != Some(p) {
                return Err(BAD_PLAN);
            }
        }
        // Landlock grants are additive, including when the protected tree
        // and writable tree are equal. Never rely on rule ordering.
        for p in self.read.iter().chain([&self.program]) {
            if self.write.iter().any(|w| p.starts_with(w)) {
                return Err(BAD_PLAN);
            }
        }
        Ok(())
    }
}

pub fn configure(cmd: &mut Command, profile: &str, helper: &HelperCommand) -> Result<(), String> {
    if profile.len() as u64 >= LIMIT {
        return Err(BAD_PLAN.into());
    }
    let (reader, mut writer) = io::pipe().map_err(|_| SETUP)?;
    writer.write_all(profile.as_bytes()).map_err(|_| SETUP)?;
    cmd.stdin(reader).arg(MODE).args(&helper.args);
    Ok(())
}

pub fn dispatch() {
    if std::env::args_os().nth(1).as_deref() == Some(MODE.as_ref()) {
        let Err(why) = enter();
        eprintln!("{why}");
        std::process::exit(8);
    }
}

fn enter() -> Result<std::convert::Infallible, &'static str> {
    let mut data = Vec::new();
    io::stdin().take(LIMIT).read_to_end(&mut data).map_err(|_| BAD_PLAN)?;
    let plan: Plan = serde_json::from_slice(&data).map_err(|_| BAD_PLAN)?;
    let first = if std::env::var("BEASTQUEST_CONTROL_FD").as_deref() == Ok("3") {
        4
    } else {
        3
    };
    let zero = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: scalar prctl options, live rlimit, and no Rust-owned descriptors in this range.
    unsafe {
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
            || libc::getppid() as u32 != plan.parent
            || libc::syscall(libc::SYS_close_range, first, u32::MAX, 0) != 0
            || libc::setrlimit(libc::RLIMIT_CORE, &zero) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
        {
            return Err(SETUP);
        }
        libc::umask(0o077);
    }
    plan.validate()?;
    if fs::read_dir("/proc/self/task").map_err(|_| SETUP)?.count() != 1 {
        return Err(SETUP);
    }
    enforce(abi(), || files(&plan), filter::install, self_check)?;
    let _ = Command::new(&plan.program).args(std::env::args_os().skip(2)).exec();
    Err("The confined C# helper could not start.")
}

type Install = Result<(), Box<dyn std::error::Error>>;

fn enforce(
    version: i64,
    restrict_files: impl FnOnce() -> Install,
    restrict_calls: impl FnOnce() -> Install,
    verify: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    require_abi(version)?;
    restrict_files().map_err(|_| "Linux could not restrict the C# helper's file access.")?;
    restrict_calls().map_err(|_| "Linux could not restrict the C# helper's system calls.")?;
    if !verify() {
        return Err("The Linux safety box failed its startup checks.");
    }
    Ok(())
}

fn self_check() -> bool {
    // SAFETY: no pointers. A successful socket is a fatal setup failure.
    let socket = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    socket == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        && fs::File::open("/").err().and_then(|e| e.raw_os_error()) == Some(libc::EACCES)
}

fn files(plan: &Plan) -> Result<(), Box<dyn std::error::Error>> {
    use AccessFs::*;
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V3))?
        .create()?;
    let read = ReadFile | ReadDir;
    let write = read | WriteFile | Truncate | MakeReg | MakeDir | RemoveDir | RemoveFile | Refer;
    for path in &plan.write {
        rules = rules.add_rule(PathBeneath::new(PathFd::new(path)?, write))?;
    }
    for path in &plan.read {
        rules = rules.add_rule(PathBeneath::new(PathFd::new(path)?, read))?;
    }
    // Not on every distribution. A missing one only leaves the helper with less to read.
    for path in ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/share/zoneinfo"] {
        if let Some(path) = present(path)? {
            rules = rules.add_rule(PathBeneath::new(path, read))?;
        }
    }
    // Named files of /proc/self only: the folder also holds this computer's network connections
    // and mounts.
    for file in [
        "/etc/ld.so.cache",
        "/etc/localtime",
        "/dev/null",
        "/dev/urandom",
        "/proc/cpuinfo",
        "/proc/meminfo",
        "/proc/stat",
        "/proc/self/limits",
        "/proc/self/maps",
        "/proc/self/stat",
        "/proc/self/statm",
        "/proc/self/status",
        "/sys/devices/system/cpu/online",
    ] {
        if let Some(file) = present(file)? {
            rules = rules.add_rule(PathBeneath::new(file, ReadFile))?;
        }
    }
    for exe in [plan.program.as_path(), Path::new("/lib64/ld-linux-x86-64.so.2")] {
        rules = rules.add_rule(PathBeneath::new(PathFd::new(exe)?, ReadFile | Execute))?;
    }
    if rules.restrict_self()?.ruleset != RulesetStatus::FullyEnforced {
        return Err(OLD.into());
    }
    Ok(())
}

/// Opens a system path for a rule, or `None` when this computer does not have it.
fn present(path: &str) -> Result<Option<PathFd>, Box<dyn std::error::Error>> {
    if fs::exists(path)? { Ok(Some(PathFd::new(path)?)) } else { Ok(None) }
}

// Keep the platform-independent path test in the original profile module.
#[cfg(test)]
#[allow(dead_code)]
#[path = "helper_sandbox.rs"]
mod mac_profile;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_around_the_players_files_is_refused() {
        let home = resolved(&std::env::home_dir().unwrap());
        let tmp = resolved(&std::env::temp_dir());
        let program = std::env::current_exe().unwrap().canonicalize().unwrap();
        let command = |read: &Path| HelperCommand {
            program: program.clone(),
            args: vec![],
            env: vec![],
            exec_allow: vec![program.clone()],
            read_allow: vec![read.to_owned()],
            allow_fork: false,
        };
        let ask = |read: &Path| {
            profile(&SandboxSpec { command: &command(read), read_only: vec![], read_write: vec![], no_write: vec![] })
        };
        assert_eq!(ask(&home), Err(TOO_WIDE.into()));
        assert_eq!(ask(home.parent().unwrap()).unwrap_err(), if home.parent().unwrap() == Path::new("/") { BAD_PLAN } else { TOO_WIDE });
        assert!(ask(&tmp).is_ok() || home.starts_with(&tmp));
    }

    #[test]
    fn a_linked_data_folder_is_followed() {
        let root = resolved(&std::env::temp_dir()).join(format!("bq-linked-{}", std::process::id()));
        fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        assert_eq!(resolved(&root.join("link/not/yet")), root.join("real/not/yet"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_stage_is_mandatory() {
        for version in [-1, 0, 1, 2] {
            assert_eq!(enforce(version, || panic!(), || panic!(), || panic!()), Err(OLD));
        }
        let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        assert!(enforce(3, denied, || panic!(), || panic!()).is_err());
        assert!(enforce(3, || Ok(()), denied, || panic!()).is_err());
        assert!(enforce(3, || Ok(()), || Ok(()), || false).is_err());
        assert!(enforce(3, || Ok(()), || Ok(()), || true).is_ok());
    }
}
