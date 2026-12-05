//! Stream mode's tag lists, read with e621's search syntax: tags separated
//! by spaces, `-tag` not, `~tag` or, `*` wildcards, and `( … )` groups,
//! which can be prefixed (`-( … )`, `~( … )`) and nested up to ten deep.
//! Inside a group the rules are e621's: every plain item must be there, at
//! least one `~` item if any, no `-` item. At the top of a line each item
//! counts on its own (a list of tags to hide means "a or b"), and a top-level
//! `-item` spares files from the line.
//!
//! The same rules as the app's `tagQuery.ts` and the booru page; the daemon
//! evaluates them so the app asks once (`POST /files/match`) instead of
//! searching tag by tag. Each tag is its own search, so a misspelt tag finds
//! nothing without spoiling the rest of the line.

use roaring::RoaringBitmap;

const MAX_DEPTH: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Plain,
    Any,
    Not,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Tag(String),
    Group(Vec<Item>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub op: Op,
    pub node: Node,
}

/// Tags and bracket tokens (`(`, `-(`, `~(`, `)`). A bracket stuck to a tag
/// is split off only when the tag's own brackets do not balance it, so
/// `(a b)` works and `name_(series)` stays one tag.
fn tokens(line: &str) -> Vec<String> {
    let count = |s: &str, c: char| s.chars().filter(|&x| x == c).count();
    let mut out = Vec::new();
    for word in line.split_whitespace() {
        let mut raw = word;
        loop {
            let prefix = if raw.starts_with("-(") || raw.starts_with("~(") {
                2
            } else if raw.starts_with('(') {
                1
            } else {
                0
            };
            if prefix == 0 || count(raw, '(') <= count(raw, ')') {
                break;
            }
            out.push(raw[..prefix].to_string());
            raw = &raw[prefix..];
        }
        let mut trail = 0;
        while raw.ends_with(')') && count(raw, ')') > count(raw, '(') {
            trail += 1;
            raw = &raw[..raw.len() - 1];
        }
        if !raw.is_empty() {
            out.push(raw.to_string());
        }
        out.extend(std::iter::repeat_n(")".to_string(), trail));
    }
    out
}

/// A line as a group of items. A stray `)` is ignored and an unclosed `(`
/// closes at the end of the line; groups deeper than ten are flattened.
pub fn parse(line: &str) -> Vec<Item> {
    fn items(t: &[String], i: &mut usize, depth: usize) -> Vec<Item> {
        let mut out = Vec::new();
        while *i < t.len() {
            let x = t[*i].as_str();
            *i += 1;
            match x {
                ")" if depth > 0 => return out,
                ")" => {}
                "(" | "-(" | "~(" => {
                    let op = match x {
                        "-(" => Op::Not,
                        "~(" => Op::Any,
                        _ => Op::Plain,
                    };
                    let inner = items(t, i, depth + 1);
                    if depth + 1 > MAX_DEPTH {
                        out.extend(inner);
                    } else if !inner.is_empty() {
                        out.push(Item { op, node: Node::Group(inner) });
                    }
                }
                _ => {
                    let (op, tag) = match x.chars().next() {
                        Some('-') if x.len() > 1 => (Op::Not, &x[1..]),
                        Some('~') if x.len() > 1 => (Op::Any, &x[1..]),
                        _ => (Op::Plain, x),
                    };
                    out.push(Item { op, node: Node::Tag(tag.to_string()) });
                }
            }
        }
        out
    }
    let t = tokens(line);
    let mut i = 0;
    items(&t, &mut i, 0)
}

/// Every tag the items mention, once each.
pub fn tags_of(items: &[Item]) -> Vec<String> {
    fn walk(list: &[Item], out: &mut Vec<String>) {
        for it in list {
            match &it.node {
                Node::Tag(t) if !out.contains(t) => out.push(t.clone()),
                Node::Tag(_) => {}
                Node::Group(g) => walk(g, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(items, &mut out);
    out
}

/// The files a line catches, given each tag's files and every file.
pub fn evaluate(items: &[Item], files: &dyn Fn(&str) -> RoaringBitmap, all: &RoaringBitmap) -> RoaringBitmap {
    fn node(n: &Node, files: &dyn Fn(&str) -> RoaringBitmap, all: &RoaringBitmap) -> RoaringBitmap {
        match n {
            Node::Tag(t) => files(t),
            Node::Group(g) => group(g, files, all),
        }
    }
    // e621's rules: all plain items, any `~` item, no `-` item.
    fn group(list: &[Item], files: &dyn Fn(&str) -> RoaringBitmap, all: &RoaringBitmap) -> RoaringBitmap {
        let mut acc: Option<RoaringBitmap> = None;
        let mut and = |s: RoaringBitmap| {
            acc = Some(match acc.take() {
                None => s,
                Some(a) => a & s,
            });
        };
        for it in list.iter().filter(|it| it.op == Op::Plain) {
            and(node(&it.node, files, all));
        }
        let ors: Vec<&Item> = list.iter().filter(|it| it.op == Op::Any).collect();
        if !ors.is_empty() {
            let mut any = RoaringBitmap::new();
            for it in ors {
                any |= node(&it.node, files, all);
            }
            and(any);
        }
        let mut out = acc.unwrap_or_else(|| all.clone());
        for it in list.iter().filter(|it| it.op == Op::Not) {
            out -= node(&it.node, files, all);
        }
        out
    }
    // The top of a line: any item catches, `-` items spare.
    let plain: Vec<&Item> = items.iter().filter(|it| it.op != Op::Not).collect();
    let mut caught = if plain.is_empty() { all.clone() } else { RoaringBitmap::new() };
    for it in plain {
        caught |= node(&it.node, files, all);
    }
    for it in items.iter().filter(|it| it.op == Op::Not) {
        caught -= node(&it.node, files, all);
    }
    caught
}

impl crate::Library {
    /// The files any of `lines` catches, in my files and the trash (where
    /// stream mode looks). Each tag is searched once however many lines
    /// mention it; a tag the search cannot read finds nothing.
    pub fn match_lines(&self, lines: &[String]) -> crate::Result<RoaringBitmap> {
        let mut domains = Vec::new();
        for spec in ["my files", "trash"] {
            if let Ok(s) = self.resolve_service(spec) {
                domains.push(s.name);
            }
        }
        let parsed: Vec<Vec<Item>> = lines.iter().map(|l| parse(l)).filter(|p| !p.is_empty()).collect();
        let mut all = RoaringBitmap::new();
        for d in &domains {
            all |= self.search_bitmap(&["system:everything".to_string()], Some(d), None)?;
        }
        let mut found = std::collections::HashMap::new();
        for p in &parsed {
            for t in tags_of(p) {
                if found.contains_key(&t) {
                    continue;
                }
                let mut files = RoaringBitmap::new();
                for d in &domains {
                    if let Ok(b) = self.search_bitmap(std::slice::from_ref(&t), Some(d), None) {
                        files |= b;
                    }
                }
                found.insert(t, files);
            }
        }
        let files = |t: &str| found.get(t).cloned().unwrap_or_default();
        let mut out = RoaringBitmap::new();
        for p in &parsed {
            out |= evaluate(p, &files, &all);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(t: &str) -> Item {
        Item { op: Op::Plain, node: Node::Tag(t.into()) }
    }

    #[test]
    fn parses_groups_prefixes_and_series_brackets() {
        assert_eq!(parse("a -b"), vec![tag("a"), Item { op: Op::Not, node: Node::Tag("b".into()) }]);
        assert_eq!(parse("(a b)"), parse("( a b )"));
        assert_eq!(parse("name_(series)"), vec![tag("name_(series)")]);
        let p = parse("-( ~x ~y )");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].op, Op::Not);
        assert_eq!(tags_of(&parse("a ( b ~a ) -c")), vec!["a", "b", "c"]);
        assert!(parse(") ) (").is_empty());
    }

    #[test]
    fn evaluates_like_the_app() {
        // files: 1 cat, 2 dog, 3 cat+dog, 4 fox, 5 cat+fox
        let files = |t: &str| -> RoaringBitmap {
            match t {
                "cat" => [1, 3, 5].into_iter().collect(),
                "dog" => [2, 3].into_iter().collect(),
                "fox" => [4, 5].into_iter().collect(),
                _ => RoaringBitmap::new(),
            }
        };
        let all: RoaringBitmap = (1..=6).collect();
        let ev = |line: &str| evaluate(&parse(line), &files, &all).into_iter().collect::<Vec<_>>();
        assert_eq!(ev("cat dog"), vec![1, 2, 3, 5], "top level: either");
        assert_eq!(ev("( cat dog )"), vec![3], "group: both");
        assert_eq!(ev("cat -fox"), vec![1, 3]);
        assert_eq!(ev("-cat"), vec![2, 4, 6]);
        assert_eq!(ev("( ~dog ~fox )"), vec![2, 3, 4, 5]);
        assert_eq!(ev("( cat ~dog ~fox )"), vec![3, 5]);
        assert_eq!(ev("cat -( ~dog ~fox )"), vec![1]);
        assert_eq!(ev("unknown cat"), vec![1, 3, 5], "an unknown tag spoils nothing");
    }
}
