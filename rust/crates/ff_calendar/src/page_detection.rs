//! Page classification used before trusting a fetched calendar page.
//!
//! Ports `scripts/forexfactory/page_detection.py`. The signal lists are kept
//! verbatim so operator-facing reasons stay stable.

/// Collapse runs of whitespace and trim, matching the legacy `normalize_text`.
///
/// ```
/// use ff_calendar::page_detection::normalize_text;
/// assert_eq!(normalize_text("  a\n\t b  "), "a b");
/// ```
#[must_use]
pub fn normalize_text(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

const SECURITY_SIGNALS: &[&str] = &[
    "performing security verification",
    "security service",
    "protect against malicious bots",
    "checking your browser",
    "cloudflare",
    "captcha",
    "access denied",
    "forbidden",
    "verify you are not a bot",
    "enable javascript",
    "unusual traffic",
    "bot detection",
];

const CONSENT_SIGNALS: &[&str] = &[
    "privacy/consent page",
    "consent",
    "accept cookies",
    "cookie settings",
];

/// Classify a page as a security challenge, consent wall, empty body, or healthy.
///
/// Returns one of `"security_verification"`, `"privacy_consent"`,
/// `"empty_body"`, or `None`.
#[must_use]
pub fn detect_page_issue(title: &str, body_text: &str, source: &str) -> Option<&'static str> {
    let haystack = format!("{title} {body_text} {source}").to_lowercase();
    if SECURITY_SIGNALS
        .iter()
        .any(|signal| haystack.contains(signal))
    {
        return Some("security_verification");
    }
    if CONSENT_SIGNALS
        .iter()
        .any(|signal| haystack.contains(signal))
    {
        return Some("privacy_consent");
    }
    let body_clean = normalize_text(body_text);
    let source_clean = normalize_text(source);
    if body_clean.is_empty() && source_clean.len() < 200 {
        return Some("empty_body");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_whitespace() {
        assert_eq!(normalize_text("  a \n b\tc "), "a b c");
    }

    #[test]
    fn detects_security() {
        assert_eq!(
            detect_page_issue("Just a moment", "Checking your browser", ""),
            Some("security_verification")
        );
    }

    #[test]
    fn detects_consent() {
        assert_eq!(
            detect_page_issue("", "Please accept cookies to continue", ""),
            Some("privacy_consent")
        );
    }

    #[test]
    fn detects_empty_body() {
        assert_eq!(detect_page_issue("", "", "short"), Some("empty_body"));
    }

    #[test]
    fn healthy_page_is_none() {
        assert_eq!(
            detect_page_issue("Forex Factory", "calendar__table rows", "<html>"),
            None
        );
    }

    #[test]
    fn long_source_is_not_empty() {
        let source = "x".repeat(250);
        assert_eq!(detect_page_issue("", "", &source), None);
    }
}
