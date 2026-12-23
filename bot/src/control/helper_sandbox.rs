//! The sandbox BeastQuest puts the C# helper in. The app owns this profile and does not rely on
//! the helper sandboxing itself. The helper runs under `/usr/bin/sandbox-exec -p <profile>`, so
//! when the sandbox cannot be applied nothing runs at all.
//!
//! The profile denies everything by default, then allows:
//! - reading the system libraries and a few device and database files every program needs, the
//!   root folder's listing, and file metadata (`stat`, needed to resolve paths, never contents);
//! - reading the folders the helper command names (the .NET install, the helper build) and the
//!   scripts root;
//! - reading and writing the run's own folders (its data, home, work and temp folders), but not
//!   deleting, renaming or replacing those folders themselves, or any other folder the profile
//!   names, or the folders that lead to one inside them;
//! - loading native code only from the system and the folders the helper command names (never
//!   from the scripts root or the run folders);
//! - starting only the programs the helper command names (the real `dotnet` binary, or the
//!   bundled self-contained helper);
//! - forking only when the command asks for it (never for the real helper).
//!
//! Everything else is denied: other files (the saved accounts and their key among them), every
//! network operation (TCP, UDP, loopback and Unix sockets alike; the inherited control socket is
//! already connected and stays usable), other programs, and mach services.

use crate::home_path::HomeDisplay;
use crate::script_library::skua::HelperCommand;
use std::path::{Path, PathBuf};

/// The program that applies a sandbox profile and then starts the helper.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// System paths any program needs to load and run.
const SYSTEM_READ_SUBPATHS: &[&str] = &[
    "/System",
    "/usr/lib",
    "/usr/share",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
];
/// Where system native code lives (the dyld shared cache is under `/System`).
const SYSTEM_CODE_SUBPATHS: &[&str] = &["/System", "/usr/lib"];
const SYSTEM_READ_LITERALS: &[&str] = &[
    "/",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/private/etc/localtime",
    "/private/var/select/sh",
];

/// What one run may reach.
#[derive(Clone, Debug)]
pub struct SandboxSpec<'a> {
    pub command: &'a HelperCommand,
    /// Read only: the scripts root.
    pub read_only: Vec<PathBuf>,
    /// Read and write: the run's data, home, work and temp folders.
    pub read_write: Vec<PathBuf>,
    /// Never written, even inside a `read_write` folder (the compile cache: what a later run
    /// loads must not be something a script planted).
    pub no_write: Vec<PathBuf>,
}

/// A path as an SBPL string literal. Refuses paths that are not absolute or that hold control
/// characters, so nothing in a path can change the profile's meaning.
fn quoted(p: &Path) -> Result<String, String> {
    let s = p.to_str().ok_or_else(|| format!("{} is not valid text", p.shown()))?;
    if !p.is_absolute() || s.chars().any(char::is_control) {
        return Err(format!("{} cannot be put in the sandbox profile", p.shown()));
    }
    Ok(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// A path with its symlinks resolved when it exists. The sandbox matches resolved paths
/// (`/var/folders/...` is really `/private/var/folders/...`).
/// A path that does not exist yet is resolved through its nearest existing parent.
fn real(p: &Path) -> PathBuf {
    if let Ok(r) = std::fs::canonicalize(p) {
        return r;
    }
    match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) if parent != p => real(parent).join(name),
        _ => p.to_path_buf(),
    }
}

fn rule(action: &str, filter: &str, paths: &[PathBuf]) -> Result<String, String> {
    verdict_rule("allow", action, filter, paths)
}

fn verdict_rule(verdict: &str, action: &str, filter: &str, paths: &[PathBuf]) -> Result<String, String> {
    let resolved: Vec<PathBuf> = paths.iter().map(|p| real(p)).collect();
    written(verdict, action, filter, &resolved)
}

/// One rule over paths that are already resolved.
fn written(verdict: &str, action: &str, filter: &str, paths: &[PathBuf]) -> Result<String, String> {
    if paths.is_empty() {
        return Ok(String::new());
    }
    let mut out = format!("({verdict} {action}");
    for p in paths {
        out.push_str(&format!(" ({filter} {})", quoted(p)?));
    }
    out.push_str(")\n");
    Ok(out)
}

/// A run's folder as the profile names it: its parent resolved and its own name added, so the
/// folder itself is never followed. Refused when a link stands where the folder should be.
fn own_folder(p: &Path) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "{} is a link where a folder of BeastQuest's should be, so the script is not run. Delete the link and start again.",
            p.shown()
        ));
    }
    Ok(match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => p.to_path_buf(),
    })
}

/// The folders that must stay where they are: every folder the run names, and every folder
/// between a writable one and a folder named inside it. A script that could move or replace one
/// would move what is protected with it, or point a later profile somewhere else.
fn fixed_folders(spec: &SandboxSpec<'_>) -> Result<Vec<PathBuf>, String> {
    let named: Vec<&PathBuf> =
        spec.read_only.iter().chain(&spec.read_write).chain(&spec.no_write).collect();
    let mut fixed = Vec::new();
    for folder in &named {
        fixed.push(own_folder(folder)?);
        for writable in &spec.read_write {
            let between = folder
                .ancestors()
                .skip(1)
                .take_while(|a| a.starts_with(writable) && *a != writable.as_path());
            for a in between {
                fixed.push(own_folder(a)?);
            }
        }
    }
    fixed.sort();
    fixed.dedup();
    Ok(fixed)
}

/// The profile text for one run.
pub fn profile(spec: &SandboxSpec<'_>) -> Result<String, String> {
    let cmd = spec.command;
    if cmd.exec_allow.is_empty() {
        return Err("the helper command names no program to start".into());
    }
    let sys_sub: Vec<PathBuf> = SYSTEM_READ_SUBPATHS.iter().map(PathBuf::from).collect();
    let sys_lit: Vec<PathBuf> = SYSTEM_READ_LITERALS.iter().map(PathBuf::from).collect();
    let map_sub: Vec<PathBuf> = SYSTEM_CODE_SUBPATHS.iter().map(PathBuf::from).collect();
    // First, so that a link is refused before any path is resolved through it.
    let fixed = fixed_folders(spec)?;
    let own = |folders: &[PathBuf]| folders.iter().map(|f| own_folder(f)).collect::<Result<Vec<_>, _>>();
    let (read_only, read_write, no_write) = (own(&spec.read_only)?, own(&spec.read_write)?, own(&spec.no_write)?);
    let mut p = String::from("(version 1)\n(deny default)\n");
    p.push_str(&rule("process-exec", "literal", &cmd.exec_allow)?);
    if cmd.allow_fork {
        p.push_str("(allow process-fork)\n");
    }
    p.push_str("(allow sysctl-read)\n(allow file-read-metadata)\n");
    p.push_str("(allow signal (target self))\n(allow process-info* (target self))\n");
    // A helper may not leave the process group BeastQuest ends it by.
    p.push_str("(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))\n");
    p.push_str(&rule("file-read*", "subpath", &sys_sub)?);
    p.push_str(&rule("file-read*", "literal", &sys_lit)?);
    p.push_str(&rule("file-read*", "literal", &cmd.exec_allow)?);
    p.push_str(&rule("file-read*", "subpath", &cmd.read_allow)?);
    p.push_str(&written("allow", "file-read*", "subpath", &read_only)?);
    p.push_str(&written("allow", "file-read* file-write*", "subpath", &read_write)?);
    p.push_str("(allow file-write-data (literal \"/dev/null\"))\n");
    // Native code only from the system and the command's own install folders, never from the
    // scripts root or a run's folders. The bundled helper runs with library validation off (ad
    // hoc code has no Team ID to validate against), so this is what keeps a script from loading
    // native code it wrote or brought along. After the read rules, which it narrows.
    p.push_str("(deny file-map-executable)\n");
    p.push_str(&rule("file-map-executable", "subpath", &map_sub)?);
    p.push_str(&rule("file-map-executable", "literal", &cmd.exec_allow)?);
    p.push_str(&rule("file-map-executable", "subpath", &cmd.read_allow)?);
    // Last, so it wins over the folders above (the last matching rule decides).
    p.push_str(&written("deny", "file-write*", "subpath", &no_write)?);
    // Writing inside a writable folder is allowed; removing, renaming or creating the folder
    // itself (which is how one is swapped for a link) is not.
    p.push_str(&written("deny", "file-write-unlink file-write-create", "literal", &fixed)?);
    Ok(p)
}

/// Whether the sandbox can be applied on this computer.
pub fn available(sandbox_exec: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("C# scripts need the macOS sandbox, which this system does not have.".into());
    }
    let ok = std::fs::metadata(sandbox_exec).is_ok_and(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "the macOS sandbox ({}) is missing, so C# scripts are not run.",
            sandbox_exec.shown()
        ))
    }
}

#[cfg(test)]
mod real_path_tests {
    use super::real;
    use std::path::PathBuf;

    #[test]
    fn a_missing_path_resolves_through_its_parent() {
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let missing = std::env::temp_dir().join("bq-no-such-folder").join("cache");
        assert_eq!(real(&missing), tmp.join("bq-no-such-folder").join("cache"));
        assert_eq!(real(&PathBuf::from("/")), PathBuf::from("/"));
    }
}

/// Native code: the profile lets the helper load native libraries only from the system and its
/// own install folders. The test binary stands in for the helper: it starts itself under the
/// profile, and the child loads a small library built for the test with `cc` (which cargo
/// already needs to link on a Mac).
#[cfg(all(test, target_os = "macos"))]
mod map_exec_tests {
    use super::{SANDBOX_EXEC, SandboxSpec, profile};
    use crate::script_library::skua::HelperCommand;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CHILD_ENV: &str = "BQ_MAP_EXEC_CHILD";
    /// The child's exit code when the library did not load.
    const REFUSED: i32 = 3;

    /// Does nothing in a normal test run. In the child it loads the library named by
    /// `CHILD_ENV` and exits 0 when that worked, `REFUSED` (with dyld's reason) when not.
    #[test]
    fn map_exec_child() {
        let Some(path) = std::env::var_os(CHILD_ENV) else {
            return;
        };
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_bytes()).unwrap_or_else(|_| std::process::exit(4));
        let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW) };
        if handle.is_null() {
            let why = unsafe { std::ffi::CStr::from_ptr(libc::dlerror()) };
            eprintln!("dlopen: {}", why.to_string_lossy());
            std::process::exit(REFUSED);
        }
        std::process::exit(0);
    }

    /// A one-function library in `dir`.
    fn library(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let src = dir.join("native.c");
        std::fs::write(&src, "int native_probe(void) { return 7; }\n").unwrap();
        let out = dir.join("libnative.dylib");
        let status = Command::new("cc").arg("-dynamiclib").arg("-o").arg(&out).arg(&src).status().unwrap();
        assert!(status.success(), "cc could not build the test library");
        out
    }

    #[test]
    fn native_code_loads_only_from_the_system_and_the_helpers_own_folders() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("bq-mapexec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
        let install = root.join("install");
        let (scripts, run) = (root.join("scripts"), root.join("run"));
        let in_install = library(&install);
        let in_scripts = library(&scripts);
        let in_run = library(&run);
        let command = HelperCommand {
            program: exe.clone(),
            exec_allow: vec![exe.clone()],
            read_allow: vec![install],
            ..HelperCommand::default()
        };
        let text = profile(&SandboxSpec {
            command: &command,
            read_only: vec![scripts],
            read_write: vec![run],
            no_write: Vec::new(),
        })
        .unwrap();
        let load = |file: &Path| {
            Command::new(SANDBOX_EXEC)
                .arg("-p")
                .arg(&text)
                .arg(&exe)
                .args([
                    "--exact",
                    "control::helper_sandbox::map_exec_tests::map_exec_child",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env_clear()
                .env(CHILD_ENV, file)
                .output()
                .map(|o| (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned()))
                .unwrap()
        };
        // Its own install folder: loads (the bundled .NET runtime lives there).
        let (code, err) = load(&in_install);
        assert_eq!(code, Some(0), "the helper's own folder: {err}");
        // The scripts root (read only) and a run's folder (writable): refused, so a script can
        // never load native code it wrote or brought along.
        let (code, err) = load(&in_scripts);
        assert_eq!(code, Some(REFUSED), "the scripts root: {err}");
        let (code, err) = load(&in_run);
        assert_eq!(code, Some(REFUSED), "a run's folder: {err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// The folders themselves: a script writes inside them but cannot take one away, move it or put
/// a link where it was. The test binary stands in for the helper, as above.
#[cfg(all(test, target_os = "macos"))]
mod own_folder_tests {
    use super::{SANDBOX_EXEC, SandboxSpec, profile};
    use crate::script_library::skua::HelperCommand;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CHILD_ENV: &str = "BQ_OWN_FOLDER_CHILD";
    /// The child's exit code when the sandbox refused the change.
    const REFUSED: i32 = 3;

    fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
        let (a, b) = (c(a)?, c(b)?);
        // SAFETY: two NUL-terminated paths that live across the call.
        match unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }

    /// Ordinary work inside a folder: files and folders made, changed, moved and removed.
    fn ordinary(dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir(dir.join("new"))?;
        std::fs::write(dir.join("new/file"), "one")?;
        std::fs::write(dir.join("new/file"), "two")?;
        std::fs::rename(dir.join("new/file"), dir.join("new/moved"))?;
        std::fs::rename(dir.join("new"), dir.join("renamed"))?;
        std::os::unix::fs::symlink(dir.join("renamed/moved"), dir.join("renamed/link"))?;
        std::fs::remove_dir_all(dir.join("renamed"))
    }

    /// Does nothing in a normal test run. In the child it makes the change named by
    /// `CHILD_ENV` and exits 0 when that worked, `REFUSED` when the sandbox stopped it.
    #[test]
    fn own_folder_child() {
        let Ok(change) = std::env::var(CHILD_ENV) else {
            return;
        };
        let mut parts = change.split('\n');
        let (op, a, b) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let (a, b) = (Path::new(a), Path::new(b));
        let result = match op {
            "delete" => std::fs::remove_dir(a),
            "rename" => std::fs::rename(a, b),
            "swap" => swap(a, b),
            _ => ordinary(a),
        };
        match result {
            Ok(()) => std::process::exit(0),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => std::process::exit(REFUSED),
            Err(e) => {
                eprintln!("{op}: {e}");
                std::process::exit(4);
            }
        }
    }

    /// A fresh tree: `own/data` (with `mid/kept` inside, never written), `own/home` and `own/src`.
    struct Tree {
        root: PathBuf,
        data: PathBuf,
        home: PathBuf,
        src: PathBuf,
    }

    impl Tree {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("bq-ownfolder-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let (data, home, src) = (root.join("own/data"), root.join("own/home"), root.join("own/src"));
            for d in [&data.join("mid/kept"), &home, &src] {
                std::fs::create_dir_all(d).unwrap();
            }
            Self { root, data, home, src }
        }

        fn profile(&self, command: &HelperCommand) -> Result<String, String> {
            profile(&SandboxSpec {
                command,
                read_only: vec![self.src.clone()],
                read_write: vec![self.data.clone(), self.home.clone()],
                no_write: vec![self.data.join("mid/kept")],
            })
        }

        /// The exit code of the change, made under this tree's profile.
        fn under(&self, op: &str, a: &Path, b: &Path) -> Option<i32> {
            let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
            let command = HelperCommand {
                program: exe.clone(),
                exec_allow: vec![exe.clone()],
                ..HelperCommand::default()
            };
            let out = Command::new(SANDBOX_EXEC)
                .arg("-p")
                .arg(self.profile(&command).unwrap())
                .arg(&exe)
                .args([
                    "--exact",
                    "control::helper_sandbox::own_folder_tests::own_folder_child",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env_clear()
                .env(CHILD_ENV, format!("{op}\n{}\n{}", a.display(), b.display()))
                .output()
                .unwrap();
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            out.status.code()
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_writable_folder_cannot_be_deleted() {
        let t = Tree::new("delete");
        assert_eq!(t.under("delete", &t.home, &t.home), Some(REFUSED));
        assert!(t.home.is_dir());
    }

    #[test]
    fn a_writable_folder_cannot_be_renamed() {
        let t = Tree::new("rename");
        assert_eq!(t.under("rename", &t.home, &t.data.join("taken")), Some(REFUSED));
        assert!(t.home.is_dir());
    }

    #[test]
    fn a_writable_folder_cannot_be_swapped_for_a_link() {
        let t = Tree::new("swap");
        let link = t.data.join("link");
        std::os::unix::fs::symlink(&t.root, &link).unwrap();
        assert_eq!(t.under("swap", &link, &t.home), Some(REFUSED));
        assert!(!std::fs::symlink_metadata(&t.home).unwrap().file_type().is_symlink());
    }

    #[test]
    fn a_folder_above_a_protected_one_cannot_be_moved() {
        let t = Tree::new("between");
        let mid = t.data.join("mid");
        assert_eq!(t.under("rename", &mid, &t.data.join("elsewhere")), Some(REFUSED));
        assert!(mid.join("kept").is_dir());
    }

    #[test]
    fn ordinary_work_inside_the_folders_still_works() {
        let t = Tree::new("ordinary");
        for dir in [&t.data, &t.home, &t.data.join("mid")] {
            assert_eq!(t.under("ordinary", dir, dir), Some(0), "{}", dir.display());
        }
    }

    #[test]
    fn a_link_where_a_folder_should_be_refuses_the_start() {
        let command = HelperCommand { exec_allow: vec![PathBuf::from("/usr/bin/true")], ..HelperCommand::default() };
        // The folder itself.
        let t = Tree::new("linked");
        std::fs::remove_dir(&t.home).unwrap();
        std::os::unix::fs::symlink(&t.root, &t.home).unwrap();
        let why = t.profile(&command).unwrap_err();
        assert!(why.contains("is a link"), "{why}");
        // A folder between a writable one and a protected one.
        let t = Tree::new("linked-mid");
        std::fs::remove_dir_all(t.data.join("mid")).unwrap();
        std::os::unix::fs::symlink(&t.home, t.data.join("mid")).unwrap();
        let why = t.profile(&command).unwrap_err();
        assert!(why.contains("is a link"), "{why}");
    }
}
