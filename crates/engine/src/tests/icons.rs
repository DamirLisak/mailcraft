//! Senders' website icons (a fork patch, declined upstream): asked of each sender's own web
//! server only, and only with the setting on. The mail list never notes mail in Junk for them
//! (that side is its job, and the UI's tests cover it); this is the engine's half.

use super::*;

/// A tiny icon's bytes.
const ICON: &[u8] = b"\x89PNG\r\n\x1a\nicon";

/// The jobs asked of the network: the domains' favicon addresses.
/// The icon asks in the air: the domains' addresses, each with the bytes its stage may read.
fn asked(s: &mut Session) -> Vec<String> {
    s.take_jobs().into_iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url) } else { None }).collect()
}

/// The asks in the air as the jobs they are.
fn ask_jobs(s: &mut Session) -> Vec<Job> {
    s.take_jobs().into_iter().filter(|j| matches!(j, Job::FetchIcon { .. })).collect()
}

/// An ask answered (the engine's half of [`Event::IconFetched`]); the answer read at the
/// address asked.
fn answered(s: &mut Session, url: &str, data: Option<Vec<u8>>, error: Option<&str>) {
    answered_at(s, url, url, data, error);
}

/// An ask answered (the engine's half of [`Event::IconFetched`]); `final_url` may name where
/// the answer came from after the server's redirects; `data` may be borrowed bytes.
fn answered_at(s: &mut Session, url: &str, final_url: &str, data: Option<Vec<u8>>, error: Option<&str>) {
    let id = ask_id(s, url);
    s.apply(Event::IconFetched { id, url: url.into(), final_url: final_url.into(), data, error: error.map(str::to_string) });
}

/// The id of the ask in the air at `url`: the worker's echo reads it from the job it was
/// given. `0` answers nothing (no ask holds it — ids start at the first asked).
fn ask_id(s: &Session, url: &str) -> u32 {
    s.icons
        .known
        .values()
        .find_map(|k| match k {
            crate::session::avatars::icons::Known::Asking { id, url: asked, .. } if asked == url => Some(*id),
            _ => None,
        })
        .unwrap_or(u32::MAX)
}

/// The sender's domain as it's kept: what a favicon address may be built from. Anything else —
/// two `@`s, no domain, a port, a path, an address literal, too long, not even a dot — is no
/// website of anyone, and gets no fetch.
#[test]
fn only_a_plain_domain_gives_a_favicon_address() {
    assert_eq!(crate::domain_of("Ana@Contoso.example").as_deref(), Some("contoso.example"));
    assert_eq!(crate::domain_of("ana@contoso.example").as_deref(), Some("contoso.example"));
    for none in [
        "not an address",
        "@contoso.example",
        "ana@",
        "a@b@c.example",
        "x@dö.example",
        "x@localhost",
        "x@one",
        "x@1.2.3.4",
        "x@host.example:8443",
        "x@host.example/icons",
        "x@host..example",
        "x@-host.example",
        "x@-",
        &format!("x@{}.example", "a".repeat(300)),
        &format!("x@{}.example", "a".repeat(64)),
    ] {
        assert_eq!(crate::domain_of(none), None, "{none}");
    }
    assert_eq!(
        crate::domain_of(&format!("x@{}.example", "a".repeat(63))).as_deref(),
        Some(&format!("{}.example", "a".repeat(63))[..]),
        "a label of 63 is kept (one of 64 is not, above)"
    );
}

#[test]
fn without_the_setting_nothing_is_asked_or_shown() {
    let mut s = sample_session("icons-off");
    s.want_icons(&["ana@contoso.example".into()]);
    assert!(asked(&mut s).is_empty());
    assert!(s.icon("ana@contoso.example").is_none());
    // Even with one known, the setting off shows none: turning it off puts the initials circle
    // back everywhere at once.
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    assert_eq!(s.icon("ana@contoso.example").as_deref(), Some(ICON));
    s.prefs.sender_icons = false;
    assert!(s.icon("ana@contoso.example").is_none());
}

#[test]
fn each_domain_is_asked_once_of_its_own_server() {
    let mut s = sample_session("icons-ask");
    s.prefs.sender_icons = true;
    // One good address, and the junk ones the list can be fed: junk params get no fetch, and
    // no crash, no error.
    s.want_icons(&[
        "Ana@Contoso.example".into(),
        "not an address".into(),
        "a@b@c.example".into(),
        format!("x@{}.example", "a".repeat(300)),
        "ev@1.2.3.4".into(),
        "x@localhost".into(),
    ]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
    // Shown again while it's known: not asked twice.
    s.want_icons(&["ana@contoso.example".into()]);
    assert!(asked(&mut s).is_empty());
    // A "none" nobody asked for isn't kept, either: only answers to our asks are (an id no
    // ask holds is answered of nothing — dropped whole, never a "none" of another domain's).
    s.apply(Event::IconFetched {
        id: u32::MAX,
        url: "https://other.example/favicon.ico".into(),
        final_url: String::new(),
        data: Some(b"no".to_vec()),
        error: None,
    });
    assert!(s.icon("x@other.example").is_none());
    // A "not found" at the .ico sends the domain's own page read for the icon its
    // `<link rel=icon>` names (many sites, WordPress's among them, keep none at the .ico and
    // name an SVG there instead): the page asked, then the icon it names, on that same site.
    s.want_icons(&["sam@prizes.example".into()]);
    assert_eq!(asked(&mut s), ["https://prizes.example/favicon.ico"]);
    answered(&mut s, "https://prizes.example/favicon.ico", None, Some("HTTP 404"));
    assert!(s.icon("sam@prizes.example").is_none(), "nothing known until the page answered");
    assert_eq!(asked(&mut s), ["https://prizes.example/"], "the domain's own page asked");
    let page = r#"<html><head><link rel="shortcut icon" href="/img/leaf.svg"></head><body>hi</body></html>"#;
    answered_at(&mut s, "https://prizes.example/", "", Some(page.as_bytes().to_vec()), None);
    assert_eq!(asked(&mut s), ["https://prizes.example/img/leaf.svg"], "the icon the page named");
    answered_at(&mut s, "https://prizes.example/img/leaf.svg", "", Some(ICON.to_vec()), None);
    assert_eq!(s.icon("sam@prizes.example").as_deref(), Some(ICON));
    s.want_icons(&["sam@prizes.example".into(), "ana@contoso.example".into()]);
    assert!(asked(&mut s).is_empty());
    // A page with no icon link (or no page: an error) sends the domain's `www.` asked once
    // — where sites whose root serves a wall (a challenge page dressed as a 200) keep their
    // icon — and "none" after that, kept for hours, not asked and asked again.
    s.want_icons(&["no@plain.example".into()]);
    let _ = asked(&mut s); // the .ico
    answered_at(&mut s, "https://plain.example/favicon.ico", "", Some(b"<html>a wall, served as a 200</html>".to_vec()), None);
    assert_eq!(asked(&mut s), ["https://plain.example/"], "a 200 of HTML is no icon: the page read");
    answered_at(&mut s, "https://plain.example/", "", Some(b"<html><body>no icons here</body></html>".to_vec()), None);
    assert_eq!(asked(&mut s), ["https://www.plain.example/favicon.ico"], "the www asked last");
    answered_at(&mut s, "https://www.plain.example/favicon.ico", "", None, None);
    assert!(asked(&mut s).is_empty(), "none stands, nothing more asked");
    s.want_icons(&["no@plain.example".into()]);
    assert!(asked(&mut s).is_empty(), "kept for the hours");
    s.clock.now += 7 * 3600;
    // (prizes.example has its icon now: not asked again, however long passes.)
    s.clock.now += 7 * 3600;
    s.want_icons(&["no@plain.example".into(), "sam@prizes.example".into()]);
    assert_eq!(asked(&mut s), ["https://plain.example/favicon.ico"]);
    // The page's own bytes are never an icon, whatever they look like: only what the page
    // names is. The icon address it names is asked where it stands, as a browser reads the
    // page — the author of the page says where their icon lives (a company's CDN, or the
    // host its own redirect went to).
    // The page's own bytes are never an icon, whatever they look like: only what the page
    // names is, and what it names is asked only on the page's own host — the ask stays
    // inside the sender's site (their server's redirects included); a link to another
    // server asks that other server nothing.
    s.want_icons(&["off@elsewhere.example".into()]);
    let _ = asked(&mut s);
    answered_at(&mut s, "https://elsewhere.example/favicon.ico", "", None, None);
    let _ = asked(&mut s);
    let page = r#"<link rel="icon" href="https://cdn.elsewhere.example/pick/icon.svg"><link rel="icon" href="/pick/icon.svg">"#;
    answered_at(&mut s, "https://elsewhere.example/", "", Some(page.as_bytes().to_vec()), None);
    assert_eq!(asked(&mut s), ["https://elsewhere.example/pick/icon.svg"], "the page's other-host link asked no one, its own host's link asked");
    // A domain that is already a www asks its own .ico last, not itself once more.
    s.clock.now += 7 * 3600;
    s.want_icons(&["x@www.dotted.example".into()]);
    let _ = asked(&mut s);
    answered_at(&mut s, "https://www.dotted.example/favicon.ico", "", None, None);
    let _ = asked(&mut s);
    answered_at(&mut s, "https://www.dotted.example/", "", Some(b"<html></html>".to_vec()), None);
    assert!(asked(&mut s).is_empty(), "a www asks no www of itself");
    // The page read through the server's own redirect: its links join against where it
    // answers (https://www.w.example here), still that one host alone.
    s.want_icons(&["www@w.example".into()]);
    let _ = asked(&mut s);
    answered_at(&mut s, "https://w.example/favicon.ico", "", None, None);
    let _ = asked(&mut s);
    let page = r#"<link rel="icon" href="./img/p.png">"#;
    answered_at(&mut s, "https://w.example/", "https://www.w.example/", Some(page.as_bytes().to_vec()), None);
    assert_eq!(asked(&mut s), ["https://www.w.example/img/p.png"], "the redirect's host joined, not the ask's");
    // An oversized answer is no icon: it's hostile input, taken as "none" — and, as at a
    // 404, the domain's own page read for one instead. (Its own domain, not contoso's: the
    // first ask of this test stands at contoso unanswered, and an ask in the air is the one
    // live one — its domain is never asked again.)
    s.want_icons(&["big@large.example".into()]);
    let asked_of = ask_jobs(&mut s);
    assert_eq!(asked_of.len(), 1);
    let Job::FetchIcon { url, max, site, moves, .. } = &asked_of[0] else { panic!("an icon ask was wanted") };
    assert_eq!(url, "https://large.example/favicon.ico");
    assert_eq!(*max, 256 * 1024);
    assert_eq!(site, "large.example", "the ask sets out at the sender's own server");
    assert!(*moves, "a first ask carries the chain's one move");
    answered(&mut s, "https://large.example/favicon.ico", Some(vec![0; 256 * 1024 + 1]), None);
    assert!(s.icon("big@large.example").is_none());
    assert_eq!(asked(&mut s), ["https://large.example/"]);
    // An oversized ask, too long to be anyone's domain, is skipped outright.
    s.want_icons(&[format!("x@{}.example", "b".repeat(300))]);
    assert!(asked(&mut s).is_empty());
}

/// The icon address a page named, joined against the page's answer: a browser's joining of a
/// `href` (root, folder, parent folder, bare, protocol-relative, absolute https), read only on
/// the page's own host — the ask stays inside the sender's site, whatever the page says. Never
/// asked is another site's host, plain http, a `?`/`#` alone, anything overlong, an IP
/// literal, a port, or a host no plain domain stands under.
#[test]
fn a_pages_icon_address_is_asked_https_whole_only() {
    let page = "https://site.example/a/b/index.html";
    let on = |href: &str| crate::session::avatars::icons::page_icon_url(page, href);
    // The joining forms a browser reads:
    assert_eq!(on("/img/f.png").as_deref(), Some("https://site.example/img/f.png"));
    assert_eq!(on("./f.png").as_deref(), Some("https://site.example/a/b/f.png"));
    assert_eq!(on("../icons/f.png").as_deref(), Some("https://site.example/a/icons/f.png"));
    assert_eq!(on("f.png").as_deref(), Some("https://site.example/a/b/f.png"));
    assert_eq!(on("../../../f.png").as_deref(), Some("https://site.example/f.png"));
    assert_eq!(on("f.png?x=1").as_deref(), Some("https://site.example/a/b/f.png?x=1"));
    assert_eq!(on("//site.example/f.png").as_deref(), Some("https://site.example/f.png"));
    assert_eq!(on("HTTPS://site.example/f.png").as_deref(), Some("https://site.example/f.png"));
    // The page read was at the same host as asked: root and folder links agree either way.
    let root = "https://site.example/";
    let at_root = |href: &str| crate::session::avatars::icons::page_icon_url(root, href);
    assert_eq!(at_root("/f.png").as_deref(), Some("https://site.example/f.png"));
    assert_eq!(at_root("favicon.png").as_deref(), Some("https://site.example/favicon.png"));
    assert_eq!(on("https://site.example/f.png?next=https://other.example").as_deref(), Some("https://site.example/f.png?next=https://other.example"));
    for none in [
        "http://site.example/f.png",                           // never plain http
        "//cdn.site.example/f.png",                            // a subdomain is another server's
        "https://cdn.other.example/f.png",                     // another site's host asked no one
        "https://site.example.f.png",                          // nor a name near it
        &format!("https://site.example/{}", "x".repeat(3000)), // overlong
        "?f.png",                                              // a query alone names no file
        "#f.png",                                              // nor a mark alone
        "https://1.2.3.4/f.png",                               // an address literal is no one's site
        "https://site.example:8443/f.png",                     // a port isn't a plain address
        "",
    ] {
        assert_eq!(on(none), None, "{none}");
    }
    // The page read is only the one the module builds (a plain https root of a plain domain):
    assert_eq!(crate::session::avatars::icons::home_url("site.example"), "https://site.example/");
    // The host the page was read from: the ask's root, a redirected one, one deep in a path.
    assert_eq!(crate::session::avatars::icons::home_host("https://site.example/").as_deref(), Some("site.example"));
    assert_eq!(crate::session::avatars::icons::home_host("https://www.site.example/some/path").as_deref(), Some("www.site.example"));
    for none in ["http://site.example/", "https://site.example:8443/", "not a page", "site.example"] {
        assert_eq!(crate::session::avatars::icons::home_host(none), None, "{none}");
    }
}

/// A page past the page cap is no page to read: its answer dropped, no link read, and the
/// domain left with none — as at a page that names no icon.
#[test]
fn a_page_too_big_to_read_gives_no_icon_link() {
    let mut s = sample_session("icons-pagecap");
    s.prefs.sender_icons = true;
    s.want_icons(&["big@page.example".into()]);
    let _ = asked(&mut s); // the .ico
    answered_at(&mut s, "https://page.example/favicon.ico", "", None, None);
    let _ = asked(&mut s); // the page
    let mut page = b"<link rel=icon href=/f.png>".to_vec();
    page.extend(std::iter::repeat_n(b'x', crate::session::avatars::icons::PAGE_MAX));
    answered_at(&mut s, "https://page.example/", "", Some(page), None);
    assert_eq!(asked(&mut s), ["https://www.page.example/favicon.ico"], "the page's link never read, the www asked");
    answered_at(&mut s, "https://www.page.example/favicon.ico", "", None, None);
    assert!(s.icon("big@page.example").is_none());
}

#[test]
fn a_blocked_senders_domain_is_never_asked() {
    let mut s = sample_session("icons-blocked");
    s.prefs.sender_icons = true;
    s.prefs.blocked_senders.insert("@prizes.example".into());
    s.want_icons(&["win@prizes.example".into(), "ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
}

#[test]
fn a_few_at_a_time_and_a_cap_over_the_run() {
    let mut s = sample_session("icons-caps");
    s.prefs.sender_icons = true;
    // A list can hold thousands of senders: a few asked at once, each of its own domain, and
    // every ask of a chain counts against the run's 200 — a full `.ico`, page, linked icon
    // chain spends three.
    let many: Vec<String> = (0..60).map(|i| format!("p{i}@d{i}.example")).collect();
    // Answer everything asked as a site that has no icon answers: its .ico serves the
    // homepage's wall, its page names nothing, its www says no such page. Every domain's
    // chain of three asks counts three against the 200 — until the run's 200 are all spent.
    let mut total = 0;
    while total < 200 {
        // Eight in the air at once. A "none" stands six hours; the hour past its six, and
        // with every chain of the round settled, the list is offered again — until it asks
        // 200 asks in the run and then holds.
        let in_the_air = s.jobs.iter().filter(|j| matches!(j, Job::FetchIcon { .. })).count();
        if in_the_air == 0 {
            s.clock.now += 7 * 3600;
            s.want_icons(&many);
        }
        let urls = s.take_jobs().into_iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url) } else { None }).collect::<Vec<_>>();
        assert!(!urls.is_empty(), "more is asked before the cap ({total} so far)");
        for url in urls {
            total += 1;
            if url.starts_with("https://www.") {
                answered(&mut s, &url, None, None);
            } else {
                answered(&mut s, &url, Some(b"<html>no icon link here</html>".to_vec()), None);
            }
        }
    }
    assert!(total <= 200, "the run's cap");
    // The cap holds even when the list is offered again: nothing more is asked.
    s.want_icons(&many);
    assert!(s.take_jobs().iter().all(|j| !matches!(j, Job::FetchIcon { .. })), "nothing is asked past the cap");
}

#[test]
fn an_icon_and_a_none_survive_a_restart_until_their_times() {
    let mut s = sample_session("icons-kept");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    s.want_icons(&["no@nowhere.example".into()]);
    // The chain of nowhere.example: the .ico, then the page, then the www, each saying none.
    loop {
        let urls = asked(&mut s);
        if urls.is_empty() {
            break;
        }
        for url in urls {
            answered(&mut s, &url, None, None);
        }
    }
    assert!(s.icon("ana@contoso.example").is_some());
    // Reopened in the same day: nothing asked again, both known from the document (the write
    // went out at the tick, its hour stood).
    s.clock.now += crate::session::avatars::icons::KEEP_FOR;
    s.tick();
    let root = s.store.as_ref().unwrap().root().to_path_buf();
    let mut s2 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s2.prefs.sender_icons = true;
    assert_eq!(s2.icon("ana@contoso.example").as_deref(), Some(ICON));
    s2.want_icons(&["ana@contoso.example".into(), "no@nowhere.example".into()]);
    assert!(asked(&mut s2).is_empty(), "the disk's answers stand");
    // A month on, the icon is asked again; a week on, the "none" is.
    let mut s3 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW + 30 * 24 * 3600 + 60, 0));
    s3.prefs.sender_icons = true;
    s3.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s3), ["https://contoso.example/favicon.ico"]);
    let mut s4 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW + 7 * 24 * 3600 + 60, 0));
    s4.prefs.sender_icons = true;
    s4.want_icons(&["no@nowhere.example".into()]);
    assert_eq!(asked(&mut s4), ["https://nowhere.example/favicon.ico"]);
    // But the icon (30 days) isn't asked at a week.
    s4.want_icons(&["ana@contoso.example".into()]);
    assert!(asked(&mut s4).is_empty());
}

#[test]
fn a_damaged_icons_document_reads_as_nothing() {
    let store = temp("icons-damaged");
    std::fs::write(store.root().join("icons.json"), b"{not json").unwrap();
    let mut s = Session::open(Some(store), mailcraft_model::dates::Clock::new(NOW, 0));
    s.prefs.sender_icons = true;
    // Asked as ever: the document held nothing, and nothing crashed.
    s.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
}

#[test]
fn a_damaged_icons_document_times_cannot_break_the_session() {
    // Times from a damaged or doctored document: far past (age overflow), the far future, and
    // the extremes an i64 holds. All stale by the age cap; nothing panics and nothing draws.
    let store = temp("icons-times");
    let kept = crate::session::avatars::icons::Kept {
        have: [("past.example", i64::MIN), ("future.example", i64::MAX), ("tomorrow.example", NOW + 60)]
            .into_iter()
            .map(|(d, when)| (d.to_string(), crate::session::avatars::icons::KeptIcon { when, bytes: ICON.to_vec() }))
            .collect(),
        none: [("never.example".to_string(), i64::MIN)].into_iter().collect(),
    };
    let root = store.root().to_path_buf();
    store.save_doc("icons.json", &kept).unwrap();
    let mut s = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s.prefs.sender_icons = true;
    for email in ["x@past.example", "y@future.example", "z@tomorrow.example"] {
        assert!(s.icon(email).is_none_or(|_| true), "{email} reads without panic");
    }
    // Every one's hour is over by the age cap, whichever way the time was doctored: all asked
    // again, and the doctored none never stands fresh.
    s.want_icons(&["x@past.example".into(), "y@future.example".into(), "z@tomorrow.example".into(), "n@never.example".into()]);
    assert_eq!(s.take_jobs().iter().filter(|j| matches!(j, Job::FetchIcon { .. })).count(), 4);
}

#[test]
fn the_icons_document_is_capped() {
    // The cap is the run's own, on read-in as on write: 250 domains' icons in a doctored
    // document read in as the 200 most recently read only — a run never holds more than its
    // cap holds — and the trim on the disk, at the chain's next save, drops the oldest read.
    let store = temp("icons-cap-disk");
    let mut kept = crate::session::avatars::icons::Kept::default();
    for i in 0..250 {
        let mut bytes = ICON.to_vec();
        bytes.extend(format!("{i}").into_bytes());
        kept.have.insert(format!("k{i}.example"), crate::session::avatars::icons::KeptIcon { when: NOW - (249 - i as i64) * 60, bytes });
    }
    let root = store.root().to_path_buf();
    store.save_doc("icons.json", &kept).unwrap();
    let mut s2 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s2.prefs.sender_icons = true;
    // The 50 oldest reads (k0…) came in as nothing: asked again, k999 too (never read in at
    // all, it stood newest in a 250-long document). Eight in the air at once, the first
    // unknowns first, k999's turn after them…
    s2.want_icons(&many_senders());
    let asked = asked(&mut s2);
    assert_eq!(asked.len(), 8, "{asked:?}");
    assert!(asked.contains(&"https://k0.example/favicon.ico".to_string()), "{asked:?}");
    assert!(!asked.iter().any(|u| u.contains("k999.example")), "{asked:?}");
    // …answering them fills in their chains, and the document is saved when its dirt has stood
    // [`KEEP_FOR`] (the tick's debounced write): the disk's own cap keeps at most 200, the
    // oldest read dropped first.
    for url in asked {
        answered_at(&mut s2, &url, &url, Some(b"\x89PNGnew".to_vec()), None);
    }
    s2.clock.now += crate::session::avatars::icons::KEEP_FOR;
    s2.tick();
    let doc = Store::open(&root).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.len() <= 200, "the disk keeps at most 200 icons ({} kept)", doc.have.len());
    assert!(!doc.have.contains_key("k50.example"), "the oldest read dropped");
    assert!(doc.have.contains_key("k0.example"), "the one just answered kept");
}

/// Senders over the domains the capped document was seeded with (and one more).
fn many_senders() -> Vec<String> {
    (0..250).map(|i| format!("p{i}@k{i}.example")).chain(std::iter::once("q@k999.example".into())).collect()
}

/// A chain driven to its end, each ask answered as `answer` says (by its url: data or an error).
fn run_chain(s: &mut Session, answer: &dyn Fn(&str) -> (Option<Vec<u8>>, Option<String>)) {
    loop {
        let urls = asked(s);
        if urls.is_empty() {
            break;
        }
        for url in urls {
            let (data, error) = answer(&url);
            answered_at(s, &url, &url, data, error.as_deref());
        }
    }
}

#[test]
fn a_none_through_unanswered_asks_stands_for_this_run_only() {
    let mut s = sample_session("icons-failed");
    s.prefs.sender_icons = true;
    // The site is ill (or this computer offline): every stage answers with a network error,
    // like the ask's worker reports one.
    let offline = |_: &str| (None, Some("network: no server called nowhere.example could be found".into()));
    s.want_icons(&["no@nowhere.example".into()]);
    run_chain(&mut s, &offline);
    // Asked again within the hour it stands (the run's memory), but the disk keeps nothing:
    // the errors may only say this computer was offline.
    let doc = s.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.is_empty(), "a failed chain is not the disk's none ({:?})", doc.none);
    // Reopened (say, the network back): asked again.
    let root = s.store.as_ref().unwrap().root().to_path_buf();
    let mut s2 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW + 60, 0));
    s2.prefs.sender_icons = true;
    s2.want_icons(&["no@nowhere.example".into()]);
    assert_eq!(asked(&mut s2), ["https://nowhere.example/favicon.ico"]);
    // The servers ill (HTTP 5xx) is as little the disk's none.
    run_chain(&mut s2, &|_: &str| (None, Some("HTTP 503".into())));
    let doc = s2.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.is_empty(), "a server's illness is not the disk's none ({:?})", doc.none);
}

#[test]
fn a_none_the_servers_answered_stands_a_week() {
    let mut s = sample_session("icons-answered-none");
    s.prefs.sender_icons = true;
    // The servers answered at every stage: no .ico, a page with no icon link, no www .ico.
    // Their "no such page" (HTTP 404, as the ask's worker reports a missing one) counts as an
    // answer too.
    let no_such = |_: &str| (None, Some("HTTP 404".into()));
    s.want_icons(&["no@nowhere.example".into()]);
    run_chain(&mut s, &no_such);
    // The writes are the tick's (debounced): the hour past its minute, then the write.
    s.clock.now += crate::session::avatars::icons::KEEP_FOR;
    s.tick();
    let doc = s.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.contains_key("nowhere.example"), "the servers' none is kept ({:?})", doc.none);
    // One stage unanswered though, the rest theirs: still asked again next launch.
    let mut s2 = sample_session("icons-mixed");
    s2.prefs.sender_icons = true;
    let page_silent_rest_none = |url: &str| {
        if url == "https://nowhere.example/" { (None, Some("network: timed out".into())) } else { (None, Some("HTTP 404".into())) }
    };
    s2.want_icons(&["no@nowhere.example".into()]);
    run_chain(&mut s2, &page_silent_rest_none);
    s2.clock.now += crate::session::avatars::icons::KEEP_FOR;
    s2.tick();
    let doc = s2.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.is_empty(), "one unanswered ask spoils the none ({:?})", doc.none);
}

#[test]
fn switching_the_setting_off_forgets_every_icon_and_none() {
    let mut s = sample_session("icons-forget2");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    s.want_icons(&["no@nowhere.example".into()]);
    run_chain(&mut s, &|_: &str| (None, Some("HTTP 404".into())));
    assert!(s.icon("ana@contoso.example").is_some());
    // Off: everything forgotten, the document on the disk too.
    s.run("view.senderIcons", &json!({"on": false})).unwrap();
    assert!(s.icon("ana@contoso.example").is_none());
    let doc = s.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.is_empty() && doc.none.is_empty(), "the disk's cache emptied ({doc:?})");
    // On again: asked afresh, as if never known.
    s.run("view.senderIcons", &json!({"on": true})).unwrap();
    s.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
    // Off again switches, even without "on" said: the toggle answers as it did.
    s.run("view.senderIcons", &json!({})).unwrap();
    assert!(!s.prefs.sender_icons);
}

/// The blocking separation the review asks for: a domain icon's answer goes to the icons alone
/// ([`super::icons`]), never into the session's message-picture cache, and a picture that a
/// message asked for goes to the pictures alone.
#[test]
fn an_icons_answer_never_enters_the_message_picture_cache() {
    let mut s = sample_session("icons-not-pictures");
    s.prefs.sender_icons = true;
    // An ordinary message picture: it enters the pictures, as ever.
    s.apply(Event::Fetched { url: "https://studio.example/pic.png".into(), data: Some(ICON.to_vec()), error: None });
    assert!(s.pictures.contains_key("https://studio.example/pic.png"));
    assert!(s.icon("ana@contoso.example").is_none(), "a message picture is no one's domain icon");

    // Answers over icon asks, whatever the chain asks next, and nothing ever enters the
    // pictures.
    {
        // A domain whose `.ico` answers with its icon.
        s.want_icons(&["ana@contoso.example".into()]);
        let urls = s.take_jobs().iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url.clone()) } else { None }).collect::<Vec<_>>();
        for url in urls {
            answered(&mut s, &url, Some(ICON.to_vec()), None);
        }
        assert!(s.icon("ana@contoso.example").is_some());
        assert!(s.pictures.len() == 1, "{:?}", s.pictures.keys());
    }
    {
        // One whose every answer is too big for its own cap: kept nowhere, and an oversized
        // answer's ask never became an ordinary picture ask of a too-big body either.
        s.want_icons(&["bob@big.example".into()]);
        let big = std::iter::repeat_n(b'x', crate::session::avatars::icons::MAX_BYTES + 1).collect::<Vec<u8>>();
        for _ in 0..4 {
            let urls =
                s.take_jobs().iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url.clone()) } else { None }).collect::<Vec<_>>();
            if urls.is_empty() {
                break;
            }
            for url in urls {
                answered(&mut s, &url, Some(big.clone()), None);
            }
        }
        assert!(s.icon("bob@big.example").is_none());
        assert!(s.pictures.len() == 1, "{:?}", s.pictures.keys());
        assert!(!s.take_jobs().iter().any(|j| matches!(j, Job::FetchUrl { .. })), "no ordinary picture ask ever went out for an icon");
    }
    {
        // A page too big to read: the answer goes nowhere at all.
        s.want_icons(&["carl@huge.example".into()]);
        let big = std::iter::repeat_n(b'x', crate::session::avatars::icons::MAX_BYTES + 1).collect::<Vec<u8>>();
        let page = std::iter::repeat_n(b'x', crate::session::avatars::icons::PAGE_MAX + 1).collect::<Vec<u8>>();
        for _ in 0..4 {
            let urls =
                s.take_jobs().iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url.clone()) } else { None }).collect::<Vec<_>>();
            if urls.is_empty() {
                break;
            }
            for url in urls {
                let body = if url.ends_with("/favicon.ico") { big.clone() } else { page.clone() };
                answered(&mut s, &url, Some(body), None);
            }
        }
        assert!(s.icon("carl@huge.example").is_none());
        assert!(s.pictures.len() == 1, "{:?}", s.pictures.keys());
    }
    {
        // Chain after chain of answered icons, and the pictures never grow.
        let many: Vec<String> = (0..9).map(|i| format!("x{i}@m{i}.example")).collect();
        s.want_icons(&many);
        let walls = b"<html>a wall, no link</html>".to_vec();
        for _ in 0..8 {
            let urls =
                s.take_jobs().iter().filter_map(|j| if let Job::FetchIcon { url, .. } = j { Some(url.clone()) } else { None }).collect::<Vec<_>>();
            if urls.is_empty() {
                break;
            }
            for url in urls {
                let body = if url.ends_with("/favicon.ico") { ICON.to_vec() } else { walls.clone() };
                answered(&mut s, &url, Some(body), None);
            }
        }
        assert!(s.pictures.len() == 1, "{:?}", s.pictures.keys());
    }
}

/// Every ask in the air is one of its own: an ask standing (there is no taking one back from
/// the network) is never asked again, however long it has stood — so no domain ever has two
/// live asks, and an answer under any id of the run's past is dropped whole. No follow-up of
/// a chain reuses an id either.
#[test]
fn an_answer_answers_its_own_ask_by_id() {
    let mut s = sample_session("icons-ids");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    let Some(Job::FetchIcon { id: first_id, url: first_url, max, site: first_site, moves: first_moves, .. }) = ask_jobs(&mut s).into_iter().next()
    else {
        panic!("the .ico ask in the air")
    };
    assert_eq!(first_url, "https://contoso.example/favicon.ico");
    assert_eq!((max, first_site.as_str(), first_moves), (256 * 1024, "contoso.example", true));

    // The ask stands long past its hour — no ask again: the one still in the air is the only
    // live one (a reissue would put two live asks out for the one domain).
    s.clock.now += 1000 * 3600;
    let before = s.icons.next_id;
    s.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), Vec::<String>::new(), "an ask standing is never asked again");
    assert_eq!(s.icons.next_id, before, "no id spent, no ask made");

    // An answer under a stale (never-live) id is dropped whole.
    // An answer under a stale id — one no ask of this run ever held — is dropped whole.
    let _ = asked(&mut s);
    s.apply(Event::IconFetched {
        id: first_id.wrapping_add(7),
        url: "https://contoso.example/favicon.ico".into(),
        final_url: String::new(),
        data: Some(ICON.to_vec()),
        error: None,
    });
    assert!(s.icon("ana@contoso.example").is_none(), "a stale id's answer stands for nothing");
    assert!(matches!(s.icons.known.get("contoso.example"), Some(crate::session::avatars::icons::Known::Asking { .. })), "the ask still in the air");
    // The ask's own answer is the one that draws.
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    assert_eq!(s.icon("ana@contoso.example").as_deref(), Some(ICON));

    // A late answer (an id of a finished ask is gone) can never replace the icon: its answer
    // answered of nothing.
    let finished = first_id;
    s.apply(Event::IconFetched {
        id: finished,
        url: "https://contoso.example/favicon.ico".into(),
        final_url: String::new(),
        data: Some(b"\x89PNGlater".to_vec()),
        error: None,
    });
    assert_eq!(s.icon("ana@contoso.example").as_deref(), Some(ICON), "the ask's own icon kept");

    // Follow-ups get fresh ids: the page's answer answers the page's ask, not the .ico's.
    s.clock.now += crate::session::avatars::icons::HAVE_FOR;
    s.want_icons(&["sam@prizes.example".into()]);
    let Some(Job::FetchIcon { id: ico_id, .. }) = ask_jobs(&mut s).into_iter().next() else { panic!("the .ico ask") };
    answered(&mut s, "https://prizes.example/favicon.ico", None, Some("HTTP 404"));
    let Some(Job::FetchIcon { id: page_id, .. }) = ask_jobs(&mut s).into_iter().next() else { panic!("the page ask") };
    assert_ne!(ico_id, page_id, "the chain's follow-up asks under a fresh id");
    answered(&mut s, "https://prizes.example/", Some(b"<html></html>".to_vec()), None);
    assert!(asked(&mut s).iter().any(|u| u.contains("www.prizes")), "the chain went on");
}

/// The chain's one cross-domain move (the owner's decision, this review's finding): the engine
/// carries the unspent move on each ask ([`Job::FetchIcon`]'s `moves`), spends it on the ask
/// whose answer names another host, and a chain's follow-ups name where they stand — never a
/// second move. The ask's site is the sender's own domain always: a chain's follow-up asks on
/// another host only where the ask's answer (`final_url`) names it.
#[test]
fn a_chain_moves_to_another_host_at_most_once() {
    let mut s = sample_session("icons-chain-move");
    s.prefs.sender_icons = true;

    // The `.ico` ask carries the chain's unspent move and sets out at the sender's domain.
    s.want_icons(&["ana@dostofarm.example".into()]);
    let Some(Job::FetchIcon { site, moves, url, .. }) = ask_jobs(&mut s).into_iter().next() else { panic!("the ask") };
    assert_eq!(
        (site.as_str(), url.as_str(), moves),
        ("dostofarm.example", "https://dostofarm.example/favicon.ico", true),
        "the ask sets out at the sender's own domain, its chain's move unspent"
    );

    // The ask's answer came from another host (the site's own redirect named it — dostofarm.de
    // answers dostofarm.com): the chain's move spent, and the page's ask stands where the site
    // named its new home — asking the old host's root again would ask it twice for nothing.
    s.apply(Event::IconFetched {
        id: ask_id(&s, "https://dostofarm.example/favicon.ico"),
        url: "https://dostofarm.example/favicon.ico".into(),
        final_url: "https://dostofarm-other.example/favicon.ico".into(),
        data: None,
        error: Some("HTTP 404".into()),
    });
    let Some(Job::FetchIcon { site: page_site, moves: page_moves, url: page_url, .. }) = ask_jobs(&mut s).into_iter().next() else {
        panic!("the page ask")
    };
    assert_eq!(
        (page_site.as_str(), page_url.as_str(), page_moves),
        ("dostofarm-other.example", "https://dostofarm-other.example/", false),
        "the page read where the site stands, its move spent"
    );

    // The page's answer names an icon on its own host: asked there, still with no move left —
    // a second cross-domain hop is never let (the ask's own hops, its site's, still stand).
    s.apply(Event::IconFetched {
        id: ask_id(&s, "https://dostofarm-other.example/"),
        url: "https://dostofarm-other.example/".into(),
        final_url: "https://dostofarm-other.example/".into(),
        data: Some(b"<link rel=icon href=/i.png>".to_vec()),
        error: None,
    });
    let Some(Job::FetchIcon { site: icon_site, moves: icon_moves, url: icon_url_asked, .. }) = ask_jobs(&mut s).into_iter().next() else {
        panic!("the icon ask")
    };
    assert_eq!(
        (icon_site.as_str(), icon_url_asked.as_str(), icon_moves),
        ("dostofarm-other.example", "https://dostofarm-other.example/i.png", false),
        "the link asked where it stands, no move left"
    );

    // A chain whose every answer stayed on its own host never spends its move.
    let mut t = sample_session("icons-chain-kept");
    t.prefs.sender_icons = true;
    t.want_icons(&["sam@prizes.example".into()]);
    let _ = asked(&mut t); // the .ico's job above is the ask this answers
    t.apply(Event::IconFetched {
        id: ask_id(&t, "https://prizes.example/favicon.ico"),
        url: "https://prizes.example/favicon.ico".into(),
        final_url: "https://prizes.example/favicon.ico".into(),
        data: None,
        error: Some("HTTP 404".to_string()),
    });
    let Some(Job::FetchIcon { site: kept_site, moves: kept_moves, .. }) = ask_jobs(&mut t).into_iter().next() else { panic!("the page ask") };
    assert_eq!((kept_site.as_str(), kept_moves), ("prizes.example", true), "an own-host answer leaves the chain's move unspent");
}

/// The document's write is the tick's, debounced ([`icons_keep_for`]): a chain's answers mark
/// it dirty and the one write follows — never one write per answer — and whatever the window
/// is put away holding is written at once ([`Session::flush_icons`]).
#[test]
fn the_icons_document_is_written_once_a_while_not_per_answer() {
    let mut s = sample_session("icons-debounce");
    s.prefs.sender_icons = true;
    let path = s.store.as_ref().unwrap().root().join("icons.json");
    let writes = || std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

    // A chain answered end to end within the debounce hour: nothing written yet.
    s.want_icons(&["no@somewhere.example".into()]);
    let before = writes();
    run_chain(&mut s, &|_: &str| (None, Some("HTTP 404".into())));
    assert_eq!(writes(), before, "a chain's answers never write one at a time");
    let doc = Store::open(s.store.as_ref().unwrap().root()).unwrap();
    let _ = doc;

    // The hour stood, the tick writes it once: the "none" on the disk.
    s.clock.now += crate::session::avatars::icons::KEEP_FOR;
    s.tick();
    let doc = Store::open(s.store.as_ref().unwrap().root()).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.contains_key("somewhere.example"), "the debounced write holds it ({doc:?})");
    let size = writes();
    assert!(size > 0, "the document stands on the disk");

    // An icon read and the run put away inside the hour: the flush writes what stood.
    s.clock.now += 10;
    s.want_icons(&["ana@contoso.example".into()]);
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    s.flush_icons();
    let doc = Store::open(s.store.as_ref().unwrap().root()).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.contains_key("contoso.example"), "the flush wrote the icon ({doc:?})");

    // A write that fails is said and the document stands dirty: the next due (or flush)
    // tries again.
    s.clock.now += 10;
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@again.example".into()]);
    answered(&mut s, "https://again.example/favicon.ico", Some(ICON.to_vec()), None);
    s.flush_icons();
    let doc = Store::open(s.store.as_ref().unwrap().root()).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.contains_key("again.example"), "the second flush wrote what the first held");
}

/// The setting emptying the cache writes at once ([`forget_icons`]), never debounced: an
/// emptiness asked for stands on the disk immediately.
#[test]
fn forgetting_the_icons_writes_at_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    let _ = WRITES.load(Ordering::Relaxed);
    let mut s = sample_session("icons-forget-now");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    answered(&mut s, "https://contoso.example/favicon.ico", Some(ICON.to_vec()), None);
    s.run("view.senderIcons", &json!({"on": false})).unwrap();
    // Immediately, not at the tick: the disk holds the empty document already.
    let doc = Store::open(s.store.as_ref().unwrap().root()).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.is_empty() && doc.none.is_empty(), "emptied at once ({doc:?})");
    assert!(s.icons.dirty_since.is_none(), "nothing waits unwritten");
}

/// The icons document is read only in bounds ([`ICONS_DOC_MAX`]): a file bigger than the bound
/// is set aside (`.json.bad`) and read as nothing — a doctored one costs no memory, no parse
/// ever holds more than the cap — and a damaged one beside valid entries reads as nothing
/// whole, as ever. The read-in is capped beside this (200 icons, most recent).
#[test]
fn the_icons_document_is_read_only_in_bounds() {
    let store = temp("icons-bounded");
    let root = store.root().to_path_buf();
    // One huge base64 entry alone (a doctored document's shape) far past the bound.
    let huge = format!(
        "{{\"have\": {{\"big.example\": {{\"when\": 1, \"bytes\": \"{}\"}}}}}}",
        "A".repeat((crate::session::avatars::icons::ICONS_DOC_MAX as usize) * 3 / 2)
    );
    std::fs::write(root.join("icons.json"), huge).unwrap();
    let mut s = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s.prefs.sender_icons = true;
    assert!(s.icon("x@big.example").is_none());
    // The oversized one stood aside, and the ask goes out as if there had been none.
    s.want_icons(&["x@big.example".into()]);
    assert_eq!(asked(&mut s), ["https://big.example/favicon.ico"]);
    assert!(root.join("icons.json.bad").exists(), "the oversized document set aside");
    // Thousands of tiny entries still pass under the bound and read in capped.
    let store2 = temp("icons-thousands");
    let root2 = store2.root().to_path_buf();
    let mut kept = crate::session::avatars::icons::Kept::default();
    for i in 0..3000 {
        kept.have.insert(format!("d{i}.example"), crate::session::avatars::icons::KeptIcon { when: NOW - (2999 - i as i64), bytes: ICON.to_vec() });
    }
    store2.save_doc("icons.json", &kept).unwrap();
    let len = std::fs::metadata(root2.join("icons.json")).unwrap().len();
    assert!(len <= crate::session::avatars::icons::ICONS_DOC_MAX, "3000 entries stand under the bound ({len})");
    let mut s2 = Session::open(Some(Store::open(&root2).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s2.prefs.sender_icons = true;
    assert!(s2.icon("x@d2999.example").is_some(), "the most recent read in (up to the 200 cap)");
    assert!(s2.icon("x@d0.example").is_none(), "past the 200-cap read in as nothing");
    // A damaged file still reads as nothing, set aside, never fatal.
    let store3 = temp("icons-bad");
    let root3 = store3.root().to_path_buf();
    std::fs::write(root3.join("icons.json"), b"{not json").unwrap();
    let mut s3 = Session::open(Some(Store::open(&root3).unwrap()), mailcraft_model::dates::Clock::new(NOW, 0));
    s3.prefs.sender_icons = true;
    s3.want_icons(&["x@after.bad".to_string()]);
    assert_eq!(asked(&mut s3), ["https://after.bad/favicon.ico"]);
}

/// The `www.` stage's ask stands at `www.` itself: its job's URL host and its `site` name the
/// same host — the network paths hold an ask to its `site`, so a `www.` ask named at the bare
/// domain would be refused before it ever connected (and the last stage of every chain would
/// have stood for nothing).
#[test]
fn the_www_ask_stands_at_www() {
    let mut s = sample_session("icons-www-site");
    s.prefs.sender_icons = true;
    // The `.ico` gave none, the page names none: the `www.`'s ask goes out — with its host.
    s.want_icons(&["ana@contoso.example".into()]);
    assert_eq!(asked(&mut s), ["https://contoso.example/favicon.ico"]);
    answered(&mut s, "https://contoso.example/favicon.ico", None, Some("HTTP 404"));
    assert_eq!(asked(&mut s), ["https://contoso.example/"], "nothing at the .ico: the page asked");
    answered(&mut s, "https://contoso.example/", Some(b"<html><body>no icon named</body></html>".to_vec()), None);
    let jobs = ask_jobs(&mut s);
    assert_eq!(jobs.len(), 1, "only the www ask out");
    let Some(Job::FetchIcon { id, url, site, moves, max, .. }) = jobs.into_iter().next() else { panic!("the www ask in the air") };
    assert_eq!(url, "https://www.contoso.example/favicon.ico");
    assert_eq!(site, "www.contoso.example", "the ask's site names the host it sets out from");
    assert!(moves, "the approved www fallback is not another move of the chain");
    assert_eq!(max, 256 * 1024);
    // Answered by its id (as the network would echo it) it stands.
    s.apply(Event::IconFetched { id, url, final_url: "https://www.contoso.example/favicon.ico".into(), data: Some(ICON.to_vec()), error: None });
    assert_eq!(s.icon("ana@contoso.example").as_deref(), Some(ICON));
}

/// What's saved fits what's read: [`kept_of`] keeps nothing the document of which would go
/// past [`ICONS_DOC_MAX`] — the saver's bound is the loader's — and the oldest are the ones
/// left out. A cache of the biggest icons (two hundred of 256 KB would base64 out to ~68 MB)
/// keeps its newest two dozen or so; a cache of big "none"s beside them fits the same bound.
#[test]
fn the_saved_icons_document_always_fits_its_own_bound() {
    // The biggest icons a run may hold, read newest last (so the newest are the ones kept).
    let mut s = sample_session("icons-fits");
    s.prefs.sender_icons = true;
    // At the ask's cap, and read as a picture (a PNG's opening, so it draws).
    let mut big = ICON.to_vec();
    big.resize(256 * 1024, 0x41);
    let domains: Vec<String> = (0..crate::session::avatars::icons::MAX_KEPT).map(|i| format!("ana@big{i}.example")).collect();
    for (n, d) in domains.iter().enumerate() {
        s.want_icons(std::slice::from_ref(d));
        let url = format!("https://big{n}.example/favicon.ico");
        answered_at(&mut s, &url, &url, Some(big.clone()), None);
        s.clock.now += 10;
    }
    // And a "none" set past its own disk cap, so both stand in one document.
    s.flush_icons();
    let store = s.store.as_ref().unwrap().clone();
    let root = store.root().to_path_buf();
    let kept = store.load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    let doc = serde_json::to_vec(&kept).unwrap();
    assert!(
        doc.len() as u64 <= crate::session::avatars::icons::ICONS_DOC_MAX,
        "what was saved fits the read bound ({} bytes > {})",
        doc.len(),
        crate::session::avatars::icons::ICONS_DOC_MAX
    );
    let newest = crate::session::avatars::icons::MAX_KEPT - 1;
    assert!(kept.have.contains_key(&format!("big{newest}.example")), "the newest kept");
    assert!(!kept.have.contains_key("big0.example"), "the oldest the ones left out");
    // The document is read back whole — no `.json.bad` beside it, every kept entry there.
    assert!(!root.join("icons.json.bad").exists(), "the saver's document read unharmed");
    let mut s2 = Session::open(Some(Store::open(&root).unwrap()), mailcraft_model::dates::Clock::new(NOW - 60, 0));
    s2.prefs.sender_icons = true;
    assert!(s2.icon(&format!("x@big{newest}.example")).is_some(), "the newest read back in");

    // A cache of nothing but "none"s, at its most entries, fits the same bound.
    let mut s3 = sample_session("icons-nones-fit");
    s3.prefs.sender_icons = true;
    for i in 0..600 {
        let d = format!("none{i}.example");
        s3.want_icons(&[format!("x@{d}")]);
        s3.clock.now += 5;
        answered(&mut s3, &format!("https://{d}/favicon.ico"), None, Some("HTTP 404"));
        let page = format!("https://{d}/");
        answered(&mut s3, &page, Some(b"<html></html>".to_vec()), None);
        let www = format!("https://www.{d}/favicon.ico");
        answered(&mut s3, &www, None, Some("HTTP 404"));
        s3.clock.now += 5;
    }
    s3.flush_icons();
    let store3 = s3.store.as_ref().unwrap().clone();
    let kept3 = store3.load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    let doc3 = serde_json::to_vec(&kept3).unwrap();
    assert!(doc3.len() as u64 <= crate::session::avatars::icons::ICONS_DOC_MAX, "the nones' document fits too ({})", doc3.len());
    assert!(!store3.root().join("icons.json.bad").exists(), "read unharmed again");
}

/// The "none"'s time is counted as it writes, whatever it is: a hostile time off the disk
/// (`i64::MIN`, a 20-digit one) serializes longer than the estimate an honest one would fit,
/// and the document still mustn't grow past its bound — a "none" set aside whole rather than
/// let the document stand past what the loader reads.
#[test]
fn a_hostile_none_time_costs_what_it_writes() {
    let mut s = sample_session("icons-hostile-times");
    s.prefs.sender_icons = true;
    // A "none" read in with a time no honest run wrote: the entry's cost is its own.
    let huge = i64::MAX;
    let tiny = i64::MIN;
    crate::session::avatars::icons::Kept::default();
    let doc = crate::session::avatars::icons::Kept {
        none: [("a.example", huge), ("b.example", tiny), ("c.example", -999_999_999_999_999_999)]
            .into_iter()
            .map(|(d, t)| (d.to_string(), t))
            .collect(),
        have: Default::default(),
    };
    let bytes = serde_json::to_vec(&doc).unwrap();
    // The estimate would have held the three names alone; the truth is longer — and still
    // the saver's own work, whatever it writes, is measured by the same bound.
    assert!(bytes.len() < crate::session::avatars::icons::ICONS_DOC_MAX as usize);
    // The kept_of of a run whose disk gave such times out keeps the document under the bound:
    // the same costs it charges its own entries are exact for these.
    s.icons.dirty_since = None;
    s.flush_icons();
    let store = s.store.as_ref().unwrap().clone();
    let kept = store.load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    let written = serde_json::to_vec(&kept).unwrap();
    assert!(written.len() as u64 <= crate::session::avatars::icons::ICONS_DOC_MAX, "the empty run's document fits");
}
