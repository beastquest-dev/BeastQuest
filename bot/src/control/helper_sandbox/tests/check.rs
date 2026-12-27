//! Local host for the functional checks. No game, accounts or external services.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() {
    panic!("requires Linux x86-64");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() {
    use grimlite_bot::{control::helper_sandbox::*, script_library::skua::HelperCommand};
    use std::{
        io::{BufRead, BufReader, Write},
        os::{
            fd::AsRawFd,
            unix::{net::UnixStream, process::CommandExt},
        },
        path::Path,
        process::Command,
    };
    dispatch();
    available(Path::new(SANDBOX_EXEC)).unwrap();
    let root = std::env::current_dir().unwrap();
    let mode = std::env::args().nth(1).unwrap();
    let native = mode == "native";
    let compile = mode == "compile";
    let program = if native {
        root.join("probe")
    } else {
        // Ubuntu's and Microsoft's builds make different system calls: check both.
        let dotnet = std::env::var("BQ_TEST_DOTNET").unwrap_or("/usr/bin/dotnet".into());
        Path::new(&dotnet).canonicalize().unwrap()
    };
    let src = root.join("src");
    let cache = root.join("cache");
    let helper = HelperCommand {
        args: if native {
            vec![]
        } else {
            vec![root.join("helper/skua-runner.dll").into()]
        },
        exec_allow: vec![program.clone()],
        read_allow: if native {
            vec![]
        } else {
            vec![program.parent().unwrap().to_owned(), root.join("helper")]
        },
        program,
        env: vec![],
        allow_fork: false,
    };
    let mut spec = SandboxSpec {
        command: &helper,
        read_only: vec![src.clone()],
        read_write: vec![root.join("tmp")],
        no_write: vec![],
    };
    spec.no_write.push(root.join("tmp/protected"));
    assert!(profile(&spec).is_err());
    spec.no_write.clear();
    if compile {
        spec.read_write.push(cache.clone());
    } else {
        if mode != "cold" {
            spec.read_only.push(cache.clone());
        }
        if mode == "options" {
            spec.read_only.push(root.join("options"));
        } else {
            spec.read_write.push(root.join("options"));
        }
        spec.read_write.extend(["data", "work", "home"].map(|d| root.join(d)));
    }
    let mut cmd = Command::new(SANDBOX_EXEC);
    configure(&mut cmd, &profile(&spec).unwrap(), &helper).unwrap();
    cmd.env_clear()
        .env("SKUA_RUNNER_DEBUG", "1")
        .env("HOME", root.join(if compile { "tmp" } else { "home" }))
        .env("TMPDIR", root.join("tmp"))
        .env("LANG", "en_US.UTF-8")
        .env("DOTNET_EnableDiagnostics", "0")
        .env("BEASTQUEST_HOST_SANDBOX", "1")
        .current_dir(root.join(if compile { "tmp" } else { "work" }))
        .process_group(0);
    if native {
        assert!(cmd.arg(&root).status().unwrap().success());
        return;
    }
    if mode == "options" {
        cmd.arg("--options");
    }
    cmd.arg(src.join("Sample.cs"))
        .arg("--scripts-root")
        .arg(&src)
        .arg("--cache-dir")
        .arg(cache);
    if compile {
        assert!(cmd.arg("--compile-only").status().unwrap().success());
        return;
    }
    cmd.arg("--data-dir")
        .arg(root.join("data"))
        .arg("--options-dir")
        .arg(root.join("options"));
    if mode == "options" {
        assert!(cmd.status().unwrap().success());
        return;
    }
    let (mut host, child) = UnixStream::pair().unwrap();
    cmd.env("BEASTQUEST_CONTROL_FD", "3").env("BEASTQUEST_CONTROL_TAB", "1");
    let fd = child.as_raw_fd();
    // SAFETY: descriptor duplication only, like the app's control server.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut proc = cmd.spawn().unwrap();
    drop(child);
    let mut ran = false;
    for line in BufReader::new(host.try_clone().unwrap()).lines() {
        let line = line.unwrap();
        println!("{line}");
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
        if frame["t"] == "hello" {
            host.write_all(b"{\"t\":\"hello\",\"protocol\":1,\"server\":\"BeastQuest\",\"version\":\"1\",\"session\":1,\"role\":\"script\",\"caps\":[\"read\",\"act\",\"script\"],\"tab\":1,\"limits\":{\"max_in_flight\":8,\"max_frame_bytes\":1048576,\"default_timeout_ms\":15000,\"max_timeout_ms\":3600000}}\n").unwrap();
        } else if frame["t"] == "req" {
            writeln!(
                host,
                "{}",
                serde_json::json!({"t":"res","id":frame["id"],"ok":true,"value":{}})
            )
            .unwrap();
        } else if line.contains("sample ran") && !ran {
            ran = true;
            if mode == "crash" {
                // As when the app is killed: the helper must go with it. The script says who it is.
                std::fs::write(root.join("helper-pid"), proc.id().to_string()).unwrap();
                // SAFETY: ends this test host only.
                unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
            }
            if mode == "stop" {
                host.write_all(b"{\"t\":\"stop\",\"reason\":\"test\"}\n").unwrap();
            }
        }
    }
    let status = proc.wait().unwrap();
    assert_eq!(status.code(), Some(if mode == "stop" { 5 } else { 0 }));
    assert!(ran);
    println!("PASS {mode} {status}");
}
