//! A quick look at a Hydrus database folder before importing it: is it one,
//! is Hydrus still running on it, how many files does it hold, and where
//! are those files. Reads `client.db` only; never writes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use hyrust_sqlite::{Database, SqliteError};

use crate::{MigrateError, Result, col, hydrus_service_type, scan};

/// Hydrus's "all local files" and "all my files" umbrella domains.
const COMBINED_LOCAL_FILE: i64 = 15;
const COMBINED_LOCAL_MEDIA: i64 = 21;

/// The three databases a Hydrus folder holds.
pub const HYDRUS_DBS: [&str; 3] = ["client.db", "client.master.db", "client.mappings.db"];

/// True when `dir` holds a Hydrus client database.
pub fn is_hydrus_dir(dir: &Path) -> bool {
    HYDRUS_DBS.iter().all(|n| dir.join(n).is_file())
}

/// Where a Hydrus database keeps its media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLocations {
    /// The folder holding `f00`..`fff`.
    pub files: PathBuf,
    /// The folder holding `t00`..`tff`.
    pub thumbnails: PathBuf,
}

#[derive(Clone, Debug)]
pub struct HydrusInfo {
    /// Files in Hydrus's local file domains (not the trash).
    pub files: u64,
    /// Hydrus has the database open (or closed without tidying up): it
    /// must be closed before importing.
    pub running: bool,
    /// Where the media is, when it could be worked out.
    pub locations: Option<FileLocations>,
    /// Why this folder cannot be imported as it stands, in plain words.
    pub problem: Option<String>,
    /// Something to check that does not stop the import.
    pub warning: Option<String>,
}

/// Look at a Hydrus database folder.
pub fn inspect(db_dir: &Path) -> Result<HydrusInfo> {
    if !is_hydrus_dir(db_dir) {
        return Err(MigrateError::Invalid(format!(
            "{} is not a Hydrus database folder (it needs client.db, client.master.db and client.mappings.db)",
            db_dir.display()
        )));
    }
    // Hydrus leaves `client_running` behind when it crashes, so the file
    // alone does not say it is open now; a write-ahead log with frames does.
    let marker = db_dir.join("client_running").exists();
    let mut info = HydrusInfo { files: 0, running: false, locations: None, problem: None, warning: None };
    let client = match Database::open(db_dir.join("client.db")) {
        Ok(db) => db,
        Err(SqliteError::WalPresent) => {
            info.running = true;
            info.problem = Some("Hydrus is still running, or did not close cleanly. Close Hydrus (or open and close it once), then try again.".into());
            return Ok(info);
        }
        Err(e) => return Err(e.into()),
    };
    info.files = local_file_count(&client)?;
    match locations_in(&client, db_dir) {
        Ok(l) => info.locations = Some(l),
        Err(e) => info.problem = Some(e.to_string()),
    }
    if marker {
        info.warning = Some(
            "Hydrus may be open, or it did not close cleanly last time. If it is open, close it before importing; if it is not, carry on."
                .into(),
        );
    }
    Ok(info)
}

/// Where a Hydrus database keeps its files and thumbnails.
pub fn file_locations(db_dir: &Path) -> Result<FileLocations> {
    let client = Database::open(db_dir.join("client.db"))?;
    locations_in(&client, db_dir)
}

fn local_file_count(client: &Database) -> Result<u64> {
    let mut by_type: Vec<(i64, i64)> = Vec::new();
    scan(client, "services", true, |t, row| {
        let id = row.i64(col(t, "service_id")?)?.unwrap_or(-1);
        let ty = row.i64(col(t, "service_type")?)?.unwrap_or(-1);
        by_type.push((id, ty));
        Ok(())
    })?;
    let count = |id: i64| -> Result<u64> {
        let name = format!("current_files_{id}");
        if !client.has_table(&name) {
            return Ok(0);
        }
        Ok(client.count_rows(client.table(&name)?)?)
    };
    // The umbrella domain counts each file once; without one, add up the
    // local domains (a file in two of them is then counted twice).
    for umbrella in [COMBINED_LOCAL_MEDIA, COMBINED_LOCAL_FILE] {
        if let Some((id, _)) = by_type.iter().find(|(_, ty)| *ty == umbrella) {
            let n = count(*id)?;
            if n > 0 || umbrella == COMBINED_LOCAL_FILE {
                return Ok(n);
            }
        }
    }
    let mut n = 0;
    for (id, ty) in &by_type {
        if *ty == hydrus_service_type::LOCAL_FILE_DOMAIN {
            n += count(*id)?;
        }
    }
    Ok(n)
}

/// Hydrus records each two-character prefix folder (`f3a`, `t3a`) and where
/// it lives, in `client_files_subfolders` (newer) or `client_files_locations`
/// (older). A location inside the database folder is stored relative to it.
/// With neither table, the files are in `<db>/client_files`.
fn locations_in(client: &Database, db_dir: &Path) -> Result<FileLocations> {
    let table = ["client_files_subfolders", "client_files_locations"].into_iter().find(|t| client.has_table(t));
    let Some(table) = table else {
        let dir = db_dir.join("client_files");
        return Ok(FileLocations { files: dir.clone(), thumbnails: dir });
    };
    let (mut files, mut thumbs) = (BTreeSet::new(), BTreeSet::new());
    let mut odd = false;
    scan(client, table, true, |t, row| {
        let prefix = row.text(col(t, "prefix")?)?.unwrap_or_default();
        let location = row.text(col(t, "location")?)?.unwrap_or_default();
        let path = Path::new(&location);
        let path = if path.is_absolute() { path.to_path_buf() } else { db_dir.join(path) };
        if prefix.len() != 3 {
            odd = true;
        } else if prefix.starts_with('f') {
            files.insert(path);
        } else if prefix.starts_with('t') {
            thumbs.insert(path);
        }
        Ok(())
    })?;
    if odd {
        return Err(MigrateError::Invalid(
            "this Hydrus database uses a file folder layout Hyrust does not read yet (subfolders deeper than f00..fff)".into(),
        ));
    }
    let one = |set: BTreeSet<PathBuf>, what: &str| -> Result<PathBuf> {
        let mut it = set.into_iter();
        match (it.next(), it.next()) {
            (Some(p), None) => Ok(p),
            (None, _) => Ok(db_dir.join("client_files")),
            (Some(_), Some(_)) => Err(MigrateError::Invalid(format!(
                "Hydrus keeps its {what} in more than one folder; Hyrust needs them in one. In Hydrus, \
                 use database > move media files to gather them into one folder, then try again."
            ))),
        }
    };
    Ok(FileLocations { files: one(files, "files")?, thumbnails: one(thumbs, "thumbnails")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_the_databases_is_not_hydrus() {
        let dir = std::env::temp_dir().join(format!("hyrust-inspect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_hydrus_dir(&dir));
        assert!(inspect(&dir).is_err());
        std::fs::remove_dir(&dir).unwrap();
    }
}
