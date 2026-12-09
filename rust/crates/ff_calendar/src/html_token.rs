//! A tiny, allocation-conscious HTML tokenizer.
//!
//! The legacy parser used `html.parser.HTMLParser`. This module reproduces the
//! small subset the calendar needs: start/end tags with attributes and decoded
//! text chunks. It is deliberately forgiving: malformed markup never panics.

use crate::http::unescape_html;

/// One parsed HTML tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// Lowercased tag name.
    pub name: String,
    /// Whether this was a closing tag.
    pub closing: bool,
    /// Decoded attributes in source order.
    pub attrs: Vec<(String, String)>,
}

impl Tag {
    /// Look up an attribute value by name.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// True when the `class` attribute contains `needle`.
    #[must_use]
    pub fn has_class(&self, needle: &str) -> bool {
        self.attr("class")
            .map(|class| class.contains(needle))
            .unwrap_or(false)
    }
}

/// A token: either raw text or a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    /// Text content (entities decoded, not whitespace-normalized).
    Text(String),
    /// A start or end tag.
    Tag(Tag),
}

fn find_tag_end(bytes: &[char], start: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut index = start;
    while index < bytes.len() {
        let ch = bytes[index];
        match quote {
            Some(current) if ch == current => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(index),
            None => {}
        }
        index += 1;
    }
    None
}

fn parse_attrs(input: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = input.chars().collect();
    let mut attrs = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index >= chars.len() || chars[index] == '/' {
            break;
        }
        let name_start = index;
        while index < chars.len()
            && !chars[index].is_whitespace()
            && chars[index] != '='
            && chars[index] != '/'
        {
            index += 1;
        }
        let name: String = chars[name_start..index].iter().collect();
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        let mut value = String::new();
        if index < chars.len() && chars[index] == '=' {
            index += 1;
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            if index < chars.len() && (chars[index] == '"' || chars[index] == '\'') {
                let quote = chars[index];
                index += 1;
                let value_start = index;
                while index < chars.len() && chars[index] != quote {
                    index += 1;
                }
                value = chars[value_start..index].iter().collect();
                if index < chars.len() {
                    index += 1;
                }
            } else {
                let value_start = index;
                while index < chars.len() && !chars[index].is_whitespace() && chars[index] != '>' {
                    index += 1;
                }
                value = chars[value_start..index].iter().collect();
            }
        }
        if !name.is_empty() {
            attrs.push((name.to_lowercase(), unescape_html(&value)));
        }
    }
    attrs
}

/// Tokenize HTML into text and tag tokens.
#[must_use]
pub fn tokenize(html: &str) -> Vec<Token> {
    let chars: Vec<char> = html.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut text_start = 0;
    while index < chars.len() {
        if chars[index] != '<' {
            index += 1;
            continue;
        }
        if text_start < index {
            tokens.push(Token::Text(chars[text_start..index].iter().collect()));
        }
        if chars[index..].starts_with(&['<', '!', '-', '-']) {
            let mut cursor = index + 4;
            while cursor + 2 < chars.len() && !chars[cursor..].starts_with(&['-', '-', '>']) {
                cursor += 1;
            }
            index = (cursor + 3).min(chars.len());
            text_start = index;
            continue;
        }
        let Some(end) = find_tag_end(&chars, index + 1) else {
            break;
        };
        let inner: String = chars[index + 1..end].iter().collect();
        index = end + 1;
        text_start = index;
        let trimmed = inner.trim();
        if trimmed.is_empty() || trimmed.starts_with(['!', '?']) {
            continue;
        }
        let (closing, rest) = match trimmed.strip_prefix('/') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, trimmed),
        };
        let name_end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_lowercase();
        if name.is_empty() {
            continue;
        }
        let attrs = if closing {
            Vec::new()
        } else {
            parse_attrs(&rest[name_end..])
        };
        tokens.push(Token::Tag(Tag {
            name,
            closing,
            attrs,
        }));
    }
    if text_start < chars.len() {
        tokens.push(Token::Text(chars[text_start..].iter().collect()));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_text_and_tags() {
        let tokens = tokenize("<td class=\"a\">hi &amp; bye</td>");
        assert_eq!(tokens.len(), 3);
        assert!(matches!(&tokens[0], Token::Tag(tag) if tag.name == "td" && tag.has_class("a")));
        assert!(matches!(&tokens[1], Token::Text(text) if text == "hi &amp; bye"));
        assert!(matches!(&tokens[2], Token::Tag(tag) if tag.closing));
    }

    #[test]
    fn tolerates_unterminated_tag() {
        let tokens = tokenize("before <td class='x'");
        assert!(tokens
            .iter()
            .any(|token| matches!(token, Token::Text(t) if t == "before ")));
    }

    #[test]
    fn skips_comments() {
        let tokens = tokenize("a<!-- hidden -->b");
        assert_eq!(
            tokens,
            vec![Token::Text("a".into()), Token::Text("b".into())]
        );
    }

    #[test]
    fn parses_unquoted_attributes() {
        let tokens = tokenize("<a href=/x/y.csv>z</a>");
        if let Token::Tag(tag) = &tokens[0] {
            assert_eq!(tag.attr("href"), Some("/x/y.csv"));
        } else {
            panic!("expected tag");
        }
    }
}
