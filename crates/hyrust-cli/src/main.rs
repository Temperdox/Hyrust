//! `hyrust`: command-line access to a Hyrust library.
//!
//! Every command runs against either a local library (`--root`) or a running
//! daemon (`--server`, `--key`). The two are the same operations behind one
//! trait, so a command that works locally works remotely too, except the few
//! that need the files on disk (init, migrate-hydrus, phash).

mod backend;

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use hyrust_api_types::{SearchRequest, SortField, TagEditBody};
use hyrust_core::Permission;
use hyrust_library::{Library, LibraryConfig};
use hyrust_media::{ThumbnailFormat, ThumbnailOptions, phash_from_bytes};
use hyrust_migrate::{Options as MigrateOptions, migrate};
use indicatif::{ProgressBar, ProgressStyle};

use backend::{Backend, CliImportOptions, LocalBackend, RemoteBackend};

#[derive(Parser)]
#[command(name = "hyrust", version = hyrust_core::VERSION, about = "Hyrust media library")]
struct Cli {
    /// Library root directory (local mode).
    #[arg(
        long,
        env = "HYRUST_ROOT",
        default_value = "hyrust-data",
        global = true
    )]
    root: PathBuf,
    /// Daemon URL, e.g. http://127.0.0.1:8787 (remote mode).
    #[arg(long, env = "HYRUST_SERVER", global = true)]
    server: Option<String>,
    /// Access key for remote mode.
    #[arg(long, env = "HYRUST_KEY", global = true, hide_env_values = true)]
    key: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new library at the root (local only).
    Init,
    /// Import files or directories. New files land in the inbox.
    Import {
        paths: Vec<PathBuf>,
        /// Tag to apply to every imported file. Repeatable.
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
        /// Tag service (id, key or name) to write tags into.
        #[arg(long)]
        tag_service: Option<String>,
        /// Files per write transaction (local mode).
        #[arg(long, default_value_t = 256)]
        batch: usize,
        #[arg(long)]
        no_thumbnails: bool,
        /// Thumbnail format: webp or jpeg (local mode).
        #[arg(long, default_value = "webp")]
        thumbnail_format: String,
        #[arg(long)]
        no_phash: bool,
        /// Import straight to the archive instead of the inbox.
        #[arg(long)]
        archived: bool,
        /// Re-import files that were previously deleted from this library.
        #[arg(long)]
        allow_deleted: bool,
        /// Remote mode: the paths are on the daemon's machine; do not upload.
        #[arg(long)]
        server_paths: bool,
    },
    /// Download URLs (files, post pages, gallery pages) into the library, or
    /// run a gallery search with --gallery. Remote mode queues a job on the
    /// daemon and waits for it; local mode runs it here.
    Download {
        urls: Vec<String>,
        /// Gallery url generator to search with (see `downloaders list`);
        /// the positional arguments are then the search query.
        #[arg(long, value_name = "GUG")]
        gallery: Option<String>,
        /// Gallery searches: stop after this many files (0 = all).
        #[arg(long, default_value_t = 0)]
        limit: u32,
        /// Tag to apply to every downloaded file. Repeatable.
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        tag_service: Option<String>,
        /// Import straight to the archive instead of the inbox.
        #[arg(long)]
        archived: bool,
        /// Re-import files that were previously deleted from this library.
        #[arg(long)]
        allow_deleted: bool,
        /// Job name shown in the UI.
        #[arg(long)]
        name: Option<String>,
        /// Return as soon as the job is queued (remote mode).
        #[arg(long)]
        no_wait: bool,
    },
    /// Background jobs: imports and downloads.
    Jobs {
        #[command(subcommand)]
        cmd: JobsCmd,
    },
    /// Downloader definitions: url classes, parsers, gallery url generators.
    Downloaders {
        #[command(subcommand)]
        cmd: DownloadersCmd,
    },
    /// Subscriptions: gallery searches checked on a schedule by the daemon.
    Subs {
        #[command(subcommand)]
        cmd: SubsCmd,
    },
    /// Add tags to a file (by SHA256 or numeric id).
    Tag {
        file: String,
        tags: Vec<String>,
        #[arg(long)]
        service: Option<String>,
    },
    /// Remove tags from a file.
    Untag {
        file: String,
        tags: Vec<String>,
        #[arg(long)]
        service: Option<String>,
    },
    /// Show a file's metadata and tags as JSON.
    Info { file: String },
    /// Search. Terms are ANDed; prefix with - to exclude.
    Search {
        /// Search terms. Prefix with - to exclude, e.g. `-creator:alice`.
        #[arg(allow_hyphen_values = true)]
        terms: Vec<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long)]
        file_domain: Option<String>,
        #[arg(long)]
        tag_domain: Option<String>,
        /// import_time, size, width, height, duration, frames, id, random
        #[arg(long, default_value = "import_time")]
        sort: String,
        #[arg(long)]
        ascending: bool,
        /// Print only the count.
        #[arg(long)]
        count: bool,
    },
    /// Tag autocomplete with counts.
    Autocomplete {
        prefix: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        service: Option<String>,
    },
    /// Move files out of the inbox.
    Archive { files: Vec<String> },
    /// Move files back into the inbox.
    Inbox { files: Vec<String> },
    /// Move files from "my files" to the trash.
    Trash {
        files: Vec<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Move files from the trash back to "my files".
    Restore { files: Vec<String> },
    /// Permanently delete trashed files from disk. Requires --yes.
    Purge {
        files: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Remove files as if they were never imported: from any domain, bytes
    /// deleted, no deletion record, so they can be imported again later.
    Discard {
        files: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Files perceptually similar to the given one.
    Similar {
        file: String,
        #[arg(long, default_value_t = 4)]
        distance: u32,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// All pairs of perceptually similar files in the library.
    Duplicates {
        #[arg(long, default_value_t = 4)]
        distance: u32,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Print the perceptual hash of image files on disk (local, not imported).
    Phash { paths: Vec<PathBuf> },
    /// Import an existing Hydrus client database into this (empty) library (local only).
    MigrateHydrus {
        /// Directory containing client.db, client.master.db and client.mappings.db.
        db_dir: PathBuf,
        /// Hydrus client_files directory, used to verify that files exist.
        #[arg(long)]
        client_files: Option<PathBuf>,
        /// Use Hydrus's media folders in place for files and thumbnails (no
        /// copying): --client-files, or else where the Hydrus database says they are.
        #[arg(long)]
        adopt: bool,
        /// Bring an already migrated library up to date with Hydrus: new files,
        /// deletions, inbox and tags. Hydrus wins: archiving, deletions and tag
        /// edits made in Hyrust since the last sync are undone. Files imported
        /// by Hyrust, keys, pages, subscriptions and arranged import times are
        /// kept. Needs --hydrus-wins; the library database is copied aside
        /// first (hyrust.redb.before-update-<time>).
        #[arg(long)]
        update: bool,
        /// Confirm that --update may overwrite changes made in Hyrust with
        /// Hydrus's state. Only for a library whose master is still Hydrus.
        #[arg(long)]
        hydrus_wins: bool,
        /// Leave Hydrus's downloader definitions (url classes, parsers, gallery
        /// url generators) out.
        #[arg(long)]
        skip_downloaders: bool,
        /// Leave Hydrus's subscriptions out.
        #[arg(long)]
        skip_subscriptions: bool,
        /// Keep each imported subscription's paused state from Hydrus instead of
        /// importing them all paused.
        #[arg(long)]
        subscriptions_active: bool,
        #[arg(long, default_value_t = 4096)]
        batch: usize,
    },
    /// Manage API access keys.
    #[command(subcommand)]
    ApiKey(ApiKeyCmd),
    /// Manage accounts (local library, daemon stopped; acts as the owner).
    /// Passwords are read from the first line of stdin.
    #[command(subcommand)]
    User(UserCmd),
    /// Nexus, the game library (local library, daemon stopped).
    #[command(subcommand)]
    Nexus(NexusCmd),
    /// Library statistics.
    Stats,
    /// List services.
    Services,
    /// Drop and rebuild every derived index from the canonical tables.
    RebuildIndex,
}

#[derive(Subcommand)]
enum JobsCmd {
    /// List jobs, newest first.
    List,
    /// Show a job with its failed and skipped items.
    Show {
        id: u64,
        /// Show every item, not just the failed and skipped ones.
        #[arg(long)]
        all: bool,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
    },
    Cancel {
        id: u64,
    },
    /// Remove a finished job and its history.
    Delete {
        id: u64,
    },
}

#[derive(Subcommand)]
enum SubsCmd {
    /// List subscriptions with their queries and next checks.
    List,
    /// Create a subscription.
    Add {
        /// Name shown in the UI; also the page name for its runs.
        name: String,
        /// Gallery url generator (see `downloaders list`).
        #[arg(long, value_name = "GUG")]
        gallery: String,
        /// One or more search queries. Repeatable.
        #[arg(short = 'q', long = "query", required = true)]
        queries: Vec<String>,
        /// Hours between checks.
        #[arg(long, default_value_t = 24.0)]
        every_hours: f64,
        /// Files to take on a query's first check (0 = all).
        #[arg(long, default_value_t = 100)]
        initial_limit: u32,
        /// Files to take on later checks (0 = all).
        #[arg(long, default_value_t = 100)]
        periodic_limit: u32,
        /// Tag to apply to every file. Repeatable.
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
        /// Import straight to the archive instead of the inbox.
        #[arg(long)]
        archived: bool,
    },
    /// Check every query of a subscription now.
    Run {
        id: u64,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
    },
    Delete {
        id: u64,
    },
}

#[derive(Subcommand)]
enum DownloadersCmd {
    /// List gallery url generators and object counts.
    List,
    /// Import Hydrus downloader objects from a JSON file (an object, a list,
    /// or a whole network domain manager dump).
    Import { path: PathBuf },
}

#[derive(Subcommand)]
enum NexusCmd {
    /// Remove every game, task and kept picture, to import again.
    /// Settings, archives and game folders stay. Requires --yes.
    Clear {
        #[arg(long)]
        yes: bool,
    },
    /// Import GameVault's games (as the app's "Import from GameVault").
    ImportGamevault {
        /// gamevault.db, or one of its backups.
        #[arg(long)]
        db: String,
        /// GameVault's covers folder; default `covers` beside the database.
        #[arg(long)]
        covers: Option<String>,
        /// GameVault's game library folder (its /library), which becomes Nexus's.
        #[arg(long)]
        library: Option<String>,
    },
    /// The newest games first, as "Recently added" lists them: where each
    /// was imported from, and whether its folder is there. No titles.
    Order {
        #[arg(long, default_value_t = 10)]
        count: usize,
    },
}

#[derive(Subcommand)]
enum UserCmd {
    /// List accounts.
    List,
    /// Add an account. The first owner is made this way, or by an admin
    /// key holder from the web app.
    Add {
        name: String,
        /// owner, admin, moderator or user.
        #[arg(long, default_value = "user")]
        role: String,
    },
    /// Change an account's role (admin, moderator, user or unverified).
    Role { name: String, role: String },
    /// Set a new password; the account's sessions end.
    Password { name: String },
    /// Approve a pending sign-up.
    Approve { name: String },
    /// Disable an account (signs it out everywhere), or --enable it again.
    Disable {
        name: String,
        #[arg(long)]
        enable: bool,
    },
    /// Remove an account.
    Remove { name: String },
    /// Pass ownership to another account; the old owner becomes an admin.
    TransferOwnership { name: String },
}

#[derive(Subcommand)]
enum ApiKeyCmd {
    /// Create a key. Permissions: Hydrus names/numbers, or "all" (the default).
    Create {
        #[arg(long)]
        name: String,
        #[arg(long = "permission", short = 'p')]
        permissions: Vec<String>,
        /// admin, moderator or user: which content rules apply to this key.
        #[arg(long, default_value = "user")]
        role: String,
    },
    /// List keys (prefixes only).
    List,
    /// Revoke a key by full value or unique prefix.
    Revoke {
        /// The key to revoke (not the key you are calling with).
        target: String,
    },
    /// List the permission names.
    Permissions,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let remote = cli.server.is_some();
    let backend = || -> Result<Box<dyn Backend>> {
        match &cli.server {
            Some(server) => Ok(Box::new(RemoteBackend::connect(
                server,
                cli.key.as_deref(),
            )?)),
            None => Ok(Box::new(LocalBackend::open(&cli.root)?)),
        }
    };
    let local_only = |what: &str| -> Result<()> {
        if remote {
            bail!("{what} works on a local library only; drop --server");
        }
        Ok(())
    };

    match cli.cmd {
        Cmd::Init => {
            local_only("init")?;
            Library::init(&cli.root)?;
            println!("created library at {}", cli.root.display());
            Ok(())
        }
        Cmd::Import {
            paths,
            tags,
            tag_service,
            batch,
            no_thumbnails,
            thumbnail_format,
            no_phash,
            archived,
            allow_deleted,
            server_paths,
        } => {
            let thumbnails = if no_thumbnails {
                None
            } else {
                let format = ThumbnailFormat::parse(&thumbnail_format)
                    .ok_or_else(|| anyhow!("unknown thumbnail format {thumbnail_format:?}"))?;
                Some(ThumbnailOptions {
                    format,
                    ..Default::default()
                })
            };
            let opts = CliImportOptions {
                tags,
                tag_service,
                thumbnails,
                phash: !no_phash,
                archived,
                allow_deleted,
                batch,
                server_paths,
            };
            import(backend()?.as_ref(), &paths, &opts)
        }
        Cmd::Tag {
            file,
            tags,
            service,
        } => {
            let body = TagEditBody {
                service,
                add: tags,
                remove: Vec::new(),
                source: None,
            };
            let n = backend()?.edit_tags(&file, &body)?;
            println!("{n} change(s) applied to file {file}");
            Ok(())
        }
        Cmd::Untag {
            file,
            tags,
            service,
        } => {
            let body = TagEditBody {
                service,
                add: Vec::new(),
                remove: tags,
                source: None,
            };
            let n = backend()?.edit_tags(&file, &body)?;
            println!("{n} change(s) applied to file {file}");
            Ok(())
        }
        Cmd::Info { file } => {
            let detail = backend()?.detail(&file)?;
            println!("{}", serde_json::to_string_pretty(&detail)?);
            Ok(())
        }
        Cmd::Search {
            terms,
            limit,
            offset,
            file_domain,
            tag_domain,
            sort,
            ascending,
            count,
        } => {
            let req = SearchRequest {
                scope: Default::default(),
                terms,
                file_domain,
                tag_domain,
                sort: SortField::parse(&sort).ok_or_else(|| anyhow!("unknown sort {sort:?}"))?,
                descending: !ascending,
                offset,
                limit: if count { 1 } else { limit },
                seed: None,
                ids_only: count,
            };
            let res = backend()?.search(&req)?;
            if count {
                println!("{}", res.result.total);
                return Ok(());
            }
            for f in &res.files {
                let dims = match (f.width, f.height) {
                    (Some(w), Some(h)) => format!("{w}x{h}"),
                    _ => "-".into(),
                };
                println!(
                    "{:>8}  {}  {:<14} {:>10}  {}",
                    f.id, f.sha256, f.mime_name, f.size, dims
                );
            }
            eprintln!(
                "{} result(s) in {:.2} ms{}",
                res.result.total,
                res.result.elapsed_us as f64 / 1000.0,
                if res.result.total as usize > res.files.len() + offset {
                    format!(", showing {}..{}", offset, offset + res.files.len())
                } else {
                    String::new()
                }
            );
            Ok(())
        }
        Cmd::Autocomplete {
            prefix,
            limit,
            service,
        } => {
            for hit in backend()?.autocomplete(&prefix, service.as_deref(), limit)? {
                println!("{:>8}  {}", hit.count, hit.tag);
            }
            Ok(())
        }
        Cmd::Archive { files } => {
            println!("{} file(s) archived", backend()?.set_inbox(&files, false)?);
            Ok(())
        }
        Cmd::Inbox { files } => {
            println!(
                "{} file(s) moved to inbox",
                backend()?.set_inbox(&files, true)?
            );
            Ok(())
        }
        Cmd::Trash { files, reason } => {
            println!(
                "{} file(s) trashed",
                backend()?.trash(&files, reason.as_deref())?
            );
            Ok(())
        }
        Cmd::Restore { files } => {
            println!("{} file(s) restored", backend()?.restore(&files)?);
            Ok(())
        }
        Cmd::Purge { files, yes } => {
            let b = backend()?;
            if !yes {
                for f in &files {
                    if let Ok(d) = b.detail(f) {
                        let s = &d.summary;
                        println!(
                            "would delete {} ({}, {} bytes)",
                            s.sha256, s.mime_name, s.size
                        );
                    }
                }
                bail!(
                    "refusing to delete {} file(s) from disk without --yes",
                    files.len()
                );
            }
            let report = b.purge(&files)?;
            for id in &report.not_in_trash {
                eprintln!("file {id} is not in the trash, skipped (trash it first)");
            }
            println!(
                "purged {} file(s), removed {} path(s) from disk",
                report.purged.len(),
                report.paths_removed
            );
            Ok(())
        }
        Cmd::Discard { files, yes } => {
            let b = backend()?;
            if !yes {
                bail!(
                    "refusing to discard {} file(s) without --yes (deletes from disk, leaves no record)",
                    files.len()
                );
            }
            let report = b.discard(&files)?;
            println!(
                "discarded {} file(s), removed {} path(s) from disk",
                report.purged.len(),
                report.paths_removed
            );
            Ok(())
        }
        Cmd::Similar {
            file,
            distance,
            limit,
        } => {
            let b = backend()?;
            let hits = b.similar(&file, distance, limit)?;
            let ids: Vec<u32> = hits.iter().map(|h| h.id).collect();
            for (hit, s) in hits.iter().zip(b.summaries(&ids)?) {
                println!(
                    "{:>3}  {:>8}  {}  {}",
                    hit.distance, s.id, s.sha256, s.mime_name
                );
            }
            eprintln!("{} match(es) within distance {distance}", hits.len());
            Ok(())
        }
        Cmd::Duplicates { distance, limit } => {
            let b = backend()?;
            let res = b.duplicates(distance, limit)?;
            for p in &res.pairs {
                let names = b.summaries(&[p.a, p.b])?;
                let ha = names.first().map(|s| s.sha256.clone()).unwrap_or_default();
                let hb = names.get(1).map(|s| s.sha256.clone()).unwrap_or_default();
                println!("{:>3}  {:>8} {ha}  {:>8} {hb}", p.distance, p.a, p.b);
            }
            eprintln!(
                "{} pair(s) within distance {distance} in {:.1} ms",
                res.total,
                res.elapsed_us as f64 / 1000.0
            );
            Ok(())
        }
        Cmd::Phash { paths } => {
            for p in paths {
                let bytes =
                    std::fs::read(&p).with_context(|| format!("reading {}", p.display()))?;
                match phash_from_bytes(&bytes) {
                    Ok(h) => println!(
                        "{h}  {}{}",
                        p.display(),
                        if h.is_blank() { "  (blank)" } else { "" }
                    ),
                    Err(e) => eprintln!("{}: {e}", p.display()),
                }
            }
            Ok(())
        }
        Cmd::MigrateHydrus {
            db_dir,
            client_files,
            adopt,
            update,
            hydrus_wins,
            skip_downloaders,
            skip_subscriptions,
            subscriptions_active,
            batch,
        } => {
            local_only("migrate-hydrus")?;
            if update && !hydrus_wins {
                bail!(
                    "--update makes Hydrus the master: files archived, deleted or re-tagged in Hyrust since \
                     the last sync go back to Hydrus's state. If Hydrus is still where you work, add \
                     --hydrus-wins. If you work in Hyrust now, do not run --update."
                );
            }
            if update {
                let db = cli.root.join("hyrust.redb");
                let stamp = hyrust_core::now_ms() / 1000;
                let copy = cli.root.join(format!("hyrust.redb.before-update-{stamp}"));
                std::fs::copy(&db, &copy).with_context(|| format!("copying {} aside", db.display()))?;
                eprintln!("library database copied to {} before updating", copy.display());
            }
            migrate_hydrus(
                &cli.root,
                &db_dir,
                client_files.as_deref(),
                adopt,
                MigrateFlags {
                    update,
                    downloaders: !skip_downloaders,
                    subscriptions: !skip_subscriptions,
                    subscriptions_active,
                },
                batch.max(1),
            )
        }
        Cmd::ApiKey(sub) => match sub {
            ApiKeyCmd::Permissions => {
                for p in Permission::ALL {
                    println!("{:>2}  {:<28} {}", p.hydrus_id(), p.name(), p.label());
                }
                Ok(())
            }
            ApiKeyCmd::Create {
                name,
                permissions,
                role,
            } => {
                let role = hyrust_core::Role::parse(&role)
                    .ok_or_else(|| anyhow::anyhow!("role must be admin, moderator or user"))?;
                let key = backend()?.create_key(&name, &permissions, role)?;
                println!("{key}");
                eprintln!("key {name:?} created; it will not be shown again");
                Ok(())
            }
            ApiKeyCmd::List => {
                for k in backend()?.access_keys()? {
                    println!(
                        "{}...  {:<20} {} permission(s)  created {}",
                        k.key_prefix,
                        k.name,
                        k.permissions.len(),
                        k.created_ms
                    );
                }
                Ok(())
            }
            ApiKeyCmd::Revoke { target } => {
                if backend()?.revoke_key(&target)? {
                    println!("revoked");
                    Ok(())
                } else {
                    bail!("no unique key matches {target:?}")
                }
            }
        },
        Cmd::Nexus(cmd) => {
            local_only("nexus")?;
            let lib = Library::open(&cli.root)?;
            match cmd {
                NexusCmd::Clear { yes } => {
                    if !yes {
                        bail!("this removes every Nexus game: add --yes");
                    }
                    let (games, tasks, pictures) = lib.clear_games()?;
                    println!("removed {games} games, {tasks} tasks, {pictures} pictures");
                }
                NexusCmd::ImportGamevault { db, covers, library } => {
                    let r = lib.import_gamevault(&hyrust_api_types::GameVaultImportBody { db, covers, library }, None)?;
                    println!(
                        "read {} games: {} added, {} updated; pictures {} copied, {} on the web, {} missing; collections {} ({} ordered); folders {} found ({} moved), {} missing in {}",
                        r.games, r.added, r.updated, r.pictures, r.pictures_remote, r.pictures_missing, r.collections, r.ordered_collections, r.folders_found, r.folders_moved, r.folders_missing, r.library
                    );
                    println!("{} problems", r.problems.len());
                }
                NexusCmd::Order { count } => {
                    let search = hyrust_api_types::GameSearch { sort: hyrust_api_types::GameSort::Added, descending: true, ..Default::default() };
                    let list = lib.search_games(&search, &[])?;
                    let all = lib.games_all()?;
                    println!("{} games", list.total);
                    for card in list.games.iter().take(count) {
                        let Some(g) = all.iter().find(|g| g.id == card.id) else { continue };
                        let folder = if g.folder.is_empty() { "no folder" } else if lib.game_library_folder(g).is_ok() { "folder there" } else { "folder MISSING" };
                        println!("{}\t{}\t{}", g.imported_from, g.added_ms, folder);
                    }
                }
            }
            Ok(())
        }
        Cmd::User(cmd) => {
            local_only("user")?;
            let lib = Library::open(&cli.root)?;
            let me = hyrust_library::accounts::Actor::local();
            let id_of = |name: &str| -> Result<u32> {
                lib.users()?
                    .into_iter()
                    .find(|u| u.name.eq_ignore_ascii_case(name))
                    .map(|u| u.id)
                    .ok_or_else(|| anyhow::anyhow!("no account named {name:?}"))
            };
            let read_password = || -> Result<String> {
                use std::io::IsTerminal;
                if std::io::stdin().is_terminal() {
                    eprint!("password (shown as you type; pipe it in to hide it): ");
                }
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                Ok(line.trim_end_matches(['\r', '\n']).to_string())
            };
            let role_of = |r: &str| -> Result<hyrust_core::Role> {
                hyrust_core::Role::parse(r).ok_or_else(|| anyhow::anyhow!("role must be owner, admin, moderator or user"))
            };
            match cmd {
                UserCmd::List => {
                    for u in lib.users()? {
                        println!("{:>4}  {:<24} {:<9} {:?}", u.id, u.name, u.role.name(), u.status);
                    }
                }
                UserCmd::Add { name, role } => {
                    let role = role_of(&role)?;
                    let u = lib.create_user(&me, &name, &read_password()?, role)?;
                    println!("added {} ({})", u.name, u.role.name());
                }
                UserCmd::Role { name, role } => {
                    let u = lib.set_user_role(&me, id_of(&name)?, role_of(&role)?)?;
                    println!("{} is now {}", u.name, u.role.name());
                }
                UserCmd::Password { name } => {
                    lib.reset_password(&me, id_of(&name)?, &read_password()?)?;
                    println!("password changed; {name}'s sessions ended");
                }
                UserCmd::Approve { name } => {
                    lib.approve_user(&me, id_of(&name)?)?;
                    println!("approved {name}");
                }
                UserCmd::Disable { name, enable } => {
                    let u = lib.set_user_disabled(&me, id_of(&name)?, !enable)?;
                    println!("{} is {:?}", u.name, u.status);
                }
                UserCmd::Remove { name } => {
                    lib.delete_user(&me, id_of(&name)?)?;
                    println!("removed {name}");
                }
                UserCmd::TransferOwnership { name } => {
                    let u = lib.transfer_ownership(&me, id_of(&name)?)?;
                    println!("{} is now the owner", u.name);
                }
            }
            Ok(())
        }
        Cmd::Download {
            urls,
            gallery,
            limit,
            tags,
            tag_service,
            archived,
            allow_deleted,
            name,
            no_wait,
        } => {
            if urls.is_empty() {
                bail!(if gallery.is_some() {
                    "no search query given"
                } else {
                    "no urls given"
                });
            }
            let b = backend()?;
            let params = hyrust_api_types::ImportJobParams {
                tags,
                tag_service,
                archived,
                allow_deleted,
                gug: gallery.clone(),
                query: gallery.as_ref().map(|_| urls.join(" ")),
                file_limit: limit,
                parsed_tag_service: None,
                subscription: None,
                query_index: None,
                route: None,
                ..Default::default()
            };
            let body = hyrust_api_types::CreateJobBody {
                kind: if gallery.is_some() {
                    hyrust_core::JobKind::Gallery
                } else {
                    hyrust_core::JobKind::ImportUrls
                },
                name,
                urls: if gallery.is_some() { Vec::new() } else { urls },
                paths: Vec::new(),
                params,
            };
            let bar = ProgressBar::new(body.urls.len().max(1) as u64);
            bar.set_style(ProgressStyle::with_template("{bar:40} {pos}/{len} {msg}").unwrap());
            let mut job = b.create_job(&body, &mut |j| {
                bar.set_length(j.total as u64);
                bar.set_position((j.done + j.skipped + j.failed) as u64);
                bar.set_message(format!("{:?}", j.state).to_lowercase());
            })?;
            if !no_wait {
                while !matches!(
                    job.state,
                    hyrust_core::JobState::Done
                        | hyrust_core::JobState::Failed
                        | hyrust_core::JobState::Cancelled
                ) {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    job = b.job(job.id)?;
                    bar.set_length(job.total as u64);
                    bar.set_position((job.done + job.skipped + job.failed) as u64);
                    bar.set_message(format!("{:?}", job.state).to_lowercase());
                }
            }
            bar.finish_and_clear();
            print_job(&job);
            if !no_wait {
                print_job_problems(&*b, job.id)?;
            }
            Ok(())
        }
        Cmd::Jobs { cmd } => {
            let b = backend()?;
            match cmd {
                JobsCmd::List => {
                    let jobs = b.jobs()?;
                    if jobs.is_empty() {
                        println!("no jobs");
                    }
                    for j in &jobs {
                        println!(
                            "#{:<5} {:<10} {:<13} {:>6}/{:<6} skipped {:<5} failed {:<5} {}",
                            j.id,
                            format!("{:?}", j.state).to_lowercase(),
                            format!("{:?}", j.kind).to_lowercase(),
                            j.done,
                            j.total,
                            j.skipped,
                            j.failed,
                            j.name
                        );
                    }
                }
                JobsCmd::Show { id, all } => {
                    let j = b.job(id)?;
                    print_job(&j);
                    if all {
                        let items = b.job_items(id, 0, 5000, None)?;
                        for it in &items.items {
                            println!(
                                "  [{}] {:<8} {} {}",
                                it.index,
                                format!("{:?}", it.status).to_lowercase(),
                                it.source,
                                it.note
                            );
                        }
                    } else {
                        print_job_problems(&*b, id)?;
                    }
                }
                JobsCmd::Pause { id } => print_job(&b.job_action(id, "pause")?),
                JobsCmd::Resume { id } => print_job(&b.job_action(id, "resume")?),
                JobsCmd::Cancel { id } => print_job(&b.job_action(id, "cancel")?),
                JobsCmd::Delete { id } => {
                    println!(
                        "{}",
                        if b.delete_job(id)? {
                            "deleted"
                        } else {
                            "no such job"
                        }
                    );
                }
            }
            Ok(())
        }
        Cmd::Subs { cmd } => {
            let b = backend()?;
            match cmd {
                SubsCmd::List => {
                    let subs = b.subscriptions()?;
                    if subs.is_empty() {
                        println!("no subscriptions");
                    }
                    for s in &subs {
                        println!(
                            "#{} {}{} via {} every {}h, limits {}/{}",
                            s.id,
                            s.name,
                            if s.paused { " (paused)" } else { "" },
                            s.gug,
                            s.check_period_secs / 3600,
                            s.initial_file_limit,
                            s.periodic_file_limit
                        );
                        for q in &s.queries {
                            let next = q
                                .next_check_ms
                                .map(format_in)
                                .unwrap_or_else(|| "now".into());
                            println!(
                                "    {:<30} next {:<12} last {} ({} new, {} seen)",
                                q.text,
                                next,
                                if q.last_status.is_empty() {
                                    "never"
                                } else {
                                    &q.last_status
                                },
                                q.last_new_files,
                                q.seen
                            );
                        }
                    }
                    Ok(())
                }
                SubsCmd::Add {
                    name,
                    gallery,
                    queries,
                    every_hours,
                    initial_limit,
                    periodic_limit,
                    tags,
                    archived,
                } => {
                    let s = b.create_subscription(&hyrust_api_types::SubscriptionBody {
                        name,
                        gug: gallery,
                        queries: queries
                            .into_iter()
                            .map(|text| hyrust_api_types::QueryBody {
                                text,
                                ..Default::default()
                            })
                            .collect(),
                        check_period_secs: (every_hours.max(0.02) * 3600.0) as u64,
                        initial_file_limit: initial_limit,
                        periodic_file_limit: periodic_limit,
                        paused: false,
                        params: hyrust_api_types::ImportJobParams {
                            tags,
                            archived,
                            ..Default::default()
                        },
                    })?;
                    println!(
                        "created subscription #{} {} with {} queries",
                        s.id,
                        s.name,
                        s.queries.len()
                    );
                    Ok(())
                }
                SubsCmd::Run { id } => {
                    let s = b.subscription_action(id, "run")?;
                    println!("#{} {}: all queries due now", s.id, s.name);
                    Ok(())
                }
                SubsCmd::Pause { id } => {
                    let s = b.subscription_action(id, "pause")?;
                    println!("#{} {} paused", s.id, s.name);
                    Ok(())
                }
                SubsCmd::Resume { id } => {
                    let s = b.subscription_action(id, "resume")?;
                    println!("#{} {} resumed", s.id, s.name);
                    Ok(())
                }
                SubsCmd::Delete { id } => {
                    println!(
                        "{}",
                        if b.delete_subscription(id)? {
                            "deleted"
                        } else {
                            "no such subscription"
                        }
                    );
                    Ok(())
                }
            }
        }
        Cmd::Downloaders { cmd } => {
            let b = backend()?;
            match cmd {
                DownloadersCmd::List => {
                    let d = b.downloaders()?;
                    println!(
                        "{} url classes, {} parsers, {} gallery url generators",
                        d.url_classes,
                        d.parsers,
                        d.gugs.len()
                    );
                    for g in &d.gugs {
                        println!(
                            "  {:<36} {} e.g. {}",
                            g.name,
                            if g.functional {
                                "ok       "
                            } else {
                                "no parser"
                            },
                            g.example_url
                        );
                    }
                }
                DownloadersCmd::Import { path } => {
                    let json = std::fs::read_to_string(&path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    let r = b.import_downloaders(&json)?;
                    println!(
                        "imported {} objects; now {} url classes, {} parsers, {} gugs",
                        r.imported,
                        r.downloaders.url_classes,
                        r.downloaders.parsers,
                        r.downloaders.gugs.len()
                    );
                }
            }
            Ok(())
        }
        Cmd::Stats => {
            let b = backend()?;
            let s = b.stats()?;
            println!("backend:       {}", b.describe());
            println!("files:         {}", s.files);
            println!("inbox:         {}", s.inbox);
            println!("phashes:       {}", s.phashes);
            println!("tags:          {}", s.tags);
            println!("urls:          {}", s.urls);
            println!("mapping log:   {} events", s.mapping_events);
            println!("thumb codecs:  {}", s.thumbnail_codecs.join(", "));
            for d in &s.domains {
                println!(
                    "domain {:<16} {} files",
                    format!("{:?}", d.service.name),
                    d.files
                );
            }
            for m in s.mimes.iter().take(10) {
                println!("mime {:<18} {}", m.name, m.files);
            }
            Ok(())
        }
        Cmd::Services => {
            for svc in backend()?.services()? {
                println!("{:>4}  {:<22} {}", svc.id, svc.kind, svc.name);
            }
            Ok(())
        }
        Cmd::RebuildIndex => {
            let r = backend()?.rebuild_index()?;
            println!(
                "replayed {} events into {} tag bitmaps ({} deleted-tag bitmaps), {} file tag lists, {} domain bitmaps; indexed {} files in {} ms",
                r.events_replayed,
                r.tag_bitmaps,
                r.deleted_tag_bitmaps,
                r.file_tag_lists,
                r.domain_bitmaps,
                r.files_indexed,
                r.elapsed_ms
            );
            Ok(())
        }
    }
}

fn import(backend: &dyn Backend, paths: &[PathBuf], opts: &CliImportOptions) -> Result<()> {
    let started = Instant::now();
    let summary = if opts.server_paths {
        backend.import_server_paths(paths, opts)?
    } else {
        let files = Library::collect_paths(paths)?;
        if files.is_empty() {
            println!("nothing to import");
            return Ok(());
        }
        let bar = ProgressBar::new(files.len() as u64);
        bar.set_style(
            ProgressStyle::with_template("{bar:40} {pos}/{len} ({eta})")?.progress_chars("=> "),
        );
        let summary = backend.import_files(&files, opts, &mut |path, err| {
            bar.inc(1);
            if let Some(e) = err {
                bar.println(format!("failed {}: {e}", path.display()));
            }
        })?;
        bar.finish_and_clear();
        summary
    };
    println!(
        "imported {} new files ({} already present, {} restored, {} previously deleted and skipped, {} failed) in {:.1}s",
        summary.added,
        summary.already_present,
        summary.restored,
        summary.skipped_deleted,
        summary.failed,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

struct MigrateFlags {
    update: bool,
    downloaders: bool,
    subscriptions: bool,
    subscriptions_active: bool,
}

fn migrate_hydrus(
    root: &Path,
    db_dir: &Path,
    client_files: Option<&Path>,
    adopt: bool,
    flags: MigrateFlags,
    batch: usize,
) -> Result<()> {
    // Without --client-files, the folders Hydrus itself records.
    let mut adopted = None;
    if adopt {
        let found = match client_files {
            Some(cf) => hyrust_migrate::FileLocations { files: cf.to_path_buf(), thumbnails: cf.to_path_buf() },
            None => hyrust_migrate::file_locations(db_dir)?,
        };
        if !found.files.is_dir() {
            bail!("{} is not a directory", found.files.display());
        }
        LibraryConfig {
            files_root: Some(found.files.clone()),
            thumbs_root: Some(found.thumbnails.clone()),
            ..LibraryConfig::load(root)?
        }
        .save(root)?;
        println!("library now uses {} for files and {} for thumbnails", found.files.display(), found.thumbnails.display());
        adopted = Some(found.files);
    }
    let client_files = client_files.or(adopted.as_deref());
    let lib = Library::open(root)?;
    let opts = MigrateOptions {
        db_dir: db_dir.to_path_buf(),
        client_files: client_files.map(Path::to_path_buf),
        batch,
        mapping_batch: 1_000_000,
        update: flags.update,
        downloaders: flags.downloaders,
        subscriptions: flags.subscriptions,
        subscriptions_active: flags.subscriptions_active,
    };
    let started = Instant::now();
    let report = migrate(&lib.store, &opts, &mut |line| eprintln!("  {line}"))?;
    lib.index.invalidate();
    println!();
    println!("{:<52} {:>12} {:>12}", "what", "hydrus", "hyrust");
    for l in &report.lines {
        println!(
            "{:<52} {:>12} {:>12}  {}",
            l.what,
            l.hydrus,
            l.hyrust,
            if l.hydrus == l.hyrust {
                "ok"
            } else {
                "DIFFERS"
            }
        );
    }
    for n in &report.notes {
        println!("note: {n}");
    }
    println!(
        "\nmigration {} in {:.1}s",
        if report.all_match() {
            "complete, all counts match"
        } else {
            "complete with differences (see notes)"
        },
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// "in 3h 20m" or "due" for a future or past millisecond timestamp.
fn format_in(t_ms: u64) -> String {
    let now = hyrust_core::now_ms();
    if t_ms <= now {
        return "due".into();
    }
    let secs = (t_ms - now) / 1000;
    if secs < 3600 {
        format!("in {}m", secs / 60)
    } else if secs < 48 * 3600 {
        format!("in {}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("in {}d", secs / 86400)
    }
}

fn print_job(j: &hyrust_api_types::JobInfo) {
    println!(
        "job #{} {:?} ({:?}): {} total, {} done, {} skipped, {} failed{}",
        j.id,
        j.state,
        j.kind,
        j.total,
        j.done,
        j.skipped,
        j.failed,
        j.error
            .as_deref()
            .map(|e| format!(" | error: {e}"))
            .unwrap_or_default()
    );
}

fn print_job_problems(b: &dyn Backend, id: u64) -> Result<()> {
    for status in ["failed", "skipped"] {
        let items = b.job_items(id, 0, 1000, Some(status))?;
        for it in &items.items {
            println!("  {status}: {} ({})", it.source, it.note);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// Catches duplicate argument ids and other clap misconfigurations that
    /// only panic at runtime in debug builds.
    #[test]
    fn cli_definition_is_valid() {
        super::Cli::command().debug_assert();
    }
}
