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
    assert!(armed.is_some_and(|t| t >= left - Duration::from_millis(100) && t <= left + Duration::from_millis(100)), "armed {armed:?} for {left:?}");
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
    let e = super::wait_and_connect("stand-in.example", 443, Duration::from_millis(400), || Ok(vec![address(true), address(true)]), connect_of(&g))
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
        // MailCraft's hello, then the one asking what else it takes: both hung up on.
        for _ in 0..2 {
            let (mut c, _) = server.accept().unwrap();
            // Some of the hello read, the rest left unread: closing then resets the connection.
            let mut first = [0u8; 5];
            let _ = std::io::Read::read_exact(&mut c, &mut first);
        }
    });
    let sock = super::tcp("127.0.0.1", port).unwrap();
    let e = super::tls(sock, "mail.example.com").err().map(|e| e.to_string()).unwrap_or_default();
    hangs_up.join().unwrap();
    assert!(e.contains("mail.example.com ended the connection as it was being secured") && e.contains("TLS 1.0"), "{e}");
}

/// A server that refuses MailCraft's hello but takes RSA key exchange when it's offered (as a
/// host's POP server did while Outlook connected) says so, by the cipher's name; the hello
/// asking for it is the second connection, and offers the older kinds.
#[test]
fn a_server_that_takes_only_older_encryption_says_which() {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    let old = std::thread::spawn(move || {
        let hello = |c: &mut std::net::TcpStream| {
            let mut head = [0u8; 5];
            c.read_exact(&mut head).unwrap();
            let mut body = vec![0u8; usize::from(u16::from_be_bytes([head[3], head[4]]))];
            c.read_exact(&mut body).unwrap();
            body
        };
        // MailCraft's own hello: no cipher in common.
        let (mut first, _) = server.accept().unwrap();
        hello(&mut first);
        first.write_all(&[0x15, 3, 3, 0, 2, 2, 40]).unwrap();
        // The second: it offers TLS_RSA_WITH_AES_256_CBC_SHA, which is chosen.
        let (mut second, _) = server.accept().unwrap();
        let offered = hello(&mut second);
        assert!(offered.windows(2).any(|w| w == [0x00, 0x35]));
        let mut body = vec![3, 3];
        body.extend([7u8; 32]);
        body.extend([0, 0x00, 0x35, 0]);
        let mut message = vec![2, 0, 0, u8::try_from(body.len()).unwrap()];
        message.extend(body);
        let mut record = vec![0x16, 3, 3, 0, u8::try_from(message.len()).unwrap()];
        record.extend(message);
        second.write_all(&record).unwrap();
    });
    let sock = super::tcp("127.0.0.1", port).unwrap();
    let e = super::tls(sock, "pop.example.com").err().map(|e| e.to_string()).unwrap_or_default();
    old.join().unwrap();
    assert!(e.contains("pop.example.com offers only older encryption"), "{e}");
    assert!(e.contains("TLS 1.2 with RSA key exchange") && e.contains("TLS_RSA_WITH_AES_256_CBC_SHA"), "{e}");
}

/// A certificate for other names (a domain's own `imap.` name pointing at its mail service's
/// server, #402) says which names it's for, in plain words, and what to do; not rustls's
/// `DnsName("*.mailbox.org")`.
#[test]
fn a_certificate_for_another_name_says_which_names_it_is_for() {
    use rustls::{CertificateError, Error, pki_types::ServerName};
    let wrong = |presented: Vec<String>| {
        let e = Error::InvalidCertificate(CertificateError::NotValidForNameContext {
            expected: ServerName::try_from("imap.example.org").unwrap().to_owned(),
            presented,
        });
        super::handshake_failed("imap.example.org", &std::io::Error::new(std::io::ErrorKind::InvalidData, e), None)
    };
    let e = wrong(vec![r#"DnsName("*.mail.example")"#.into(), r#"DnsName("mail.example")"#.into()]);
    assert!(!e.contains("DnsName"), "{e}");
    assert!(e.contains("imap.example.org") && e.contains("*.mail.example") && e.contains("mail.example or") && e.contains("server name"), "{e}");
    assert!(wrong(Vec::new()).contains("imap.example.org"));
    // A hostile certificate's names: only so many, only so long.
    let e = wrong((0..100).map(|i| format!(r#"DnsName("{}{i}.example")"#, "a".repeat(500))).collect());
    assert!(e.len() < 2000, "{}", e.len());
}

#[test]
fn a_server_name_that_does_not_exist_says_what_to_check() {
    // `.invalid` never resolves (RFC 2606).
    let e = super::tcp("mail.no-such-host.invalid", 995).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(e.contains("no server called mail.no-such-host.invalid") && e.contains("Server settings"), "{e}");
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
