//! HTML parsing formula support: BeautifulSoup-style tag rules over a
//! `scraper` document.

use ego_tree::NodeRef;
use scraper::node::Element;
use scraper::{ElementRef, Html, Node};

use crate::Result;
use crate::hydrus::{self, HObj};
use crate::strings::StringMatch;

pub const RULE_DESCENDING: u8 = 0;
pub const RULE_ASCENDING: u8 = 1;
pub const RULE_NEXT_SIBLINGS: u8 = 2;
pub const RULE_PREV_SIBLINGS: u8 = 3;

pub const CONTENT_ATTRIBUTE: u8 = 0;
pub const CONTENT_STRING: u8 = 1;
pub const CONTENT_HTML: u8 = 2;

#[derive(Clone, Debug)]
pub struct HtmlRule {
    pub rule_type: u8,
    pub tag_name: Option<String>,
    pub attributes: Vec<(String, String)>,
    pub index: Option<i64>,
    pub depth: Option<usize>,
    pub test_string: bool,
    pub string_match: StringMatch,
}

impl HtmlRule {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_PARSE_RULE_HTML, "html parse rule")?;
        let i = &o.info;
        let attributes = hydrus::field(i, 2, "attributes")?
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            rule_type: hydrus::num(hydrus::field(i, 0, "rule type")?, "rule type")? as u8,
            tag_name: hydrus::opt_string(hydrus::field(i, 1, "tag name")?),
            attributes,
            index: hydrus::opt_int(hydrus::field(i, 3, "index")?),
            depth: hydrus::field(i, 4, "depth")?.as_u64().map(|n| n as usize),
            test_string: hydrus::field(i, 5, "test string")
                .map(|v| v.as_bool().unwrap_or(false))
                .unwrap_or(false),
            string_match: match hydrus::field(i, 6, "string match") {
                Ok(v) if !v.is_null() => StringMatch::from_hydrus(&HObj::from_value(v)?)?,
                _ => StringMatch::default(),
            },
        })
    }

    fn element_matches(&self, el: &Element) -> bool {
        if let Some(name) = &self.tag_name
            && el.name() != name
        {
            return false;
        }
        for (k, v) in &self.attributes {
            if k == "class" {
                if !el.classes().any(|c| c == v) {
                    return false;
                }
            } else {
                match el.attr(k) {
                    Some(actual) if actual == v => {}
                    _ => return false,
                }
            }
        }
        true
    }

    /// Apply the rule to each node, producing the next node set. Nodes are
    /// raw tree nodes so the document root (bs4's soup object) can be the
    /// starting point, as in Hydrus.
    pub fn apply<'a>(&self, nodes: &[NodeRef<'a, Node>]) -> Vec<NodeRef<'a, Node>> {
        let mut out = Vec::new();
        for node in nodes {
            let mut found: Vec<NodeRef<'a, Node>> = Vec::new();
            let is_match = |n: &NodeRef<'a, Node>| {
                n.value()
                    .as_element()
                    .is_some_and(|e| self.element_matches(e))
            };
            match self.rule_type {
                RULE_DESCENDING => found.extend(node.descendants().skip(1).filter(is_match)),
                RULE_NEXT_SIBLINGS => found.extend(node.next_siblings().filter(is_match)),
                RULE_PREV_SIBLINGS => found.extend(node.prev_siblings().filter(is_match)),
                RULE_ASCENDING => {
                    let want = self.depth.unwrap_or(1);
                    let mut num_found = 0;
                    let mut cur = node.parent();
                    while let Some(p) = cur {
                        let Some(el) = p.value().as_element() else {
                            break;
                        };
                        let counts = match &self.tag_name {
                            None => true,
                            Some(n) => el.name() == n,
                        };
                        if counts {
                            num_found += 1;
                        }
                        if num_found == want {
                            found.push(p);
                            break;
                        }
                        cur = p.parent();
                    }
                }
                _ => {}
            }
            if self.rule_type != RULE_ASCENDING
                && let Some(idx) = self.index
            {
                let len = found.len() as i64;
                let i = if idx < 0 { len + idx } else { idx };
                found = if i >= 0 && i < len {
                    vec![found[i as usize]]
                } else {
                    Vec::new()
                };
            }
            out.extend(found);
        }
        if self.test_string {
            out.retain(|n| self.string_match.matches(&tag_string(n)));
        }
        out
    }
}

/// Hydrus's `GetHTMLTagString`: every text node in document order, with a
/// newline where a `<br>` or `<p>` begins.
pub fn tag_string(node: &NodeRef<'_, Node>) -> String {
    let mut out = String::new();
    for d in node.descendants() {
        match d.value() {
            Node::Element(e) if e.name() == "br" || e.name() == "p" => out.push('\n'),
            Node::Text(t) => out.push_str(t),
            _ => {}
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct HtmlFormula {
    pub rules: Vec<HtmlRule>,
    pub content_to_fetch: u8,
    pub attribute_to_fetch: String,
}

impl HtmlFormula {
    pub fn raw_texts(&self, text: &str) -> Vec<String> {
        let doc = Html::parse_document(text);
        // Start from the document node, so <html> itself is a descendant.
        let mut nodes: Vec<NodeRef<'_, Node>> = vec![doc.tree.root()];
        for rule in &self.rules {
            nodes = rule.apply(&nodes);
            if nodes.is_empty() {
                break;
            }
        }
        let mut out = Vec::new();
        for n in nodes {
            let Some(el) = ElementRef::wrap(n) else {
                continue;
            };
            let result = match self.content_to_fetch {
                CONTENT_ATTRIBUTE => el
                    .value()
                    .attr(&self.attribute_to_fetch)
                    .map(str::to_string),
                CONTENT_STRING => Some(tag_string(&n)),
                CONTENT_HTML => Some(el.html()),
                _ => None,
            };
            if let Some(r) = result
                && !r.is_empty()
            {
                out.push(r);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(v: serde_json::Value) -> HtmlRule {
        HtmlRule::from_hydrus(&HObj::from_value(&v).unwrap()).unwrap()
    }

    const DOC: &str = r#"<html><body>
      <ul class="artist-tag-list"><li class="category-1"><a class="search-tag" href="/posts?tags=someone">someone</a></li>
        <li class="category-1"><a class="search-tag other" href="/posts?tags=other">other</a></li></ul>
      <section id="image-container" data-file-url="https://static/x.png" data-md5="ab"><p>Hello</p><p>World<br>!</p></section>
      <div class="source-link"><a href="https://src/1">s</a></div>
    </body></html>"#;

    #[test]
    fn descends_by_name_and_class() {
        let f = HtmlFormula {
            rules: vec![
                rule(
                    serde_json::json!([62, 3, [0, "ul", {"class": "artist-tag-list"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
                ),
                rule(
                    serde_json::json!([62, 3, [0, "li", {"class": "category-1"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
                ),
                rule(
                    serde_json::json!([62, 3, [0, "a", {"class": "search-tag"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
                ),
            ],
            content_to_fetch: CONTENT_STRING,
            attribute_to_fetch: "href".into(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["someone", "other"]);
    }

    #[test]
    fn attributes_and_indexes() {
        let f = HtmlFormula {
            rules: vec![rule(
                serde_json::json!([62, 3, [0, "section", {"id": "image-container"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
            )],
            content_to_fetch: CONTENT_ATTRIBUTE,
            attribute_to_fetch: "data-file-url".into(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["https://static/x.png"]);
        let f = HtmlFormula {
            rules: vec![rule(serde_json::json!([
                62,
                3,
                [0, "a", {}, 1, null, false, [51, 1, [3, "", null, null, ""]]]
            ]))],
            content_to_fetch: CONTENT_ATTRIBUTE,
            attribute_to_fetch: "href".into(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["/posts?tags=other"]);
        let f = HtmlFormula {
            rules: vec![rule(
                serde_json::json!([62, 3, [0, null, {"id": "image-container"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
            )],
            content_to_fetch: CONTENT_STRING,
            attribute_to_fetch: String::new(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["\nHello\nWorld\n!"]);
    }

    #[test]
    fn ascends_and_walks_siblings() {
        let f = HtmlFormula {
            rules: vec![
                rule(
                    serde_json::json!([62, 3, [0, "a", {"class": "other"}, null, null, false, [51, 1, [3, "", null, null, ""]]]]),
                ),
                rule(serde_json::json!([
                    62,
                    3,
                    [
                        1,
                        "ul",
                        null,
                        null,
                        1,
                        false,
                        [51, 1, [3, "", null, null, ""]]
                    ]
                ])),
            ],
            content_to_fetch: CONTENT_ATTRIBUTE,
            attribute_to_fetch: "class".into(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["artist-tag-list"]);
        let f = HtmlFormula {
            rules: vec![
                rule(serde_json::json!([
                    62,
                    3,
                    [
                        0,
                        "li",
                        {},
                        0,
                        null,
                        false,
                        [51, 1, [3, "", null, null, ""]]
                    ]
                ])),
                rule(serde_json::json!([
                    62,
                    3,
                    [
                        2,
                        "li",
                        {},
                        null,
                        null,
                        false,
                        [51, 1, [3, "", null, null, ""]]
                    ]
                ])),
                rule(serde_json::json!([
                    62,
                    3,
                    [
                        0,
                        "a",
                        {},
                        null,
                        null,
                        true,
                        [51, 1, [2, "^oth", null, null, ""]]
                    ]
                ])),
            ],
            content_to_fetch: CONTENT_STRING,
            attribute_to_fetch: String::new(),
        };
        assert_eq!(f.raw_texts(DOC), vec!["other"]);
    }
}
