//! Tagging rules: files some keys may see but not tag. A rule names where
//! files came from (sites, matched against the urls recorded for a file;
//! subscriptions, matched against the urls their checks came across)
//! and/or tags they carry, and who it applies to. It is checked on every
//! tag edit, whatever API the edit came through, so a key given to an AI
//! tagger cannot tag what a rule keeps from it.

use hyrust_api_types::{Change, ChangedField, ClearAiTagsResponse, RuleScope, TaggingRule, TaggingRules};
use hyrust_core::{FileId, MappingChange, MappingOp, Role, now_ms};

use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "tagging_rules";

/// A site as rules keep it: `https://www.E621.net/posts` is `e621.net`.
pub fn normal_site(s: &str) -> String {
    let host = host_of(s).unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(&host).to_string()
}

/// The host of a url (or of a bare `host/path`), lower case, without
/// sign-in or port.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next()?.trim_matches('.').to_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The name a site's files are tagged with (`source:e621`): the host's own
/// name, without what is in front of it or the ending after it. So
/// `https://static1.e621.net/data/1.png` is `e621`, `www.site.co.uk` is `site`.
pub fn site_name(url: &str) -> Option<String> {
    let host = host_of(url)?;
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Some(host);
    }
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    // `co.uk`, `com.au`, `ne.jp`: a country's ending of two parts.
    let ending = if n >= 3 && labels[n - 1].len() == 2 && ["co", "com", "net", "org", "ne", "or", "ac", "gov", "edu"].contains(&labels[n - 2]) {
        2
    } else {
        1
    };
    let name = if n > ending { labels[n - ending - 1] } else { labels[0] };
    // A site's file host and its other names are the site.
    let name = match name {
        "twimg" | "twitter" | "fxtwitter" | "vxtwitter" | "fixupx" | "fixvx" => "x",
        "pximg" => "pixiv",
        "facdn" => "furaffinity",
        "metapix" => "inkbunny",
        other => other,
    };
    (!name.is_empty()).then(|| name.to_string())
}

/// A site that collects pictures from elsewhere and names where each came
/// from (a booru). A file with a booru's address was downloaded from the
/// booru: the other sites among its urls are the sources the booru names.
pub fn collects_from_elsewhere(site: &str) -> bool {
    site.ends_with("booru")
        || ["e621", "e926", "rule34", "paheal", "yande", "konachan", "sankakucomplex", "tbib", "hypnohub", "rule34hentai"].contains(&site)
}

const SOURCE_TAGS_KEY: &str = "source_tags";

impl Library {
    /// Whether a download is tagged with the site it came from
    /// (`source:e621`). On unless turned off.
    pub fn source_tags_on(&self) -> Result<bool> {
        Ok(self.store.read()?.setting(SOURCE_TAGS_KEY)?.as_deref() != Some("off"))
    }

    pub fn set_source_tags_on(&self, on: bool) -> Result<bool> {
        let mut w = self.store.write()?;
        w.put_setting(SOURCE_TAGS_KEY, if on { "on" } else { "off" })?;
        w.commit()?;
        Ok(on)
    }
}

/// True when `host` is `site` or under it (`static1.e621.net` for `e621.net`).
pub fn host_is(host: &str, site: &str) -> bool {
    host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.'))
}

/// Whether a file with these urls came in through one of the
/// subscriptions: a check of it came across one of the file's urls.
fn from_subscription(read: &hyrust_store::ReadTxn, urls: &[String], subscriptions: &[u64]) -> Result<bool> {
    for s in subscriptions {
        for u in urls {
            if read.subscription_has_seen(*s, u)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn covers(scope: &RuleScope, role: Role, key_prefix: Option<&str>) -> bool {
    match scope {
        RuleScope::Users => !role.is_staff(),
        RuleScope::NonAdmins => !role.at_least(Role::Admin),
        RuleScope::Guests => role.is_guest_like(),
        RuleScope::Keys { prefixes } => key_prefix.is_some_and(|p| prefixes.iter().any(|x| x.eq_ignore_ascii_case(p))),
    }
}

/// What a caller may tag of the files it asked to.
#[derive(Debug, Default)]
pub struct Taggable {
    pub allowed: Vec<FileId>,
    /// How many files a rule kept out.
    pub skipped: u64,
    /// The names of the rules that did.
    pub rules: Vec<String>,
}

impl Library {
    pub fn tagging_rules(&self) -> Result<TaggingRules> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("tagging rules are unreadable: {e}"))),
            None => Ok(TaggingRules::default()),
        }
    }

    /// Replace the rules. Sites are reduced to their host, tags trimmed,
    /// and a rule that names neither is dropped.
    pub fn set_tagging_rules(&self, mut rules: TaggingRules) -> Result<TaggingRules> {
        let mut next_id = rules.rules.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        // A subscription that is gone is dropped from the rules naming it.
        let known: Vec<u64> = self.subscriptions()?.iter().map(|s| s.id).collect();
        for r in &mut rules.rules {
            r.name = r.name.trim().to_string();
            r.sites = r.sites.iter().map(|s| normal_site(s)).filter(|s| !s.is_empty()).collect();
            r.sites.sort();
            r.sites.dedup();
            r.tags = r.tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
            r.tags.sort();
            r.tags.dedup();
            r.subscriptions.retain(|s| known.contains(s));
            r.subscriptions.sort();
            r.subscriptions.dedup();
            if let RuleScope::Keys { prefixes } = &mut r.scope {
                prefixes.retain(|p| !p.trim().is_empty());
            }
            if r.id == 0 {
                r.id = next_id;
                next_id += 1;
            }
        }
        rules.rules.retain(|r| !(r.sites.is_empty() && r.tags.is_empty() && r.subscriptions.is_empty()));
        let json = serde_json::to_string(&rules).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit(Change::ContentRulesChanged);
        Ok(rules)
    }

    /// The rules that apply to a caller.
    pub fn tagging_rules_for(&self, role: Role, key_prefix: Option<&str>) -> Result<Vec<TaggingRule>> {
        Ok(self.tagging_rules()?.rules.into_iter().filter(|r| covers(&r.scope, role, key_prefix)).collect())
    }

    /// Split the files a caller wants to tag into those it may and those a
    /// rule keeps from it. Costs nothing when no rule applies to the caller.
    pub fn taggable(&self, ids: &[FileId], role: Role, key_prefix: Option<&str>) -> Result<Taggable> {
        let rules = self.tagging_rules_for(role, key_prefix)?;
        if rules.is_empty() {
            return Ok(Taggable { allowed: ids.to_vec(), ..Default::default() });
        }
        // Files carrying a rule's tags (as displayed), one set per rule.
        let mut tagged = Vec::with_capacity(rules.len());
        for r in &rules {
            tagged.push(if r.tags.is_empty() { None } else { Some(self.hidden_files(&r.tags)?) });
        }
        let any_url = rules.iter().any(|r| !r.sites.is_empty() || !r.subscriptions.is_empty());
        let read = self.store.read()?;
        let mut out = Taggable::default();
        for id in ids {
            let urls = if any_url { read.file_urls(*id)? } else { Vec::new() };
            let hosts: Vec<String> = urls.iter().filter_map(|u| host_of(u)).collect();
            let mut hit = None;
            for (r, bm) in rules.iter().zip(&tagged) {
                if bm.as_ref().is_some_and(|b| b.contains(id.raw()))
                    || r.sites.iter().any(|s| hosts.iter().any(|h| host_is(h, s)))
                    || from_subscription(&read, &urls, &r.subscriptions)?
                {
                    hit = Some(r);
                    break;
                }
            }
            match hit {
                Some(r) => {
                    out.skipped += 1;
                    if !out.rules.contains(&r.name) {
                        out.rules.push(r.name.clone());
                    }
                }
                None => out.allowed.push(*id),
            }
        }
        Ok(out)
    }
}

impl Library {
    /// Take tags off every file from one of `sites`, brought in by one of
    /// `subscriptions`, or carrying one of `tags`: those a model applied (recorded as applied by an AI key),
    /// or with `service` every tag in that tag service, for a tagger that
    /// wrote to a service of its own. Nothing else is touched, on those
    /// files or any other. With `dry_run`, only counts.
    pub fn clear_ai_tags(
        &self,
        sites: &[String],
        tags: &[String],
        subscriptions: &[u64],
        service: Option<&str>,
        dry_run: bool,
    ) -> Result<ClearAiTagsResponse> {
        let sites: Vec<String> = sites.iter().map(|s| normal_site(s)).filter(|s| !s.is_empty()).collect();
        let tags: Vec<String> = tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
        if sites.is_empty() && tags.is_empty() && subscriptions.is_empty() {
            return Err(LibraryError::Invalid("name a site, a subscription or a tag: which files should lose the tags?".into()));
        }
        let service = match service.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => {
                let id = self.tag_service_for_write(Some(s))?;
                if !self.service(id)?.kind.is_tag_domain() {
                    return Err(LibraryError::Invalid(format!("{s} is not a tag service")));
                }
                Some(id)
            }
            None => None,
        };
        let tagged = if tags.is_empty() { None } else { Some(self.hidden_files(&tags)?) };
        let mut changes: Vec<MappingChange> = Vec::new();
        let mut files: Vec<FileId> = Vec::new();
        {
            let read = self.store.read()?;
            let matches = |file: FileId| -> Result<bool> {
                if tagged.as_ref().is_some_and(|b| b.contains(file.raw())) {
                    return Ok(true);
                }
                if sites.is_empty() && subscriptions.is_empty() {
                    return Ok(false);
                }
                let urls = read.file_urls(file)?;
                Ok(urls.iter().filter_map(|u| host_of(u)).any(|h| sites.iter().any(|s| host_is(&h, s)))
                    || from_subscription(&read, &urls, subscriptions)?)
            };
            match service {
                // Every tag of the service, on every matched file.
                Some(service) => {
                    let mut live = roaring::RoaringBitmap::new();
                    for s in [self.my_files()?, self.trash_service()?] {
                        live |= read.domain_bitmap(s.id)?;
                    }
                    for id in live.iter() {
                        let file = FileId::new(id);
                        if !matches(file)? {
                            continue;
                        }
                        let on = read.file_tags(service, file)?;
                        if on.is_empty() {
                            continue;
                        }
                        files.push(file);
                        changes.extend(on.into_iter().map(|tag| MappingChange { service, tag, file, op: MappingOp::Remove }));
                    }
                }
                // Tags an AI key applied, by file so each file's urls are read once.
                None => {
                    let mut by_ai: Vec<_> = read.all_mapping_actors()?.into_iter().filter(|(_, _, _, who)| who.starts_with("ai:")).collect();
                    by_ai.sort_by_key(|(_, f, _, _)| f.raw());
                    let mut last: Option<(FileId, bool)> = None;
                    for (service, file, tag, _) in by_ai {
                        let matched = match last {
                            Some((f, m)) if f == file => m,
                            _ => {
                                let m = matches(file)?;
                                last = Some((file, m));
                                if m {
                                    files.push(file);
                                }
                                m
                            }
                        };
                        if matched {
                            changes.push(MappingChange { service, tag, file, op: MappingOp::Remove });
                        }
                    }
                }
            }
        }
        let out = ClearAiTagsResponse { files: files.len() as u32, tags: changes.len() as u32 };
        if dry_run || changes.is_empty() {
            return Ok(out);
        }
        // In pieces, so one write never holds millions of changes.
        for piece in changes.chunks(50_000) {
            let mut w = self.store.write()?;
            w.apply_mappings(piece, now_ms())?;
            w.set_mapping_actors(piece, None)?;
            w.commit()?;
        }
        self.index.invalidate_bitmaps();
        for piece in files.chunks(5_000) {
            self.emit_files_changed(piece, ChangedField::Tags);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_named_by_its_own_name() {
        for (url, name) in [
            ("https://e621.net/posts/1", "e621"),
            ("https://static1.e621.net/data/ab/cd.png", "e621"),
            ("https://www.Example.co.uk/a", "example"),
            ("https://pbs.twimg.com/media/a.jpg", "x"),
            ("https://twitter.com/a/status/1", "x"),
            ("https://i.pximg.net/img/1.png", "pixiv"),
            ("rule34.xxx/index.php?page=post", "rule34"),
            ("http://127.0.0.1:8080/posts/2", "127.0.0.1"),
            ("http://localhost/x", "localhost"),
        ] {
            assert_eq!(site_name(url).as_deref(), Some(name), "{url}");
        }
        assert_eq!(site_name(""), None);
    }

    #[test]
    fn ai_tags_come_off_files_from_a_site_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let id = |b: &[u8]| FileId::new(lib.import_bytes(b.to_vec(), None, &Default::default()).unwrap().id);
        let (from_site, elsewhere) = (id(b"one"), id(b"two"));
        lib.add_file_urls(from_site, &["https://e621.net/posts/1".into()]).unwrap();
        lib.add_file_urls(elsewhere, &["https://example.com/2".into()]).unwrap();
        let service = lib.tag_service_for_write(None).unwrap();
        let tag = |t: &str| hyrust_core::Tag::parse(t).unwrap();
        let add = |t: &[&str], who: Option<&str>| {
            let edit = crate::TagEdit { add: t.iter().map(|t| tag(t)).collect(), remove: Vec::new() };
            lib.edit_tags_many_as(&[from_site, elsewhere], service, &edit, who).unwrap();
        };
        add(&["from the site", "by hand"], None);
        add(&["guess one", "guess two"], Some("ai:tagger"));
        let names = |f: FileId| {
            let read = lib.store.read().unwrap();
            let mut v: Vec<String> = read.file_tags(service, f).unwrap().into_iter().map(|t| read.tag(t).unwrap().unwrap().to_string()).collect();
            v.sort();
            v
        };
        assert!(lib.clear_ai_tags(&[], &[], &[], None, true).is_err());
        let would = lib.clear_ai_tags(&["e621.net".into()], &[], &[], None, true).unwrap();
        assert_eq!((would.files, would.tags), (1, 2));
        assert_eq!(names(from_site).len(), 4, "a dry run changes nothing");
        let did = lib.clear_ai_tags(&["https://www.e621.net/".into()], &[], &[], None, false).unwrap();
        assert_eq!((did.files, did.tags), (1, 2));
        assert_eq!(names(from_site), vec!["by hand".to_string(), "from the site".to_string()]);
        assert_eq!(names(elsewhere).len(), 4, "a file from elsewhere keeps its AI tags");
        assert_eq!(lib.clear_ai_tags(&["e621.net".into()], &[], &[], None, false).unwrap().tags, 0);
        // A whole tag service, for a tagger that had one of its own: every
        // tag of it on the site's files, and only there.
        let svc = service.raw().to_string();
        assert!(lib.clear_ai_tags(&["e621.net".into()], &[], &[], Some("no such service"), true).is_err());
        let did = lib.clear_ai_tags(&["e621.net".into()], &[], &[], Some(&svc), false).unwrap();
        assert_eq!((did.files, did.tags), (1, 2));
        assert!(names(from_site).is_empty());
        assert_eq!(names(elsewhere).len(), 4);
    }

    #[test]
    fn hosts_and_sites() {
        assert_eq!(host_of("https://static1.e621.net/data/ab/cd.png?x=1").as_deref(), Some("static1.e621.net"));
        assert_eq!(host_of("http://user:pw@Example.com:8080/a").as_deref(), Some("example.com"));
        assert_eq!(normal_site(" https://www.E621.net/posts "), "e621.net");
        assert_eq!(normal_site("e621.net"), "e621.net");
        assert!(host_is("e621.net", "e621.net") && host_is("static1.e621.net", "e621.net"));
        assert!(!host_is("note621.net", "e621.net") && !host_is("e621.net.evil.example", "e621.net"));
    }

    #[test]
    fn a_rule_keeps_a_key_from_tagging_files_from_a_site_or_with_a_tag() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let id = |b: &[u8]| FileId::new(lib.import_bytes(b.to_vec(), None, &Default::default()).unwrap().id);
        let (from_site, tagged, free) = (id(b"one"), id(b"two"), id(b"three"));
        lib.add_file_urls(from_site, &["https://static1.e621.net/data/one.png".into()]).unwrap();
        lib.add_file_urls(free, &["https://example.com/three.png".into()]).unwrap();
        let service = lib.tag_service_for_write(None).unwrap();
        let edit = crate::TagEdit { add: vec![hyrust_core::Tag::parse("hand tagged").unwrap()], remove: Vec::new() };
        lib.edit_tags_many_as(&[tagged], service, &edit, None).unwrap();
        let all = [from_site, tagged, free];

        // No rules: everything.
        assert_eq!(lib.taggable(&all, Role::User, Some("abcd1234")).unwrap().allowed, all);
        let saved = lib
            .set_tagging_rules(TaggingRules {
                rules: vec![
                    TaggingRule {
                        id: 0,
                        name: "not e621".into(),
                        sites: vec!["https://www.e621.net/".into()],
                        tags: Vec::new(),
                        subscriptions: Vec::new(),
                        scope: RuleScope::Keys { prefixes: vec!["abcd1234".into()] },
                    },
                    TaggingRule {
                        id: 0,
                        name: "done by hand".into(),
                        sites: Vec::new(),
                        tags: vec!["Hand Tagged".into()],
                        subscriptions: Vec::new(),
                        scope: RuleScope::Keys { prefixes: vec!["abcd1234".into()] },
                    },
                    TaggingRule { id: 0, name: "empty".into(), sites: vec![" ".into()], tags: Vec::new(), subscriptions: Vec::new(), scope: RuleScope::Users },
                ],
            })
            .unwrap();
        assert_eq!(saved.rules.len(), 2, "a rule naming nothing is dropped");
        assert_eq!(saved.rules[0].sites, vec!["e621.net".to_string()]);

        let t = lib.taggable(&all, Role::User, Some("abcd1234")).unwrap();
        assert_eq!(t.allowed, vec![free]);
        assert_eq!((t.skipped, t.rules.len()), (2, 2));
        // Another key, and the owner, are not held by it.
        assert_eq!(lib.taggable(&all, Role::User, Some("ffff0000")).unwrap().allowed, all);
        assert_eq!(lib.taggable(&all, Role::Admin, None).unwrap().allowed, all);
    }
}
