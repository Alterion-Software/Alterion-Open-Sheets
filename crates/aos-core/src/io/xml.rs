//! A thin layer over quick-xml for the readers: a streaming walk for large
//! parts (worksheets, shared strings) and a small tree for the rest.
//!
//! Element and attribute names are reduced to their local part, because
//! spreadsheet files may or may not prefix the main namespace.

use quick_xml::{Reader, XmlVersion};
use quick_xml::events::Event;

/// An element's attributes, by local name.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attrs(Vec<(String, String)>);

impl Attrs {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn num<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.trim().parse().ok()
    }

    /// "1"/"true" or "0"/"false".
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.get(key).map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }
}

pub(crate) enum Ev<'a> {
    Start(&'a str, &'a Attrs),
    /// A self-closing element.
    Empty(&'a str, &'a Attrs),
    End(&'a str),
    Text(&'a str),
}

fn local(name: &str) -> String {
    match name.rfind(':') {
        Some(i) => name[i + 1..].to_string(),
        None => name.to_string(),
    }
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            return char::from_u32(code);
        }
    })
}

/// Walk every event of a document. Text is delivered whole, with entity
/// references already resolved.
pub(crate) fn walk(xml: &str, mut f: impl FnMut(Ev) -> Result<(), String>) -> Result<(), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = false;
    let mut text = String::new();
    let mut attrs = Attrs::default();
    let err = |e: quick_xml::Error| format!("The file's XML is damaged: {e}");
    loop {
        let ev = reader.read_event().map_err(err)?;
        match &ev {
            Event::Text(t) => {
                text.push_str(&t.xml10_content());
                continue;
            }
            Event::CData(t) => {
                text.push_str(t);
                continue;
            }
            Event::GeneralRef(r) => {
                if let Some(c) = entity(&r.xml10_content()) {
                    text.push(c);
                }
                continue;
            }
            _ => {}
        }
        if !text.is_empty() {
            f(Ev::Text(&text))?;
            text.clear();
        }
        match ev {
            Event::Start(e) => {
                read_attrs(&e, &mut attrs)?;
                f(Ev::Start(&local(e.name().as_ref()), &attrs))?;
            }
            Event::Empty(e) => {
                read_attrs(&e, &mut attrs)?;
                f(Ev::Empty(&local(e.name().as_ref()), &attrs))?;
            }
            Event::End(e) => f(Ev::End(&local(e.name().as_ref())))?,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}

fn read_attrs(e: &quick_xml::events::BytesStart, out: &mut Attrs) -> Result<(), String> {
    out.0.clear();
    for a in e.attributes().with_checks(false).flatten() {
        let v = a.normalized_value(XmlVersion::Implicit1_0).map_err(|e| format!("The file's XML is damaged: {e}"))?;
        out.0.push((local(a.key.as_ref()), v.into_owned()));
    }
    Ok(())
}

/// A small element tree for the parts of a file that are not large.
#[derive(Clone, Debug, Default)]
pub(crate) struct Node {
    pub name: String,
    pub attrs: Attrs,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.get(k)
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The first descendant with a name, depth first.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|c| if c.name == name { Some(c) } else { c.find(name) })
    }
}

pub(crate) fn tree(xml: &str) -> Result<Node, String> {
    let mut stack: Vec<Node> = vec![Node::default()];
    walk(xml, |ev| {
        match ev {
            Ev::Start(n, a) => stack.push(Node { name: n.to_string(), attrs: a.clone(), ..Node::default() }),
            Ev::Empty(n, a) => {
                let node = Node { name: n.to_string(), attrs: a.clone(), ..Node::default() };
                if let Some(top) = stack.last_mut() {
                    top.children.push(node);
                }
            }
            Ev::End(_) => {
                if stack.len() > 1
                    && let Some(done) = stack.pop()
                    && let Some(top) = stack.last_mut()
                {
                    top.children.push(done);
                }
            }
            Ev::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(t);
                }
            }
        }
        Ok(())
    })?;
    let mut root = stack.into_iter().next().unwrap_or_default();
    Ok(root.children.pop().unwrap_or_default())
}

/// Escape text for XML content or attribute values.
pub(crate) fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_and_entities() {
        let t = tree(r#"<?xml version="1.0"?><x:a k="v &amp; w"><b>1 &lt; 2</b><c/><b>x&#65;</b></x:a>"#).unwrap();
        assert_eq!(t.name, "a");
        assert_eq!(t.attr("k"), Some("v & w"));
        assert_eq!(t.all("b").map(|b| b.text.clone()).collect::<Vec<_>>(), vec!["1 < 2", "xA"]);
        assert!(t.child("c").is_some());
        assert_eq!(esc("a<b & \"c\""), "a&lt;b &amp; &quot;c&quot;");
    }
}
