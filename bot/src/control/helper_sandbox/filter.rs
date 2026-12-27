//! x86-64 only. Unlisted calls return EPERM. glibc needs ENOSYS for clone3
//! to fall back to clone, whose flags the kernel filter can actually see.
use libc::*;
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen::Qword, SeccompCmpOp::Eq, SeccompCondition, SeccompFilter, SeccompRule,
    TargetArch,
};
use std::collections::BTreeMap;

pub(super) fn install() -> Result<(), Box<dyn std::error::Error>> {
    seccompiler::apply_filter(&compile()?)?;
    Ok(())
}

fn compile() -> Result<BpfProgram, Box<dyn std::error::Error>> {
    let mut rules = BTreeMap::new();
    for nr in [
        // Dynamic loader and JIT. Landlock checks executable and file access. The runner takes
        // execve away again (Sandbox.cs, StopStartingPrograms) before any script code runs.
        SYS_execve,
        SYS_arch_prctl,
        SYS_brk,
        SYS_mmap,
        SYS_munmap,
        SYS_mremap,
        SYS_mprotect,
        SYS_madvise,
        SYS_memfd_create,
        SYS_membarrier,
        // Assembly discovery, sources, regular file I/O and atomic cache writes.
        SYS_openat,
        SYS_openat2,
        SYS_close,
        SYS_read,
        SYS_write,
        SYS_readv,
        SYS_writev,
        SYS_pread64,
        SYS_pwrite64,
        SYS_lseek,
        SYS_ftruncate,
        SYS_fsync,
        SYS_fdatasync,
        SYS_chdir,
        SYS_getcwd,
        SYS_getdents64,
        SYS_readlink,
        SYS_readlinkat,
        SYS_access,
        SYS_faccessat,
        SYS_fstat,
        SYS_newfstatat,
        // Microsoft's own .NET build still asks through these two. They tell no more than newfstatat.
        SYS_stat,
        SYS_lstat,
        SYS_statx,
        SYS_statfs,
        SYS_fstatfs,
        SYS_mkdir,
        SYS_mkdirat,
        SYS_unlink,
        SYS_unlinkat,
        SYS_rmdir,
        SYS_renameat,
        SYS_renameat2,
        // Runtime identity, GC sizing, entropy, timers and worker scheduling.
        SYS_getpid,
        SYS_getppid,
        SYS_gettid,
        SYS_getuid,
        SYS_geteuid,
        SYS_getgid,
        SYS_getegid,
        SYS_uname,
        SYS_sysinfo,
        SYS_getrandom,
        SYS_clock_gettime,
        SYS_gettimeofday,
        SYS_nanosleep,
        SYS_clock_nanosleep,
        SYS_sched_yield,
        SYS_getrusage,
        SYS_sched_get_priority_max,
        SYS_sched_get_priority_min,
        // Thread startup, synchronization, exceptions and shutdown.
        SYS_set_tid_address,
        SYS_set_robust_list,
        SYS_rseq,
        SYS_futex,
        SYS_sigaltstack,
        SYS_rt_sigaction,
        SYS_rt_sigprocmask,
        SYS_rt_sigreturn,
        SYS_exit,
        SYS_exit_group,
        // Managed stream polling and runtime wakeups.
        SYS_pipe2,
        SYS_poll,
        SYS_ppoll,
        SYS_epoll_create1,
        SYS_epoll_ctl,
        SYS_epoll_wait,
        SYS_epoll_pwait,
        SYS_eventfd2,
    ] {
        rules.insert(nr, Vec::new());
    }
    let mut allow = |nr, args: &[(u8, u64)]| -> Result<(), Box<dyn std::error::Error>> {
        let conditions = args
            .iter()
            .map(|&(i, v)| SeccompCondition::new(i, Qword, Eq, v))
            .collect::<Result<Vec<_>, _>>()?;
        rules.entry(nr).or_default().push(SeccompRule::new(conditions)?);
        Ok(())
    };
    // Only the pthread flag combination, never a process or namespace.
    let flags = CLONE_VM
        | CLONE_FS
        | CLONE_FILES
        | CLONE_SIGHAND
        | CLONE_THREAD
        | CLONE_SYSVSEM
        | CLONE_SETTLS
        | CLONE_PARENT_SETTID
        | CLONE_CHILD_CLEARTID;
    allow(SYS_clone, &[(0, flags as u64)])?;
    allow(SYS_tgkill, &[(0, std::process::id().into())])?;
    allow(SYS_prlimit64, &[(0, 0), (2, 0)])?;
    allow(SYS_sched_getaffinity, &[(0, 0)])?;
    for op in [
        PR_GET_NAME,
        PR_SET_NAME,
        PR_GET_NO_NEW_PRIVS,
        PR_GET_SECCOMP,
        PR_GET_PDEATHSIG,
    ] {
        allow(SYS_prctl, &[(0, op as u64)])?;
    }
    // SECCOMP_SET_MODE_FILTER with TSYNC and no other flag: it can only take more calls away.
    allow(SYS_seccomp, &[(0, 1), (1, 1)])?;
    // Descriptor bookkeeping, no ownership, leases or notification requests.
    for op in [F_GETFD, F_SETFD, F_GETFL, F_SETFL, F_DUPFD_CLOEXEC] {
        allow(SYS_fcntl, &[(1, op as u64)])?;
    }
    for op in [FIOCLEX, FIONBIO, FIONREAD] {
        allow(SYS_ioctl, &[(1, op)])?;
    }
    // The only socket supplied by the app is the connected control stream.
    for opt in [SO_RCVTIMEO, SO_SNDTIMEO] {
        allow(SYS_setsockopt, &[(0, 3), (1, SOL_SOCKET as u64), (2, opt as u64)])?;
    }
    for nr in [SYS_recvfrom, SYS_sendto] {
        allow(nr, &[(0, 3), (4, 0)])?;
    }
    for nr in [
        SYS_recvmsg,
        SYS_getsockopt,
        SYS_getsockname,
        SYS_getpeername,
        SYS_shutdown,
    ] {
        allow(nr, &[(0, 3)])?;
    }

    let mut code: BpfProgram = SeccompFilter::new(
        rules,
        SeccompAction::Errno(EPERM as u32),
        SeccompAction::Allow,
        TargetArch::x86_64,
    )?
    .try_into()?;
    // seccomp_data.arch (offset 4), nr (offset 0). Reject compat and x32
    // before any matching, including the clone3 fallback.
    let ins = |code, jt, jf, k| seccompiler::sock_filter { code, jt, jf, k };
    code.splice(
        0..0,
        [
            ins(0x20, 0, 0, 4),
            ins(0x15, 1, 0, 0xc000003e),
            ins(6, 0, 0, SECCOMP_RET_KILL_PROCESS),
            ins(0x20, 0, 0, 0),
            ins(0x35, 0, 1, 0x40000000),
            ins(6, 0, 0, SECCOMP_RET_KILL_PROCESS),
            ins(0x15, 0, 1, SYS_clone3 as u32),
            ins(6, 0, 0, SECCOMP_RET_ERRNO | ENOSYS as u32),
        ],
    );
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evaluate the actual generated instructions on synthetic seccomp_data.
    // This checks our filter independently of any policy on the test host.
    fn verdict(code: &BpfProgram, arch: u32, nr: i64, arg: u64) -> u32 {
        let mut data = [0u32; 16];
        data[0] = nr as u32;
        data[1] = arch;
        data[4] = arg as u32;
        data[5] = (arg >> 32) as u32;
        let (mut pc, mut a) = (0, 0);
        loop {
            let ins = &code[pc];
            pc += 1;
            let yes = match ins.code {
                0x20 => {
                    a = data[ins.k as usize / 4];
                    continue;
                }
                0x05 => {
                    pc += ins.k as usize;
                    continue;
                }
                0x15 => a == ins.k,
                0x35 => a >= ins.k,
                0x06 => return ins.k,
                _ => panic!("unreviewed BPF instruction {}", ins.code),
            };
            pc += usize::from(if yes { ins.jt } else { ins.jf });
        }
    }

    #[test]
    fn compiled_policy_denies_unlisted_operations() {
        let code = compile().unwrap();
        let check = |nr, arg| verdict(&code, 0xc000003e, nr, arg);
        let denied = SECCOMP_RET_ERRNO | EPERM as u32;
        for nr in [
            SYS_fork,
            SYS_vfork,
            SYS_clone,
            SYS_socket,
            SYS_socketpair,
            SYS_connect,
            SYS_bind,
            SYS_kill,
            SYS_tkill,
            SYS_setpgid,
            SYS_setsid,
            SYS_ptrace,
            SYS_process_vm_readv,
            SYS_process_vm_writev,
            SYS_unshare,
            SYS_setns,
            SYS_mount,
            SYS_keyctl,
            SYS_io_uring_setup,
            SYS_shmget,
            SYS_shmat,
            SYS_inotify_init1,
            SYS_fanotify_init,
            SYS_chmod,
            SYS_fchmod,
            SYS_fchmodat,
            SYS_chown,
            SYS_setxattr,
            SYS_removexattr,
            SYS_utimensat,
            SYS_bpf,
            SYS_seccomp,
            i64::from(9999),
        ] {
            assert_eq!(check(nr, 0), denied, "syscall {nr}");
        }
        assert_eq!(check(SYS_clone3, 0), SECCOMP_RET_ERRNO | ENOSYS as u32);
        assert_eq!(check(SYS_tgkill, 0), denied);
        assert_eq!(check(SYS_tgkill, std::process::id().into()), SECCOMP_RET_ALLOW);
        assert_eq!(check(SYS_prctl, PR_SET_PDEATHSIG as u64), denied);
        for nr in [SYS_read, SYS_stat, SYS_lstat, SYS_newfstatat] {
            assert_eq!(check(nr, 0), SECCOMP_RET_ALLOW, "syscall {nr}");
        }
        assert_eq!(check(SYS_mknod, 0), denied);
        assert_eq!(check(0x40000000, 0), SECCOMP_RET_KILL_PROCESS);
        assert_eq!(verdict(&code, 0x40000003, 0, 0), SECCOMP_RET_KILL_PROCESS);
    }
}
