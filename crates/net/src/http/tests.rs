use std::io::{BufRead, BufReader, ErrorKind};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use super::*;
use crate::fakes::measure::peak_working_set;

/// Found in review: a redirect to another site took the request's sign-in along (the
/// password of a JMAP account, a Microsoft token). It stays with the site it was for.
#[test]
fn a_sign_in_doesnt_follow_a_redirect_to_another_site() {
    for (a, b, same) in [
        ("example.com", "EXAMPLE.com.", true),
        ("example.com", "api.example.com", true),
        ("api.example.com", "www.example.com", true),
        ("a.b.example.com", "c.example.com", false),
        ("example.com", "example.net", false),
        ("example.com", "evilexample.com", false),
        ("a.co.uk", "b.co.uk", false),
        ("mail.a.co.uk", "dav.a.co.uk", true),
        ("127.0.0.1", "127.0.0.1", true),
        ("127.0.0.1", "127.0.0.2", false),
        ("localhost", "example.com", false),
        ("example.com", "com", false),
        ("a.github.io", "b.github.io", false),
        ("x.a.github.io", "a.github.io", true),
        ("mail.example.co.uk", "co.uk", false),
    ] {
        assert_eq!(same_site(a, b), same, "{a} / {b}");
    }
    let req =
        Request::get("https://example.com/.well-known/jmap", 1000).header("Authorization", "Basic c2VjcmV0").header("Accept", "application/json");
    let at = |u: &str| Url::parse(u).unwrap();
    // Another site: the rest of the request goes on, without it.
    let bare = redirected(&req, &at("https://example.com/a"), &at("https://elsewhere.example/b")).unwrap();
    assert_eq!(bare.headers, [("Accept".to_string(), "application/json".to_string())]);
    // The same site, or nothing secret in it: as it is.
    assert!(redirected(&req, &at("https://example.com/a"), &at("https://api.example.com/b")).is_none());
    assert!(redirected(&bare, &at("https://example.com/a"), &at("https://elsewhere.example/b")).is_none());
}

/// Found in review: a JMAP account set up at its domain's own `/.well-known/jmap`, which sends
/// MailCraft on to its provider, another site: the sign-in stays behind, and the provider's
/// refusal was said to be the password's. It says to type the server's address instead.
#[test]
fn a_refusal_where_the_sign_in_didnt_go_says_to_type_the_server() {
    let (far, far_seen) = serve(vec![
        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"mail\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
    ]);
    let port = far.rsplit(':').next().unwrap_or_default().to_string();
    let (near, _) = serve(vec![
        format!("HTTP/1.1 301 Moved Permanently\r\nLocation: http://localhost:{port}/jmap/session\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes(),
    ]);
    let Err(e) = crate::protocols::jmap::Client::connect(&near, "me", "pw", false) else { panic!("connected") };
    let said = e.to_string();
    assert!(said.contains("type the server's address (localhost)") && !said.contains("refused"), "{said}");
    let seen = far_seen.join().unwrap();
    assert!(!seen.iter().any(|r| r.to_ascii_lowercase().contains("authorization")), "{seen:?}");
}

/// Found in review: a short name under a country's was taken for a registry's whatever it was
/// (`gmx.de`, `web.de`: their own hosts were other sites), and names given out to all comers
/// that weren't listed were taken for one site (`uk.com`, `s3.amazonaws.com`, `appspot.com`).
#[test]
fn a_site_is_told_from_a_registry() {
    for (a, b) in [
        ("gmx.de", "api.gmx.de"),
        ("imap.gmx.de", "caldav.gmx.de"),
        ("web.de", "mail.web.de"),
        ("imap.web.de", "dav.web.de"),
        ("caldav.icloud.com", "p42-caldav.icloud.com"),
        ("mail.example.co.uk", "dav.example.co.uk"),
        ("imap.example.com.au", "dav.example.com.au"),
        ("imap.wp.pl", "dav.wp.pl"),
        ("imap.ya.ru", "caldav.ya.ru"),
        ("mail.example.biz.pl", "dav.example.biz.pl"),
    ] {
        assert!(same_site(a, b), "{a} / {b}: one site's");
    }
    for (a, b) in [
        ("x.uk.com", "y.uk.com"),
        ("uk.com", "x.uk.com"),
        ("one.s3.amazonaws.com", "two.s3.amazonaws.com"),
        ("one.s3.amazonaws.com", "s3.amazonaws.com"),
        ("a.compute-1.amazonaws.com", "b.compute-1.amazonaws.com"),
        ("one.appspot.com", "two.appspot.com"),
        ("one.blob.core.windows.net", "two.blob.core.windows.net"),
        ("a.co.jp", "b.co.jp"),
        ("a.ne.jp", "b.ne.jp"),
        ("a.com.au", "b.com.au"),
        ("a.gv.at", "b.gv.at"),
        // Found in review: registries' names the earlier list didn't have.
        ("a.biz.pl", "b.biz.pl"),
        ("a.web.za", "b.web.za"),
        ("a.nom.br", "b.nom.br"),
        ("a.gen.in", "b.gen.in"),
        ("a.ind.in", "b.ind.in"),
        ("a.tm.fr", "b.tm.fr"),
        ("a.art.br", "b.art.br"),
        ("a.id.au", "b.id.au"),
        ("a.asn.au", "b.asn.au"),
        ("a.gr.jp", "b.gr.jp"),
        ("a.ad.jp", "b.ad.jp"),
        ("a.bj.cn", "b.gd.cn"),
        ("a.bj.cn", "b.bj.cn"),
        ("a.info.pl", "b.info.pl"),
        ("a.name.vn", "b.name.vn"),
        ("a.firm.in", "b.firm.in"),
        ("a.kiwi.nz", "b.kiwi.nz"),
        ("a.blog.br", "b.blog.br"),
        // Found in review: dynamic DNS, home servers' and tunnels' names, given to anyone.
        ("alice.synology.me", "bob.synology.me"),
        ("home.myfritz.net", "x.myfritz.net"),
        ("me.ddns.net", "you.ddns.net"),
        ("nas.asuscomm.com", "x.asuscomm.com"),
        ("nas.myqnapcloud.com", "x.myqnapcloud.com"),
        ("me.dynu.net", "you.dynu.net"),
        ("me.hopto.org", "you.hopto.org"),
        ("me.eu.org", "you.eu.org"),
        ("svc-1.run.app", "svc-2.run.app"),
        ("a.ngrok-free.app", "b.ngrok-free.app"),
        ("me.duckdns.org", "you.duckdns.org"),
        ("me.no-ip.biz", "you.no-ip.biz"),
        ("me.no-ip.org", "you.no-ip.org"),
        ("me.dyndns.info", "you.dyndns.info"),
        ("me.dyndns.org", "you.dyndns.org"),
    ] {
        assert!(!same_site(a, b), "{a} / {b}: two sites");
    }
}

/// How long a test's server waits for its next connection, and for each read or write on one,
/// before it gives up: a client that never comes fails the test that waits on the server, where
/// it hung the whole run (a test waited for a token request that wasn't coming, for an hour).
pub(crate) const TEST_SERVER_WAIT: Duration = Duration::from_secs(60);

/// The next connection to `l` within `wait`, its reads and writes timing out after as long;
/// `None` when none came in that time.
pub(crate) fn accept_within(l: &TcpListener, wait: Duration) -> Option<TcpStream> {
    l.set_nonblocking(true).ok()?;
    let end = Instant::now() + wait;
    loop {
        match l.accept() {
            Ok((s, _)) => {
                // Taken from a listener that doesn't block, it wouldn't either (on Windows).
                s.set_nonblocking(false).ok()?;
                s.set_read_timeout(Some(wait)).ok()?;
                s.set_write_timeout(Some(wait)).ok()?;
                return Some(s);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
}

/// Serve `responses` (one per connection, in order) on localhost; returns the base URL and
/// the requests received. A request that doesn't come within [`TEST_SERVER_WAIT`] fails the
/// server's thread, and so whoever joins it, saying how many came.
pub(crate) fn serve(responses: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    serve_within("127.0.0.1:0", responses, TEST_SERVER_WAIT)
}

/// [`serve`], on the address named (`addr`: a host:port the caller holds — a senders'-icon
/// test names its port in a hop's https address and opens it over plain TCP).
#[cfg(test)]
pub(crate) fn serve_on(addr: &str, responses: Vec<Vec<u8>>) -> std::thread::JoinHandle<Vec<String>> {
    let (_, h) = serve_within(addr, responses, TEST_SERVER_WAIT);
    h
}

/// [`serve`], waiting `wait` for each request.
fn serve_within(addr: &str, responses: Vec<Vec<u8>>, wait: Duration) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let l = TcpListener::bind(addr).unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let all = responses.len();
        for r in responses {
            let Some(mut s) = accept_within(&l, wait) else {
                panic!("the test server was sent {} of its {all} requests: no other came in {wait:?}", seen.len());
            };
            let mut reader = BufReader::new(s.try_clone().unwrap());
            let mut req = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                req.push_str(&line);
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            req.push_str(&String::from_utf8_lossy(&body));
            seen.push(req);
            s.write_all(&r).unwrap();
        }
        seen
    });
    (base, h)
}

/// Test hang: a test joined the token server once asked to sign in again, and the token request
/// the server still waited for never came; the server waited for it, and the test with it, for an
/// hour. A request that doesn't come in time fails the server's thread, saying how many did.
#[test]
fn a_test_server_waits_for_its_requests_only_so_long() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    let (base, h) = serve_within("127.0.0.1:0", vec![ok.clone(), ok], Duration::from_millis(300));
    assert_eq!(get(&base, 100).unwrap().body, b"ok");
    let began = Instant::now();
    let why = h.join().expect_err("the second request never came");
    assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(why.contains("1 of its 2 requests"), "{why}");
    // A client that connects and says nothing is let go as soon.
    let (base, h) = serve_within("127.0.0.1:0", vec![b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec()], Duration::from_millis(300));
    let quiet = TcpStream::connect(base.trim_start_matches("http://")).unwrap();
    let seen = h.join();
    drop(quiet);
    assert!(seen.is_ok_and(|s| s == [""]), "an empty request served, not waited on");
}

/// The path encoder before it wrote each character's UTF-8 bytes, as it was.
fn old_spaces_escaped(path: &str) -> String {
    path.chars()
        .flat_map(|c| if c == ' ' || c.is_control() { format!("%{:02X}", u32::from(c) & 0xff).chars().collect::<Vec<_>>() } else { vec![c] })
        .collect()
}

/// A control past ASCII is written as its UTF-8 bytes, not one byte of its number; everything
/// else in a path is as it was.
#[test]
fn a_paths_controls_are_written_as_their_utf8_bytes() {
    assert_eq!(Url::parse("http://h/a\u{85}b\u{9f}").unwrap().path, "/a%C2%85b%C2%9F");
    assert_eq!(old_spaces_escaped("/a\u{85}b"), "/a%85b", "one byte of the number, no character");
    for path in ["/", "/dav/cal/1.ics", "/a b/c\td", "/é €/x\r\ny", "/?q=a b&r=\u{7f}", "/\u{0}\u{1f}", "/日本 語"] {
        assert_eq!(Url::parse(&format!("https://h{path}")).unwrap().path, old_spaces_escaped(path), "{path:?}");
    }
}

/// Run by hand (release, under the machine's lock): Url::parse on DAV-like addresses.
#[test]
#[ignore = "a measurement: run in release"]
fn measure_url_parse() {
    let urls = ["https://dav.example.com/dav/calendars/riley/work/0123456789abcdef-0123-4567.ics", "https://h.example/a b/c d e/f g.ics"];
    for url in urls {
        let n = 300_000;
        let start = Instant::now();
        let mut len = 0;
        for _ in 0..n {
            len += Url::parse(std::hint::black_box(url)).map(|u| u.path.len()).unwrap_or(0);
        }
        let took = start.elapsed();
        println!("MEASURE url_parse {url:?}: {:.0} ns each ({len})", took.as_nanos() as f64 / f64::from(n));
    }
}

#[test]
fn urls() {
    let u = Url::parse("HTTPS://Mail.Example.com/a/b?x=1#frag").unwrap();
    assert_eq!((u.https, u.host.as_str(), u.port, u.path.as_str()), (true, "mail.example.com", 443, "/a/b?x=1"));
    assert_eq!(Url::parse("http://h:8080").unwrap().path, "/");
    assert_eq!(Url::parse("http://[::1]:99/x").unwrap().host, "::1");
    for (url, here) in [("http://[::1]:99/", true), ("http://LOCALHOST/", true), ("http://127.0.0.1:8/", true), ("http://127.0.0.2/", false)] {
        assert_eq!(is_loopback(&Url::parse(url).unwrap().host), here, "{url}");
    }
    assert_eq!(Url::parse("http://h/a b").unwrap().path, "/a%20b");
    for bad in ["ftp://h/", "http://", "http://user@h/", "http://h:0/", "http://h:x/", "javascript:alert(1)", "http://h h/"] {
        assert!(Url::parse(bad).is_err(), "{bad}");
    }
    let u = Url::parse("https://h.example/a/b/c?q").unwrap();
    assert_eq!(u.join("/x").unwrap().path, "/x");
    assert_eq!(u.join("d").unwrap().path, "/a/b/d");
    assert_eq!(u.join("//other.example/p").unwrap().host, "other.example");
    assert!(!u.join("http://x.example/").unwrap().https);
    assert_eq!(pct("a b&c=é"), "a%20b%26c%3D%C3%A9");
    assert_eq!(form(&[("a", "1 2"), ("b", "/")]), b"a=1%202&b=%2F".to_vec());
}

#[test]
fn lengths_chunks_redirects_and_limits() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 302 Found\r\nLocation: /two\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\nxx".to_vec(),
        b"HTTP/1.0 200 OK\r\n\r\nuntil the end".to_vec(),
        b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        b"garbage\r\n\r\n".to_vec(),
    ]);
    let r = get(&format!("{base}/one"), 1000).unwrap();
    assert_eq!((r.status, r.body.as_slice(), r.header("content-type")), (200, &b"hello"[..], Some("text/plain")));
    assert_eq!(get(&base, 1000).unwrap().body, b"Wikipedia");
    assert!(matches!(get(&base, 1000), Err(NetError::Protocol(m)) if m.contains("larger")));
    assert_eq!(get(&base, 1000).unwrap().body, b"until the end");
    let r = send(
        &Request::post(&format!("{base}/token"), "application/x-www-form-urlencoded", form(&[("code", "x y")]), 100)
            .header("Authorization", "Bearer t"),
    )
    .unwrap();
    assert!(r.ok() && r.body == b"ok");
    assert!(get(&base, 1000).is_err());
    let seen = h.join().unwrap();
    assert!(seen[0].starts_with("GET /one HTTP/1.1\r\nHost: 127.0.0.1:"), "{}", seen[0]);
    assert!(seen[1].starts_with("GET /two "), "redirect followed: {}", seen[1]);
    assert!(seen[5].starts_with("POST /token ") && seen[5].contains("Authorization: Bearer t") && seen[5].ends_with("code=x%20y"), "{}", seen[5]);
    // Header injection is refused before anything is sent.
    assert!(send(&Request::get(&base, 10).header("X", "a\r\nEvil: 1")).is_err());
}

/// A chunked answer whose connection ends before its trailer does is whole, but nothing more
/// goes on that connection: the next request would be read from the middle of nothing.
#[test]
fn a_connection_cut_in_the_trailer_isnt_used_again() {
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n";
    for (end, usable) in [("0\r\n", false), ("0\r\nX-Sum: 1\r\n", false), ("0\r\n\r\n", true)] {
        let (base, h) = serve(vec![format!("{head}{end}").into_bytes()]);
        let mut conn = Conn::open(&base).unwrap();
        assert_eq!(conn.send(&Request::get(&base, 100)).unwrap().body, b"abc", "{end:?}");
        assert_eq!(conn.usable(), usable, "{end:?}");
        h.join().unwrap();
    }
}

/// A chunked answer carrying `n` bytes of `x`, in chunks of `size`.
fn chunked(n: usize, size: usize) -> Vec<u8> {
    let mut v = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let mut left = n;
    while left > 0 {
        let c = left.min(size);
        v.extend(format!("{c:x}\r\n").as_bytes());
        v.extend(std::iter::repeat_n(b'x', c));
        v.extend(b"\r\n");
        left -= c;
    }
    v.extend(b"0\r\n\r\n");
    v
}

/// Found in the code audit: a chunked body was capped on the bytes as they came, framing
/// included, so a body under the cap sent in small chunks was refused as larger than it.
#[test]
fn a_chunked_body_is_capped_by_its_size_not_its_framing() {
    let max = 100_000;
    let (base, h) = serve(vec![chunked(max, 1), chunked(max + 1, 1)]);
    let r = get(&base, max).unwrap();
    assert!(r.body.len() == max && r.body.iter().all(|b| *b == b'x'), "{} bytes", r.body.len());
    assert!(matches!(get(&base, max), Err(NetError::Protocol(m)) if m.contains("larger")), "one byte past the cap");
    // The server's write of the refused answer may fail: the client hung up.
    let _ = h.join();
}

/// A chunked answer of `n` bytes in chunks of `size`, made as it is read (so the answer itself
/// takes no memory), sent in reads of 16 KB.
struct Chunks {
    left: usize,
    size: usize,
    out: Vec<u8>,
    pos: usize,
    ended: bool,
}

impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.out.len() {
            self.out.clear();
            self.pos = 0;
            while self.out.len() < 16 << 10 && !self.ended {
                let c = self.left.min(self.size);
                self.out.extend(format!("{c:x}\r\n").as_bytes());
                self.out.extend(std::iter::repeat_n(b'x', c));
                self.out.extend(if c == 0 { &b""[..] } else { b"\r\n" });
                self.ended = c == 0;
                self.left -= c;
            }
            if self.ended && self.out.ends_with(b"0\r\n") {
                self.out.extend(b"\r\n");
            }
        }
        let n = buf.len().min(self.out.len() - self.pos);
        buf[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Write for Chunks {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Time and peak memory of reading a chunked answer of `n` bytes in chunks of `size`.
fn measure_chunked(n: usize, size: usize) {
    let url = Url::parse("http://127.0.0.1/big").unwrap();
    let req = Request::get("http://127.0.0.1/big", 1 << 30);
    let mut head = std::io::Cursor::new(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec());
    let mut body = Chunks { left: n, size, out: Vec::new(), pos: 0, ended: false };
    let mut s = ReadThen(&mut head, &mut body);
    let before = peak_working_set();
    let t = std::time::Instant::now();
    let r = exchange(&mut s, &req, &url).unwrap();
    let took = t.elapsed();
    assert_eq!(r.body.len(), n);
    let grew = before.zip(peak_working_set()).map(|(b, a)| a.saturating_sub(b) >> 20);
    println!("MEASURE chunked {} MB in {size}-byte chunks: {took:?}, peak working set grew {grew:?} MB", n >> 20);
}

/// One reader, then another; writes go nowhere.
struct ReadThen<'a, A, B>(&'a mut A, &'a mut B);

impl<A: Read, B: Read> Read for ReadThen<'_, A, B> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf)? {
            0 => self.1.read(buf),
            n => Ok(n),
        }
    }
}

impl<A, B> Write for ReadThen<'_, A, B> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Run alone (`--exact`): the peak is the process's.
#[test]
#[ignore = "a measurement: run alone, in release"]
fn measure_chunked_big_chunks() {
    measure_chunked(64 << 20, 16 << 10);
}

/// Run alone (`--exact`): the peak is the process's.
#[test]
#[ignore = "a measurement: run alone, in release"]
fn measure_chunked_one_byte_chunks() {
    measure_chunked(8 << 20, 1);
}

/// Hands out bytes a few at a time, then "times out".
struct Drip(Vec<u8>, usize);

impl Read for Drip {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0.is_empty() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "nothing yet"));
        }
        let n = self.1.min(self.0.len()).min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0.drain(..n);
        Ok(n)
    }
}

impl crate::stream::Timeouts for Drip {
    fn set_read_timeout(&mut self, _: Option<std::time::Duration>) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn event_streams() {
    let body = ": hello\n\nevent: state\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\ndata: plain\n\n";
    // Chunked, split at awkward places.
    let mut chunked = Vec::new();
    for part in [&body[..5], &body[5..23], &body[23..]] {
        chunked.extend(format!("{:x};ext=1\r\n{part}\r\n", part.len()).as_bytes());
    }
    for step in [1, 3, 64] {
        let mut es = EventStream::new(Drip(chunked.clone(), step), true);
        let mut got = Vec::new();
        for _ in 0..200 {
            if let Some(e) = es.next(std::time::Duration::from_millis(1)).unwrap() {
                got.push(e);
            }
        }
        assert_eq!(
            got,
            vec![Sse { event: "state".into(), data: "{\"a\":\n1}".into() }, Sse { event: "message".into(), data: "plain".into() }],
            "step {step}"
        );
    }
    let mut es = EventStream::new(Drip(body.as_bytes().to_vec(), 7), false);
    let first = (0..50).find_map(|_| es.next(std::time::Duration::from_millis(1)).unwrap());
    assert_eq!(first.map(|e| e.event), Some("state".into()), "plain (not chunked) too");
    // The end of the stream, and hostile input.
    assert!(matches!(EventStream::new(Drip(b"0\r\n\r\n".to_vec(), 9), true).next(std::time::Duration::ZERO), Err(NetError::Closed(_))));
    assert!(EventStream::new(Drip(b"zz\r\n".to_vec(), 9), true).next(std::time::Duration::ZERO).is_err());
    let endless = vec![b'x'; MAX_EVENT + 10];
    let mut es = EventStream::new(Drip(endless, 1 << 16), false);
    assert!((0..100).any(|_| es.next(std::time::Duration::ZERO).is_err()), "an event without an end is refused");
    // The chunk decoders became one (from the code audit): the stream checks the CRLF after a
    // chunk, and takes a size line as answers do.
    let mut es = EventStream::new(Drip(b"9\r\ndata: a\n\nXY5\r\n".to_vec(), 4), true);
    assert!((0..20).any(|_| matches!(es.next(std::time::Duration::ZERO), Err(NetError::Protocol(m)) if m.contains("chunk end"))));
    for bad in [&b"+7\r\n"[..], b" 7\r\n", &[b'0'; 1100]] {
        assert!(EventStream::new(Drip(bad.to_vec(), 2000), true).next(std::time::Duration::ZERO).is_err());
    }
}

/// The redirect loops became one (from the code audit): up to five redirects are followed,
/// never from https down to http, and only for a GET or a HEAD.
#[test]
fn redirects() {
    let at = |u: &str| Url::parse(u).unwrap();
    let answer = |status: u16, location: Option<&str>| Response {
        status,
        headers: location.map(|l| ("Location".to_string(), l.to_string())).into_iter().collect(),
        body: Vec::new(),
    };
    let from = at("https://example.com/a/b");
    assert_eq!(next_hop(&from, &answer(302, Some("c"))).unwrap(), Some(at("https://example.com/a/c")));
    assert_eq!(next_hop(&from, &answer(308, Some("https://other.example/"))).unwrap(), Some(at("https://other.example/")));
    assert_eq!(next_hop(&from, &answer(302, None)).unwrap(), None);
    assert_eq!(next_hop(&from, &answer(200, Some("/x"))).unwrap(), None);
    assert!(matches!(next_hop(&from, &answer(301, Some("http://example.com/"))), Err(NetError::Tls(_))));
    let hop = b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n".to_vec();
    let done = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    let (base, h) = serve([vec![hop.clone(); 5], vec![done.clone()]].concat());
    assert_eq!(get(&base, 100).unwrap().body, b"ok", "five redirects");
    h.join().unwrap();
    let (base, h) = serve(vec![hop.clone(); 6]);
    assert!(matches!(get(&base, 100), Err(NetError::Protocol(m)) if m.contains("too many redirects")));
    h.join().unwrap();
    let (base, h) = serve(vec![hop.clone(); 6]);
    let mut got = Vec::new();
    assert!(get_into(&Request::get(&base, 100), |_| Ok(Some(&mut got))).is_err(), "downloads too");
    h.join().unwrap();
    // A POST's redirect is its answer.
    let (base, h) = serve(vec![hop]);
    assert_eq!(send(&Request::post(&base, "text/plain", b"x".to_vec(), 100)).unwrap().status, 302);
    h.join().unwrap();
}

/// A sender's domain icon is asked of its own site only, from the internet only: no ask that
/// names another site, or a computer that isn't on the internet (loopback, private, link-local)
/// ever writes a request — the connection is refused before one is made.
#[test]
fn a_senders_icon_is_asked_of_its_site_from_the_internet_only() {
    // Not the site asked: refused before anything is connected.
    let e = get_icon("https://evil.example/favicon.ico", "site.example", 100).err().unwrap();
    assert!(e.to_string().contains("not the site asked"), "{e}");
    // A loopback address: never asked, whatever the site named.
    for (url, site) in
        [("https://127.0.0.1/favicon.ico", "127.0.0.1"), ("https://localhost/favicon.ico", "localhost"), ("https://[::1]/favicon.ico", "::1")]
    {
        let e = get_icon(url, site, 100).err().unwrap();
        assert!(e.to_string().contains("only addresses on the internet"), "{url}: {e}");
    }
    // A private network address: the same.
    let e = get_icon("https://192.168.1.10/favicon.ico", "192.168.1.10", 100).err().unwrap();
    assert!(e.to_string().contains("only addresses on the internet"), "{e}");
}

/// A senders' icon ask follows at most one redirect — the site's own "moved" answer
/// (dostofarm.de answers dostofarm.com, its icon there now). A second hop is a chain someone
/// built, not a site moving: refused whole (the stage's "none"), and no third request is ever
/// written. The asks and their hops in real runs are https at its default port from internet
/// hosts ([`stream::tcp_public`], [`a_senders_icon_is_asked_of_its_site_from_the_internet_only`]);
/// the loop here is driven over the loopback server, whose address stands in for the https
/// one the redirect names.
#[test]
fn a_senders_icon_follows_one_redirect_at_most() {
    // `open` connects to the loopback server whatever https address a hop names — the stand-in
    // for the TLS connect production makes. The hop's https address names the ask's own port.
    // The ask's address on a free port: a listener taken, held, and handed to the server
    // below, so the ask's own host:port and a hop's named one are the same server.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    // The ask's stand-in site (a plain domain — the hop rules name plain domains only) at the
    // loopback server's port: the server below answers whatever host the request line names,
    // and `open` connects to it whatever address a hop names — the stand-in for the TLS
    // connect production makes.
    let site = "stand-in.example".to_string();
    let ends = std::time::Instant::now() + std::time::Duration::from_secs(crate::http::ICON_ASK_FOR.as_secs());
    let open = move |_url: &Url, _ends: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);

    // The one hop: read where the answer named, and the server saw only the ask's two reads.
    let h = serve_on(
        &format!("127.0.0.1:{port}"),
        vec![
            format!("HTTP/1.1 301 Moved Permanently\r\nLocation: https://{site}/elsewhere\r\n\r\n").into_bytes(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        ],
    );
    let (resp, final_url) = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, true, ends, open).unwrap();
    assert!(resp.ok());
    assert_eq!(final_url, format!("https://{site}/elsewhere"));
    assert_eq!(h.join().unwrap().len(), 2);

    // A second hop refused, the stage's "none", the third request never written.
    let h = serve_on(
        &format!("127.0.0.1:{port}"),
        vec![
            format!("HTTP/1.1 301 Moved Permanently\r\nLocation: https://{site}/second\r\n\r\n").into_bytes(),
            format!("HTTP/1.1 301 Moved Permanently\r\nLocation: https://{site}/third\r\n\r\n").into_bytes(),
        ],
    );
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, true, ends, open).err().unwrap();
    assert!(e.to_string().contains("redirect at most"), "{e}");
    assert_eq!(h.join().unwrap().len(), 2, "no third request written");
}

/// The chain's one cross-domain move (the owner's decision: one redirect to another host per
/// whole chain, spent on the ask that takes it) — the same ask follows where its site named on
/// its own host freely ([`MAX_ICON_HOPS`] of them), but a move to another host is allowed to
/// the ask with the chain's permission only, and once that permission is spent (`moves =
/// false`), a second ask of the chain follows on its own host only. A hop to an IP address
/// (no plain domain name) is refused whatever the chain says.
#[test]
fn a_chain_moves_to_another_host_once() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    // The ask's stand-in site, as in [`a_senders_icon_follows_one_redirect_at_most`]: a plain
    // domain at the loopback server's port, `open` connecting there whatever a hop names.
    let site = "stand-in.example".to_string();
    let ends = std::time::Instant::now() + std::time::Duration::from_secs(crate::http::ICON_ASK_FOR.as_secs());
    let open = move |_url: &Url, _ends: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);

    // The chain's move: the ask with the permission follows the site's one "moved" answer to
    // another host, and reads there.
    let h = serve_on(
        &format!("127.0.0.1:{port}"),
        vec![
            b"HTTP/1.1 301 Moved Permanently\r\nLocation: https://other.example/icon\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        ],
    );
    let (resp, final_url) = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, true, ends, open).unwrap();
    assert!(resp.ok());
    assert_eq!(final_url, "https://other.example/icon");
    assert_eq!(h.join().unwrap().len(), 2);

    // The permission spent: this ask (the chain's follow-up) is not let away, however the
    // server answers.
    let h = serve_on(&format!("127.0.0.1:{port}"), vec![b"HTTP/1.1 301 Moved Permanently\r\nLocation: https://elsewhere.example/i\r\n\r\n".to_vec()]);
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, false, ends, open).err().unwrap();
    assert!(e.to_string().contains("one host away"), "{e}");
    assert_eq!(h.join().unwrap().len(), 1, "the refused move's answer not read");

    // A redirect to an address (two all-digit labels) is never followed: a plain domain
    // name only, a move or not.
    let h = serve_on(&format!("127.0.0.1:{port}"), vec![b"HTTP/1.1 301 Moved Permanently\r\nLocation: https://93.184.216.34/i\r\n\r\n".to_vec()]);
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, true, ends, open).err().unwrap();
    assert!(e.to_string().contains("plain domain name"), "{e}");
    assert_eq!(h.join().unwrap().len(), 1);

    // A user-info host (`user@host`, how a URL's authority can carry more than a host) and
    // an IPv6 literal are refused the same way (each before its exchange: the user-info one
    // as no web address, the IPv6 literal in the loop's own-host rules) — a third request is
    // never written either way.
    for next in ["https://user@www.example.com/i", "https://[2001:db8::1]/i"] {
        let h = serve_on(&format!("127.0.0.1:{port}"), vec![format!("HTTP/1.1 301 Moved Permanently\r\nLocation: {next}\r\n\r\n").into_bytes()]);
        let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), &site, 100, true, ends, open).err().unwrap();
        assert!(e.to_string().contains("unexpected server response"), "{next}: {e}");
        assert_eq!(h.join().unwrap().len(), 1);
    }
}

/// [`plain_domain`]: the rules a redirect's target host must meet before the ask follows it —
/// the engine's `valid_domain` rules where net can reach. A plain domain name passes; an IP
/// address (all-digit last label), a single word, an empty label, an overlong label, a dash
/// at a label's edge, a stray character and an IPv6 literal do not.
#[test]
fn a_redirect_target_is_a_plain_domain_name() {
    for host in ["www.example.com", "dostofarm.com", "a-b.co", "x.io", "one.two.three.four"] {
        plain_domain(host).unwrap();
    }
    for host in [
        "",
        "93.184.216.34",
        "[2001:db8::1]",
        "localhost",
        "www..example.com",
        ".example.com",
        "example.com.",
        "-www.example.com",
        "www-.example.com",
        "www.exa_mple.com",
        "a.very-long-label-that-goes-on-and-on-and-on-and-on-and-on-and-on-and-on-and-and-on.example.com",
    ] {
        plain_domain(host).unwrap_err();
    }
}

/// The `www.` stage's job reaches the server: the engine names that ask's host (`www.`) in its
/// `site` — an ask of `https://www.site/favicon.ico` whose `site` still named the bare domain
/// would be refused here before a connection, and the chains' last stage would stand for
/// nothing (this review's finding). The pair the engine now builds is read whole.
#[test]
fn the_www_stages_job_reaches_the_server() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let ends = std::time::Instant::now() + std::time::Duration::from_secs(crate::http::ICON_ASK_FOR.as_secs());
    let open = move |_url: &Url, _ends: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);
    // The engine's www pair stands: the `www.` host named as the site, the ask answered.
    let h = serve_on(&format!("127.0.0.1:{port}"), vec![b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec()]);
    let (resp, final_url) =
        get_icon_with_tests(&format!("https://www.stand-in.example:{port}/favicon.ico"), "www.stand-in.example", 100, true, ends, open).unwrap();
    assert!(resp.ok());
    assert_eq!(final_url, format!("https://www.stand-in.example:{port}/favicon.ico"));
    assert_eq!(h.join().unwrap().len(), 1);
    // The old shape (the `www.` ask with the bare domain as its site) is refused still.
    let e =
        get_icon_with_tests(&format!("https://www.stand-in.example:{port}/favicon.ico"), "stand-in.example", 100, true, ends, open).err().unwrap();
    assert!(e.to_string().contains("not the site asked"), "{e}");
}

/// One ask's whole asking stands at its deadline ([`ICON_ASK_FOR`], injected short here): a
/// server that takes the connection, takes the request, and never answers, costs the ask the
/// deadline and ends it — told as a `TimedOut`, and no longer than the deadline stood (a few
/// times of it for the test's own give).
#[test]
fn a_stalled_server_costs_the_ask_its_deadline_and_no_more() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut take = [0u8; 512];
        let _ = (&s).read(&mut take); // the request (its writer is the ask)
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
    let site = "stand-in.example";
    let open = move |_: &Url, _: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);
    let ends = std::time::Instant::now() + std::time::Duration::from_millis(200);
    let began = std::time::Instant::now();
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), site, 100, true, ends, open).err().unwrap();
    let taken = began.elapsed();
    assert!(past_the_deadline(&e), "{e}");
    assert!(taken < std::time::Duration::from_millis(1600), "the ask ended at its deadline, not {taken:?}");
    h.join().unwrap();
}

/// A body that trickles a byte at a time never outlives the deadline: each read of it is
/// armed with what's left ([`Bounded`]), and the ask ends at the hour however much came.
#[test]
fn a_trickling_body_ends_at_the_deadline() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n").unwrap();
        while s.write_all(b"x").is_ok() {
            std::thread::sleep(std::time::Duration::from_millis(20)); // a byte each time: never done
        }
    });
    let site = "stand-in.example";
    let open = move |_: &Url, _: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);
    let ends = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let began = std::time::Instant::now();
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), site, 100, true, ends, open).err().unwrap();
    let taken = began.elapsed();
    assert!(past_the_deadline(&e), "{e}");
    assert!(taken < std::time::Duration::from_millis(1600), "the trickling ask ended at its deadline, not {taken:?}");
    h.join().unwrap();
}

/// A hop's second request can't be started on a deadline already spent: the first answer read
/// to the very end of the ask's time, and the hop — its connection, its writing — refused on
/// what's left (none). One request only ever reached the server.
#[test]
fn a_hop_cannot_start_past_the_deadline() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let site = "stand-in.example";
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut take = [0u8; 512];
        let _ = (&s).read(&mut take);
        std::thread::sleep(std::time::Duration::from_millis(350)); // the answer late in the ask
        s.write_all(format!("HTTP/1.1 301 Moved Permanently\r\nLocation: https://{site}/elsewhere\r\n\r\n").as_bytes()).unwrap();
        // The hop's request may come; it gets no fresh time: holding the answer past the ask's
        // deadline ends it (and the ask) there. Whether it comes at all stands on the timing —
        // waited on a moment, not forever.
        let _ = l.set_nonblocking(true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        let mut s2 = None;
        while std::time::Instant::now() < deadline {
            match l.accept() {
                Ok((s, _)) => {
                    s2 = Some(s);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = l.set_nonblocking(false);
        if let Some(mut s2) = s2 {
            let mut take = [0u8; 512];
            let _ = (&s2).read(&mut take);
            let _ = s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });
    let open = move |_: &Url, _: std::time::Instant| crate::stream::tcp("127.0.0.1", port).map(Stream::Plain);
    let ends = std::time::Instant::now() + std::time::Duration::from_millis(400);
    let began = std::time::Instant::now();
    let e = get_icon_with_tests(&format!("https://{site}:{port}/favicon.ico"), site, 100, true, ends, open).err().unwrap();
    let taken = began.elapsed();
    assert!(past_the_deadline(&e), "{e}");
    assert!(taken < std::time::Duration::from_millis(1600), "the hop ran on what was left, not a fresh bound: {taken:?}");
    h.join().unwrap();
}

/// The ask ended on its deadline: told as `TimedOut` where the deadline was checked outright,
/// and (`WouldBlock`) where the socket's own timeout, armed with what was left, ran out.
fn past_the_deadline(e: &NetError) -> bool {
    matches!(e, NetError::Io(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock))
}

/// A connect that never completes costs the ask its deadline and no more: the ask's connect —
/// its resolution waited on, every address tried — stands at `left` all told. Held in the
/// [`crate::stream`]'s own stand-in tests (the connector there can be made to hold its whole
/// budget and answer nothing, no live address's manners needed); here, the whole ask through
/// the real path: a name whose server never answers, the ask cut at its hour. `ignored` — it
/// waits on a real system resolver (`.invalid` never resolves, RFC 2606), run by hand.
#[test]
#[ignore = "waits on a real system resolver: run by hand"]
fn a_connect_that_never_completes_ends_at_the_deadline() {
    let began = std::time::Instant::now();
    let e = crate::stream::tcp_public_within("stand-in.invalid", 4343, std::time::Duration::from_millis(250)).err().unwrap();
    let taken = began.elapsed();
    assert!(past_the_deadline(&e), "{e}");
    assert!(taken < std::time::Duration::from_millis(1500), "the connect ended at the ask's deadline, not {taken:?}");
}

/// rustls reads its transport inside its own loop (`complete_io`, again and again while the
/// handshake wants read), so the hour stands on the ask's socket at every read of its
/// ([`crate::stream::Ends`]): a handshake that trickles a byte at a time — no single read ever
/// stalls, and rustls never leaves its loop — ends at the ask's deadline, told as the ask's
/// answer (the `TimedOut` its "none" reads), not as a failed handshake.
#[test]
fn a_trickling_handshake_ends_at_the_deadline() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        // A handshake record (16 KB's worth) whose body never arrives whole, dripped a byte at
        // a time: no read of it ever times out on its own, and no message is ever complete.
        s.write_all(&[0x16, 0x03, 0x03, 0x40, 0x00]).unwrap();
        while s.write_all(b"\x00").is_ok() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let ends = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let began = std::time::Instant::now();
    let e = crate::stream::tls_within(sock, "stand-in.example", ends).err().unwrap();
    let taken = began.elapsed();
    assert!(past_the_deadline(&e), "{e}");
    assert!(matches!(&e, NetError::Io(e) if e.kind() == ErrorKind::TimedOut), "the ask's answer, not a failed handshake: {e}");
    assert!(taken < std::time::Duration::from_millis(1600), "the trickle ended at the ask's deadline, not {taken:?}");
    // The client gave its socket up at the hour; the server's drip ends with it.
    drop(e);
    h.join().unwrap();
}
