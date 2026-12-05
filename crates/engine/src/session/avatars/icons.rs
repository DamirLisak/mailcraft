//! Senders' website icons in the mail list — a fork patch, declined upstream (the owner's answer
//! to a request was: BIMI, Gravatar and favicon lookups aren't planned, each one tells an outside
//! server who is writing to you): the icon the sender's own web server serves at its
//! `favicon.ico` address, asked ([`Job::FetchUrl`]) only once the user turned the setting on.
//! Asking tells that server that this computer receives its mail, so these guardrails hold:
//! off until the user turns `view.senderIcons` on and, off, nothing is ever asked; never for a
//! blocked sender, and the mail list never notes mail in Junk; at most [`MAX_ASKING`] asked at
//! once and [`MAX_TOTAL`] over a run; one attempt per domain at a time, a "none" kept for hours.
//! An ask that is answered with no icon (404, an error, a wall dressed as a 200) moves the
//! domain on, and no more than one ask of each kind stands at a time: the `.ico` at the domain,
//! then the domain's own page ([`home_url`]) read for the icon its `<link rel=icon>` names, then
//! the `.ico` at `www.` (where sites whose root serves a wall keep their icon). The address the
//! page's link names is asked where it stands, as a browser reads it — the page itself was only
//! fetched of the sender's own server, and what its author points at is who MailCraft asks;
//! MailCraft never builds an icon service's address itself. Every answer is taken as an icon
//! only when it answers as one ([`picture_like`], read from its own bytes); a wall is "none",
//! never kept for the list to draw. Kept in memory only, as the people's photos ([`photos`]) are;
//! drawn by the mail list, whose avatar falls back to the initials circle without one; an SVG an
//! icon turns out to be is the mail list's to draw (crates/ui-egui/src/look/photos.rs).

use std::collections::HashMap;
use std::sync::Arc;

use super::*;

/// The most domains whose icon, or that they have none, is kept.
const MAX_KNOWN: usize = 400;
/// The most asked of servers at once.
const MAX_ASKING: usize = 8;
/// The most asked of servers over a run: a list can hold thousands of senders.
const MAX_TOTAL: usize = 200;
/// How long a server's "none", or a failure to ask, stands before it's asked again.
const NONE_FOR: i64 = 6 * 3600;
/// How long a question unanswered stands (a worker gone) before it's asked again.
const ASKING_FOR: i64 = 120;
/// The largest icon kept — they're small, and a bigger answer is hostile input.
const MAX_BYTES: usize = 128 * 1024;
/// The largest page read for an icon link — pages are bigger than icons, and one that says
/// more than this is no page to read.
pub(crate) const PAGE_MAX: usize = 1024 * 1024;
/// The kinds of ask a domain can be in the middle of: the `.ico` at the domain, its page read
/// for a link, the icon that link named, or the `.ico` at `www.` — what sites keep when their
/// root serves a wall (LinkedIn's root serves one) instead of the icon.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Ico,
    Page,
    Icon,
    Www,
}

/// What's known of each domain's icon, by the domain in lower case.
#[derive(Debug, Default)]
pub struct Icons {
    known: HashMap<String, Known>,
    /// The domains asked of over this run ([`MAX_TOTAL`]).
    asked: usize,
    /// Bumped whenever an icon comes or goes: what the window drew from may have changed.
    pub rev: u64,
}

#[derive(Debug)]
enum Known {
    /// The ask in the air, and the exact address it was asked of: an answer is matched to it
    /// by that address, whatever host it sat on.
    Asking {
        since: i64,
        stage: Stage,
        url: String,
    },
    Have(Arc<[u8]>),
    None {
        at: i64,
    },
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

/// A plain host name out of what the sender's mail said: lower case, letters, digits, hyphens
/// and dots, every part well formed, more than one part, its last not all digits. Anything else
/// — a port, a path, an address literal, too long — is no website of anyone: `None`.
pub fn valid_domain(domain: &str) -> Option<String> {
    let domain = domain.trim().to_ascii_lowercase();
    if domain.is_empty() || domain.len() > 253 || !domain.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
        return None;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    let last = labels.last()?;
    if labels.len() < 2 || last.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    for label in labels {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return None;
        }
    }
    Some(domain)
}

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

/// The domain the home page at `url` was read for: only ones [`home_url`] makes say it.
pub(crate) fn home_host(url: &str) -> Option<String> {
    url.strip_prefix("https://").and_then(|rest| rest.strip_suffix('/')).and_then(valid_domain)
}

/// The icon address a page at `url` named, joined there, asked where the page said or no one:
/// https, on a plain host, and none too long — what the page names is input from the network,
/// taken as a plain address and nothing more.
pub(crate) fn page_icon_url(page_url: &str, href: &str) -> Option<String> {
    let domain = home_host(page_url)?;
    let joined = if let Some(rest) = href.strip_prefix("https://") {
        format!("https://{}", rest)
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        // A path on its own (`favicon.png`): where the page's folder would put it is a
        // browser's rule MailCraft doesn't need — a page meant for icons says where it keeps
        // them.
        format!("{}{}", home_url(&domain), href.strip_prefix('/')?)
    };
    if joined.len() > 2048 {
        return None;
    }
    host_of(&joined).map(|_| joined)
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
        match self.icons.known.get(&domain_of(email)?) {
            Some(Known::Have(b)) => Some(b.clone()),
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
        let mut asking = self.icons.known.values().filter(|k| matches!(k, Known::Asking { since, .. } if now - since < ASKING_FOR)).count();
        let mut budget = MAX_TOTAL - self.icons.asked;
        for email in emails {
            if asking >= MAX_ASKING || budget == 0 {
                break;
            }
            let k = email.trim().to_lowercase();
            if k.len() > 320 || self.sender_blocked(&k) {
                continue;
            }
            let Some(domain) = domain_of(&k) else { continue };
            let stale = match self.icons.known.get(&domain) {
                None => true,
                Some(Known::Have(_)) => false,
                Some(Known::Asking { since, .. }) => now - since >= ASKING_FOR,
                Some(Known::None { at }) => now - at >= NONE_FOR,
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
            self.icons.asked += 1;
            budget -= 1;
            let url = icon_url(&domain);
            self.icons.known.insert(domain.clone(), Known::Asking { since: now, stage: Stage::Ico, url: url.clone() });
            self.jobs.push(Job::FetchUrl { url });
            asking += 1;
        }
    }

    /// What a server answered an ask; only what was asked for is kept, and only answers to
    /// asks this module has in the air are noticed, by the exact address they went to. An
    /// answer of no icon (404, an error, a wall dressed as a 200) sends the domain on: to its
    /// page for the icon link it names, and from no such link to its `www.`, before "none"
    /// stands for the hours.
    pub(crate) fn icon_came(&mut self, url: &str, data: Option<&[u8]>, error: Option<&String>) {
        let now = self.clock.now;
        // Which ask in the air went to exactly this address.
        let Some((domain, stage)) = self.icons.known.iter().find_map(|(domain, k)| match k {
            Known::Asking { stage, url: asked, .. } if asked == url => Some((domain.clone(), *stage)),
            _ => None,
        }) else {
            return;
        };
        if let Some(e) = error {
            log::info!("icon: {e}");
        }
        // A page's answer is judged by the page's cap, an icon's by the icon's; and an answer
        // that is bytes but no picture (a wall for a 200) means none, for any stage.
        let cap = if stage == Stage::Page { PAGE_MAX } else { MAX_BYTES };
        let came = data.filter(|d| !d.is_empty() && d.len() <= cap).filter(|d| stage == Stage::Page || picture_like(d));
        // The page's own bytes are never an icon: only its `<link rel=icon>` says the icon.
        match (stage, came) {
            (Stage::Ico | Stage::Icon | Stage::Www, Some(d)) => {
                self.icons.known.insert(domain, Known::Have(d.into()));
            }
            (Stage::Page, _) => {
                // The page read: the first icon address it names that joins is asked where it
                // stands; none said, the domain's `www.` read last (a site whose root serves
                // a wall keeps its icon beside its www), and none after that.
                if let Some(icon) =
                    came.and_then(|d| mailcraft_mime::html_icon_links(&String::from_utf8_lossy(d)).into_iter().find_map(|h| page_icon_url(url, &h)))
                {
                    self.icons.known.insert(domain.clone(), Known::Asking { since: now, stage: Stage::Icon, url: icon.clone() });
                    self.jobs.push(Job::FetchUrl { url: icon });
                } else {
                    self.after_the_page(now, url, domain);
                }
            }
            (Stage::Ico, None) => {
                // Nothing at the `.ico` address: the domain's own page read for one.
                self.ask_page(now, Stage::Page, home_url(&domain), domain);
            }
            (Stage::Icon | Stage::Www, None) => {
                log::info!("icon: {domain}: none found (its .ico, page and www gave none)");
                self.icons.known.insert(domain, Known::None { at: now });
            }
        };
        self.icons.rev = self.icons.rev.wrapping_add(1);
    }

    /// After a page said no icon: the domain's `www.` asked once, whose host is the domain's
    /// own site still, unless the domain is already a `www` (the one asked then is the one it
    /// asked of) or the page the answer answered wasn't the domain's own root.
    fn after_the_page(&mut self, now: i64, page_url: &str, domain: String) {
        if Some(&domain) == home_host(page_url).as_ref() && !domain.starts_with("www.") {
            self.ask_page(now, Stage::Www, www_url(&domain), domain);
        } else {
            log::info!("icon: {domain}: none found (its page names none and its www gave none)");
            self.icons.known.insert(domain, Known::None { at: now });
        }
    }

    /// The next ask put in the air, where it goes and what its answer is matched by.
    fn ask_page(&mut self, now: i64, stage: Stage, url: String, domain: String) {
        self.icons.known.insert(domain, Known::Asking { since: now, stage, url: url.clone() });
        self.jobs.push(Job::FetchUrl { url });
    }
}
