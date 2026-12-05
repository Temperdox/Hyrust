//! Minimal `*` wildcard matching, as Hydrus uses in tag searches.

/// Match `text` against `pattern` where `*` matches any run of characters.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// The wildcard rule for tag searches. `_` and a space are the same
/// character (booru front ends write tags with underscores, Hydrus with
/// spaces, and imported tags keep either), and a pattern that does not start
/// with `*` may match from the start of any word in the tag, after a space,
/// `_`, `/` or `(`: `male*` finds "male", "male focus", "solo male" and
/// "male_focus" but not "female", which `*male*` finds.
pub fn tag_glob(pattern: &str, text: &str) -> bool {
    let same = |c: char| if c == '_' { ' ' } else { c };
    let p: String = pattern.chars().map(same).collect();
    let t: String = text.chars().map(same).collect();
    if glob_match(&p, &t) {
        return true;
    }
    if p.starts_with('*') || !p.contains('*') {
        return false;
    }
    t.char_indices()
        .filter(|&(_, c)| matches!(c, ' ' | '/' | '('))
        .any(|(i, c)| glob_match(&p, &t[i + c.len_utf8()..]))
}

#[cfg(test)]
mod tests {
    use super::{glob_match, tag_glob};

    #[test]
    fn tag_wildcards_take_words_and_underscores() {
        for t in ["male", "male focus", "solo male", "male_focus", "big_male_wolf", "male/female", "wolf (male)"] {
            assert!(tag_glob("male*", t), "{t}");
        }
        assert!(!tag_glob("male*", "female"));
        assert!(tag_glob("*male*", "female"));
        assert!(tag_glob("male_f*", "male focus"));
        assert!(tag_glob("male f*", "male_focus"));
        assert!(tag_glob("*_male", "solo male"));
        assert!(tag_glob("*male", "female"));
        assert!(!tag_glob("male", "solo male"), "no star, no word matching: exact only");
    }

    #[test]
    fn matches() {
        assert!(glob_match("*", ""));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("sam*", "samus aran"));
        assert!(glob_match("*aran", "samus aran"));
        assert!(glob_match("s*s*n", "samus aran"));
        assert!(glob_match("exact", "exact"));
        assert!(!glob_match("exact", "exactly"));
        assert!(!glob_match("*x*", "samus aran"));
    }
}
