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
    // A "not found" is a "none", not an error: kept for hours, not asked and asked again.
    s.want_icons(&["sam@prizes.example".into()]);
    assert_eq!(asked(&mut s), ["https://prizes.example/favicon.ico"]);
    s.apply(Event::Fetched { url: "https://prizes.example/favicon.ico".into(), data: None, error: Some("HTTP 404".into()) });
    assert!(s.icon("sam@prizes.example").is_none());
    s.want_icons(&["sam@prizes.example".into(), "ana@contoso.example".into()]);
    assert!(asked(&mut s).is_empty());
    s.clock.now += 7 * 3600;
    s.want_icons(&["sam@prizes.example".into()]);
    assert_eq!(asked(&mut s), ["https://prizes.example/favicon.ico"]);
    // An oversized answer is no icon: it's hostile input, taken as "none".
    s.want_icons(&["big@contoso.example".into()]);
    let asked_of = s.take_jobs();
    assert_eq!(asked_of, [Job::FetchUrl { url: "https://contoso.example/favicon.ico".into() }]);
    s.apply(Event::Fetched { url: "https://contoso.example/favicon.ico".into(), data: Some(vec![0; 128 * 1024 + 1]), error: None });
    assert!(s.icon("big@contoso.example").is_none());
    // An oversized ask, too long to be anyone's domain, is skipped outright.
    s.want_icons(&[format!("x@{}.example", "b".repeat(300))]);
    assert!(asked(&mut s).is_empty());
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
