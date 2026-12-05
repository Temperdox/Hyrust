//! Tag siblings and parents: the rules a tag service holds, and which
//! services' rules apply where. Storage tags are never rewritten; display
//! and search read through the rules (see `hyrust_index::DisplayRules`).

use hyrust_api_types::{Change, TagRules, TagRulesBody};
use hyrust_core::{ServiceId, Tag, TagId};

use crate::{Library, LibraryError, Result};

impl Library {
    /// The rules one tag service holds, as tag text.
    pub fn tag_rules(&self, service: ServiceId) -> Result<TagRules> {
        let svc = self.service(service)?;
        if !svc.kind.is_tag_domain() {
            return Err(LibraryError::Invalid(format!(
                "{} is not a tag service",
                svc.name
            )));
        }
        let read = self.store.read()?;
        let name =
            |id: TagId| -> Result<Option<String>> { Ok(read.tag(id)?.map(|t| t.to_string())) };
        let mut siblings = Vec::new();
        for (bad, good) in read.tag_siblings(service)? {
            if let (Some(b), Some(g)) = (name(bad)?, name(good)?) {
                siblings.push([b, g]);
            }
        }
        let mut parents = Vec::new();
        for (child, parent) in read.tag_parents(service)? {
            if let (Some(c), Some(p)) = (name(child)?, name(parent)?) {
                parents.push([c, p]);
            }
        }
        let sources = read
            .tag_rule_sources(service)?
            .unwrap_or_else(|| vec![service])
            .into_iter()
            .map(|s| s.raw())
            .collect();
        Ok(TagRules {
            service: service.raw(),
            service_name: svc.name,
            siblings,
            parents,
            sources,
        })
    }

    /// Replace a tag service's rules. Tags are interned as needed, so a rule
    /// may name a tag no file carries yet.
    pub fn set_tag_rules(&self, service: ServiceId, body: &TagRulesBody) -> Result<TagRules> {
        let svc = self.service(service)?;
        if !svc.kind.is_tag_domain() {
            return Err(LibraryError::Invalid(format!(
                "{} is not a tag service",
                svc.name
            )));
        }
        let parse = |s: &str| -> Result<Tag> { Ok(Tag::parse(s)?) };
        let mut sib_tags = Vec::with_capacity(body.siblings.len());
        for [bad, good] in &body.siblings {
            let (b, g) = (parse(bad)?, parse(good)?);
            if b != g {
                sib_tags.push((b, g));
            }
        }
        let mut par_tags = Vec::with_capacity(body.parents.len());
        for [child, parent] in &body.parents {
            let (c, p) = (parse(child)?, parse(parent)?);
            if c != p {
                par_tags.push((c, p));
            }
        }
        let mut sources: Vec<ServiceId> = Vec::new();
        for s in &body.sources {
            let other = self.service(ServiceId::new(*s))?;
            if !other.kind.is_tag_domain() {
                return Err(LibraryError::Invalid(format!(
                    "{} is not a tag service",
                    other.name
                )));
            }
            if !sources.contains(&other.id) {
                sources.push(other.id);
            }
        }
        {
            let mut w = self.store.write()?;
            let mut siblings = Vec::with_capacity(sib_tags.len());
            for (b, g) in &sib_tags {
                siblings.push((w.intern_tag(b)?, w.intern_tag(g)?));
            }
            let mut parents = Vec::with_capacity(par_tags.len());
            for (c, p) in &par_tags {
                parents.push((w.intern_tag(c)?, w.intern_tag(p)?));
            }
            w.set_tag_siblings(service, &siblings)?;
            w.set_tag_parents(service, &parents)?;
            // Just itself is the default and needs no row.
            let stored: &[ServiceId] = if sources == [service] { &[] } else { &sources };
            w.set_tag_rule_sources(service, stored)?;
            w.commit()?;
        }
        self.index.invalidate();
        self.emit(Change::TagRulesChanged {
            service: service.raw(),
        });
        self.tag_rules(service)
    }

    pub fn tag_id(&self, tag: &Tag) -> Result<Option<TagId>> {
        Ok(self.store.read()?.tag_id(tag)?)
    }

    pub fn tag_name(&self, id: TagId) -> Result<Option<String>> {
        Ok(self.store.read()?.tag(id)?.map(|t| t.to_string()))
    }

    /// A tag's place in a service's rules: its ideal, the ideal's sibling
    /// group, ancestors and descendants.
    #[allow(clippy::type_complexity)]
    pub fn tag_relations(
        &self,
        service: ServiceId,
        tag: TagId,
    ) -> Result<(TagId, Vec<TagId>, Vec<TagId>, Vec<TagId>)> {
        let read = self.store.read()?;
        let rules = self.index.rules_for(&read, &[service])?;
        let ideal = rules.ideal_of(tag);
        Ok((
            ideal,
            rules.members_of(ideal),
            rules.ancestors_of(ideal),
            rules.descendants_of(ideal),
        ))
    }

    /// What files with these storage tags display in a tag domain (None:
    /// all known tags).
    pub fn display_tags(
        &self,
        service: Option<ServiceId>,
        storage: &[TagId],
    ) -> Result<Vec<TagId>> {
        let services: Vec<ServiceId> = match service {
            Some(s) => vec![s],
            None => self
                .services()?
                .into_iter()
                .filter(|s| s.kind.is_tag_domain())
                .map(|s| s.id)
                .collect(),
        };
        Ok(self.index.display_tags(&services, storage)?)
    }
}
