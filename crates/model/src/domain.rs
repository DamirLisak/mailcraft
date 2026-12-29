//! A plain domain name, the one rule everywhere a domain crosses between mail and web: a
//! sender's website asked for its icon, a redirect's target judged before it's followed, a
//! domain typed in settings. Nothing here does I/O.

pub mod site;

/// A plain host name out of what the sender's mail said (or a redirect named): lower case,
/// letters, digits, hyphens and dots, every part well formed, more than one part, its last not
/// all digits (an address is never taken for a name). Anything else — a port, a path, an
/// address literal, too long, one part — is no website of anyone: `None`.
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

/// How long one ask of a sender's icon may hold — connect, its one hop, and the answer's
/// reading together, the same on every path (the desktop's worker and the browser's fetch
/// hold their job to it): a server that never answers, or one that trickles, costs the ask no
/// longer than this, where it ends as that run's "none". Well past any honest site's answer.
pub const ICON_ASK_FOR: u64 = 90;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_domain_passes_and_the_rest_does_not() {
        for d in ["www.example.com", "EXAMPLE.com", "  dostofarm.de ", "a-b.co", "x.io"] {
            assert_eq!(valid_domain(d), Some(d.trim().to_ascii_lowercase()), "{d}");
        }
        // An address literal (IP or IPv6), one part, an empty or edge-dashed label and the
        // rest a domain never is.
        for d in [
            "",
            "   ",
            "93.184.216.34",
            "[2001:db8::1]",
            "2001:db8::1",
            "localhost",
            "www..example.com",
            ".example.com",
            "example.com.",
            "-www.example.com",
            "www-.example.com",
            "www.exa_mple.com",
            "www.example.com:443",
            "user@www.example.com",
            &"a".repeat(64),
            &format!("a.{}.com", "b".repeat(64)),
        ] {
            assert_eq!(valid_domain(d), None, "{d}");
        }
    }
}
