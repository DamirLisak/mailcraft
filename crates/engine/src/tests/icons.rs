//! Senders' website icons (a fork patch, declined upstream): asked of each sender's own web
//! server only, and only with the setting on. The mail list never notes mail in Junk for them
//! (that side is its job, and the UI's tests cover it); this is the engine's half.

use super::*;

/// A tiny icon's bytes.
const ICON: &[u8] = b"\x89PNG\r\n\x1a\nicon";

/// The jobs asked of the network: the domains' favicon addresses.
fn asked(s: &mut Session) -> Vec<String> {
    s.take_jobs().into_iter().filter_map(|j| if let Job::FetchUrl { url } = j { Some(url) } else { None }).collect()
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
    s.apply(Event::Fetched { url: "https://contoso.example/favicon.ico".into(), data: Some(ICON.to_vec()), error: None });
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
    // A "none" nobody asked for isn't kept, either: only answers to our asks are.
    s.apply(Event::Fetched { url: "https://other.example/favicon.ico".into(), data: Some(b"no".to_vec()), error: None });
    assert!(s.icon("x@other.example").is_none());
    // A "not found" at the .ico sends the domain's own page read for the icon its
    // `<link rel=icon>` names (many sites, WordPress's among them, keep none at the .ico and
    // name an SVG there instead): the page asked, then the icon it names, on that same site.
    s.want_icons(&["sam@prizes.example".into()]);
    assert_eq!(asked(&mut s), ["https://prizes.example/favicon.ico"]);
    s.apply(Event::Fetched { url: "https://prizes.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    assert!(s.icon("sam@prizes.example").is_none(), "nothing known until the page answered");
    assert_eq!(asked(&mut s), ["https://prizes.example/"], "the domain's own page asked");
    let page = r#"<html><head><link rel="shortcut icon" href="/img/leaf.svg"></head><body>hi</body></html>"#;
    s.apply(Event::Fetched { url: "https://prizes.example/".into(), data: Some(page.as_bytes().to_vec()), error: None });
    assert_eq!(asked(&mut s), ["https://prizes.example/img/leaf.svg"], "the icon the page named");
    s.apply(Event::Fetched { url: "https://prizes.example/img/leaf.svg".into(), data: Some(ICON.to_vec()), error: None });
    assert_eq!(s.icon("sam@prizes.example").as_deref(), Some(ICON));
    s.want_icons(&["sam@prizes.example".into(), "ana@contoso.example".into()]);
    assert!(asked(&mut s).is_empty());
    // A page with no icon link (or no page: an error) sends the domain's `www.` asked once
    // — where sites whose root serves a wall (a challenge page dressed as a 200) keep their
    // icon — and "none" after that, kept for hours, not asked and asked again.
    s.want_icons(&["no@plain.example".into()]);
    let _ = asked(&mut s); // the .ico
    s.apply(Event::Fetched {
        url: "https://plain.example/favicon.ico".into(),
        data: Some(b"<html>a wall, served as a 200</html>".to_vec()),
        error: None,
    });
    assert_eq!(asked(&mut s), ["https://plain.example/"], "a 200 of HTML is no icon: the page read");
    s.apply(Event::Fetched { url: "https://plain.example/".into(), data: Some(b"<html><body>no icons here</body></html>".to_vec()), error: None });
    assert_eq!(asked(&mut s), ["https://www.plain.example/favicon.ico"], "the www asked last");
    s.apply(Event::Fetched { url: "https://www.plain.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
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
    s.want_icons(&["off@elsewhere.example".into()]);
    let _ = asked(&mut s);
    s.apply(Event::Fetched { url: "https://elsewhere.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    let _ = asked(&mut s);
    let page = r#"<link rel="icon" href="https://cdn.elsewhere.example/pick/icon.svg">"#;
    s.apply(Event::Fetched { url: "https://elsewhere.example/".into(), data: Some(page.as_bytes().to_vec()), error: None });
    assert_eq!(asked(&mut s), ["https://cdn.elsewhere.example/pick/icon.svg"]);
    // A domain that is already a www asks its own .ico last, not itself once more.
    s.clock.now += 7 * 3600;
    s.want_icons(&["x@www.dotted.example".into()]);
    let _ = asked(&mut s);
    s.apply(Event::Fetched { url: "https://www.dotted.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    let _ = asked(&mut s);
    s.apply(Event::Fetched { url: "https://www.dotted.example/".into(), data: Some(b"<html></html>".to_vec()), error: None });
    assert!(asked(&mut s).is_empty(), "a www asks no www of itself");
    // A same-site subdomain (the www of it) is the sender's own site still.
    s.want_icons(&["www@w.example".into()]);
    let _ = asked(&mut s);
    s.apply(Event::Fetched { url: "https://w.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    let _ = asked(&mut s);
    let page = r#"<link rel="icon" href="//www.w.example/img/p.png">"#;
    s.apply(Event::Fetched { url: "https://w.example/".into(), data: Some(page.as_bytes().to_vec()), error: None });
    assert_eq!(asked(&mut s), ["https://www.w.example/img/p.png"]);
    // An oversized answer is no icon: it's hostile input, taken as "none" — and, as at a
    // 404, the domain's own page read for one instead.
    s.want_icons(&["big@contoso.example".into()]);
    let asked_of = s.take_jobs();
    assert_eq!(asked_of, [Job::FetchUrl { url: "https://contoso.example/favicon.ico".into() }]);
    s.apply(Event::Fetched { url: "https://contoso.example/favicon.ico".into(), data: Some(vec![0; 128 * 1024 + 1]), error: None });
    assert!(s.icon("big@contoso.example").is_none());
    assert_eq!(asked(&mut s), ["https://contoso.example/"]);
    // An oversized ask, too long to be anyone's domain, is skipped outright.
    s.want_icons(&[format!("x@{}.example", "b".repeat(300))]);
    assert!(asked(&mut s).is_empty());
}

/// The icon address a page named, joined to the page it named it on: https only, on a plain
/// host, nothing overlong or strange. Where the page points is asked — a company's CDN, or
/// the host its own redirect went to, is who its author has the address for; never asked is
/// plain http, a bare path, an overlong one, or anything no plain host stands under.
#[test]
fn a_pages_icon_address_is_asked_https_whole_only() {
    let page = "https://site.example/";
    let on = |href: &str| crate::session::avatars::icons::page_icon_url(page, href);
    assert_eq!(on("/img/f.png").as_deref(), Some("https://site.example/img/f.png"));
    assert_eq!(on("//cdn.site.example/f.png").as_deref(), Some("https://cdn.site.example/f.png"));
    assert_eq!(on("https://site.example/f.png?x=1").as_deref(), Some("https://site.example/f.png?x=1"));
    assert_eq!(on("https://cdn.other.example/f.png").as_deref(), Some("https://cdn.other.example/f.png"));
    // A query that names another address asks that other server nothing: the request stays on
    // the href's own host.
    assert_eq!(on("https://site.example/f.png?next=https://other.example").as_deref(), Some("https://site.example/f.png?next=https://other.example"));
    for none in [
        "http://site.example/f.png",                           // never plain http
        "favicon.png",                                         // a path on its own: no plain rule puts it anywhere
        &format!("https://site.example/{}", "x".repeat(3000)), // overlong
        "https://site.example:8443/f.png",                     // a port isn't a plain address
        "",
    ] {
        assert_eq!(on(none), None, "{none}");
    }
    // The page read is only the one the module builds (a plain https root of a plain domain):
    assert_eq!(crate::session::avatars::icons::home_url("site.example"), "https://site.example/");
    assert_eq!(crate::session::avatars::icons::home_host("https://site.example/").as_deref(), Some("site.example"));
    for none in ["http://site.example/", "https://site.example/a", "https://site.example:8443/", "https://site.example", "not a page"] {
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
    s.apply(Event::Fetched { url: "https://page.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    let _ = asked(&mut s); // the page
    let mut page = b"<link rel=icon href=/f.png>".to_vec();
    page.extend(std::iter::repeat_n(b'x', crate::session::avatars::icons::PAGE_MAX));
    s.apply(Event::Fetched { url: "https://page.example/".into(), data: Some(page), error: None });
    assert_eq!(asked(&mut s), ["https://www.page.example/favicon.ico"], "the page's link never read, the www asked");
    s.apply(Event::Fetched { url: "https://www.page.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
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
    // A list can hold thousands of senders: a few asked at once, each of its own domain.
    let many: Vec<String> = (0..60).map(|i| format!("p{i}@d{i}.example")).collect();
    s.want_icons(&many);
    assert_eq!(asked(&mut s).len(), 8);
    // …at most 200 over the run, whatever the list holds. (A worker gone lets a domain be
    // asked again after two minutes; the cap counts the asks either way.)
    let mut total = 8;
    while total < 200 {
        s.clock.now += 121;
        s.want_icons(&many);
        let got = asked(&mut s);
        let before = total;
        total += got.len();
        assert!(!got.is_empty(), "more can be asked before the cap ({before} so far)");
        assert!(total <= 200, "the run's cap");
    }
    s.want_icons(&many);
    assert!(asked(&mut s).is_empty(), "nothing is asked past the cap");
}

#[test]
fn an_icon_and_a_none_survive_a_restart_until_their_times() {
    let mut s = sample_session("icons-kept");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    s.apply(Event::Fetched { url: "https://contoso.example/favicon.ico".into(), data: Some(ICON.to_vec()), error: None });
    s.want_icons(&["no@nowhere.example".into()]);
    // The chain of nowhere.example: the .ico, then the page, then the www, each saying none.
    loop {
        let urls = asked(&mut s);
        if urls.is_empty() {
            break;
        }
        for url in urls {
            s.apply(Event::Fetched { url, data: None, error: None });
        }
    }
    assert!(s.icon("ana@contoso.example").is_some());
    // Reopened in the same day: nothing asked again, both known from the document.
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
fn the_icons_document_is_capped() {
    // The cap is on what's written: 250 domains' icons in, at most 200 back on the disk, the
    // oldest read dropped first. (One run asks at most 200 anyway; this makes the trim
    // reachable without counting on it.)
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
    // All 250 came in (none was dropped at read-in; the ask's own caps decide asking)…
    s2.want_icons(&many_senders());
    assert_eq!(asked(&mut s2), ["https://k999.example/favicon.ico"], "everything known was kept in");
    // …the one unknown domain asked; its answer saves a trimmed document: the oldest read
    // (k0…) dropped first.
    s2.apply(Event::Fetched { url: "https://k999.example/favicon.ico".into(), data: Some(b"\x89PNGnew".to_vec()), error: None });
    let doc = Store::open(&root).unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.have.len() <= 200, "the disk keeps at most 200 icons ({} kept)", doc.have.len());
    assert!(!doc.have.contains_key("k0.example"), "the oldest read dropped");
    assert!(doc.have.contains_key("k999.example"), "the one just answered kept");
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
            s.apply(Event::Fetched { url, data, error });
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
    let doc = s2.store.as_ref().unwrap().load_doc::<crate::session::avatars::icons::Kept>("icons.json").unwrap();
    assert!(doc.none.is_empty(), "one unanswered ask spoils the none ({:?})", doc.none);
}

#[test]
fn switching_the_setting_off_forgets_every_icon_and_none() {
    let mut s = sample_session("icons-forget2");
    s.prefs.sender_icons = true;
    s.want_icons(&["ana@contoso.example".into()]);
    s.apply(Event::Fetched { url: "https://contoso.example/favicon.ico".into(), data: Some(ICON.to_vec()), error: None });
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
