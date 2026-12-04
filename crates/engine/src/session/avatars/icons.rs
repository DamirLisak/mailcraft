//! Senders' website icons in the mail list — a fork patch, declined upstream (the owner's answer
//! to a request was: BIMI, Gravatar and favicon lookups aren't planned, each one tells an outside
//! server who is writing to you): the icon the sender's own web server serves at its
//! `favicon.ico` address, asked ([`Job::FetchUrl`]) only once the user turned the setting on.
//! Asking tells that server that this computer receives its mail, so these guardrails hold:
//! off until the user turns `view.senderIcons` on and, off, nothing is ever asked; never for a
//! blocked sender, and the mail list never notes mail in Junk; only the sender's own web server
//! from a plain host name ([`icon_url`]), never an icon service's; at most [`MAX_ASKING`]
//! asked at once and [`MAX_TOTAL`] over a run; one attempt per domain at a time, a "none" kept
//! for hours. Kept in memory only, as the people's photos ([`photos`]) are; drawn by the
//! mail list, whose avatar falls back to the initials circle without one.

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
    Asking { since: i64 },
    Have(Arc<[u8]>),
    None { at: i64 },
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
/// a browser would try. The user's own servers are the only others ever asked anything.
pub fn icon_url(domain: &str) -> String {
    format!("https://{domain}/favicon.ico")
}

/// The domain a favicon URL was asked of: only ones this module makes ([`icon_url`]) say it.
fn favicon_host(url: &str) -> Option<String> {
    url.strip_prefix("https://")?.strip_suffix("/favicon.ico").and_then(valid_domain)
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
        let mut asking = self.icons.known.values().filter(|k| matches!(k, Known::Asking { since } if now - since < ASKING_FOR)).count();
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
                Some(Known::Asking { since }) => now - since >= ASKING_FOR,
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
            self.icons.known.insert(domain.clone(), Known::Asking { since: now });
            self.jobs.push(Job::FetchUrl { url: icon_url(&domain) });
            asking += 1;
        }
    }

    /// What the sender's server said of its icon; only what was asked for is kept, and only
    /// addresses this module asks about are noticed.
    pub(crate) fn icon_came(&mut self, url: &str, data: Option<&[u8]>, error: Option<&String>) {
        let Some(domain) = favicon_host(url) else { return };
        if !matches!(self.icons.known.get(&domain), Some(Known::Asking { .. })) {
            return;
        }
        if let Some(e) = error {
            log::info!("icon: {e}");
        }
        let known = match data.filter(|d| !d.is_empty() && d.len() <= MAX_BYTES) {
            Some(d) => Known::Have(d.into()),
            None => Known::None { at: self.clock.now },
        };
        self.icons.known.insert(domain, known);
        self.icons.rev = self.icons.rev.wrapping_add(1);
    }
}
