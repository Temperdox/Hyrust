//! Tag siblings and parents, resolved for display and search.
//!
//! Storage keeps the tags a file was given. Display collapses siblings onto
//! one ideal tag and adds every ancestor through parents, as Hydrus does. A
//! search for a tag matches every file whose display tags include it: the
//! tag's whole sibling group, plus the groups of every descendant.

use std::collections::{HashMap, HashSet};

use hyrust_core::TagId;

#[derive(Debug, Default)]
pub struct DisplayRules {
    /// Every tag that collapses onto another: bad -> ideal.
    ideal: HashMap<TagId, TagId>,
    /// ideal -> every storage tag that collapses onto it (itself included).
    members: HashMap<TagId, Vec<TagId>>,
    /// ideal child -> ideal parents.
    parents: HashMap<TagId, Vec<TagId>>,
    /// ideal parent -> ideal children.
    children: HashMap<TagId, Vec<TagId>>,
}

impl DisplayRules {
    /// From raw rules: sibling pairs (bad, good) and parent pairs (child,
    /// parent). Chains are followed to their end, a tag with several good
    /// siblings keeps the first, and a loop is cut at its first tag.
    pub fn build(siblings: &[(TagId, TagId)], parents: &[(TagId, TagId)]) -> Self {
        let mut next: HashMap<TagId, TagId> = HashMap::new();
        for (bad, good) in siblings {
            if bad != good {
                next.entry(*bad).or_insert(*good);
            }
        }
        let mut ideal: HashMap<TagId, TagId> = HashMap::new();
        for bad in next.keys() {
            let mut seen = vec![*bad];
            let mut cur = *bad;
            while let Some(n) = next.get(&cur) {
                if seen.contains(n) {
                    break;
                }
                seen.push(*n);
                cur = *n;
            }
            if cur != *bad {
                ideal.insert(*bad, cur);
            }
        }
        let mut members: HashMap<TagId, Vec<TagId>> = HashMap::new();
        for (bad, good) in &ideal {
            members.entry(*good).or_default().push(*bad);
        }
        let mut rules = Self { ideal, members, parents: HashMap::new(), children: HashMap::new() };
        for (child, parent) in parents {
            let c = rules.ideal_of(*child);
            let p = rules.ideal_of(*parent);
            if c == p {
                continue;
            }
            let ps = rules.parents.entry(c).or_default();
            if !ps.contains(&p) {
                ps.push(p);
            }
            let cs = rules.children.entry(p).or_default();
            if !cs.contains(&c) {
                cs.push(c);
            }
        }
        rules
    }

    pub fn is_empty(&self) -> bool {
        self.ideal.is_empty() && self.parents.is_empty()
    }

    pub fn ideal_of(&self, tag: TagId) -> TagId {
        self.ideal.get(&tag).copied().unwrap_or(tag)
    }

    /// The storage tags that show as `ideal`: itself and its siblings.
    pub fn members_of(&self, ideal: TagId) -> Vec<TagId> {
        let mut out = vec![ideal];
        if let Some(m) = self.members.get(&ideal) {
            out.extend(m.iter().copied());
        }
        out
    }

    /// Every ancestor of an ideal tag, nearest first, without repeats.
    pub fn ancestors_of(&self, ideal: TagId) -> Vec<TagId> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = vec![ideal];
        seen.insert(ideal);
        while let Some(t) = queue.pop() {
            if let Some(ps) = self.parents.get(&t) {
                for p in ps {
                    if seen.insert(*p) {
                        out.push(*p);
                        queue.push(*p);
                    }
                }
            }
        }
        out
    }

    /// Every descendant of an ideal tag.
    pub fn descendants_of(&self, ideal: TagId) -> Vec<TagId> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = vec![ideal];
        seen.insert(ideal);
        while let Some(t) = queue.pop() {
            if let Some(cs) = self.children.get(&t) {
                for c in cs {
                    if seen.insert(*c) {
                        out.push(*c);
                        queue.push(*c);
                    }
                }
            }
        }
        out
    }

    /// The storage tags a search for `tag` should match: the tag's sibling
    /// group and the groups of all its descendants.
    pub fn search_expansion(&self, tag: TagId) -> Vec<TagId> {
        let ideal = self.ideal_of(tag);
        let mut out = self.members_of(ideal);
        for d in self.descendants_of(ideal) {
            out.extend(self.members_of(d));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// What a file with these storage tags shows: ideals plus ancestors.
    pub fn display(&self, storage: &[TagId]) -> Vec<TagId> {
        let mut out: Vec<TagId> = Vec::with_capacity(storage.len());
        for t in storage {
            let i = self.ideal_of(*t);
            if !out.contains(&i) {
                out.push(i);
            }
            for a in self.ancestors_of(i) {
                if !out.contains(&a) {
                    out.push(a);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u32) -> TagId {
        TagId::new(n)
    }

    #[test]
    fn chains_loops_and_parents_resolve_like_hydrus() {
        // 1 -> 2 -> 3 (chain), 4 -> 5 and 5 -> 4 (loop), 3 has parent 10, 10 has parent 11
        let rules = DisplayRules::build(&[(t(1), t(2)), (t(2), t(3)), (t(4), t(5)), (t(5), t(4))], &[(t(1), t(10)), (t(10), t(11))]);
        assert_eq!(rules.ideal_of(t(1)), t(3));
        assert_eq!(rules.ideal_of(t(2)), t(3));
        assert_eq!(rules.ideal_of(t(3)), t(3));
        // the loop is cut: 4 ends at 5, 5 ends at 4
        assert_eq!(rules.ideal_of(t(4)), t(5));
        assert_eq!(rules.ideal_of(t(5)), t(4));
        let mut m = rules.members_of(t(3));
        m.sort();
        assert_eq!(m, vec![t(1), t(2), t(3)]);
        // the parent rule on 1 applies to the ideal 3
        assert_eq!(rules.ancestors_of(t(3)), vec![t(10), t(11)]);
        assert_eq!(rules.display(&[t(2)]), vec![t(3), t(10), t(11)]);
        // searching the grandparent finds the whole chain below it
        assert_eq!(rules.search_expansion(t(11)), vec![t(1), t(2), t(3), t(10), t(11)]);
        assert_eq!(rules.search_expansion(t(7)), vec![t(7)]);
    }
}
