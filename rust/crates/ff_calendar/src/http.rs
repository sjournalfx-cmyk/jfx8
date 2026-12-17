//! HTTP and markup helpers used by the live providers.
//!
//! Ports `scripts/forexfactory/providers/http.py`. `urllib` becomes `ureq`,
//! and the unchecked `read()` is replaced by an 8 MiB body cap. The pure
//! helpers (`extract_title`, `body_text`, `discover_export_links`,
//! `calendar_rows_present`, `classify_http_calendar`) are unit-testable without
//! network access.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;

use crate::error::{CalendarError, Result};
use crate::page_detection::{detect_page_issue, normalize_text};

/// Maximum response body kept in memory (8 MiB).
pub const MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;

/// Default browser-like request headers.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/149.0.0.0 Safari/537.36";

/// Result of an HTTP fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResult {
    /// Requested URL.
    pub url: String,
    /// HTTP status code.
    pub status_code: u16,
    /// Final URL after redirects.
    pub final_url: String,
    /// Response content type.
    pub content_type: String,
    /// Lossy UTF-8 body.
    pub text: String,
}

/// Fetch `url` with a body cap and explicit timeout.
pub fn fetch_url(url: &str, timeout: Duration) -> Result<HttpResult> {
    let request = ureq::get(url)
        .timeout(timeout)
        .set("User-Agent", DEFAULT_USER_AGENT)
        .set(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .set("Accept-Language", "en-US,en;q=0.9");
    let response = match request.call() {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => {
            return Err(CalendarError::Http {
                url: url.to_string(),
                message: error.to_string(),
            })
        }
    };
    let status_code = response.status();
    let final_url = response.get_url().to_string();
    let content_type = response.header("content-type").unwrap_or("").to_string();
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BODY_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BODY_BYTES {
        return Err(CalendarError::Http {
            url: url.to_string(),
            message: format!("response exceeded {MAX_BODY_BYTES} bytes"),
        });
    }
    Ok(HttpResult {
        url: url.to_string(),
        status_code,
        final_url,
        content_type,
        text: String::from_utf8_lossy(&bytes).to_string(),
    })
}

/// Decode the common HTML entities emitted by ForexFactory pages.
#[must_use]
pub fn unescape_html(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(position) = rest.find('&') {
        output.push_str(&rest[..position]);
        rest = &rest[position..];
        let Some(end) = rest.find(';') else {
            output.push_str(rest);
            return output;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            _ => decode_numeric(entity),
        };
        if let Some(ch) = decoded {
            output.push(ch);
            rest = &rest[end + 1..];
        } else {
            output.push('&');
            rest = &rest[1..];
        }
    }
    output.push_str(rest);
    output
}

fn decode_numeric(entity: &str) -> Option<char> {
    let value = entity.strip_prefix('#')?;
    let code = if let Some(hex) = value.strip_prefix('x').or_else(|| value.strip_prefix('X')) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        value.parse::<u32>().ok()?
    };
    char::from_u32(code)
}

/// Extract and normalize the `<title>` text.
#[must_use]
pub fn extract_title(html: &str) -> String {
    let Ok(pattern) = Regex::new(r"(?is)<title[^>]*>(.*?)</title>") else {
        return String::new();
    };
    pattern
        .captures(html)
        .map(|caps| normalize_text(&unescape_html(&caps[1])))
        .unwrap_or_default()
}

/// Strip scripts/styles/tags, unescape entities, and normalize whitespace.
#[must_use]
pub fn body_text(html: &str) -> String {
    let mut text = html.to_string();
    for pattern in [r"(?is)<script\b.*?</script>", r"(?is)<style\b.*?</style>"] {
        if let Ok(re) = Regex::new(pattern) {
            text = re.replace_all(&text, " ").into_owned();
        }
    }
    if let Ok(re) = Regex::new(r"(?is)<[^>]+>") {
        text = re.replace_all(&text, " ").into_owned();
    }
    normalize_text(&unescape_html(&text))
}

fn is_export_link(href: &str) -> bool {
    Regex::new(r"(?i)(\.ics|\.csv|\.json|\.xml|nfs\.faireconomy\.media|ff_calendar)")
        .map(|re| re.is_match(href))
        .unwrap_or(false)
}

/// Discover and absolutize export links in a page.
#[must_use]
pub fn discover_export_links(html: &str, base_url: &str) -> Vec<String> {
    let Ok(pattern) = Regex::new(r#"(?i)(?:href|src)=["']([^"']+)["']"#) else {
        return Vec::new();
    };
    let mut links = BTreeSet::new();
    for caps in pattern.captures_iter(html) {
        let href = unescape_html(&caps[1]);
        if is_export_link(&href) {
            links.insert(join_url(base_url, &href));
        }
    }
    links.into_iter().collect()
}

/// Join a possibly relative URL against a base URL.
#[must_use]
pub fn join_url(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let (scheme, after) = match base.split_once("://") {
        Some((scheme, after)) => (scheme, after),
        None => return href.to_string(),
    };
    let authority_end = after.find('/').unwrap_or(after.len());
    let root = format!("{scheme}://{}", &after[..authority_end]);
    if let Some(stripped) = href.strip_prefix("//") {
        return format!("{scheme}://{stripped}");
    }
    if href.starts_with('/') {
        return format!("{root}{href}");
    }
    let base_no_query = base.split(['?', '#']).next().unwrap_or(base);
    if base_no_query.ends_with('/') {
        format!("{base_no_query}{href}")
    } else {
        let parent = base_no_query
            .rfind('/')
            .map_or(base_no_query, |index| &base_no_query[..=index]);
        format!("{parent}{href}")
    }
}

/// True when the HTML looks like a ForexFactory calendar table.
#[must_use]
pub fn calendar_rows_present(html: &str) -> bool {
    let lowered = html.to_lowercase();
    lowered.contains("calendar__table")
        || lowered.contains("calendar__row")
        || lowered.contains("data-event-id")
}

fn strong_security_signal(html: &str) -> bool {
    let lowered = html.to_lowercase();
    [
        "performing security verification",
        "protect against malicious bots",
        "checking your browser",
        "verify you are not a bot",
    ]
    .iter()
    .any(|signal| lowered.contains(signal))
}

/// Classify a fetched page, allowing real calendar rows to pass weak signals.
#[must_use]
pub fn classify_http_calendar(result: &HttpResult) -> Option<&'static str> {
    let issue = detect_page_issue(
        &extract_title(&result.text),
        &body_text(&result.text),
        &result.text,
    );
    if issue == Some("security_verification")
        && calendar_rows_present(&result.text)
        && !strong_security_signal(&result.text)
    {
        return None;
    }
    issue
}

/// Write an HTML/TXT debug artifact pair, returning their paths.
pub fn dump_http_debug(
    result: &HttpResult,
    reason: &str,
    debug_name: &str,
    export_links: &[String],
    debug_dir: &Path,
) -> Result<(PathBuf, PathBuf)> {
    std::fs::create_dir_all(debug_dir)?;
    let base = debug_dir.join(debug_name);
    let html_path = base.with_extension("html");
    let txt_path = base.with_extension("txt");
    std::fs::write(&html_path, &result.text)?;
    let body_preview = body_text(&result.text)
        .chars()
        .take(2000)
        .collect::<String>();
    let mut lines = vec![
        format!("url: {}", result.url),
        format!("status_code: {}", result.status_code),
        format!("final_url: {}", result.final_url),
        format!("title: {}", extract_title(&result.text)),
        format!("content_length: {}", result.text.len()),
        format!("detected_reason: {reason}"),
        format!("export_links_found: {}", !export_links.is_empty()),
        format!(
            "calendar_rows_found: {}",
            calendar_rows_present(&result.text)
        ),
        "export_links:".to_string(),
    ];
    lines.extend(export_links.iter().cloned());
    lines.push("body_preview:".to_string());
    lines.push(body_preview);
    lines.push(String::new());
    std::fs::write(&txt_path, lines.join("\n"))?;
    Ok((html_path, txt_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><title>A &amp; B</title></head>
<body><script>bad()</script><a href="/events/ff_calendar_thisweek.csv">csv</a>
<a href="https://cdn.test/x.ics">ics</a><div class="calendar__row">row</div></body></html>"#;

    #[test]
    fn extracts_title() {
        assert_eq!(extract_title(PAGE), "A & B");
    }

    #[test]
    fn strips_scripts_and_tags() {
        let text = body_text(PAGE);
        assert!(!text.contains("bad()"));
        assert!(text.contains("csv"));
    }

    #[test]
    fn finds_and_absolutizes_export_links() {
        let links = discover_export_links(PAGE, "https://www.forexfactory.com/calendar?week=x");
        assert!(
            links.contains(&"https://www.forexfactory.com/events/ff_calendar_thisweek.csv".into())
        );
        assert!(links.contains(&"https://cdn.test/x.ics".into()));
    }

    #[test]
    fn detects_calendar_rows() {
        assert!(calendar_rows_present(PAGE));
        assert!(!calendar_rows_present("<html>nothing</html>"));
    }

    #[test]
    fn weak_security_signal_with_rows_passes() {
        let result = HttpResult {
            url: "u".into(),
            status_code: 200,
            final_url: "u".into(),
            content_type: "text/html".into(),
            text: format!("<title>Calendar</title><div>cloudflare</div>{PAGE}"),
        };
        assert_eq!(classify_http_calendar(&result), None);
    }

    #[test]
    fn strong_security_signal_is_reported() {
        let result = HttpResult {
            url: "u".into(),
            status_code: 200,
            final_url: "u".into(),
            content_type: "text/html".into(),
            text: "Checking your browser".into(),
        };
        assert_eq!(
            classify_http_calendar(&result),
            Some("security_verification")
        );
    }

    #[test]
    fn joins_relative_urls() {
        assert_eq!(join_url("https://a.test/x/y", "z"), "https://a.test/x/z");
        assert_eq!(join_url("https://a.test/x/y", "/z"), "https://a.test/z");
        assert_eq!(
            join_url("https://a.test/x/y", "https://b.test/z"),
            "https://b.test/z"
        );
    }
}
