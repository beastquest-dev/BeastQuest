//! BeastQuest: who holds a TCP socket on this Mac. Two questions, each asked again before every
//! connection that depends on it, never answered once at launch:
//!
//! - [`peer_is_this_process`]: is the client end of a connection to the proxy relay a socket
//!   this process holds? The relay serves BeastQuest only; a connection from any other program
//!   is dropped before anything reaches the proxy.
//! - [`listener_owner`]: who runs the socket listening at the proxy's address? A login nobody
//!   watches only goes through a proxy run by this Mac user (or one that asks for a username and
//!   password), so another user of this Mac can't stand in for it.
//!
//! How, as settled against the platform API (20261221, macOS 27):
//!
//! - TCP has no peer credential on macOS: `LOCAL_PEERCRED`, `LOCAL_PEERPID` and `LOCAL_PEEREPID`
//!   answer for Unix sockets only. A loopback connection is one four-tuple, though, and the
//!   kernel never lets two live connections share one. So the client end of a relay connection
//!   is held by this process exactly when one of this process's own sockets has the peer's
//!   address as its local address and the relay's address as its remote one. The descriptor list
//!   comes from libproc (`proc_pidinfo(PROC_PIDLISTFDS)`, sockets only) on macOS and from
//!   `/proc/self/fd` on Linux; each socket's two addresses from `getsockname` and `getpeername`.
//! - The listener: on macOS, libproc's descriptor list and socket details
//!   (`PROC_PIDFDSOCKETINFO`) of every program this process may inspect, with each program's
//!   user (`PROC_PIDT_SHORTBSDINFO`). Only this user's programs can be inspected (every user's
//!   when running as root), so another user's listener is not seen: it reads as "nothing of
//!   yours listens there", which is never trusted either. The kernel's own TCP list
//!   (`sysctl net.inet.tcp.pcblist64`, `pcblist_n`) was tried first and lists only the calling
//!   process's sockets on this macOS, so it can't answer. On Linux, `/proc/net/tcp` and
//!   `/proc/net/tcp6` list every user's sockets with their owner.
//!
//! Fail closed: anything that can't be read, or doesn't look as expected, is an error or
//! [`ListenerOwner::Unknown`], and neither is ever trusted.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Who holds the socket listening at an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListenerOwner {
    /// Every socket on this Mac that could take a connection to the address belongs to this
    /// Mac user.
    SameUser,
    /// A socket that could take a connection to the address belongs to another user (the
    /// numeric user id).
    OtherUser(u32),
    /// Nothing this Mac user runs listens at the address: a proxy on another machine, one that
    /// is not running, or (on macOS, where another user's programs can't be inspected) one
    /// another user runs.
    NoListener,
    /// The owner could not be found out (the reason, in plain words). Never trusted.
    Unknown(String),
}

impl ListenerOwner {
    pub fn is_same_user(&self) -> bool {
        matches!(self, Self::SameUser)
    }
}

/// One TCP socket on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TcpEntry {
    pub listening: bool,
    pub port: u16,
    /// The local IPv4 address when the socket takes IPv4 (unspecified: every address).
    pub v4: Option<Ipv4Addr>,
    /// The local IPv6 address when the socket takes IPv6 (unspecified: every address).
    pub v6: Option<Ipv6Addr>,
    /// The user that owns the socket.
    pub uid: u32,
}

/// Who holds the socket listening at `addr`, found out now.
pub fn listener_owner(addr: SocketAddr) -> ListenerOwner {
    match platform::tcp_table() {
        Ok(table) => owner_in(&table, addr, platform::effective_uid()),
        Err(e) => ListenerOwner::Unknown(e),
    }
}

/// The TCP sockets this process can see now: on macOS the listening sockets of every program
/// it may inspect, on Linux every socket of every user.
pub fn tcp_table() -> Result<Vec<TcpEntry>, String> {
    platform::tcp_table()
}

/// The user this process runs as.
pub fn effective_uid() -> u32 {
    platform::effective_uid()
}

/// The decision behind [`listener_owner`], for a given table and user `me`: every listening
/// socket that could take a connection to `addr` (bound to that address, or to every address
/// of its family) must belong to `me`. A wildcard socket of another user counts against the
/// route even where the kernel would prefer a more exact one: being wrong that way only refuses.
pub fn owner_in(table: &[TcpEntry], addr: SocketAddr, me: u32) -> ListenerOwner {
    let ip = canonical_ip(addr.ip());
    let mut found = false;
    for entry in table.iter().filter(|e| e.listening && e.port == addr.port()) {
        let takes = match ip {
            IpAddr::V4(want) => entry.v4.is_some_and(|bound| bound == want || bound.is_unspecified()),
            IpAddr::V6(want) => entry.v6.is_some_and(|bound| bound == want || bound.is_unspecified()),
        };
        if !takes {
            continue;
        }
        if entry.uid != me {
            return ListenerOwner::OtherUser(entry.uid);
        }
        found = true;
    }
    if found { ListenerOwner::SameUser } else { ListenerOwner::NoListener }
}

/// One listening socket of a program, before the program's user is attached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listening {
    pub port: u16,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

/// The macOS table, from the programs `pids` on this machine: `uid_of` says who runs a program
/// (`None`: it has ended), `listeners_of` lists its listening sockets (`Ok(None)`: it may not be
/// inspected, or has ended; `Err`: its details could not be read as expected). Every entry
/// carries the user of the program that holds it, and another user's program is not opened
/// unless `me` is root (macOS refuses it anyway), so another user's listener never reads as
/// `me`'s: it is left out, which [`owner_in`] reads as "nothing of yours listens there". Fails
/// when no program at all could be inspected.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn table_of_programs(
    me: u32,
    pids: &[i32],
    uid_of: impl Fn(i32) -> Option<u32>,
    listeners_of: impl Fn(i32) -> Result<Option<Vec<Listening>>, String>,
) -> Result<Vec<TcpEntry>, String> {
    let mut out = Vec::new();
    let mut inspected = 0usize;
    for &pid in pids {
        let Some(uid) = uid_of(pid) else { continue };
        if uid != me && me != 0 {
            continue;
        }
        let Some(listening) = listeners_of(pid)? else { continue };
        inspected += 1;
        out.extend(listening.into_iter().map(|l| TcpEntry {
            listening: true,
            port: l.port,
            v4: l.v4,
            v6: l.v6,
            uid,
        }));
    }
    if inspected == 0 {
        return Err("no program on this Mac could be inspected".into());
    }
    Ok(out)
}

/// Whether the client end of a connection the relay accepted from `peer`, on the relay's
/// address `relay`, is a socket this process holds. `Err` when this process's sockets can't be
/// listed; the caller treats that as "not ours".
pub fn peer_is_this_process(peer: SocketAddr, relay: SocketAddr) -> Result<bool, String> {
    let (peer, relay) = (canonical(peer), canonical(relay));
    for fd in platform::socket_fds()? {
        if platform::socket_addr(fd, false) == Some(peer) && platform::socket_addr(fd, true) == Some(relay) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// An IPv4 address written as IPv6 (`::ffff:a.b.c.d`) is the IPv4 address.
fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

fn canonical(addr: SocketAddr) -> SocketAddr {
    SocketAddr::new(canonical_ip(addr.ip()), addr.port())
}

/// One line of `/proc/net/tcp` or `/proc/net/tcp6`, or `None` for the header and anything that
/// doesn't parse. Linux prints each 32-bit word of an address as the hexadecimal of its value
/// in this machine's byte order, so `to_ne_bytes` gives back the address bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_net_tcp_line(line: &str, v6: bool) -> Option<TcpEntry> {
    const LISTEN: u8 = 0x0A;
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 8 || !fields[0].ends_with(':') {
        return None;
    }
    let (addr, port) = fields[1].split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let state = u8::from_str_radix(fields[3], 16).ok()?;
    let uid: u32 = fields[7].parse().ok()?;
    let word = |hex: &str| u32::from_str_radix(hex, 16).ok().map(u32::to_ne_bytes);
    let (v4, v6) = if v6 {
        if addr.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (i, chunk) in bytes.chunks_mut(4).enumerate() {
            chunk.copy_from_slice(&word(&addr[i * 8..i * 8 + 8])?);
        }
        let ip = Ipv6Addr::from(bytes);
        match ip.to_ipv4_mapped() {
            Some(mapped) => (Some(mapped), None),
            // A wildcard IPv6 socket may take IPv4 too (unless it is IPv6-only, which this
            // table doesn't show): count it for both.
            None if ip.is_unspecified() => (Some(Ipv4Addr::UNSPECIFIED), Some(ip)),
            None => (None, Some(ip)),
        }
    } else {
        if addr.len() != 8 {
            return None;
        }
        (Some(Ipv4Addr::from(word(addr)?)), None)
    };
    Some(TcpEntry {
        listening: state == LISTEN,
        port,
        v4,
        v6,
        uid,
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod sockaddr {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    /// A descriptor's local (`remote` false) or remote address, when it is an IP socket.
    pub fn socket_addr(fd: i32, remote: bool) -> Option<SocketAddr> {
        // SAFETY: getsockname and getpeername write at most `len` bytes into a zeroed
        // sockaddr_storage, which is large enough for every address family.
        unsafe {
            let mut storage: libc::sockaddr_storage = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            let ptr = &mut storage as *mut libc::sockaddr_storage as *mut libc::sockaddr;
            let rc = if remote { libc::getpeername(fd, ptr, &mut len) } else { libc::getsockname(fd, ptr, &mut len) };
            if rc != 0 {
                return None;
            }
            let addr = match i32::from(storage.ss_family) {
                libc::AF_INET => {
                    let sin = &*(ptr as *const libc::sockaddr_in);
                    SocketAddr::new(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).into(), u16::from_be(sin.sin_port))
                }
                libc::AF_INET6 => {
                    let sin6 = &*(ptr as *const libc::sockaddr_in6);
                    SocketAddr::new(Ipv6Addr::from(sin6.sin6_addr.s6_addr).into(), u16::from_be(sin6.sin6_port))
                }
                _ => return None,
            };
            Some(super::canonical(addr))
        }
    }

    pub fn effective_uid() -> u32 {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    pub use super::sockaddr::{effective_uid, socket_addr};
    use super::{Listening, TcpEntry};
    use std::net::{Ipv4Addr, Ipv6Addr};

    // From the macOS SDK's <sys/proc_info.h> (natural alignment, not packed). The kernel says
    // how many bytes it wrote for a socket, so a layout that ever stops matching is caught and
    // the answer is "could not tell".

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct ProcFileinfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: i64,
        fi_type: i32,
        fi_guardflags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct VinfoStat {
        vst_dev: u32,
        vst_mode: u16,
        vst_nlink: u16,
        vst_ino: u64,
        vst_uid: u32,
        vst_gid: u32,
        /// atime, atimensec, mtime, mtimensec, ctime, ctimensec, birthtime, birthtimensec.
        vst_times: [i64; 8],
        vst_size: i64,
        vst_blocks: i64,
        vst_blksize: i32,
        vst_flags: u32,
        vst_gen: u32,
        vst_rdev: u32,
        vst_qspare: [i64; 2],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct SockbufInfo {
        sbi_cc: u32,
        sbi_hiwat: u32,
        sbi_mbcnt: u32,
        sbi_mbmax: u32,
        sbi_lowat: u32,
        sbi_flags: i16,
        sbi_timeo: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct InSockinfoV6 {
        in6_hlim: u8,
        in6_cksum: i32,
        in6_ifindex: u16,
        in6_hops: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct InSockinfo {
        /// The ports, in network byte order, in an `int`.
        insi_fport: i32,
        insi_lport: i32,
        insi_gencnt: u64,
        insi_flags: u32,
        insi_flow: u32,
        insi_vflag: u8,
        insi_ip_ttl: u8,
        rfu_1: u32,
        /// `union { struct in4in6_addr; struct in6_addr; }`: 16 bytes, 4-byte aligned. The
        /// IPv4 address is the last word.
        insi_faddr: [u32; 4],
        insi_laddr: [u32; 4],
        /// `struct { u_char in4_tos; }`
        insi_v4: u8,
        insi_v6: InSockinfoV6,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct TcpSockinfo {
        tcpsi_ini: InSockinfo,
        tcpsi_state: i32,
        tcpsi_timer: [i32; 4],
        tcpsi_mss: i32,
        tcpsi_flags: u32,
        rfu_1: u32,
        tcpsi_tp: u64,
    }

    /// `soi_proto`: the largest member is `struct un_sockinfo` (two handles and two 255-byte
    /// addresses, 526 bytes), 8-byte aligned.
    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    union SoiProto {
        pri_tcp: TcpSockinfo,
        pri_un: [u8; 526],
        align: [u64; 0],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct SocketInfo {
        soi_stat: VinfoStat,
        soi_so: u64,
        soi_pcb: u64,
        soi_type: i32,
        soi_protocol: i32,
        soi_family: i32,
        soi_options: i16,
        soi_linger: i16,
        soi_state: i16,
        soi_qlen: i16,
        soi_incqlen: i16,
        soi_qlimit: i16,
        soi_timeo: i16,
        soi_error: u16,
        soi_oobmark: u32,
        soi_rcv: SockbufInfo,
        soi_snd: SockbufInfo,
        soi_kind: i32,
        rfu_1: u32,
        soi_proto: SoiProto,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct SocketFdinfo {
        pfi: ProcFileinfo,
        psi: SocketInfo,
    }

    /// `PROC_PIDFDSOCKETINFO`, `SOCKINFO_TCP`, `TSI_S_LISTEN`, `INI_IPV4` and `INI_IPV6` in
    /// <sys/proc_info.h>.
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    /// `PROC_ALL_PIDS` in <sys/proc_info.h>.
    const PROC_ALL_PIDS: u32 = 1;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;
    const INI_IPV4: u8 = 0x1;
    const INI_IPV6: u8 = 0x2;

    /// This process's socket descriptors, from libproc.
    pub fn socket_fds() -> Result<Vec<i32>, String> {
        // SAFETY: getpid has no preconditions.
        socket_fds_of(unsafe { libc::getpid() })
            .map_err(|e| format!("could not list this program's connections ({e})"))
    }

    /// A process's socket descriptors. Fails for a process this one may not inspect (another
    /// user's, unless this one runs as root) and for one that has ended.
    fn socket_fds_of(pid: libc::pid_t) -> Result<Vec<i32>, std::io::Error> {
        let entry = std::mem::size_of::<libc::proc_fdinfo>();
        let mut room = 256usize;
        loop {
            let mut buf: Vec<libc::proc_fdinfo> = Vec::with_capacity(room);
            let bytes = (room * entry) as libc::c_int;
            // SAFETY: the buffer has room for `room` entries, which is `bytes` bytes, and
            // proc_pidinfo writes at most that many.
            let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, buf.as_mut_ptr().cast(), bytes) };
            if got <= 0 {
                let e = std::io::Error::last_os_error();
                return Err(if got == 0 && e.raw_os_error() == Some(0) { std::io::Error::other("no descriptors") } else { e });
            }
            let count = got as usize / entry;
            // A full buffer may have been cut short: try again with more room.
            if count >= room {
                room *= 2;
                if room > 1 << 20 {
                    return Err(std::io::Error::other("too many open files"));
                }
                continue;
            }
            // SAFETY: proc_pidinfo initialised the first `count` entries.
            unsafe { buf.set_len(count) };
            return Ok(buf
                .iter()
                .filter(|info| info.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
                .map(|info| info.proc_fd)
                .collect());
        }
    }

    /// Every process on this Mac, by id.
    fn all_pids() -> Result<Vec<libc::pid_t>, String> {
        let failed = || format!("could not list the programs on this Mac ({})", std::io::Error::last_os_error());
        // SAFETY: a size query: no buffer.
        let estimate = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
        if estimate <= 0 {
            return Err(failed());
        }
        // Room for programs started between the two calls.
        let room = estimate as usize / std::mem::size_of::<libc::pid_t>() + 256;
        let mut pids: Vec<libc::pid_t> = vec![0; room];
        let bytes = (room * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `pids` has `bytes` bytes and proc_listpids writes at most that many.
        let got = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), bytes) };
        if got <= 0 {
            return Err(failed());
        }
        pids.truncate(got as usize / std::mem::size_of::<libc::pid_t>());
        pids.retain(|&pid| pid > 0);
        Ok(pids)
    }

    /// The user a process runs as (its effective user id).
    pub(super) fn process_uid(pid: libc::pid_t) -> Option<u32> {
        // SAFETY: proc_bsdshortinfo is plain data; zeroed is a valid value.
        let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
        // SAFETY: `info` has `size` bytes and proc_pidinfo writes at most that many.
        let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, (&mut info as *mut libc::proc_bsdshortinfo).cast(), size) };
        (got == size).then_some(info.pbsi_uid)
    }

    /// A socket's details, or `Ok(None)` when it is gone (closed since it was listed).
    fn socket_info(pid: libc::pid_t, fd: i32) -> Result<Option<SocketFdinfo>, String> {
        // SAFETY: SocketFdinfo is plain data (integers and a union of integers); zeroed is valid.
        let mut info: SocketFdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<SocketFdinfo>() as libc::c_int;
        // SAFETY: `info` has `size` bytes and proc_pidfdinfo writes at most that many.
        let got = unsafe { libc::proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, (&mut info as *mut SocketFdinfo).cast(), size) };
        if got <= 0 {
            return Ok(None);
        }
        if got != size {
            return Err(format!("a connection's details look different than expected ({got} bytes, not {size})"));
        }
        Ok(Some(info))
    }

    /// The listening TCP sockets of every program this one may inspect: this user's (every
    /// user's when running as root). Another user's programs can't be opened, so their sockets
    /// are not in the list. The table itself is put together by [`super::table_of_programs`].
    pub fn tcp_table() -> Result<Vec<TcpEntry>, String> {
        super::table_of_programs(effective_uid(), &all_pids()?, process_uid, listeners_of)
    }

    /// A program's listening TCP sockets; `Ok(None)` when it may not be inspected (another
    /// user's, unless this one runs as root) or has ended.
    pub(super) fn listeners_of(pid: libc::pid_t) -> Result<Option<Vec<Listening>>, String> {
        let Ok(fds) = socket_fds_of(pid) else { return Ok(None) };
        let mut out = Vec::new();
        for fd in fds {
            let Some(info) = socket_info(pid, fd)? else { continue };
            let psi = info.psi;
            if psi.soi_kind != SOCKINFO_TCP {
                continue;
            }
            // SAFETY: `soi_kind` says the union holds `pri_tcp`.
            let tcp = unsafe { psi.soi_proto.pri_tcp };
            if tcp.tcpsi_state != TSI_S_LISTEN {
                continue;
            }
            out.push(listening(&tcp.tcpsi_ini));
        }
        Ok(Some(out))
    }

    fn listening(ini: &InSockinfo) -> Listening {
        let words = ini.insi_laddr;
        let mut bytes = [0u8; 16];
        for (i, w) in words.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_ne_bytes());
        }
        Listening {
            port: u16::from_be(ini.insi_lport as u16),
            v4: (ini.insi_vflag & INI_IPV4 != 0).then(|| Ipv4Addr::from(words[3].to_ne_bytes())),
            v6: (ini.insi_vflag & INI_IPV6 != 0).then(|| Ipv6Addr::from(bytes)),
        }
    }

    #[cfg(test)]
    pub(super) const LAYOUT: [(&str, usize, usize); 5] = [
        ("in_sockinfo", std::mem::size_of::<InSockinfo>(), 80),
        ("tcp_sockinfo", std::mem::size_of::<TcpSockinfo>(), 120),
        ("socket_info.soi_proto", std::mem::offset_of!(SocketInfo, soi_proto), 240),
        ("socket_info", std::mem::size_of::<SocketInfo>(), 768),
        ("socket_fdinfo", std::mem::size_of::<SocketFdinfo>(), 792),
    ];
}

#[cfg(target_os = "linux")]
mod platform {
    pub use super::sockaddr::{effective_uid, socket_addr};
    use super::TcpEntry;

    /// This process's descriptors (sockets and others; `socket_addr` skips the others).
    pub fn socket_fds() -> Result<Vec<i32>, String> {
        let dir = std::fs::read_dir("/proc/self/fd").map_err(|e| format!("could not list this program's connections ({e})"))?;
        Ok(dir.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
    }

    /// The kernel's TCP table, every user's sockets included.
    pub fn tcp_table() -> Result<Vec<TcpEntry>, String> {
        let mut out = Vec::new();
        for (path, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                // A system without IPv6 has no tcp6 table.
                Err(e) if v6 && e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("could not read the connection table ({e})")),
            };
            out.extend(text.lines().skip(1).filter_map(|line| super::parse_proc_net_tcp_line(line, v6)));
        }
        Ok(out)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::TcpEntry;
    use std::net::SocketAddr;

    const UNSUPPORTED: &str = "this system can't tell which program holds a connection";

    pub fn socket_fds() -> Result<Vec<i32>, String> {
        Err(UNSUPPORTED.into())
    }

    pub fn socket_addr(_fd: i32, _remote: bool) -> Option<SocketAddr> {
        None
    }

    pub fn tcp_table() -> Result<Vec<TcpEntry>, String> {
        Err(UNSUPPORTED.into())
    }

    pub fn effective_uid() -> u32 {
        u32::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(port: u16, v4: Option<&str>, v6: Option<&str>, uid: u32) -> TcpEntry {
        TcpEntry {
            listening: true,
            port,
            v4: v4.map(|a| a.parse().unwrap()),
            v6: v6.map(|a| a.parse().unwrap()),
            uid,
        }
    }

    fn at(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    const ME: u32 = 501;

    #[test]
    fn a_listener_of_this_user_is_same_user() {
        let table = [entry(25345, Some("127.0.0.1"), None, ME), entry(80, Some("0.0.0.0"), None, 0)];
        assert_eq!(owner_in(&table, at("127.0.0.1:25345"), ME), ListenerOwner::SameUser);
        // Written as IPv6, the IPv4 address is the same address.
        assert_eq!(owner_in(&table, at("[::ffff:127.0.0.1]:25345"), ME), ListenerOwner::SameUser);
    }

    #[test]
    fn a_listener_of_another_user_or_none_is_never_same_user() {
        let theirs = [entry(25345, Some("127.0.0.1"), None, 502)];
        assert_eq!(owner_in(&theirs, at("127.0.0.1:25345"), ME), ListenerOwner::OtherUser(502));
        assert_eq!(owner_in(&theirs, at("127.0.0.1:25346"), ME), ListenerOwner::NoListener);
        assert_eq!(owner_in(&[], at("127.0.0.1:25345"), ME), ListenerOwner::NoListener);
        // Another address on the same port is a different listener.
        assert_eq!(owner_in(&theirs, at("127.0.0.2:25345"), ME), ListenerOwner::NoListener);
        // A socket that only connects (not listening) is not the route's listener.
        let client = [TcpEntry { listening: false, ..entry(25345, Some("127.0.0.1"), None, ME) }];
        assert_eq!(owner_in(&client, at("127.0.0.1:25345"), ME), ListenerOwner::NoListener);
        assert!(!ListenerOwner::Unknown("x".into()).is_same_user());
    }

    #[test]
    fn a_wildcard_listener_of_another_user_counts_against_the_route() {
        let table = [entry(25345, Some("127.0.0.1"), None, ME), entry(25345, Some("0.0.0.0"), Some("::"), 0)];
        assert_eq!(owner_in(&table, at("127.0.0.1:25345"), ME), ListenerOwner::OtherUser(0));
        assert_eq!(owner_in(&table, at("[::1]:25345"), ME), ListenerOwner::OtherUser(0));
        // An IPv6-only listener of another user can't take an IPv4 connection.
        let v6_only = [entry(25345, Some("127.0.0.1"), None, ME), entry(25345, None, Some("::"), 0)];
        assert_eq!(owner_in(&v6_only, at("127.0.0.1:25345"), ME), ListenerOwner::SameUser);
        assert_eq!(owner_in(&v6_only, at("[::1]:25345"), ME), ListenerOwner::OtherUser(0));
    }

    #[test]
    fn proc_net_tcp_lines_parse() {
        // Written as a little-endian Linux machine prints them; on a big-endian one the words
        // read the other way round, so the expected addresses are built the same way.
        let le = |b: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(b));
        let line = format!(
            "   0: {}:6301 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0 100 0 0 10 0",
            le([127, 0, 0, 1])
        );
        let got = parse_proc_net_tcp_line(&line, false).unwrap();
        assert_eq!(got, entry(0x6301, Some("127.0.0.1"), None, 1000));
        let established = line.replacen(" 0A ", " 01 ", 1);
        assert!(!parse_proc_net_tcp_line(&established, false).unwrap().listening);
        assert!(parse_proc_net_tcp_line("  sl  local_address rem_address   st tx_queue", false).is_none());
        assert!(parse_proc_net_tcp_line("   0: zz:6301 00000000:0000 0A 0:0 0:0 0 1000", false).is_none());

        let any6 = format!("{}{}{}{}", le([0; 4]), le([0; 4]), le([0; 4]), le([0; 4]));
        let line6 = format!("   1: {any6}:1F90 {any6}:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1");
        assert_eq!(parse_proc_net_tcp_line(&line6, true).unwrap(), entry(0x1F90, Some("0.0.0.0"), Some("::"), 0));
        let mapped = format!("{}{}{}{}", le([0; 4]), le([0; 4]), le([0, 0, 0xff, 0xff]), le([127, 0, 0, 1]));
        let line_mapped = format!("   2: {mapped}:1F90 {any6}:0000 0A 00000000:00000000 00:00000000 00000000   33        0 1 1");
        assert_eq!(parse_proc_net_tcp_line(&line_mapped, true).unwrap(), entry(0x1F90, Some("127.0.0.1"), None, 33));
    }

    fn listening(port: u16, v4: Option<&str>, v6: Option<&str>) -> Listening {
        Listening {
            port,
            v4: v4.map(|a| a.parse().unwrap()),
            v6: v6.map(|a| a.parse().unwrap()),
        }
    }

    /// Three programs, as macOS would show them to a program of user `me`: one of user 501
    /// listening on 127.0.0.1:25345, one of root on 127.0.0.1:25346, one of user 502 on every
    /// address at 25347. Only root may open another user's program.
    fn three_programs(me: u32) -> (Result<Vec<TcpEntry>, String>, Vec<i32>) {
        let opened = std::cell::RefCell::new(Vec::new());
        let uid_of = |pid: i32| match pid {
            10 => Some(501),
            20 => Some(0),
            30 => Some(502),
            _ => None,
        };
        let listeners_of = |pid: i32| -> Result<Option<Vec<Listening>>, String> {
            opened.borrow_mut().push(pid);
            if me != 0 && uid_of(pid) != Some(me) {
                return Ok(None);
            }
            Ok(Some(match pid {
                10 => vec![listening(25345, Some("127.0.0.1"), None)],
                20 => vec![listening(25346, Some("127.0.0.1"), None)],
                30 => vec![listening(25347, Some("0.0.0.0"), Some("::"))],
                _ => Vec::new(),
            }))
        };
        let table = table_of_programs(me, &[10, 20, 30, 40], uid_of, listeners_of);
        (table, opened.into_inner())
    }

    #[test]
    fn another_users_program_never_reads_as_this_users_listener() {
        // A program of user 501: root's and user 502's programs are never opened, and their
        // listeners read as nothing of 501's, never as 501's.
        let (table, opened) = three_programs(ME);
        let table = table.unwrap();
        assert_eq!(opened, vec![10], "only this user's programs are opened");
        assert_eq!(table, vec![entry(25345, Some("127.0.0.1"), None, ME)]);
        assert_eq!(owner_in(&table, at("127.0.0.1:25345"), ME), ListenerOwner::SameUser);
        assert_eq!(owner_in(&table, at("127.0.0.1:25346"), ME), ListenerOwner::NoListener);
        assert_eq!(owner_in(&table, at("127.0.0.1:25347"), ME), ListenerOwner::NoListener);

        // As root, every program is opened, and each listener carries its own program's user.
        let (table, opened) = three_programs(0);
        let table = table.unwrap();
        assert_eq!(opened, vec![10, 20, 30]);
        assert_eq!(owner_in(&table, at("127.0.0.1:25345"), 0), ListenerOwner::OtherUser(501));
        assert_eq!(owner_in(&table, at("127.0.0.1:25346"), 0), ListenerOwner::SameUser);
        assert_eq!(owner_in(&table, at("[::1]:25347"), 0), ListenerOwner::OtherUser(502));
    }

    #[test]
    fn a_table_nothing_could_be_read_for_is_an_error() {
        let none = table_of_programs(ME, &[10, 20], |_| Some(ME), |_| Ok(None));
        assert!(none.unwrap_err().contains("could be inspected"));
        let ended = table_of_programs(ME, &[10], |_| None, |_| panic!("an ended program is not opened"));
        assert!(ended.is_err());
        let odd = table_of_programs(ME, &[10], |_| Some(ME), |_| Err("details look different".into()));
        assert_eq!(odd.unwrap_err(), "details look different");
    }

    /// The real readers behind the macOS table: launchd (process 1) runs as root on every Mac,
    /// this test as its own user, and a program of another user can't be opened.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_readers_tell_users_apart() {
        let me = effective_uid();
        // SAFETY: getpid has no preconditions.
        let pid = unsafe { libc::getpid() };
        assert_eq!(platform::process_uid(pid), Some(me));
        assert_eq!(platform::process_uid(1), Some(0), "launchd runs as root");
        assert!(platform::listeners_of(pid).unwrap().is_some());
        if me != 0 {
            assert_eq!(platform::listeners_of(1), Ok(None), "root's programs can't be opened");
        }
    }

    /// Mac only: Linux reads `/proc` as text and has no libproc structures to line up with.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_libproc_layout_matches_the_sdk() {
        for (name, got, want) in platform::LAYOUT {
            assert_eq!(got, want, "{name}");
        }
    }
}
