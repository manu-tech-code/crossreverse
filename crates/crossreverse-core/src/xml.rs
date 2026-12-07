//! A small, dependency-free XML reader: enough for CrossTie (`.tie`/`.c4p`)
//! files, which use plain elements, attributes, text, comments and the five
//! predefined entities (plus numeric character references). It builds a
//! tree; namespaces, DTDs and processing instructions are skipped.

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Concatenated character data directly inside this element.
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Direct children called `name`.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub fn first(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Trimmed text of the first child `name` that has no `lang` attribute
    /// (the untranslated value), else of the first child `name`.
    pub fn text_of(&self, name: &str) -> Option<String> {
        self.all(name)
            .find(|c| c.attr("lang").is_none())
            .or_else(|| self.first(name))
            .map(|c| c.text.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Trimmed texts of every child `name` without a `lang` attribute.
    pub fn texts_of(&self, name: &str) -> Vec<String> {
        self.all(name)
            .filter(|c| c.attr("lang").is_none())
            .map(|c| c.text.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

fn err(msg: impl Into<String>, pos: usize) -> Error {
    Error::Unsupported(format!("XML error at byte {pos}: {}", msg.into()))
}

/// Decodes `&amp;` style entities and `&#NN;`/`&#xNN;` references.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parses a document and returns its root element.
pub fn parse(text: &str) -> Result<Element> {
    let b = text.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<Element> = vec![Element::default()]; // synthetic document node
    while i < b.len() {
        if b[i] != b'<' {
            let end = text[i..].find('<').map(|e| i + e).unwrap_or(b.len());
            let chunk = &text[i..end];
            if stack.len() > 1 {
                stack.last_mut().unwrap().text.push_str(&unescape(chunk));
            }
            i = end;
            continue;
        }
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            i += rest
                .find("-->")
                .ok_or_else(|| err("unterminated comment", i))?
                + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest
                .find("]]>")
                .ok_or_else(|| err("unterminated CDATA", i))?;
            if stack.len() > 1 {
                stack.last_mut().unwrap().text.push_str(&rest[9..end]);
            }
            i += end + 3;
        } else if rest.starts_with("<?") {
            i += rest
                .find("?>")
                .ok_or_else(|| err("unterminated declaration", i))?
                + 2;
        } else if rest.starts_with("<!") {
            i += rest
                .find('>')
                .ok_or_else(|| err("unterminated doctype", i))?
                + 1;
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').ok_or_else(|| err("unterminated end tag", i))?;
            let name = r[..end].trim();
            let el = stack.pop().ok_or_else(|| err("unbalanced end tag", i))?;
            if el.name != name || stack.is_empty() {
                return Err(err(format!("expected </{}>, found </{name}>", el.name), i));
            }
            stack.last_mut().unwrap().children.push(el);
            i += end + 3;
        } else {
            // Start tag: find the closing '>' outside quotes.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < b.len() {
                match (quote, b[j]) {
                    (Some(q), c) if c == q => quote = None,
                    (None, b'"') | (None, b'\'') => quote = Some(b[j]),
                    (None, b'>') => break,
                    _ => {}
                }
                j += 1;
            }
            if j >= b.len() {
                return Err(err("unterminated start tag", i));
            }
            let inner = &text[i + 1..j];
            let self_closing = inner.ends_with('/');
            let inner = inner.trim_end_matches('/');
            let name_end = inner
                .find(|c: char| c.is_whitespace())
                .unwrap_or(inner.len());
            let mut el = Element {
                name: inner[..name_end].to_string(),
                ..Default::default()
            };
            if el.name.is_empty() {
                return Err(err("empty tag name", i));
            }
            el.attrs = parse_attrs(&inner[name_end..]).map_err(|m| err(m, i))?;
            if self_closing {
                stack.last_mut().unwrap().children.push(el);
            } else {
                stack.push(el);
            }
            i = j + 1;
        }
    }
    if stack.len() != 1 {
        return Err(err(
            format!("unclosed <{}>", stack.last().unwrap().name),
            b.len(),
        ));
    }
    let doc = stack.pop().unwrap();
    doc.children
        .into_iter()
        .next()
        .ok_or_else(|| err("no root element", 0))
}

fn parse_attrs(s: &str) -> std::result::Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=').ok_or("attribute without value")?;
        let name = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next().ok_or("attribute without value")?;
        if q != '"' && q != '\'' {
            return Err("unquoted attribute".into());
        }
        let end = after[1..].find(q).ok_or("unterminated attribute")?;
        out.push((name, unescape(&after[1..1 + end])));
        rest = after[end + 2..].trim_start();
    }
    Ok(out)
}

/// Escapes text for XML output.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_elements_attributes_text_and_entities() {
        let doc = parse(
            r#"<?xml version="1.0"?>
<!-- c --><c4p a='1'>
  <app appid="x&amp;y"><name>A &lt;b&gt; &#233;&#x41;</name><name lang="de">B</name>
  <empty/><![CDATA[<raw>]]></app>
</c4p>"#,
        )
        .unwrap();
        assert_eq!(doc.name, "c4p");
        assert_eq!(doc.attr("a"), Some("1"));
        let app = doc.first("app").unwrap();
        assert_eq!(app.attr("appid"), Some("x&y"));
        assert_eq!(app.text_of("name").unwrap(), "A <b> éA");
        assert_eq!(app.all("name").count(), 2);
        assert!(app.first("empty").is_some());
        assert!(app.text.contains("<raw>"));
    }

    #[test]
    fn rejects_malformed_documents() {
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("<a>").is_err());
        assert!(parse("<a x=1/>").is_err());
        assert!(parse("").is_err());
        assert_eq!(unescape("a & b &bogus; &amp;"), "a & b &bogus; &");
    }
}
