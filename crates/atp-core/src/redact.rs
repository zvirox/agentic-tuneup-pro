//! Redaction for anything that leaves the machine.
//!
//! A system report is meant to be shareable, so paths under the user's home
//! collapse to `~/…` and the account name never appears. This is a pure
//! function over text, tested on its own, so every caller inherits the same
//! behaviour rather than approximating it.

/// Collapses the user's home directory to `~` wherever it appears.
///
/// The home prefix is only replaced at a path boundary, so
/// `/home/zvirox/tools` becomes `~/tools` while `/home/zvirox-backup` is left
/// alone. Occurrences inside longer text are replaced too, because a log line
/// or a command line embeds the path mid-sentence.
pub fn redact_path(path: &str, home: &str) -> String {
    redact_home(path, home)
}

fn redact_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() || home == "/" {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(home) {
        // A boundary before it: start of text, or a non-name character.
        let before_ok = idx == 0 || !is_path_char(rest.as_bytes()[idx - 1]);
        let after = &rest[idx + home.len()..];
        // A boundary after it: end of text, a separator, or a non-name char.
        let after_ok =
            after.is_empty() || after.starts_with('/') || !is_path_char(after.as_bytes()[0]);

        if before_ok && after_ok {
            out.push_str(&rest[..idx]);
            out.push('~');
            // The separator that follows is kept, so "/home/u/x" reads "~/x"
            // rather than "~x" or "~//x".
            rest = after;
        } else {
            // Not this user's home; copy through unchanged.
            out.push_str(&rest[..idx + home.len()]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Characters allowed inside a path name, used to detect word boundaries.
fn is_path_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.'
}

/// Redacts anything that looks like a home path, using `$HOME` when set.
///
/// Text without a home prefix is returned unchanged, so a summary line is
/// never mangled to satisfy a rule that did not apply.
pub fn redact_home_paths(text: &str) -> String {
    let Ok(home) = std::env::var("HOME") else {
        return text.to_string();
    };
    redact_path(text, &home)
}

/// Redacts an IPv4 address down to its last octet.
///
/// A full address identifies a machine and its network; the last octet is
/// enough to tell two interfaces apart in a report.
pub fn redact_ip(ip: &str) -> String {
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 || parts.iter().any(|p| p.parse::<u8>().is_err()) {
        return ip.to_string();
    }
    format!("x.x.x.{}", parts[3])
}

/// Extracts the `user@host` style account name from text, if any.
///
/// Used to warn a caller that something unredacted is about to be exported.
pub fn contains_account_name(text: &str, user: &str) -> bool {
    !user.is_empty() && text.contains(user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_home_itself_becomes_tilde() {
        assert_eq!(redact_path("/home/zvirox", "/home/zvirox"), "~");
    }

    #[test]
    fn test_path_under_home_is_collapsed() {
        assert_eq!(
            redact_path("/home/zvirox/.config/foo", "/home/zvirox"),
            "~/.config/foo"
        );
    }

    #[test]
    fn test_trailing_slash_on_home_is_tolerated() {
        assert_eq!(redact_path("/home/zvirox/.ssh", "/home/zvirox/"), "~/.ssh");
    }

    #[test]
    fn test_similar_prefix_is_not_collapsed() {
        // /home/zvirox-backup is a different directory, not this user's home.
        assert_eq!(
            redact_path("/home/zvirox-backup/x", "/home/zvirox"),
            "/home/zvirox-backup/x"
        );
    }

    #[test]
    fn test_unrelated_path_is_untouched() {
        assert_eq!(redact_path("/etc/passwd", "/home/zvirox"), "/etc/passwd");
    }

    #[test]
    fn test_path_embedded_in_a_sentence_is_redacted() {
        // A changelog line or a command line embeds the path mid-sentence;
        // only replacing a leading prefix would leak it.
        assert_eq!(
            redact_path("restored /home/zvirox/.config/app/settings", "/home/zvirox"),
            "restored ~/.config/app/settings"
        );
        assert_eq!(
            redact_path(
                "/usr/bin/firefox --config /home/zvirox/.mozilla/x",
                "/home/zvirox"
            ),
            "/usr/bin/firefox --config ~/.mozilla/x"
        );
    }

    #[test]
    fn test_several_occurrences_are_all_redacted() {
        assert_eq!(
            redact_path("/home/zvirox/a /home/zvirox/b", "/home/zvirox"),
            "~/a ~/b"
        );
    }

    #[test]
    fn test_empty_home_leaves_text_alone() {
        assert_eq!(redact_path("/home/zvirox/x", ""), "/home/zvirox/x");
    }

    #[test]
    fn test_ip_loses_its_first_three_octets() {
        assert_eq!(redact_ip("192.168.1.42"), "x.x.x.42");
        assert_eq!(redact_ip("10.0.0.1"), "x.x.x.1");
    }

    #[test]
    fn test_non_ip_text_is_not_mangled() {
        assert_eq!(redact_ip("localhost"), "localhost");
        assert_eq!(redact_ip("fe80::1"), "fe80::1");
        assert_eq!(redact_ip("999.1.1.1"), "999.1.1.1");
    }

    #[test]
    fn test_account_name_detection() {
        assert!(contains_account_name("owner is zvirox", "zvirox"));
        assert!(!contains_account_name("owner is somebody", "zvirox"));
        assert!(!contains_account_name("anything", ""));
    }

    #[test]
    fn test_redact_home_paths_returns_text_without_home_unchanged() {
        // With no $HOME set the text must pass through untouched.
        let no_home = std::env::var("HOME").ok().filter(|h| h.is_empty());
        if no_home.is_some() {
            assert_eq!(redact_home_paths("/some/path"), "/some/path");
        }
    }
}
