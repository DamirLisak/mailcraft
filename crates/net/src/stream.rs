//! Connections: TCP with timeouts, optionally wrapped in TLS.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};

use crate::{NetError, Result};

pub(crate) mod binding;
pub(crate) mod trust;
pub use trust::Trusted;
pub(crate) use trust::system_verifier;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub const IO_TIMEOUT: Duration = Duration::from_secs(60);
/// Per-address budget when more candidates remain. With a black-holed IPv6 route each AAAA
/// record used to cost the full [`CONNECT_TIMEOUT`] before any A record was tried.
const SHORT_TRY: Duration = Duration::from_secs(3);

/// Set the first time an IPv4 address connects after an IPv6 one of the same host didn't.
static V4_LEADS: AtomicBool = AtomicBool::new(false);

/// A stream whose read timeout can change (IDLE waits in short slices); a write's bound set
/// beside it (an ask's deadline holds a request's writing too).
pub trait Timeouts {
    fn set_read_timeout(&mut self, t: Option<Duration>) -> io::Result<()>;
    /// Only what the ask's deadline needs; a plain stream's writing is left at its connect's
    /// setting ([`IO_TIMEOUT`]) when the ask stands on one. The default is the socket's, for
    /// the [`Stream`]s the ask stands on; a type with nothing under it refuses (a test
    /// stand-in's write is its own bound).
    fn set_write_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        let _ = t;
        Err(io::Error::other("no writing bound"))
    }
}

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, Ends>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

impl Timeouts for Stream {
    fn set_read_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.set_read_timeout(t),
            Stream::Tls(s) => s.sock.sock.set_read_timeout(t),
        }
    }
    fn set_write_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.set_write_timeout(t),
            Stream::Tls(s) => s.sock.sock.set_write_timeout(t),
        }
    }
}

impl Timeouts for TcpStream {
    fn set_read_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, t)
    }
    fn set_write_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        TcpStream::set_write_timeout(self, t)
    }
}

/// A socket read and written only up to `ends` (an ask's deadline — [`None`] is an ordinary
/// connection, nothing cut). rustls makes its own repeated blocking reads of the transport
/// inside one call of its own (`complete_io`'s loop), so the socket's timeout — armed once
/// with what the deadline had left — doesn't hold it: the deadline is checked before every
/// read and write here, whichever layer asks for it, and the socket's timeouts armed with
/// what's left each time. Past the hour is [`TimedOut`] (what Windows tells for an armed
/// timeout; Linux speaks of a read that didn't come and says it [`WouldBlock`], and both are
/// heard as the deadline met).
pub struct Ends {
    sock: TcpStream,
    ends: Option<Instant>,
}

impl Ends {
    fn arm(&self) -> io::Result<()> {
        match self.ends {
            Some(ends) => match ends.checked_duration_since(Instant::now()) {
                Some(left) => {
                    self.sock.set_read_timeout(Some(left))?;
                    self.sock.set_write_timeout(Some(left))
                }
                None => Err(io::Error::from(io::ErrorKind::TimedOut)),
            },
            None => Ok(()),
        }
    }
}

impl Read for Ends {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.arm()?;
        self.sock.read(buf)
    }
}

impl Write for Ends {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.arm()?;
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.arm()?;
        self.sock.flush()
    }
}

/// What every TLS connection trusts: the bundled Mozilla roots and the system's, less what the
/// system distrusts ([`trust`]).
fn tls_config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<std::result::Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG.get_or_init(|| trust::system_verifier().and_then(trust::client_config)).clone().map_err(NetError::Tls)
}

/// Interleave address families (RFC 8305 §4): sort by each address's rank among those of its
/// own family, ties going to the leading family, which is the resolver's first unless
/// `prefer_v4`. Order within a family is kept.
fn attempt_order(addrs: Vec<SocketAddr>, prefer_v4: bool) -> Vec<SocketAddr> {
    let lead_is_v6 = match addrs.first() {
        Some(a) => a.is_ipv6() && !prefer_v4,
        None => return addrs,
    };
    let mut count = [0usize; 2];
    let mut ranked: Vec<(usize, bool, SocketAddr)> = addrs
        .into_iter()
        .map(|a| {
            let fam = usize::from(a.is_ipv6());
            let rank = count[fam];
            count[fam] += 1;
            (rank, a.is_ipv6() != lead_is_v6, a)
        })
        .collect();
    ranked.sort_by_key(|(rank, trailing, _)| (*rank, *trailing));
    ranked.into_iter().map(|(_, _, a)| a).collect()
}

/// Open a TCP connection, trying each resolved address in turn.
pub fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    connect(host, port, false)
}

/// [`tcp`] to the internet only: never this computer, its network, or a link-local address,
/// whatever the name resolves to. For what a message makes MailCraft fetch (its pictures): a
/// picture address must not reach a router's or printer's web page, or a service on this
/// computer. Checked on the addresses connected to, so a name that resolves to one is refused.
pub fn tcp_public(host: &str, port: u16) -> Result<TcpStream> {
    connect(host, port, true)
}

/// Whether an address is on the public internet: not loopback, private (RFC 1918, IPv6 unique
/// local), link-local, shared (100.64/10), unspecified, multicast or broadcast; an IPv4 address
/// written as IPv6 is judged as itself.
pub fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let [first, second, third, _] = v4.octets();
            // What the standard library already knows how to recognise…
            let named = [
                v4.is_unspecified(),
                v4.is_loopback(),
                v4.is_private(),
                v4.is_link_local(),
                v4.is_broadcast(),
                v4.is_documentation(),
                v4.is_multicast(),
            ];
            // …and the blocks it doesn't: 0/8, shared 100.64/10, IETF 192.0.0/24, reserved 240/4.
            let shared = first == 100 && (second & 0xc0) == 0x40;
            let ietf = (first, second, third) == (192, 0, 0);
            !(named.contains(&true) || first == 0 || shared || ietf || first >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first & 0xffc0) == 0xfec0
                || first == 0x2001 && v6.segments()[1] == 0x0db8)
        }
    }
}

fn connect(host: &str, port: u16, public_only: bool) -> Result<TcpStream> {
    // A name that doesn't resolve is almost always a mistyped or guessed server name.
    let addrs = (host, port).to_socket_addrs().map_err(|e| {
        NetError::Io(io::Error::new(
            e.kind(),
            format!("no server called {host} could be found: check the server name in Server settings, and that this computer is online ({e})"),
        ))
    })?;
    Ok(candidates(host, port, public_only, addrs.take(64), None)?.0)
}

/// The addresses of a resolved name, connected to in their turn. The [`connect`] the mail
/// servers stand on gives each its usual budget; [`tcp_public_within`], a senders' icon ask's
/// own, cuts every attempt at `left` (the ask's deadline), and gives back what's left on the
/// connection's socket (never asked for again).
fn candidates(
    host: &str,
    port: u16,
    public_only: bool,
    addrs: impl Iterator<Item = SocketAddr>,
    at_most: Option<Duration>,
) -> Result<(TcpStream, Duration)> {
    let begun = Instant::now();
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"));
    let found: Vec<SocketAddr> = addrs.take(64).collect();
    let reachable: Vec<SocketAddr> = if public_only { found.iter().copied().filter(|a| is_public(a.ip())).collect() } else { found.clone() };
    if reachable.is_empty() && !found.is_empty() {
        return Err(NetError::Protocol(format!("{host} is on this computer or its network: only addresses on the internet are fetched")));
    }
    let candidates = attempt_order(reachable, V4_LEADS.load(Ordering::Relaxed));
    let mut v6_missed = false;
    let mut left = candidates.len();
    for a in &candidates {
        let overall = at_most.map(|l| l.saturating_sub(begun.elapsed()));
        if overall.is_some_and(|l| l.is_zero()) {
            return Err(NetError::Io(io::Error::from(io::ErrorKind::TimedOut)));
        }
        left -= 1;
        let budget = match overall {
            Some(l) => l.min(if left == 0 { CONNECT_TIMEOUT } else { SHORT_TRY }),
            None if left == 0 => CONNECT_TIMEOUT,
            None => SHORT_TRY,
        };
        match TcpStream::connect_timeout(a, budget) {
            Ok(s) => {
                if v6_missed && a.is_ipv4() {
                    V4_LEADS.store(true, Ordering::Relaxed);
                }
                let left = overall.unwrap_or(IO_TIMEOUT);
                s.set_read_timeout(Some(left))?;
                s.set_write_timeout(Some(left))?;
                let _ = s.set_nodelay(true);
                return Ok((s, left));
            }
            Err(e) => {
                v6_missed |= a.is_ipv6();
                last = e;
            }
        }
    }
    Err(NetError::Io(io::Error::new(last.kind(), format!("{host}:{port}: {last}"))))
}

/// [`tcp_public`] under one deadline: the ask's name resolved, every address tried, all of it
/// — the waiting on the addresses and the connecting alike — stands at `left` all told: what
/// the resolution spent is cut off the connecting's budget, so a name that took nearly the
/// whole of it cannot buy its addresses a fresh one. A resolver that never answers doesn't
/// hold the ask either: the resolution is waited on no longer than the deadline leaves (that
/// wait is in a thread of its own, which ends when the system's resolver does; asks are the
/// one thing that wait on it this way, a handful at most a run). What's left when the
/// connection is made is returned: the ask's reading and writing stand under the same
/// deadline still.
pub fn tcp_public_within(host: &str, port: u16, left: Duration) -> Result<(TcpStream, Duration)> {
    let named = format!("{host}\0{port}");
    wait_and_connect(
        host,
        port,
        left,
        move || {
            let Some((host, port)) = named.split_once('\0') else { return Err(io::Error::other("a name badly cut apart")) };
            let Ok(port) = port.parse::<u16>() else { return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{port}: no such port"))) };
            (host, port).to_socket_addrs().map(|a| a.collect())
        },
        |a: SocketAddr, budget| TcpStream::connect_timeout(&a, budget),
    )
}

/// [`tcp_public_within`]'s one budget: `resolve` (its own thread — a system resolver's wait
/// can't be cut) is waited on only as long as `left` gives it, and what it spent is cut off
/// what `connect` holds — the address's attempts never stand on the whole of `left` again,
/// and a resolution that took it all connects nothing. The tests hand their own `resolve` and
/// `connect` in, ones that can be made slow, and that say what budget they were granted.
fn wait_and_connect(
    host: &str,
    port: u16,
    left: Duration,
    resolve: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static,
    connect: impl Fn(SocketAddr, Duration) -> io::Result<TcpStream> + Send + Sync + 'static,
) -> Result<(TcpStream, Duration)> {
    let began = Instant::now();
    let past = || NetError::Io(io::Error::new(io::ErrorKind::TimedOut, format!("{host}: the ask's deadline passed waiting for its addresses")));
    let ends = began.checked_add(left).ok_or_else(|| NetError::Io(io::Error::new(io::ErrorKind::TimedOut, "a bound no instant can hold")))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("resolve".into()).spawn(move || {
        if let Ok(resolved) = resolve() {
            let _ = tx.send(resolved);
        }
    })?;
    let left = ends.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(past)?;
    let addrs = rx.recv_timeout(left).map_err(|_| past())?;
    let left = ends.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(past)?;
    candidates_with(host, port, addrs.into_iter(), Some(left), &connect, &Instant::now)
}

/// [`candidates`], the connection handed in: the tests' stand-in for
/// [`TcpStream::connect_timeout`], so the budgets the addresses are granted are the test's to
/// see (the deadline's arithmetic is proved on what the stand-in was given, not on a live
/// address's manners). Everything else — the order, the public-only rule, the per-address
/// shares of `at_most` — as [`candidates`] holds it (an ask's connect is the one caller, and
/// public-only; the mail servers' own keeps [`candidates`]). The clock is handed in beside
/// the connector: `now` says when the reading stands (the run's own clock for the real ask;
/// one the tests advance, so its arithmetic is theirs to place exactly).
fn candidates_with(
    host: &str,
    port: u16,
    addrs: impl Iterator<Item = SocketAddr>,
    at_most: Option<Duration>,
    connect: &(impl Fn(SocketAddr, Duration) -> io::Result<TcpStream> + Sync),
    now: &impl Fn() -> Instant,
) -> Result<(TcpStream, Duration)> {
    let found: Vec<SocketAddr> = addrs.take(64).collect();
    let reachable: Vec<SocketAddr> = found.iter().copied().filter(|a| is_public(a.ip())).collect();
    if reachable.is_empty() && !found.is_empty() {
        return Err(NetError::Protocol(format!("{host} is on this computer or its network: only addresses on the internet are fetched")));
    }
    let candidates = attempt_order(reachable, V4_LEADS.load(Ordering::Relaxed));
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"));
    let mut v6_missed = false;
    let mut left = candidates.len();
    let attempt = now();
    // The addresses share `at_most` all told: one absolute hour (`ends`), taken once at the
    // attempts' start, that every grant and the returned remainder are read against — what
    // the attempts before this one spent is gone from `ends - now` on its own, never
    // subtracted a second time from a share that already stood without it. A public helper's
    // caller can name any bound it likes: one no `Instant` can hold is no hour at all — the
    // ask ends before it begins, said as the timeout, never a panic on hostile input
    // (`checked_add`, not `+`).
    let ends = match at_most.map(|l| attempt.checked_add(l)) {
        Some(Some(ends)) => Some(ends),
        Some(None) => return Err(NetError::Io(io::Error::new(io::ErrorKind::TimedOut, "a bound no instant can hold"))),
        None => None,
    };
    let remaining = |ends: Option<Instant>| ends.map(|e| e.saturating_duration_since(now()));
    for a in &candidates {
        let overall = remaining(ends);
        if overall.is_some_and(|l| l.is_zero()) {
            return Err(NetError::Io(io::Error::from(io::ErrorKind::TimedOut)));
        }
        left -= 1;
        let budget = overall.unwrap_or(if left == 0 { CONNECT_TIMEOUT } else { SHORT_TRY });
        match connect(*a, budget.min(if left == 0 { CONNECT_TIMEOUT } else { SHORT_TRY })) {
            Ok(s) => {
                if v6_missed && a.is_ipv4() {
                    V4_LEADS.store(true, Ordering::Relaxed);
                }
                // One clock, one subtraction: what's left *now* is what the connection's
                // reading and writing stand on — the connecting's own spending, and the
                // attempts before it, are already counted in `ends - now` (a second
                // subtraction of the elapsed time would hand back none of an ask whose
                // earlier candidates spent part of its hour).
                let left = remaining(ends).unwrap_or(IO_TIMEOUT);
                if left.is_zero() {
                    if at_most.is_some() {
                        return Err(NetError::Io(io::Error::from(io::ErrorKind::TimedOut)));
                    }
                    // No deadline stood (the mail servers' own connect): the usual bound.
                    let _ = s.set_read_timeout(Some(IO_TIMEOUT));
                    let _ = s.set_write_timeout(Some(IO_TIMEOUT));
                } else {
                    s.set_read_timeout(Some(left))?;
                    s.set_write_timeout(Some(left))?;
                }
                let _ = s.set_nodelay(true);
                return Ok((s, left));
            }
            Err(e) => {
                v6_missed |= a.is_ipv6();
                last = e;
            }
        }
    }
    Err(NetError::Io(io::Error::new(last.kind(), format!("{host}:{port}: {last}"))))
}

/// Wrap a TCP connection in TLS, verifying the certificate against `host`.
pub fn tls(sock: TcpStream, host: &str) -> Result<Stream> {
    handshake(sock, host, None, None)
}

/// Whether a connection is to this computer itself (a loopback address, whatever name led there).
pub(crate) fn on_this_computer(ip: std::net::IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// [`tls`], for an account's own mail server: a certificate no authority vouches for is accepted
/// when the account trusts it (`trusted`, [`trust::Own`] says how far), and otherwise refused
/// saying which it was ([`NetError::Untrusted`]), so the user can be asked.
pub fn tls_trusting(sock: TcpStream, host: &str, trusted: Trusted<'_>) -> Result<Stream> {
    handshake(sock, host, Some(trusted), None)
}

/// [`tls_trusting`] cut at `ends` (a senders' icon ask's deadline): the handshake — a trickling
/// server's every exchange in it — stands at the same overall instant the ask's connect and
/// reading do.
pub fn tls_within(sock: TcpStream, host: &str, ends: Instant) -> Result<Stream> {
    handshake(sock, host, None, Some(ends))
}

/// The STARTTLS upgrade (IMAP, POP's STLS, ManageSieve) once the server has agreed: `plain`'s
/// connection is wrapped in TLS as [`tls_trusting`] does. `unread` is how many bytes the client
/// had already read past the server's go-ahead: any is plain text slipped in before TLS, which
/// would be taken as if it came over TLS (RFC 3207 §4.2 analogue), so the connection is dropped.
pub fn starttls(plain: Stream, unread: usize, host: &str, trusted: Trusted<'_>) -> Result<Stream> {
    if unread != 0 {
        return Err(NetError::Tls("unexpected data before TLS negotiation".into()));
    }
    let Stream::Plain(sock) = plain else {
        return Err(NetError::Tls("connection already encrypted".into()));
    };
    tls_trusting(sock, host, trusted)
}

/// The handshake of [`tls`] (`trusted` is `None`: a web address, checked as ever, wherever it
/// is) and of [`tls_trusting`]; `ends`, an ask's deadline, bounds every exchange of it (the
/// usual [`IO_TIMEOUT`] per exchange otherwise) — and, on the ask's socket ([`Ends`]), every
/// blocking read of the transport rustls makes inside its own loop.
fn handshake(sock: TcpStream, host: &str, trusted: Option<Trusted<'_>>, ends: Option<Instant>) -> Result<Stream> {
    // The connect laid the timeouts on the socket; the Tls wrapper reads through the same
    // socket ([`Timeouts`]), so they hold through the handshake and every later read — an
    // overall bound per read, which an ask's deadline stands beside (and cuts).
    let timeout = match ends {
        Some(ends) => ends.saturating_duration_since(Instant::now()),
        None => IO_TIMEOUT,
    };
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    match trusted {
        Some(trusted) => tls_checked(sock, host, trust::system_verifier().map_err(NetError::Tls)?, trusted),
        None => secure(sock, host, tls_config()?, None, ends),
    }
}

/// [`tls_trusting`], the usual check being `usual` (the system's, or a test's stand-in for it).
pub(crate) fn tls_checked(sock: TcpStream, host: &str, usual: Arc<trust::Distrusting>, trusted: Trusted<'_>) -> Result<Stream> {
    let here = sock.peer_addr().is_ok_and(|a| on_this_computer(a.ip()));
    let check = trust::Own::new(usual, trusted, host, here);
    let config = trust::client_config(Arc::clone(&check)).map_err(NetError::Tls)?;
    secure(sock, host, config, Some(check), None)
}

/// The handshake itself, `config` checking the server's certificates; `local`, the account's
/// own check, says which certificate it refused, for the user to be asked. `ends`, an ask's
/// deadline, is checked between the handshake's every exchange, so a trickling one can't slip
/// past its bound (each exchange's socket timeouts hold what's left).
fn secure(sock: TcpStream, host: &str, config: Arc<ClientConfig>, local: Option<Arc<trust::Own>>, ends: Option<Instant>) -> Result<Stream> {
    let name = ServerName::try_from(host.to_string()).map_err(|e| NetError::Tls(format!("{host}: {e}")))?;
    let conn = ClientConnection::new(config, name).map_err(|e| NetError::Tls(e.to_string()))?;
    let mut s = StreamOwned::new(conn, Ends { sock, ends });
    // Finish the handshake now so certificate problems surface as TLS errors, not later I/O.
    while s.conn.is_handshaking() {
        if let Some(ends) = ends
            && ends <= Instant::now()
        {
            return Err(NetError::Io(io::Error::new(io::ErrorKind::TimedOut, format!("{host}: the ask's deadline passed in the handshake"))));
        }
        if let Err(e) = s.conn.complete_io(&mut s.sock) {
            // The ask's deadline met inside rustls's own reads ([`Ends`]) is the ask's answer,
            // not a failed handshake: said as the timeout the ask's "none" reads.
            if ends.is_some() && matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
                return Err(NetError::Io(io::Error::new(io::ErrorKind::TimedOut, format!("{host}: the ask's deadline passed in the handshake"))));
            }
            return Err(match local.as_ref().and_then(|l| l.refused()) {
                Some(shown) => NetError::Untrusted(Box::new(shown)),
                None => NetError::Tls(handshake_failed(host, &e)),
            });
        }
    }
    Ok(Stream::Tls(Box::new(s)))
}

/// What a handshake that failed says. A server that hangs up on MailCraft's hello, or answers
/// that they have no encryption in common, most likely offers only what's older than MailCraft
/// uses (TLS 1.0 or 1.1, or TLS 1.2 with CBC ciphers alone): said so, with the server's name.
/// An Exchange 2013 server reset the connection, and all that was said was the system's "an
/// existing connection was forcibly closed", in its language (#153).
fn handshake_failed(host: &str, e: &io::Error) -> String {
    use rustls::{AlertDescription as A, Error as E};
    let hung_up = matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::UnexpectedEof);
    let refused = e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<E>())
        .is_some_and(|r| matches!(r, E::AlertReceived(A::HandshakeFailure | A::ProtocolVersion | A::InsufficientSecurity) | E::PeerIncompatible(_)));
    if !(hung_up || refused) {
        return e.to_string();
    }
    log::warn!("{host}: the secure connection failed as it began: {e}");
    format!(
        "{host} ended the connection as it was being secured ({e}): it may offer only older encryption than MailCraft \
         uses (TLS 1.0 or 1.1, or TLS 1.2 without an ECDHE cipher with AES-GCM or ChaCha20), which the server's administrator can turn on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an ask's connect stand-in reports about every attempt: the addresses it was given
    /// (in their order), and the budget each was granted — the deadline's arithmetic, said by
    /// the stand-in itself.
    struct Grant {
        seen: std::sync::Mutex<Vec<(SocketAddr, Duration)>>,
        /// What the attempt answers: nothing (it hangs its `budget`), or a made-up address to
        /// connect to, or the error a black hole makes.
        answer: std::sync::Mutex<Option<Duration>>,
    }

    impl Grant {
        fn seen(&self) -> Vec<(SocketAddr, Duration)> {
            self.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
        }
    }

    fn grants() -> Arc<Grant> {
        Arc::new(Grant { seen: std::sync::Mutex::new(Vec::new()), answer: std::sync::Mutex::new(None) })
    }

    fn connect_of(grants: &Arc<Grant>) -> impl Fn(SocketAddr, Duration) -> io::Result<TcpStream> + Send + Sync + 'static {
        let grants = Arc::clone(grants);
        move |a, budget| {
            grants.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((a, budget));
            let hang = grants.answer.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            match hang {
                // The address holds its whole budget and gives nothing, as a black hole does.
                Some(hang) => {
                    std::thread::sleep(hang);
                    Err(io::Error::from(io::ErrorKind::TimedOut))
                }
                None => Err(io::Error::new(io::ErrorKind::ConnectionRefused, "no one there")),
            }
        }
    }

    fn address(public: bool) -> SocketAddr {
        let ip: std::net::IpAddr = if public { "93.184.216.34".parse().unwrap() } else { "127.0.0.1".parse().unwrap() };
        SocketAddr::new(ip, 443)
    }

    /// The socket a successful stand-in hands back: a closed loopback pair's one end reads
    /// nothing, says nothing, and takes whatever timeouts are laid on it — the connection's
    /// post-connect arming, said in whether those holds and what they hold.
    fn idle_socket() -> TcpStream {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let given = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (taken, _) = l.accept().unwrap();
        // The server's end is dropped (its half closed); the ask's end stands.
        drop(taken);
        given
    }

    /// A connector that spends `spend` of whatever budget it was granted, then connects (as a
    /// server slow to answer does): what it returns with, the ask's reading stands on.
    fn slow_then_connect(spend: Duration) -> impl Fn(SocketAddr, Duration) -> io::Result<TcpStream> + Send + Sync + 'static {
        move |_, budget| {
            std::thread::sleep(spend.min(budget));
            Ok(idle_socket())
        }
    }

    /// A connection that spent most of its budget being made hands the reading only what was
    /// left: the connection's own timeouts say so (what the reading will wait by), not the
    /// budget the connect was granted.
    #[test]
    fn a_successful_slow_connect_hands_the_reading_what_is_left() {
        let granted = Duration::from_secs(10);
        let spent = Duration::from_secs(6);
        let (_, taken) =
            super::candidates_with("stand-in.example", 443, [address(true)].into_iter(), Some(granted), &slow_then_connect(spent), &Instant::now)
                .unwrap();
        // About four seconds: the budget the connect spent is not handed back.
        assert!(taken <= granted - spent && taken >= granted - spent - Duration::from_millis(100), "{taken:?} after 6 of 10");
        let (sock, left) = super::wait_and_connect("stand-in.example", 443, granted, || Ok(vec![address(true)]), slow_then_connect(spent)).unwrap();
        // The ask's remainder agrees with the socket's (each within its own run's slack of
        // four seconds — two runs connect twice, so none is held to the other's exact tick).
        assert!(left <= granted - spent && left >= granted - spent - Duration::from_millis(100), "{left:?} after 6 of 10");
        // The connection's own timeouts say the same: the reading will wait by what's left,
        // not by the budget the connect was granted.
        let armed = sock.read_timeout().unwrap();
        assert!(armed.is_some_and(|t| t <= granted - spent), "the socket was armed with what the connect left: {armed:?}");
    }

    /// A connect that consumed the whole budget while succeeding has nothing left to read
    /// by: the ask ends at its hour, told as its timeout — the connection is not let stand
    /// with a stale bound it already spent.
    #[test]
    fn a_connect_that_spent_the_whole_budget_leaves_nothing_to_read_by() {
        let granted = Duration::from_millis(300);
        let e = super::candidates_with(
            "stand-in.example",
            443,
            [address(true)].into_iter(),
            Some(granted),
            &slow_then_connect(Duration::from_millis(400)),
            &Instant::now,
        )
        .err()
        .unwrap();
        assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::TimedOut), "{e}");
        let e = super::wait_and_connect("stand-in.example", 443, granted, || Ok(vec![address(true)]), slow_then_connect(Duration::from_millis(400)))
            .err()
            .unwrap();
        assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::TimedOut), "{e}");
    }

    /// Failed addresses and the address after them share the ask's one budget: what the
    /// failures spent is cut off what the next address is granted, all told under the one
    /// clock — never a fresh bound at the next attempt.
    #[test]
    fn spent_failures_cut_the_next_attempts_budget_too() {
        let g = grants();
        let granted = Duration::from_millis(400);
        let e = super::candidates_with(
            "stand-in.example",
            443,
            [address(true), address(true)].into_iter(),
            Some(granted),
            &{
                let g = Arc::clone(&g);
                let mut hung = g.answer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                *hung = Some(Duration::from_millis(250));
                drop(hung);
                connect_of(&g)
            },
            &Instant::now,
        )
        .err()
        .unwrap();
        assert!(matches!(&e, NetError::Io(_)), "{e}");
        let seen = g.seen();
        assert_eq!(seen.len(), 2, "{seen:?}");
        let (_, first) = seen[0];
        let (_, second) = seen[1];
        // The first held 250 of 400; the second was granted what that left — not the 400 again.
        assert!(first <= granted, "{first:?}");
        assert!(second <= granted - Duration::from_millis(200), "the second stood on what the failure left: {seen:?}");
    }

    /// A failing first candidate and a succeeding second hold one hour between them: the
    /// second's connection reads by what the whole ask still has (what the failure spent is
    /// counted once, in the absolute hour), never a second subtraction of it — a 250 ms
    /// failure of a 400 ms ask leaves its successful connection exactly 150 ms. The clock is
    /// handed in: the first candidate asks it once to spend its time (the connector's own
    /// sleep is none), so the arithmetic is exact, with no real-time window a loaded runner
    /// could miss.
    #[test]
    fn a_late_success_reads_by_what_the_ask_still_has() {
        let granted = Duration::from_millis(400);
        let spent = Duration::from_millis(250);
        // The ask's clock: purely logical, standing still until the first connector call
        // moves it 250 ms on — no sleep, no wall the scheduler can stretch.
        let once = Instant::now();
        let advanced = std::sync::atomic::AtomicU64::new(0);
        let clock = {
            let advanced = &advanced;
            move || once + Duration::from_millis(advanced.load(std::sync::atomic::Ordering::Relaxed))
        };
        let connector = |_: SocketAddr, _: Duration| {
            if advanced.swap(250, std::sync::atomic::Ordering::Relaxed) == 0 {
                // The failing attempt held its whole grant: the clock jumps its 250 on.
                Err(io::Error::from(io::ErrorKind::TimedOut))
            } else {
                Ok(idle_socket())
            }
        };
        let (sock, left) =
            super::candidates_with("stand-in.example", 443, [address(true), address(true)].into_iter(), Some(granted), &connector, &clock).unwrap();
        // Exactly 150 ms: the failure's 250 is in the hour once, not once in the grant and
        // again in the remainder (which stood at none under the double subtraction).
        assert_eq!(left, granted - spent, "{left:?} after a 250 of 400");
        // The connection's own timeouts say the same.
        let armed = sock.read_timeout().unwrap();
        assert_eq!(armed, Some(granted - spent), "armed {armed:?}");
    }

    /// A bound no `Instant` can hold is no hour: a hostile caller's `Duration::MAX` through
    /// the public [`tcp_public_within`]-shaped ask ends as the timeout, said and done — never
    /// a panic on the addition that builds the absolute deadline.
    #[test]
    fn a_bound_no_instant_can_hold_ends_said_not_a_panic() {
        let resolved = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resolve_ran = std::sync::Arc::clone(&resolved);
        let e = super::wait_and_connect(
            "stand-in.example",
            443,
            Duration::MAX,
            move || {
                resolve_ran.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(vec![address(true)])
            },
            |_: SocketAddr, _| Err(io::Error::from(io::ErrorKind::TimedOut)),
        )
        .err()
        .unwrap();
        assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::TimedOut), "{e}");
        assert!(!resolved.load(std::sync::atomic::Ordering::Relaxed), "an unholdable bound ends before the resolver starts");

        for too_big in [Duration::MAX, Duration::from_secs(60 * 60 * 24 * 365 * 100)] {
            let e = super::wait_and_connect(
                "stand-in.example",
                443,
                too_big,
                || Ok(vec![address(true)]),
                |a: SocketAddr, _| {
                    let _ = TcpStream::connect_timeout(&a, Duration::from_millis(1));
                    Err(io::Error::from(io::ErrorKind::TimedOut))
                },
            )
            .err()
            .unwrap();
            assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::TimedOut), "{e}");
        }
    }

    /// An ask's own 90 seconds (and any ordinary bound) still builds its finite deadline: the
    /// overflow-safe construction changed nothing for the sizes the client itself hands in.
    #[test]
    fn an_ordinary_bound_still_builds_its_deadline() {
        let g = grants();
        let granted = Duration::from_secs(90);
        // A connect that succeeds at once, saying what budget it was granted.
        let connector = {
            let g = Arc::clone(&g);
            move |a: SocketAddr, budget: Duration| {
                g.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((a, budget));
                Ok(idle_socket())
            }
        };
        let (sock, left) =
            super::candidates_with("stand-in.example", 443, [address(true)].into_iter(), Some(granted), &connector, &Instant::now).unwrap();
        // The whole 90 seconds, finite as ever: the single address's grant keeps its usual
        // cap, but the ask's own hour stands whole for what the connection reads by.
        assert_eq!(g.seen()[0].1, super::CONNECT_TIMEOUT);
        assert!(left <= granted && left > granted - Duration::from_secs(10), "{left:?}");
        // The socket's own bound agrees (the kernel keeps it in 10 ms jiffies, so near, not
        // equal — as the other armed-socket tests read theirs).
        let armed = sock.read_timeout().unwrap();
        assert!(
            armed.is_some_and(|t| t >= left - Duration::from_millis(100) && t <= left + Duration::from_millis(100)),
            "armed {armed:?} for {left:?}"
        );
        assert_eq!(g.seen().len(), 1);
    }
    #[test]
    fn slow_addresses_cost_the_connect_what_is_left() {
        let g = grants();
        let e = super::wait_and_connect(
            "stand-in.example",
            443,
            Duration::from_millis(300),
            || {
                // The resolver took 200 of the 300 the ask had...
                std::thread::sleep(Duration::from_millis(200));
                Ok(vec![address(true)])
            },
            connect_of(&g),
        )
        .err()
        .unwrap();
        // The stand-in answered as a black hole does (its TimedOut, cut off at what it held);
        // it was called, and what it was granted is the point.
        assert!(matches!(&e, NetError::Io(_)), "{e}");
        // ...so the one address was granted only what remained: never the whole 300 again.
        let seen = g.seen();
        assert_eq!(seen.len(), 1, "{seen:?}");
        let (_, budget) = seen[0];
        assert!(budget <= Duration::from_millis(100), "the connect stood on what the waiting left, granted {budget:?}");
    }

    /// The whole budget spent on the resolution connects nothing: the stand-in is never
    /// called, and the ask ends at its hour.
    #[test]
    fn addresses_that_took_the_whole_budget_connect_nothing() {
        let g = grants();
        let began = Instant::now();
        let e = super::wait_and_connect(
            "stand-in.example",
            443,
            Duration::from_millis(250),
            || {
                std::thread::sleep(Duration::from_millis(300)); // past the ask's whole hour
                Ok(vec![address(true)])
            },
            connect_of(&g),
        )
        .err()
        .unwrap();
        let taken = began.elapsed();
        assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::TimedOut), "{e}");
        assert!(g.seen().is_empty(), "no connection was attempted: {:?}", g.seen());
        assert!(taken < Duration::from_millis(400), "the ask ended at its hour, not {taken:?}");
    }

    /// A server that holds every address it is given to its whole budget and answers nothing
    /// cannot hold the ask past its hour: the second address is granted only what's left of
    /// the ask's own time, never a fresh bound of the connect's own.
    #[test]
    fn held_addresses_cannot_buy_a_fresh_budget() {
        let g = grants();
        let e =
            super::wait_and_connect("stand-in.example", 443, Duration::from_millis(400), || Ok(vec![address(true), address(true)]), connect_of(&g))
                .err()
                .unwrap();
        // Both attempts stood and were cut: what they were granted is the point.
        assert!(matches!(&e, NetError::Io(_)), "{e}");
        let seen = g.seen();
        assert_eq!(seen.len(), 2, "{seen:?}");
        let (_, first) = seen[0];
        let (_, second) = seen[1];
        // The first held all it was given (nothing elapsed on the ask between the grants: the
        // stand-in's cut answers within its own budget), so the second was granted what was
        // left of the ask's 400 — less than a fresh one, and together never more than one.
        assert!(second <= first && second < Duration::from_millis(400), "the second stood on what the first left: {seen:?}");
    }

    /// What the connect stand-in is granted is the ask's deadline less what the resolution
    /// spent: said in the granted budget itself, to the moment (no sleeping races in it — the
    /// resolution answers at once, so what's left is the whole budget less its own run).
    #[test]
    fn the_connector_is_granted_exactly_what_the_resolution_left() {
        let g = grants();
        let left = Duration::from_secs(2);
        let e = super::wait_and_connect("stand-in.example", 443, left, || Ok(vec![address(true)]), connect_of(&g)).err().unwrap();
        assert!(matches!(&e, NetError::Io(e) if e.kind() == io::ErrorKind::ConnectionRefused), "{e}");
        let seen = g.seen();
        assert_eq!(seen.len(), 1, "{seen:?}");
        let (_, budget) = seen[0];
        // The resolver answered at once: what's left is the whole budget, less only the
        // resolution's own (never more than it, never a fresh one).
        assert!(budget <= left, "{budget:?} of {left:?}");
    }

    /// An address on this computer or its network is refused before any connect is attempted,
    /// the same rule the live connect holds ([`is_public`]).
    #[test]
    fn the_stand_in_connects_this_computers_addresses_neither() {
        let g = grants();
        let e = super::wait_and_connect("stand-in.example", 443, Duration::from_secs(2), || Ok(vec![address(false)]), connect_of(&g)).err().unwrap();
        assert!(e.to_string().contains("only addresses on the internet"), "{e}");
        assert!(g.seen().is_empty(), "nothing was attempted: {:?}", g.seen());
    }

    /// A picture address on this computer is refused, even with a server listening there.
    #[test]
    fn only_internet_addresses_are_public() {
        for ip in ["93.184.216.34", "8.8.8.8", "2606:4700::1111", "1.1.1.1"] {
            assert!(super::is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "::ffff:127.0.0.1",
            "192.0.0.8",
            "240.0.0.1",
        ] {
            assert!(!super::is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    /// A picture address on this computer is refused, even with a server listening there.
    #[test]
    fn a_picture_on_this_computer_is_not_fetched() {
        let local = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = local.local_addr().unwrap();
        let port = address.port();
        let why = |host: &str| match super::tcp_public(host, port) {
            Ok(_) => String::from("connected"),
            Err(e) => e.to_string(),
        };
        let by_address = why("127.0.0.1");
        assert!(by_address.contains("only addresses on the internet"), "{by_address}");
        let by_name = why("localhost");
        assert!(by_name.contains("only addresses on the internet"), "a name resolving to it too: {by_name}");
        assert!(super::tcp("127.0.0.1", port).is_ok(), "the account's own servers may be anywhere");
    }

    /// A server that hangs up on the hello (as Exchange 2013 on an older Windows Server did,
    /// #153) is said by name, with what's likely wrong; not only as the system's words for a
    /// connection closed.
    #[test]
    fn a_server_that_hangs_up_on_the_hello_says_why_it_may_have() {
        let server = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let hangs_up = std::thread::spawn(move || {
            let (mut c, _) = server.accept().unwrap();
            // Some of the hello read, the rest left unread: closing then resets the connection.
            let mut first = [0u8; 5];
            let _ = std::io::Read::read_exact(&mut c, &mut first);
        });
        let sock = super::tcp("127.0.0.1", port).unwrap();
        let e = super::tls(sock, "mail.example.com").err().map(|e| e.to_string()).unwrap_or_default();
        hangs_up.join().unwrap();
        assert!(e.contains("mail.example.com ended the connection as it was being secured") && e.contains("TLS 1.0"), "{e}");
    }

    #[test]
    fn a_server_name_that_does_not_exist_says_what_to_check() {
        // `.invalid` never resolves (RFC 2606).
        let e = super::tcp("mail.no-such-host.invalid", 995).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains("no server called mail.no-such-host.invalid") && e.contains("Server settings"), "{e}");
    }
}

#[cfg(test)]
mod attempt_order_tests {
    use super::*;

    #[test]
    fn connection_attempts_alternate_ip_versions() {
        let p = |s: &str| -> SocketAddr { s.parse().unwrap() };
        let (x1, x2, x3) = (p("198.51.100.7:993"), p("198.51.100.8:993"), p("198.51.100.9:993"));
        let (y1, y2) = (p("[2001:db8:0:1::7]:993"), p("[2001:db8:0:1::8]:993"));
        // Resolver led with AAAA: v6, v4, v6, v4, then the spare v4.
        assert_eq!(attempt_order(vec![y1, y2, x1, x2, x3], false), vec![y1, x1, y2, x2, x3]);
        // After a v6 miss, A records lead.
        assert_eq!(attempt_order(vec![y1, y2, x1, x2, x3], true), vec![x1, y1, x2, y2, x3]);
        // Resolver led with A: unchanged lead.
        assert_eq!(attempt_order(vec![x1, y1, y2], false), vec![x1, y1, y2]);
        assert_eq!(attempt_order(vec![], true), Vec::<SocketAddr>::new());
    }
}
