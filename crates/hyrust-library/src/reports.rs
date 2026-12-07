//! Reported posts, and the audit log.
//!
//! * **Reports.** An account reports a post it thinks should not be here,
//!   with a few words if it likes. Those who may review (the account
//!   settings name the least role, and any accounts besides) see the
//!   accounts with reports waiting, and each one's reported posts. A report
//!   names which of the post's tags are the trouble. It ends one of four
//!   ways: the post is removed (sent to the trash, gone for everyone), the
//!   post is hidden from the account that reported it and nobody else,
//!   tags are blocked for that account (every post with one of them is
//!   hidden from it, and nobody else), or the report is dismissed.
//! * **The audit log.** What was done to reports, accounts and requests,
//!   by whom, in order. A line that can be undone carries what it takes to
//!   put things back.

use hyrust_api_types::{AuditEntry, Change, ReportAction, ReportUser, ReportedPost};
use hyrust_core::{FileId, Role, now_ms};
use hyrust_store::WriteTxn;
use hyrust_store::tables::{decode_bitmap, decode_json, encode_bitmap, encode_json};
use roaring::RoaringBitmap;
use serde::{Deserialize, Serialize};

use crate::accounts::Actor;
use crate::social::LOCAL_USER;
use crate::{Library, LibraryError, Result};

const REPORTS: &str = "reports";
const HIDDEN: &str = "hidden";
const BLOCKED_TAGS: &str = "blocked_tags";
/// Tags a report can name, and tags that can be blocked for one account.
pub const MAX_REPORT_TAGS: usize = 20;
pub const MAX_BLOCKED_TAGS: usize = 500;
/// Reports one account can have waiting.
pub const MAX_REPORTS: usize = 500;
pub const MAX_REASON: usize = 300;
/// The most lines of the log shown at once.
pub const MAX_AUDIT: usize = 500;

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

fn forbidden(msg: impl Into<String>) -> LibraryError {
    LibraryError::Forbidden(msg.into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Report {
    file: u32,
    #[serde(default)]
    reason: String,
    at_ms: u64,
    #[serde(default)]
    tags: Vec<String>,
}

/// What it takes to put a change back.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Undo {
    /// Reports to put back: (account, report).
    #[serde(default)]
    pub(crate) reports: Vec<(u32, Report)>,
    /// Files to bring back from the trash.
    #[serde(default)]
    pub(crate) restore: Vec<u32>,
    /// Files to show an account again.
    #[serde(default)]
    pub(crate) unhide: Option<(u32, Vec<u32>)>,
    /// Tags to stop blocking for an account.
    #[serde(default)]
    pub(crate) unblock_tags: Option<(u32, Vec<String>)>,
    /// An account's role as it was.
    #[serde(default)]
    pub(crate) role: Option<(u32, Role)>,
    /// Whether an account was disabled.
    #[serde(default)]
    pub(crate) disabled: Option<(u32, bool)>,
    /// A kick or ban to lift.
    #[serde(default)]
    pub(crate) block: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AuditRecord {
    at_ms: u64,
    actor: String,
    kind: String,
    summary: String,
    #[serde(default)]
    undo: Option<Undo>,
    #[serde(default)]
    undone_ms: Option<u64>,
    #[serde(default)]
    undone_by: Option<String>,
}

/// Add a line to the audit log, in the transaction that makes the change.
pub(crate) fn log(w: &mut WriteTxn, actor: &Actor, kind: &str, summary: String, undo: Option<Undo>) -> Result<u64> {
    let rec = AuditRecord { at_ms: now_ms(), actor: actor.name.clone(), kind: kind.into(), summary, undo, undone_ms: None, undone_by: None };
    Ok(w.add_audit(&encode_json(&rec)?)?)
}

fn reports_of(bytes: Option<Vec<u8>>) -> Result<Vec<Report>> {
    Ok(match bytes {
        Some(b) => decode_json(&b)?,
        None => Vec::new(),
    })
}

fn put_reports(w: &mut WriteTxn, user: u32, list: &[Report]) -> Result<()> {
    if list.is_empty() {
        w.put_user_data(user, REPORTS, None)?;
    } else {
        w.put_user_data(user, REPORTS, Some(&encode_json(&list)?))?;
    }
    Ok(())
}

fn put_hidden(w: &mut WriteTxn, user: u32, bm: &RoaringBitmap) -> Result<()> {
    if bm.is_empty() {
        w.put_user_data(user, HIDDEN, None)?;
    } else {
        w.put_user_data(user, HIDDEN, Some(&encode_bitmap(bm)?))?;
    }
    Ok(())
}

fn blocked_of(bytes: Option<Vec<u8>>) -> Result<Vec<String>> {
    Ok(match bytes {
        Some(b) => decode_json(&b)?,
        None => Vec::new(),
    })
}

fn put_blocked(w: &mut WriteTxn, user: u32, tags: &[String]) -> Result<()> {
    if tags.is_empty() {
        w.put_user_data(user, BLOCKED_TAGS, None)?;
    } else {
        w.put_user_data(user, BLOCKED_TAGS, Some(&encode_json(&tags)?))?;
    }
    Ok(())
}

/// A tag as the library keeps it: lower case, spaces for underscores.
fn tidy_tag(t: &str) -> String {
    t.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn posts(n: usize) -> String {
    if n == 1 { "1 post".into() } else { format!("{n} posts") }
}

impl Library {
    /// May this actor review reported posts? The owner's settings name the
    /// least role that may, and accounts that may whatever their role.
    pub fn may_review_reports(&self, actor: &Actor) -> Result<bool> {
        let s = self.account_settings()?;
        let least = if s.report_role.at_least(Role::User) { s.report_role } else { Role::User };
        Ok(actor.role.at_least(least) || actor.user_id.is_some_and(|id| actor.role.at_least(Role::User) && s.report_users.contains(&id)))
    }

    fn account_name(&self, id: u32) -> Result<String> {
        if id == LOCAL_USER {
            return self.local_name();
        }
        Ok(self.store.read()?.user(id)?.map(|u| u.name).unwrap_or_else(|| format!("account {id}")))
    }

    /// Report a post, naming which of its tags are the trouble (one at
    /// least). Reporting it again changes what was written.
    pub fn report_post(&self, user: u32, file: u32, reason: &str, tags: &[String]) -> Result<()> {
        let reason: String = reason.split_whitespace().collect::<Vec<_>>().join(" ");
        if reason.chars().count() > MAX_REASON {
            return Err(invalid(format!("the reason is {MAX_REASON} characters at most")));
        }
        let Some(detail) = self.detail(FileId::new(file))? else {
            return Err(invalid(format!("no post {file}")));
        };
        let mut named: Vec<String> = tags.iter().map(|t| tidy_tag(t)).filter(|t| !t.is_empty()).collect();
        named.sort();
        named.dedup();
        // Only tags the post shows count.
        let shown: std::collections::BTreeSet<String> = detail.tags.iter().flat_map(|s| s.display.iter().map(|t| tidy_tag(t))).collect();
        // A post with no tags at all can still be reported.
        if named.is_empty() && !shown.is_empty() {
            return Err(invalid("pick at least one of the post's tags: which of them is the trouble?"));
        }
        if named.len() > MAX_REPORT_TAGS {
            return Err(invalid(format!("a report names {MAX_REPORT_TAGS} tags at most")));
        }
        if let Some(stray) = named.iter().find(|t| !shown.contains(*t)) {
            return Err(invalid(format!("the post has no tag {stray:?}")));
        }
        let mut w = self.store.write()?;
        let mut list = reports_of(w.user_data(user, REPORTS)?)?;
        list.retain(|r| r.file != file);
        if list.len() >= MAX_REPORTS {
            return Err(invalid(format!("{MAX_REPORTS} reports can wait at a time; some of yours have to be looked at first")));
        }
        list.push(Report { file, reason, at_ms: now_ms(), tags: named });
        put_reports(&mut w, user, &list)?;
        w.commit()?;
        self.emit(Change::ReportsChanged);
        Ok(())
    }

    /// Take one's own report back.
    pub fn withdraw_report(&self, user: u32, file: u32) -> Result<()> {
        let mut w = self.store.write()?;
        let mut list = reports_of(w.user_data(user, REPORTS)?)?;
        let before = list.len();
        list.retain(|r| r.file != file);
        if list.len() != before {
            put_reports(&mut w, user, &list)?;
            w.commit()?;
            self.emit(Change::ReportsChanged);
        }
        Ok(())
    }

    /// The posts an account has reported that nobody has dealt with yet.
    pub fn my_reports(&self, user: u32) -> Result<Vec<u32>> {
        Ok(reports_of(self.store.read()?.user_data(user, REPORTS)?)?.iter().map(|r| r.file).collect())
    }

    /// The posts hidden from one account alone.
    pub fn user_hidden(&self, user: u32) -> Result<RoaringBitmap> {
        Ok(match self.store.read()?.user_data(user, HIDDEN)? {
            Some(b) => decode_bitmap(&b)?,
            None => RoaringBitmap::new(),
        })
    }

    /// The tags blocked for one account alone: it sees no post with one.
    pub fn user_blocked_tags(&self, user: u32) -> Result<Vec<String>> {
        blocked_of(self.store.read()?.user_data(user, BLOCKED_TAGS)?)
    }

    /// The accounts with reports waiting, the newest report first.
    pub fn report_users(&self, actor: &Actor) -> Result<Vec<ReportUser>> {
        if !self.may_review_reports(actor)? {
            return Err(forbidden("you may not review reported posts"));
        }
        let r = self.store.read()?;
        let mut ids: Vec<u32> = r.users()?.iter().map(|(id, _)| *id).collect();
        ids.push(LOCAL_USER);
        let mut out = Vec::new();
        for id in ids {
            let list = reports_of(r.user_data(id, REPORTS)?)?;
            if let Some(newest) = list.iter().map(|x| x.at_ms).max() {
                out.push(ReportUser { user: id, user_name: self.account_name(id)?, count: list.len() as u32, newest_ms: newest });
            }
        }
        out.sort_by_key(|u| std::cmp::Reverse(u.newest_ms));
        Ok(out)
    }

    /// One account's reported posts, newest first; `within` narrows them to
    /// the files a search found.
    pub fn reported_posts(&self, actor: &Actor, user: u32, within: Option<&RoaringBitmap>) -> Result<Vec<ReportedPost>> {
        if !self.may_review_reports(actor)? {
            return Err(forbidden("you may not review reported posts"));
        }
        let r = self.store.read()?;
        let mut out = Vec::new();
        for rep in reports_of(r.user_data(user, REPORTS)?)?.into_iter().rev() {
            if within.is_some_and(|w| !w.contains(rep.file)) {
                continue;
            }
            let Some(f) = r.file(FileId::new(rep.file))? else { continue };
            out.push(ReportedPost { file: rep.file, reason: rep.reason, at_ms: rep.at_ms, sha256: f.meta.sha256.to_hex(), mime: f.meta.mime.mime_type().to_string(), tags: rep.tags });
        }
        Ok(out)
    }

    /// Deal with some of an account's reports: remove the posts, hide them
    /// from that account, block tags for that account, or dismiss the
    /// reports. Returns how many reports were settled.
    pub fn resolve_reports(&self, actor: &Actor, user: u32, files: &[u32], action: ReportAction, tags: &[String]) -> Result<u32> {
        if !self.may_review_reports(actor)? {
            return Err(forbidden("you may not review reported posts"));
        }
        let name = self.account_name(user)?;
        let mine: Vec<u32> = self.my_reports(user)?.into_iter().filter(|f| files.contains(f)).collect();
        if mine.is_empty() {
            return Ok(0);
        }
        let mut block: Vec<String> = tags.iter().map(|t| tidy_tag(t)).filter(|t| !t.is_empty()).collect();
        block.sort();
        block.dedup();
        if action == ReportAction::BlockTags && block.is_empty() {
            return Err(invalid("name the tags to block"));
        }
        let mut undo = Undo::default();
        if action == ReportAction::Remove {
            // Only what is in the library now goes to the trash, and only
            // that comes back when this is undone.
            let here = self.search_bitmap(&["system:everything".to_string()], None, None)?;
            let ids: Vec<FileId> = mine.iter().filter(|f| here.contains(**f)).map(|f| FileId::new(*f)).collect();
            self.trash(&ids, Some("reported"))?;
            undo.restore = ids.iter().map(|f| f.raw()).collect();
        }
        let everyone: Vec<u32> = self.store.read()?.users()?.iter().map(|(id, _)| *id).collect();
        let mut w = self.store.write()?;
        // A removed post is gone for everyone, so everyone's report of it is settled.
        let whose: Vec<u32> = if action == ReportAction::Remove {
            let mut v = everyone;
            v.push(LOCAL_USER);
            v
        } else {
            vec![user]
        };
        for u in whose {
            let list = reports_of(w.user_data(u, REPORTS)?)?;
            let (gone, kept): (Vec<Report>, Vec<Report>) = list.into_iter().partition(|r| mine.contains(&r.file));
            if !gone.is_empty() {
                put_reports(&mut w, u, &kept)?;
                undo.reports.extend(gone.into_iter().map(|r| (u, r)));
            }
        }
        let summary = match action {
            ReportAction::Remove => format!("removed {} reported by {name}", posts(mine.len())),
            ReportAction::Blacklist => {
                let mut bm = match w.user_data(user, HIDDEN)? {
                    Some(b) => decode_bitmap(&b)?,
                    None => RoaringBitmap::new(),
                };
                let new: Vec<u32> = mine.iter().copied().filter(|f| bm.insert(*f)).collect();
                put_hidden(&mut w, user, &bm)?;
                undo.unhide = Some((user, new));
                format!("hid {} from {name}, who reported {}", posts(mine.len()), if mine.len() == 1 { "it" } else { "them" })
            }
            ReportAction::BlockTags => {
                let mut list = blocked_of(w.user_data(user, BLOCKED_TAGS)?)?;
                let new: Vec<String> = block.iter().filter(|t| !list.contains(*t)).cloned().collect();
                list.extend(new.iter().cloned());
                if list.len() > MAX_BLOCKED_TAGS {
                    return Err(invalid(format!("{MAX_BLOCKED_TAGS} tags can be blocked for one account")));
                }
                put_blocked(&mut w, user, &list)?;
                undo.unblock_tags = Some((user, new));
                format!("blocked {} for {name}, settling {}", block.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(", "), posts(mine.len()))
            }
            ReportAction::Dismiss => format!("dismissed {name}'s report of {}", posts(mine.len())),
        };
        log(&mut w, actor, "reports", summary, Some(undo))?;
        w.commit()?;
        self.emit(Change::ReportsChanged);
        self.emit(Change::AuditChanged);
        Ok(mine.len() as u32)
    }

    /// The audit log, newest first. Admins and the owner read all of it;
    /// those who review reports read the lines about reports.
    pub fn audit(&self, actor: &Actor) -> Result<Vec<AuditEntry>> {
        let all = actor.role.at_least(Role::Admin);
        if !all && !self.may_review_reports(actor)? {
            return Err(forbidden("the audit log is for admins, the owner and those who review reports"));
        }
        let live: std::collections::HashSet<u64> = self
            .blocks()?
            .iter()
            .filter(|b| b.active)
            .map(|b| b.id)
            .collect();
        let mut out = Vec::new();
        for (id, bytes) in self.store.read()?.audit_newest(MAX_AUDIT)? {
            let r: AuditRecord = decode_json(&bytes)?;
            if !all && r.kind != "reports" {
                continue;
            }
            out.push(AuditEntry {
                id,
                at_ms: r.at_ms,
                actor: r.actor,
                kind: r.kind,
                summary: r.summary,
                // a kick or ban that is over has nothing left to undo
                can_undo: r.undone_ms.is_none()
                    && r.undo
                        .as_ref()
                        .is_some_and(|u| u.block.is_none_or(|b| live.contains(&b))),
                undone_ms: r.undone_ms,
                undone_by: r.undone_by,
            });
        }
        Ok(out)
    }

    /// Put a logged change back. Whoever could have made the change can
    /// undo it.
    pub fn undo_audit(&self, actor: &Actor, id: u64) -> Result<()> {
        let rec: AuditRecord = match self.store.write()?.audit(id)? {
            Some(b) => decode_json(&b)?,
            None => return Err(invalid(format!("no line {id} in the audit log"))),
        };
        if rec.undone_ms.is_some() {
            return Err(invalid("that has been undone already"));
        }
        let Some(undo) = rec.undo.clone() else { return Err(invalid("that cannot be undone")) };
        if rec.kind == "reports" && !self.may_review_reports(actor)? {
            return Err(forbidden("you may not review reported posts"));
        }
        // Account changes check the actor themselves.
        if let Some((user, role)) = undo.role {
            self.set_user_role(actor, user, role)?;
        }
        if let Some((user, was)) = undo.disabled {
            self.set_user_disabled(actor, user, was)?;
        }
        if let Some(block) = undo.block {
            // the undo line says it; a second "lifted" line would only repeat it
            self.lift_block_logged(actor, block, false)?;
        }
        if !undo.restore.is_empty() {
            let ids: Vec<FileId> = undo.restore.iter().map(|f| FileId::new(*f)).collect();
            self.restore(&ids)?;
        }
        let mut w = self.store.write()?;
        if let Some((user, files)) = &undo.unhide {
            let mut bm = match w.user_data(*user, HIDDEN)? {
                Some(b) => decode_bitmap(&b)?,
                None => RoaringBitmap::new(),
            };
            for f in files {
                bm.remove(*f);
            }
            put_hidden(&mut w, *user, &bm)?;
        }
        if let Some((user, tags)) = &undo.unblock_tags {
            let mut list = blocked_of(w.user_data(*user, BLOCKED_TAGS)?)?;
            list.retain(|t| !tags.contains(t));
            put_blocked(&mut w, *user, &list)?;
        }
        // Reports go back to accounts that are still here.
        let mut by_user: std::collections::BTreeMap<u32, Vec<Report>> = Default::default();
        for (u, r) in undo.reports {
            by_user.entry(u).or_default().push(r);
        }
        for (u, back) in by_user {
            if u != LOCAL_USER && w.user(u)?.is_none() {
                continue;
            }
            let mut list = reports_of(w.user_data(u, REPORTS)?)?;
            for r in back {
                if !list.iter().any(|x| x.file == r.file) {
                    list.push(r);
                }
            }
            list.sort_by_key(|r| r.at_ms);
            put_reports(&mut w, u, &list)?;
        }
        let mut rec = rec;
        rec.undone_ms = Some(now_ms());
        rec.undone_by = Some(actor.name.clone());
        w.put_audit(id, &encode_json(&rec)?)?;
        w.commit()?;
        self.emit(Change::ReportsChanged);
        self.emit(Change::AuditChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn account(lib: &Library, name: &str, role: Role) -> Actor {
        let u = lib.create_user(&Actor::local(), name, "password1", role).unwrap();
        Actor { role, name: name.into(), user_id: Some(u.id) }
    }

    /// A file tagged "bad thing".
    fn file(lib: &Library, bytes: &[u8]) -> u32 {
        let id = lib.import_bytes(bytes.to_vec(), None, &Default::default()).unwrap().id;
        let service = lib.services().unwrap().into_iter().find(|s| s.kind == hyrust_core::ServiceKind::LocalTags).unwrap().id;
        let edit = crate::TagEdit { add: vec![hyrust_core::Tag::parse("bad thing").unwrap()], remove: Vec::new() };
        lib.edit_tags(FileId::new(id), service, &edit).unwrap();
        id
    }

    fn here(lib: &Library) -> RoaringBitmap {
        lib.search_bitmap(&["system:everything".to_string()], None, None).unwrap()
    }

    #[test]
    fn reports_are_reviewed_by_those_who_may_and_every_end_can_be_undone() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User);
        let bob = account(&lib, "bob", Role::User);
        let moderator = account(&lib, "moe", Role::Moderator);
        let (a, b, c) = (file(&lib, b"one"), file(&lib, b"two"), file(&lib, b"three"));
        let (ann_id, bob_id) = (ann.user_id.unwrap(), bob.user_id.unwrap());
        // as the booru writes it: underscores for spaces
        let tag = vec!["Bad_Thing".to_string()];

        lib.report_post(ann_id, a, "  not   for here ", &tag).unwrap();
        lib.report_post(ann_id, b, "", &tag).unwrap();
        lib.report_post(ann_id, c, "", &tag).unwrap();
        lib.report_post(bob_id, a, "", &tag).unwrap();
        // a report names a tag, and one the post has
        assert!(lib.report_post(bob_id, b, "", &[]).is_err());
        assert!(lib.report_post(bob_id, b, "", &["not on it".to_string()]).is_err());
        assert!(lib.report_post(ann_id, 9999, "", &tag).is_err());

        // a user may not review; a moderator may, and sees who has reports waiting
        assert!(lib.report_users(&ann).is_err());
        let users = lib.report_users(&moderator).unwrap();
        let mut seen: Vec<(&str, u32)> = users.iter().map(|u| (u.user_name.as_str(), u.count)).collect();
        seen.sort_unstable();
        assert_eq!(seen, vec![("ann", 3), ("bob", 1)]);
        let posts = lib.reported_posts(&moderator, ann_id, None).unwrap();
        assert_eq!(posts.iter().map(|p| p.file).collect::<Vec<_>>(), vec![c, b, a]);
        assert_eq!(posts[2].reason, "not for here");
        let only: RoaringBitmap = [b].into_iter().collect();
        assert_eq!(lib.reported_posts(&moderator, ann_id, Some(&only)).unwrap().len(), 1);

        // hidden from the one who reported it, and nobody else
        assert_eq!(lib.resolve_reports(&moderator, ann_id, &[b], ReportAction::Blacklist, &[]).unwrap(), 1);
        assert!(lib.user_hidden(ann_id).unwrap().contains(b));
        assert!(lib.user_hidden(bob_id).unwrap().is_empty());
        assert!(here(&lib).contains(b));

        // removed: gone for everyone, and everyone's report of it is settled
        assert_eq!(lib.resolve_reports(&moderator, ann_id, &[a], ReportAction::Remove, &[]).unwrap(), 1);
        assert!(!here(&lib).contains(a));
        assert!(lib.my_reports(bob_id).unwrap().is_empty());

        assert_eq!(posts[0].tags, vec!["bad thing".to_string()]);

        // dismissed: the post stays, the report goes
        assert_eq!(lib.resolve_reports(&moderator, ann_id, &[c], ReportAction::Dismiss, &[]).unwrap(), 1);
        assert!(lib.report_users(&moderator).unwrap().is_empty());

        // the log has a line for each, newest first, and each can be undone
        let log = lib.audit(&moderator).unwrap();
        assert_eq!(log.len(), 3);
        assert!(log.iter().all(|l| l.can_undo && l.kind == "reports" && l.actor == "moe"));
        assert!(lib.audit(&ann).is_err());
        assert!(lib.undo_audit(&ann, log[0].id).is_err());
        for l in &log {
            lib.undo_audit(&moderator, l.id).unwrap();
        }
        assert!(lib.undo_audit(&moderator, log[0].id).is_err());
        assert!(here(&lib).contains(a));
        assert!(lib.user_hidden(ann_id).unwrap().is_empty());
        let mut back = lib.my_reports(ann_id).unwrap();
        back.sort_unstable();
        assert_eq!(back, vec![a, b, c]);
        assert_eq!(lib.my_reports(bob_id).unwrap(), vec![a]);

        // a tag blocked for the one who reported: kept for that account alone, and undone from the log
        assert!(lib.resolve_reports(&moderator, ann_id, &[c], ReportAction::BlockTags, &[]).is_err());
        assert_eq!(lib.resolve_reports(&moderator, ann_id, &[c], ReportAction::BlockTags, &tag).unwrap(), 1);
        assert_eq!(lib.user_blocked_tags(ann_id).unwrap(), vec!["bad thing".to_string()]);
        assert!(lib.user_blocked_tags(bob_id).unwrap().is_empty());
        assert_eq!(lib.hidden_files(&lib.user_blocked_tags(ann_id).unwrap()).unwrap().len(), 3);
        let line = &lib.audit(&moderator).unwrap()[0];
        lib.undo_audit(&moderator, line.id).unwrap();
        assert!(lib.user_blocked_tags(ann_id).unwrap().is_empty());
        assert!(lib.audit(&moderator).unwrap().iter().all(|l| !l.can_undo && l.undone_by.as_deref() == Some("moe")));
    }

    #[test]
    fn an_account_can_be_let_review_and_account_changes_are_logged() {
        let (_d, lib) = lib();
        let owner = Actor::local();
        let ann = account(&lib, "ann", Role::User);
        assert!(!lib.may_review_reports(&ann).unwrap());
        let mut s = lib.account_settings().unwrap();
        s.report_users = vec![ann.user_id.unwrap()];
        lib.set_account_settings(&owner, s).unwrap();
        assert!(lib.may_review_reports(&ann).unwrap());

        let bob = account(&lib, "bob", Role::User).user_id.unwrap();
        lib.set_user_role(&owner, bob, Role::Moderator).unwrap();
        let log = lib.audit(&owner).unwrap();
        assert_eq!(log[0].summary, "made bob a moderator (was a user)");
        // one who only reviews reports sees no account lines
        assert!(lib.audit(&ann).unwrap().is_empty());
        lib.undo_audit(&owner, log[0].id).unwrap();
        assert_eq!(lib.user_info(bob).unwrap().unwrap().role, Role::User);
    }
}
