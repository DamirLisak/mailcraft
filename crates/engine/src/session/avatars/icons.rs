//! Senders' website icons in the mail list — a fork patch, declined upstream (the owner's answer
//! to a request was: BIMI, Gravatar and favicon lookups aren't planned, each one tells an outside
//! server who is writing to you): the icon the sender's own web server serves at its
//! `favicon.ico` address, asked ([`Job::FetchIcon`]) only once the user turned the setting on.
//! Asking tells that server that this computer receives its mail, so these guardrails hold:
//! off until the user turns `view.senderIcons` on and, off, nothing is ever asked; never for a
//! blocked sender, checked again at every follow-up of a chain, and the mail list never notes
//! mail in Junk; at most [`MAX_ASKING`] outstanding at once and [`MAX_TOTAL`] asks over a run,
//! every ask of a chain counted ([`Icons::asked`]); one attempt per domain at a time, a "none"
//! kept for hours. An ask that is answered with no icon (404, an error, a wall dressed as a 200)
//! moves the domain on, and no more than one ask of each kind stands at a time: the `.ico` at
//! the domain, then the domain's own page ([`home_url`]) read for the icon its `<link rel=icon>`
//! names, then the `.ico` at `www.` (where sites whose root serves a wall keep their icon). The
//! address the page's link names is asked on the page's own host alone, joined as a browser
//! joins it against the address the page was read from after its redirects — the page itself
//! was only fetched of the sender's own server, the ask never moves to a host of its own
//! choosing (a page's link to a CDN or an icon service is not asked); MailCraft never builds
//! an icon service's address itself. The servers' own redirects are followed — at most one
//! hop per ask on https at its own port, and one host away at most over a chain's whole
//! asking: once an ask lands on another host (the owner's decision, in the handover's review —
//! dostofarm.de answers "moved" to dostofarm.com, and the site that names where its icon
//! stands now is read there, its follow-ups asked at the new home), the chain's move is spent
//! and no ask of it is let away again (a chain of hops is not a site moving but one someone
//! built), from the internet only ([`net`] reads `http::get_icon`). The browser's fetch
//! exposes a redirect to no one — it answers `redirect: "error"` and never names where the
//! server said to go — so the browser's ask treats a redirecting site as no answer for now
//! (the owner's decision: the same rule as the desktop cannot be kept where the hop itself
//! can't be seen), asked again at the next opening and drawn as the initials until one. A
//! chain whose ask goes unanswered (offline, the server ill) ends as a "none" for this run
//! alone ([`NoneFrom`]). Every answer
//! is taken as an icon only when it answers as one ([`picture_like`], read from its own bytes);
//! a wall is "none", never kept for the list to draw. Kept across launches in the store's
//! [`ICONS_DOC`] — icons asked again after [`HAVE_FOR`], "none"s after [`NONE_FOR_DISK`] — and
//! in memory for the run, as the people's photos ([`photos`]) are; drawn by the mail list, whose
//! avatar falls back to the initials circle without one; an SVG an icon turns out to be is the
//! mail list's to draw (crates/ui-egui/src/look/photos.rs).

use std::collections::HashMap;
use std::sync::Arc;

use super::*;

/// The most domains whose icon, or that they have none, is kept.
const MAX_KNOWN: usize = 400;
/// The most icons kept on the disk (each of bytes up to [`MAX_BYTES`]): an icon cache past
/// this drops its oldest, so the store's data folder stays small.
pub(crate) const MAX_KEPT: usize = 200;
/// The most domains' "none" kept on the disk.
pub(crate) const MAX_NONES: usize = 400;
/// The most asked of servers at once: live asks (chain stages), one per domain — a stage's
/// own hop (its job's second request, when its server names one) is part of the ask, never a
/// second live ask. A reissue while one stands would break this, so none is ever made.
const MAX_ASKING: usize = 8;
/// The most asked of servers over a run: a list can hold thousands of senders. Counts asks —
/// chain stages, one job each, whose single hop is inside the job — not HTTP requests.
const MAX_TOTAL: usize = 200;
/// How long a server's "none", or a failure to ask, stands before it's asked again.
const NONE_FOR: i64 = 6 * 3600;
/// How long a kept icon stands before its server is asked again: a site redesigns its page
/// sometimes. A "none" kept on the disk stands [`NONE_FOR_DISK`] before it's asked again.
pub(crate) const HAVE_FOR: i64 = 30 * 24 * 3600;
/// How long a "none" kept on the disk stands: a site that has no icon yet may gain one.
const NONE_FOR_DISK: i64 = 7 * 24 * 3600;
/// How old a kept time may be before the entry it's in is dropped at read-in ([`HAVE_FOR`] at
/// most, with room to spare): a document's times are hostile disk input, and one from before
/// this stands for nothing.
const KEPT_OLDEST: i64 = 90 * 24 * 3600;
/// How long the domains' icons document stands unwritten before [`Session::icons_save_due`]
/// writes it: a chain's answers mark the document dirty, and the one write follows — never
/// one write per answer ([`Session::tick`] calls it every frame).
pub(crate) const KEEP_FOR: i64 = 60;
/// The largest icon kept — a bigger answer is hostile input. Icons are small; eurogerm-
/// deutschland.com's own icon link names a 132 KB PNG (a header drawing), so the cap has room
/// past that: two hundred icons at most ever kept, so even this square stays bounded.
pub(crate) const MAX_BYTES: usize = 256 * 1024;
/// The largest page read for an icon link — pages are bigger than icons, and one that says
/// more than this is no page to read.
pub(crate) const PAGE_MAX: usize = 1024 * 1024;
/// The kinds of ask a domain can be in the middle of: the `.ico` at the domain, its page read
/// for a link, the icon that link named, or the `.ico` at `www.` — what sites keep when their
/// root serves a wall (LinkedIn's root serves one) instead of the icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    Ico,
    Page,
    Icon,
    Www,
}

/// What's known of each domain's icon, by the domain in lower case.
#[derive(Debug, Default)]
pub struct Icons {
    pub(crate) known: HashMap<String, Known>,
    /// The domains asked of over this run ([`MAX_TOTAL`]).
    asked: usize,
    /// The next ask's id ([`Known::Asking`]'s): every ask of the run names its own.
    pub(crate) next_id: u32,
    /// The document's save stood since (the run's clock): the chain's answers mark it, and
    /// the write goes out once it has stood [`KEEP_FOR`] ([`Session::icons_save_due`]) —
    /// a chain's every answer never writes alone.
    pub(crate) dirty_since: Option<i64>,
    /// Bumped whenever an icon comes or goes: what the window drew from may have changed.
    pub rev: u64,
}

/// What the disk keeps of a domain's icon, between launches: the icon's bytes and when they
/// were read (asked again after [`HAVE_FOR`]), or that the domain has none and when that was
/// found out (asked again after [`NONE_FOR_DISK`]). Saved in the store's data folder as one
/// document ([`ICONS_DOC`]); a damaged one is set aside by the store's reader, never fatal.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Kept {
    /// The icons, by domain, most recently read last (the cap drops the oldest).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) have: BTreeMap<String, KeptIcon>,
    /// The domains found to have none, by domain, most recently found last.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) none: BTreeMap<String, i64>,
}

/// An icon's bytes as stored, at most [`MAX_BYTES`] (the ask's own cap; anything bigger was
/// never kept in the first place).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct KeptIcon {
    /// When the icon was read (the run's clock, as every time in MailCraft is).
    pub(crate) when: i64,
    /// The icon's bytes: an SVG, PNG, GIF, JPEG, BMP, WebP or .ico that drew.
    #[serde(with = "base64_bytes")]
    pub(crate) bytes: Vec<u8>,
}

/// Base64 in the document (a JSON document can't hold bytes); an unreadable one is no icon.
mod base64_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&mailcraft_mime::encode_base64(bytes))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        String::deserialize(d).and_then(|t| mailcraft_mime::decode_base64(&t).ok_or_else(|| serde::de::Error::custom("no base64")))
    }
}

/// The domains' icons document, in the store's data folder.
pub(crate) const ICONS_DOC: &str = "icons.json";
/// What the icons document may weigh, written and read alike — the one invariant between
/// them: [`kept_of`] keeps nothing the document of which would go past this, and the loader
/// ([`startup`]) reads nothing bigger, setting one over it aside (`.json.bad`) as damaged
/// (only damage or doctoring can make one bigger — a doctored one should cost no memory).
/// Two hundred icons at [`MAX_BYTES`]' 256 KB would base64 out far past it, so the size
/// budget, not the count, is what binds: the newest icons and "none"s are the ones kept.
pub(crate) const ICONS_DOC_MAX: u64 = 8 << 20;

/// What's known of a domain's icon, as the disk keeps it: bytes within their time, or "none"
/// within its time. Nothing is left off for being out of date — the ages [`age_of`] works out
/// say when each entry is asked again, and a time the disk held that stands for nothing only
/// drops its own entry (the ask comes again, as for anything else the disk can't vouch for).
pub(crate) fn kept_from(kept: &Kept) -> Icons {
    // The run's own cap is also the load's: a doctored document with a million names in it is
    // read only to its most recent ones and overwritten at the chain's end.
    let mut icons = Icons::default();
    let mut have: Vec<(&String, &KeptIcon)> = kept.have.iter().collect();
    have.sort_unstable_by_key(|(_, icon)| icon.when);
    for (domain, icon) in have.into_iter().rev().take(MAX_KEPT) {
        if let Some(domain) = valid_domain(domain)
            && icon.bytes.len() <= MAX_BYTES
        {
            icons.known.insert(domain, Known::Have { bytes: Arc::from(icon.bytes.as_slice()), when: icon.when });
        }
    }
    let mut none: Vec<(&String, &i64)> = kept.none.iter().collect();
    none.sort_unstable_by_key(|(_, when)| **when);
    for (domain, when) in none.into_iter().rev().take(MAX_NONES) {
        if let Some(domain) = valid_domain(domain) {
            icons.known.insert(domain, Known::None { at: *when, from: NoneFrom::Disk });
        }
    }
    icons
}

/// What to keep of what's known now: the icons and "none"s worth their times, capped by count
/// ([`MAX_KEPT`], [`MAX_NONES`]) and — the same rule the loader holds the file to — by the
/// document's serialized size ([`ICONS_DOC_MAX`]): the oldest icons and "none"s are dropped
/// first, until what's left fits. So a saved document is never bigger than its own read bound,
/// however big its entries (a cache of the biggest icons keeps the newest two dozen or so, of
/// smaller ones far more); what's dropped is asked again on its [`HAVE_FOR`]/[`NONE_FOR_DISK`]
/// hour. The asks in the air are left out (an ask lost to a restart is asked again).
pub(crate) fn kept_of(icons: &Icons) -> Kept {
    // Every cost is exact: what a `KeptIcon` or an `i64` time serializes to (a hostile time
    // off the disk can be 20 digits and a sign — the estimate holds nothing back), beside its
    // domain's name as JSON writes it (quoted, special characters escaped), and the colon and
    // comma around the entry. A cost past the budget stands for "this entry doesn't fit".
    let escaped = |domain: &str| serde_json::to_string(domain).map_or(usize::MAX, |j| j.len());
    let icon_cost = |domain: &str, when: i64, bytes: &[u8]| {
        serde_json::to_vec(&KeptIcon { when, bytes: bytes.to_vec() }).map_or(usize::MAX, |j| j.len() + escaped(domain) + 4)
    };
    let none_cost = |domain: &str, at: i64| serde_json::to_string(&at).map_or(usize::MAX, |j| j.len() + escaped(domain) + 4);
    // The document's own frame (`{"have":{...},"none":{...}}`, its empties skipped) with room
    // to spare.
    let frame = 64;
    let mut budget = ICONS_DOC_MAX as usize - frame;
    let mut kept = Kept::default();
    let mut have: Vec<(&String, i64, &Arc<[u8]>)> = icons
        .known
        .iter()
        .filter_map(|(d, k)| match k {
            Known::Have { bytes, when } => Some((d, *when, bytes)),
            _ => None,
        })
        .collect();
    // Newest first, so the count cap and the size budget keep the most recently read.
    have.sort_unstable_by_key(|(_, when, _)| *when);
    for (domain, when, bytes) in have.into_iter().rev() {
        if kept.have.len() >= MAX_KEPT {
            break;
        }
        let cost = icon_cost(domain, when, bytes);
        // One icon alone is bigger than the document may be: it can never be read back, so
        // it's left out (and its server asked again when its hour stands).
        if cost > budget {
            continue;
        }
        budget -= cost;
        kept.have.insert(domain.clone(), KeptIcon { when, bytes: bytes.to_vec() });
    }
    let mut none: Vec<(&String, i64)> = icons
        .known
        .iter()
        .filter_map(|(d, k)| match k {
            Known::None { at, from } if *from != NoneFrom::Failed => Some((d, *at)),
            _ => None,
        })
        .collect();
    none.sort_unstable_by_key(|(_, at)| *at);
    for (domain, at) in none.into_iter().rev() {
        if kept.none.len() >= MAX_NONES {
            break;
        }
        let cost = none_cost(domain, at);
        if cost > budget {
            break;
        }
        budget -= cost;
        kept.none.insert(domain.clone(), at);
    }
    kept
}

#[derive(Debug)]
pub(crate) enum Known {
    /// The ask in the air: `id` the ask's own ([`Job::FetchIcon`] carries it, and
    /// [`Event::IconFetched`] answers by it — an answer of a superseded ask's id, or none of
    /// this module's, is dropped whole), the exact address it was asked of, at most that many
    /// bytes read, and the sender it went out for (a chain stops when their mail may no longer
    /// be asked about). `moves` the chain's still-unspent one redirect to another host (spent
    /// when the answer says the ask's redirects landed on one). `failed` says an ask of the
    /// chain so far went unanswered (offline, a DNS miss, the server ill): a "none" that ends
    /// such a chain is this run's alone, never the disk's.
    Asking { id: u32, stage: Stage, url: String, site: String, email: String, moves: bool, failed: bool },
    Have {
        bytes: Arc<[u8]>,
        /// When the bytes were read: in this run the ask's answer, off the disk what the
        /// document kept (re-asked after [`HAVE_FOR`]).
        when: i64,
    },
    None {
        at: i64,
        /// Where the "none" stands on (see [`NoneFrom`]): the disk's are asked again after
        /// [`NONE_FOR_DISK`], the rest after [`NONE_FOR`].
        from: NoneFrom,
    },
}

/// Where a domain's "none" stands on. Only one the servers themselves answered is kept on
/// the disk: a body that was no picture, or their own "no such page" (`HTTP 4xx`). One that
/// ends a chain of unanswered asks may only say this computer was offline or the site ill —
/// asking again at the next launch is what would have happened without any cache.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum NoneFrom {
    /// Every stage of the chain answered (maybe with "no such page"): the site's own none.
    Answered,
    /// An ask of the chain went unanswered or a server answered ill (`HTTP 5xx`, a network
    /// error): this run's alone, never kept on the disk.
    Failed,
    /// Read off the disk at open, and kept on it again when the document is written.
    Disk,
}

/// The sender's domain as it's kept: lower case, trimmed.
pub fn domain_of(email: &str) -> Option<String> {
    let email = email.trim();
    let mut parts = email.split('@');
    let local = parts.next()?;
    let domain = parts.next()?;
    if local.is_empty() || parts.next().is_some() {
        return None;
    }
    valid_domain(domain)
}

/// A plain host name out of what the sender's mail said: [`mailcraft_model::domain::valid_domain`],
/// re-exported so the icons' rule stays spoken of here. The redirect targets a hop follows are
/// judged by the same rule (in `net`, which cannot reach this crate).
pub use mailcraft_model::domain::valid_domain;

/// The web address asked for a domain's own icon: `https://{domain}/favicon.ico`, the address
/// a browser would try. When the server says none there, its own page ([`home_url`]) is read
/// for the icon its `<link rel=icon>` names ([`html_icon_links`]) — where the page says its
/// icon lives, as a browser reads it (a site's icon is often on the CDN the page names, or
/// reached by the server's own redirect), and the address the page answers to is only ever
/// asked once per domain at a time, https, never built from a guess. A domain whose root
/// serves a wall instead of its icon has its `www.` ([`www_url`]) asked at last.
pub fn icon_url(domain: &str) -> String {
    format!("https://{domain}/favicon.ico")
}

/// The web address a domain's own page is read at, for an icon `favicon.ico` didn't give.
pub(crate) fn home_url(domain: &str) -> String {
    format!("https://{domain}/")
}

/// The address asked last, when all before gave none: the `www.` of the domain — its own site
/// still, and where sites whose root answers a challenge keep their icon.
pub(crate) fn www_url(domain: &str) -> String {
    format!("https://www.{domain}/favicon.ico")
}

/// The host the page at `url` was read from (any https address on a plain domain — the ask's
/// own root, or where its server's redirects landed): the only host its icon links are joined
/// to. A page read at another site answers as one of none.
pub(crate) fn home_host(url: &str) -> Option<String> {
    host_of(url)
}

/// The icon address a page named, joined against `page_url` — the address the page's answer
/// came from, after the server's redirects — as a browser joins a `href` it reads: an absolute
/// https address, a protocol-relative one, one from the root (`/img/f.png`), from the page's own
/// or a parent folder (`./f.png`, `../icons/f.png`) or bare (`favicon.png`) — all on the page's
/// own host alone (what the page names is input from the network, and the ask stays inside the
/// sender's site), https only, nothing overlong.
pub(crate) fn page_icon_url(page_url: &str, href: &str) -> Option<String> {
    let href = href.trim();
    let host = home_host(page_url)?;
    let lower = href[..href.len().min(9)].to_ascii_lowercase();
    let joined = if let Some(rest) = lower.starts_with("https://").then(|| href.get(8..)).flatten() {
        format!("https://{rest}")
    } else if lower.starts_with("http:") || lower.starts_with("ftp:") || lower.starts_with("data:") {
        // A scheme that is no one's icon ask: never asked.
        return None;
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.starts_with('/') {
        format!("https://{host}{href}")
    } else {
        // A href that names no file at all: empty, or a query or mark alone.
        if href.is_empty() || href.starts_with('?') || href.starts_with('#') {
            return None;
        }
        // The page's path, after its host, up to its last `/`, folded with the `href`'s
        // `.` and `..` steps.
        let path = page_url.get(8..).unwrap_or("/");
        let path = path.split_once('/').map_or("/", |(_, p)| p);
        let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
        let folded = format!("{dir}{href}");
        let mut out: Vec<&str> = Vec::with_capacity(href.len() / 2 + 2);
        for part in folded.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    out.pop();
                }
                p => out.push(p),
            }
        }
        return if out.is_empty() { None } else { Some(format!("https://{host}/{}", out.join("/"))) };
    };
    if joined.len() > 2048 || host_of(&joined).is_none_or(|h| h != host) {
        return None;
    }
    Some(joined)
}

/// How long ago `when` was, safely: a time from the disk is hostile input, so one out of range
/// (before this run could have read it, after now, or past [`KEPT_OLDEST`]) stands for nothing
/// and the entry it's in reads as expired — never a panic, never a wrap.
fn age_of(now: i64, when: i64) -> i64 {
    if when <= 0 || when > now || now.saturating_sub(when) > KEPT_OLDEST { KEPT_OLDEST + 1 } else { now - when }
}

/// The https host of an address (`https://www.site.example/a` is `www.site.example`).
fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find('/').unwrap_or(rest.len());
    valid_domain(rest.get(..end)?)
}

/// Whether bytes answer as a picture a list can draw: SVG, PNG, GIF, JPEG, BMP, WebP or a
/// Windows .ico, read from the bytes' own start, whatever the server called them. Anything
/// else — a bot wall's page, an error dressed as a 200 — is taken to mean the server said
/// none, so the ask moves on instead of the list holding garbage it can't draw.
fn picture_like(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    // A text format first: SVG, by its own tag, however much whitespace or a byte-order mark
    // a server put first.
    let text = |n: usize| {
        std::str::from_utf8(&b[..b.len().min(n)]).ok().is_some_and(|t| {
            t.trim_start_matches('\u{feff}').trim_start().starts_with("<svg") || t.trim_start_matches('\u{feff}').trim_start().starts_with("<?xml")
        })
    };
    if text(256) {
        return true;
    }
    let starts = |m: &[u8]| b.starts_with(m);
    starts(b"\x89PNG")
        || starts(b"GIF8")
        || starts(b"\xFF\xD8\xFF")
        || starts(b"BM")
        || (starts(b"RIFF") && b.get(8..12) == Some(b"WEBP"))
        // A Windows .ico: reserved 0, type 1, image count.
        || (starts(&[0, 0, 1, 0]) && b[2] <= 4)
}

impl Session {
    /// The sender's domain's icon, when one's known and the setting is on: with it off, the
    /// initials circle comes back everywhere at once.
    pub fn icon(&self, email: &str) -> Option<Arc<[u8]>> {
        if !self.prefs.sender_icons {
            return None;
        }
        let k = email.trim().to_lowercase();
        if self.sender_blocked(&k) {
            // A blocked sender's mail shows no one's icon, however it was asked for before.
            return None;
        }
        match self.icons.known.get(&domain_of(&k)?) {
            Some(Known::Have { bytes, .. }) => Some(bytes.clone()),
            _ => None,
        }
    }

    /// The senders shown now (the mail list notes them as they're drawn): their domains'
    /// icons asked of their own web servers, the ones it hasn't been yet.
    pub fn want_icons(&mut self, emails: &[String]) {
        // A domain icon is asked of the sender's web server, which learns that someone here
        // receives their mail: only with the setting on, and never for a blocked sender.
        if !self.prefs.sender_icons || self.icons.asked >= MAX_TOTAL {
            return;
        }
        let now = self.clock.now;
        // What's outstanding: every ask in the air, however long it has stood. There is no
        // taking a ask back from the network (a worker's answer is its only ending), so while
        // one stands its domain asks never again this run: a reissue now would put two live
        // asks in the air for the one domain — the cap of [`MAX_ASKING`] promises "at most
        // this many asks live", and only this way does it hold. An ask lost whole (a worker
        // gone without an answer) costs this run's icon and no more: the next launch asks
        // afresh (asks are never kept on the disk).
        let mut outstanding = self.icons.known.values().filter(|k| matches!(k, Known::Asking { .. })).count();
        let mut budget = MAX_TOTAL - self.icons.asked;
        for email in emails {
            if outstanding >= MAX_ASKING || budget == 0 {
                break;
            }
            let k = email.trim().to_lowercase();
            if k.len() > 320 || self.sender_blocked(&k) {
                continue;
            }
            let Some(domain) = domain_of(&k) else { continue };
            let stale = match self.icons.known.get(&domain) {
                // An ask in the air is never stale: see the outstanding above.
                Some(Known::Asking { .. }) => false,
                Some(Known::Have { when, .. }) => age_of(now, *when) >= HAVE_FOR,
                Some(Known::None { at, from }) => age_of(now, *at) >= if *from == NoneFrom::Disk { NONE_FOR_DISK } else { NONE_FOR },
                None => true,
            };
            if !stale {
                continue;
            }
            if self.icons.known.len() >= MAX_KNOWN && !self.icons.known.contains_key(&domain) {
                // The "none"s go first; everything if that's not enough.
                self.icons.known.retain(|_, v| !matches!(v, Known::None { .. }));
                if self.icons.known.len() >= MAX_KNOWN {
                    self.icons.known.clear();
                    self.icons.rev = self.icons.rev.wrapping_add(1);
                }
            }
            budget -= 1;
            let url = icon_url(&domain);
            self.icons.known.insert(
                domain.clone(),
                Known::Asking {
                    id: self.icons.next_id,
                    stage: Stage::Ico,
                    url: url.clone(),
                    site: domain.clone(),
                    email: k,
                    moves: true,
                    failed: false,
                },
            );
            if !self.ask(url, MAX_BYTES) {
                // The run's budget spent: no ask was put in the air, and the domain back to
                // unknown for the next `want_icons` (which still can't ask past the cap).
                self.icons.known.remove(&domain);
                break;
            }
            self.icons.next_id = self.icons.next_id.wrapping_add(1);
            outstanding += 1;
        }
    }

    /// The ask put in the air, counted against the run's budget ([`MAX_TOTAL`]): every real
    /// ask counts, a chain's follow-ups as much as a first one (a redirect is part of its
    /// ask's one job — [`net`] reads it within the ask's own hop cap — never a fresh count).
    fn ask(&mut self, url: String, max: usize) -> bool {
        if self.icons.asked >= MAX_TOTAL {
            return false;
        }
        self.icons.asked += 1;
        // The ask's job carries who it is: its id (the answer answers by it), its site (where
        // this ask sets out — the sender's own server, or the host its chain's one move
        // landed at) and the chain's one unspent move.
        let (id, site, moves) = self
            .icons
            .known
            .values()
            .find_map(|k| match k {
                Known::Asking { id, url: asked, site, moves, .. } if *asked == url => Some((*id, site.clone(), *moves)),
                _ => None,
            })
            .unwrap_or_default();
        self.jobs.push(Job::FetchIcon { id, site, moves, url, max: max as u32 });
        true
    }

    /// What a server answered an icon ask ([`Job::FetchIcon`] through [`Event::IconFetched`]):
    /// only answers to asks of this module's own are noticed, by the ask's id — an answer of
    /// a superseded ask's id (its [`ASKING_FOR`] hour passed and the domain asked again), or
    /// of no ask of this module's at all, is dropped whole, and a late answer never stands in
    /// for a newer one. An answer of no icon (404, an error, a wall dressed as a 200) sends
    /// the domain on: to its page for the icon link it names, and from no such link to its
    /// `www.`, before "none" stands. Neither the bytes nor any answer is kept as a message
    /// picture — the picture cache never sees an icon ask.
    pub(crate) fn icon_came(&mut self, id: u32, url: &str, final_url: &str, data: Option<&[u8]>, error: Option<&String>) {
        let now = self.clock.now;
        // Which ask in the air is this answer's — by its id (and its address beside, a belt
        // against a worker that echoes one and names another).
        let Some((domain, stage, email, site, moves, failed_so_far)) = self.icons.known.iter().find_map(|(domain, k)| match k {
            Known::Asking { id: ask_id, stage, url: asked, site, email, moves, failed, .. } if *ask_id == id && asked == url => {
                Some((domain.clone(), *stage, email.clone(), site.clone(), *moves, *failed))
            }
            _ => None,
        }) else {
            return;
        };
        if let Some(e) = error {
            log::info!("icon: {e}");
        }
        // Did the servers answer this ask? Their own "no such page" (`HTTP 4xx`, or a redirect
        // their site sends an ask of an icon to) is an answer; offline, a DNS miss and `HTTP
        // 5xx` are not — a chain that ends through one of those is this run's none, never the
        // disk's (the next launch asks again, as it would without any cache).
        let said_no_page = error.is_some_and(|e| e.starts_with("HTTP 3") || e.starts_with("HTTP 4"));
        let failed = failed_so_far || (error.is_some() && !said_no_page);
        // The chain's one redirect to another host: spent when this ask's answer names one
        // (`final_url` stands elsewhere than the ask set out) — the site named its new home,
        // and the chain's follow-ups stand there, never a second move.
        let landed = (!final_url.is_empty()).then_some(final_url).and_then(home_host);
        let moved = landed.filter(|h| h != &site);
        let site = moved.clone().unwrap_or(site);
        let moves = moves && moved.is_none();
        // A page's answer is judged by the page's cap, an icon's by the icon's; and an answer
        // that is bytes but no picture (a wall for a 200) means none, for any stage.
        let cap = if stage == Stage::Page { PAGE_MAX } else { MAX_BYTES };
        let came = data.filter(|d| !d.is_empty() && d.len() <= cap).filter(|d| stage == Stage::Page || picture_like(d));
        // The page's own bytes are never an icon: only its `<link rel=icon>` says the icon.
        match (stage, came) {
            (Stage::Ico | Stage::Icon | Stage::Www, Some(d)) => {
                self.icons.known.insert(domain, Known::Have { bytes: d.into(), when: now });
                self.mark_kept();
            }
            (Stage::Page, _) => {
                // The page read from where it answers: the first icon address it names that
                // joins on the page's own host is asked where it stands; none said, the
                // site's `www.` (its root's own host's) read last — when the site has one —
                // and none after that.
                let base = if final_url.is_empty() || home_host(final_url).is_none() { url } else { final_url };
                match came
                    .and_then(|d| mailcraft_mime::html_icon_links(&String::from_utf8_lossy(d)).into_iter().find_map(|h| page_icon_url(base, &h)))
                {
                    Some(link) => self.chain_next(domain, email, site, moves, Stage::Icon, link, MAX_BYTES, failed),
                    None => self.after_the_page(now, base, domain, email, site, moves, failed),
                }
            }
            (Stage::Ico, None) => {
                // Nothing at the `.ico` address: the site's own page read for one — at where
                // the site stands now (its own redirect's landing, when it moved).
                let page = moved.map(|h| format!("https://{h}/")).unwrap_or_else(|| home_url(&domain));
                self.chain_next(domain, email, site, moves, Stage::Page, page, PAGE_MAX, failed);
            }
            (Stage::Icon | Stage::Www, None) => {
                if failed {
                    log::info!(
                        "icon: {domain}: none for now (its .ico, page and www gave none, but an ask on the way went unanswered; asked again next launch)"
                    );
                } else {
                    log::info!("icon: {domain}: none found (its .ico, page and www gave none)");
                }
                self.icons.known.insert(domain, Known::None { at: now, from: if failed { NoneFrom::Failed } else { NoneFrom::Answered } });
                self.mark_kept();
            }
        };
        self.icons.rev = self.icons.rev.wrapping_add(1);
    }

    /// The chain's next ask put in the air, when it may go on: the setting still on, the
    /// sender's mail still askable-about, and the run's budget still there. Everything else
    /// ends the chain here, and the half-known of it is left as it stood (an icon the setting
    /// hides, a "none" this run alone); the next `want_icons` judges again. `moves` is the
    /// ask's chain's still-unspent one redirect to another host ([`icon_came`] spent it).
    fn chain_next(&mut self, domain: String, email: String, site: String, moves: bool, stage: Stage, url: String, max: usize, failed: bool) {
        if !self.prefs.sender_icons || self.icons.asked >= MAX_TOTAL || self.sender_blocked(&email) {
            self.chain_stopped(domain, email);
            return;
        }
        let id = self.icons.next_id;
        self.icons.next_id = self.icons.next_id.wrapping_add(1);
        self.icons.known.insert(domain, Known::Asking { id, stage, url: url.clone(), site, email, moves, failed });
        self.ask(url, max);
    }

    /// A chain that may not go on: said in the log, its ask taken back in — the domain is
    /// neither an icon nor a none, so nothing stands in the way of the next `want_icons`
    /// judging it afresh.
    fn chain_stopped(&mut self, domain: String, email: String) {
        log::info!("icon: {domain}: stopped (the setting off, or the sender blocked)");
        self.icons.known.remove(&domain_of(&email).unwrap_or(domain));
    }

    /// After a page said no icon: the site's `www.` (the domain's, at the domain itself — a
    /// moved site answers at its landing, whose `www.` is a stranger's) asked once, whose job
    /// stands at `www.` itself (the ask's `site` names the host it sets out from — the network
    /// paths hold an ask to that — and is not another move of the chain), unless the site asked
    /// is already a `www` (the one asked then is the one it asked of) or the page the answer
    /// answered wasn't the site's own root.
    fn after_the_page(&mut self, now: i64, page_url: &str, domain: String, email: String, site: String, moves: bool, failed: bool) {
        if Some(&site) == home_host(page_url).as_ref() && !site.starts_with("www.") {
            let www = www_url(&site);
            self.chain_next(domain, email, format!("www.{site}"), moves, Stage::Www, www, MAX_BYTES, failed);
        } else {
            if failed {
                log::info!(
                    "icon: {domain}: none for now (its page names none and its www gave none, but an ask on the way went unanswered; asked again next launch)"
                );
            } else {
                log::info!("icon: {domain}: none found (its page names none and its www gave none)");
            }
            self.icons.known.insert(domain, Known::None { at: now, from: if failed { NoneFrom::Failed } else { NoneFrom::Answered } });
            self.mark_kept();
        }
    }

    /// The document stands dirty: written when its dirt has stood [`KEEP_FOR`] seconds
    /// ([`Session::icons_save_due`], called from [`Session::tick`]), so a chain's answers
    /// never write one at a time — and once more when the window is put away
    /// ([`Session::flush_icons`]). A run without a store keeps them in memory alone.
    fn mark_kept(&mut self) {
        if self.icons.dirty_since.is_none() {
            self.icons.dirty_since = Some(self.clock.now);
        }
    }

    /// The dirty document's write, once its dirt has stood [`KEEP_FOR`]: crash-safe by the
    /// store's atomic write, so a crash mid-chain costs only re-asking (a lost ask is asked
    /// again — its answer was never the only copy of anything).
    pub(crate) fn icons_save_due(&mut self) {
        let Some(since) = self.icons.dirty_since else { return };
        if self.clock.now - since < KEEP_FOR {
            return;
        }
        self.write_kept();
    }

    /// The dirty document's write now (the window's put away): whatever stood unwritten.
    pub fn flush_icons(&mut self) {
        if self.icons.dirty_since.take().is_some() {
            self.write_kept();
        }
    }

    /// The document's write ([`kept_of`]): a failed one is said in the log and the document
    /// stands dirty — the next due (or the window's put away) tries again.
    fn write_kept(&mut self) {
        self.icons.dirty_since = None;
        if let Some(store) = &self.store
            && let Err(e) = store.save_doc(ICONS_DOC, &kept_of(&self.icons))
        {
            log::warn!("the domains' icons couldn't be saved: {e}");
            self.mark_kept();
        }
    }

    /// The setting off, or the cache wanted empty: every icon and none forgotten, this run's
    /// and the disk's, so the next on starts asking afresh ([`view.senderIcons`]). Not the
    /// debounced write: an emptiness asked for is written at once.
    pub fn forget_icons(&mut self) {
        self.icons = Icons::default();
        if let Some(store) = &self.store
            && let Err(e) = store.save_doc(ICONS_DOC, &Kept::default())
        {
            log::warn!("the domains' icons couldn't be saved: {e}");
        }
        self.icons.rev = self.icons.rev.wrapping_add(1);
    }
}
