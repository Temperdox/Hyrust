//! Small edits and lookups the Hydrus-compatible API needs beyond the
//! native one: url removal, notes, deletion records, hashes by id.

use hyrust_api_types::ChangedField;
use hyrust_core::{FileId, RatingValue, ServiceId, ServiceKind};

use crate::{Library, LibraryError, Result};

impl Library {
    /// Forget URLs on a file. Unknown URLs are ignored.
    pub fn remove_file_urls(&self, file: FileId, urls: &[String]) -> Result<()> {
        let mut w = self.store.write()?;
        let mut ids = Vec::new();
        for u in urls {
            if let Some(id) = w.url_id(u)? {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(());
        }
        w.remove_file_urls(file, &ids)?;
        w.commit()?;
        self.emit_files_changed(&[file], ChangedField::Urls);
        Ok(())
    }

    /// Attach and forget urls in one go.
    pub fn edit_urls(&self, file: FileId, add: &[String], remove: &[String]) -> Result<()> {
        let add: Vec<String> = add
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect();
        let remove: Vec<String> = remove
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect();
        if !remove.is_empty() {
            self.remove_file_urls(file, &remove)?;
        }
        if !add.is_empty() {
            self.add_file_urls(file, &add)?;
        }
        Ok(())
    }

    /// Set or clear a file's rating on one rating service. The value must
    /// match the service's kind: like, numerical (0 to 1) or a counter.
    pub fn set_rating(
        &self,
        file: FileId,
        service: ServiceId,
        value: Option<RatingValue>,
    ) -> Result<()> {
        let svc = self.service(service)?;
        let ok = match (&svc.kind, &value) {
            (_, None) => true,
            (ServiceKind::LocalRatingLike, Some(RatingValue::Like(_))) => true,
            (ServiceKind::LocalRatingNumerical, Some(RatingValue::Numerical(f))) => {
                (0.0..=1.0).contains(f)
            }
            (ServiceKind::LocalRatingIncDec, Some(RatingValue::IncDec(_))) => true,
            (
                ServiceKind::LocalRatingLike
                | ServiceKind::LocalRatingNumerical
                | ServiceKind::LocalRatingIncDec,
                Some(_),
            ) => false,
            _ => {
                return Err(LibraryError::Invalid(format!(
                    "{} is not a rating service",
                    svc.name
                )));
            }
        };
        if !ok {
            return Err(LibraryError::Invalid(format!(
                "that value does not fit the rating service {}",
                svc.name
            )));
        }
        let mut w = self.store.write()?;
        w.set_rating(service, file, value)?;
        w.commit()?;
        self.emit_files_changed(&[file], ChangedField::Ratings);
        Ok(())
    }

    /// A file's notes as (name, text), sorted by name.
    pub fn notes(&self, file: FileId) -> Result<Vec<(String, String)>> {
        Ok(self.store.read()?.notes(file)?)
    }

    /// Replace a file's notes.
    pub fn set_notes(&self, file: FileId, notes: &[(String, String)]) -> Result<()> {
        let mut w = self.store.write()?;
        w.set_notes(file, notes)?;
        w.commit()?;
        self.emit_files_changed(&[file], ChangedField::Notes);
        Ok(())
    }

    /// Forget that files were ever deleted from any file domain, so a later
    /// import treats them as new. The files themselves are untouched.
    pub fn clear_deletion_records(&self, ids: &[FileId]) -> Result<()> {
        let domains: Vec<_> = self
            .services()?
            .into_iter()
            .filter(|s| s.kind.is_file_domain())
            .collect();
        let mut w = self.store.write()?;
        for id in ids {
            for s in &domains {
                w.clear_deletion(s.id, *id)?;
            }
        }
        w.commit()?;
        self.emit_files_changed(ids, ChangedField::Domain);
        Ok(())
    }

    /// SHA256 hex of each id; None where no such file.
    pub fn sha256s(&self, ids: &[FileId]) -> Result<Vec<Option<String>>> {
        let read = self.store.read()?;
        ids.iter()
            .map(|id| Ok(read.file(*id)?.map(|r| r.meta.sha256.to_hex())))
            .collect()
    }
}
