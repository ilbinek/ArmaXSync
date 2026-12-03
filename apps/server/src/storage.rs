//! Repository storage folders: validating a folder chosen by an admin and
//! moving a repository's content to another folder ("Move storage").
//!
//! A managed repository is stored in `<repos_dir>/<slug>` unless it has a
//! storage folder of its own (`repos.path`). Repositories stored outside the
//! data folder keep their staging and trash in `<root>/.axs/work`, on the same
//! filesystem as the content (see [`AppState::colocated_work`]).

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use axs_model::AXS_FOLDER;

use crate::jobs::JobCtx;
use crate::state::{absolute, AppState, Published, RepoMode, RepoRecord, RepoRuntime, WORK_DIR};

/// Left in a target folder while a move copies into it, so an interrupted move
/// can be retried into the same folder.
pub const MOVE_MARKER: &str = ".axs-move-incomplete";

/// Tests: skip the same-filesystem rename so the copy path runs.
#[doc(hidden)]
pub static FORCE_COPY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// New repository: existing content is adopted as its first revision.
    Create,
    /// Move storage: the target has to be empty.
    Relocate,
}

/// What a storage folder holds (for the admin UI).
#[derive(Debug, Clone, Serialize)]
pub struct PathInfo {
    /// The folder as it will be stored.
    pub path: String,
    pub exists: bool,
    /// No entries at all (or only the leftovers of an interrupted move).
    pub empty: bool,
    /// Content files (metadata and sidecars not counted).
    pub files: u64,
    pub bytes: u64,
    /// Holds ArmA3Sync / ArmaXSync metadata (`.a3s` / `.axs`).
    pub repository: bool,
}

/// Where a repository's content lives, for the API.
pub fn storage_kind(r: &RepoRecord) -> &'static str {
    match (r.mode, &r.path) {
        (RepoMode::External, _) => "external",
        (_, Some(_)) => "custom",
        (_, None) => "default",
    }
}

/// `p` with symlinks resolved as far as it exists, the rest appended.
fn resolve(p: &Path) -> PathBuf {
    let abs = absolute(p);
    let mut existing = abs.as_path();
    let mut rest = vec![];
    loop {
        if let Ok(c) = existing.canonicalize() {
            let mut out = c;
            for r in rest.iter().rev() {
                out.push(r);
            }
            return strip_verbatim(out);
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => return abs,
        }
    }
}

/// `\\?\C:\x` → `C:\x` (canonicalize on Windows), so prefixes compare.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return PathBuf::from(rest);
            }
            return PathBuf::from(format!(r"\\{}", &rest[4..]));
        }
    }
    p
}

fn same_or_nested(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Content files and their total size (metadata, sidecars and the work
/// folder not counted).
fn count_content(root: &Path) -> (u64, u64) {
    let (files, _) = crate::mirror::list_content(root);
    (files.len() as u64, files.values().map(|m| m.size).sum())
}

fn only_move_leftovers(dir: &Path) -> bool {
    dir.join(MOVE_MARKER).is_file()
}

/// Check a folder an admin wants to store a repository in.
///
/// `slug` is the repository it is for: its own current folder is left out of
/// the overlap checks for [`Purpose::Create`] and must not overlap the target
/// for [`Purpose::Relocate`].
pub fn check_path(
    state: &AppState,
    raw: &str,
    slug: Option<&str>,
    purpose: Purpose,
) -> Result<PathInfo, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("enter a folder".into());
    }
    let p = PathBuf::from(raw);
    if !p.is_absolute() {
        return Err(format!("{raw} is not an absolute path"));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("the path must not contain '..'".into());
    }
    let target = resolve(&p);
    if target.parent().is_none() {
        return Err("a drive or filesystem root cannot be a repository folder".into());
    }
    if p.exists() && !p.is_dir() {
        return Err(format!("{raw} is a file, not a folder"));
    }

    let data = resolve(&state.cfg.data_dir);
    let repos = resolve(&state.cfg.repos_dir());
    if data.starts_with(&target) {
        return Err("this folder contains the server's data folder".into());
    }
    if repos.starts_with(&target) {
        return Err("this folder contains the server's repositories folder".into());
    }
    if target.starts_with(&data) && !target.starts_with(&repos) {
        return Err(format!(
            "this folder is inside the server's data folder ({}); use a folder of its own",
            state.cfg.data_dir.display()
        ));
    }
    for rt in state.repo_list() {
        let r = rt.record();
        let other = resolve(&rt.root());
        if Some(r.slug.as_str()) == slug {
            if purpose == Purpose::Relocate && same_or_nested(&target, &other) {
                return Err(if target == other {
                    "the repository is already stored in this folder".into()
                } else {
                    "the new folder must not be inside the current one, or contain it".into()
                });
            }
            continue;
        }
        if same_or_nested(&target, &other) {
            return Err(format!(
                "this folder overlaps the folder of repository \"{}\" ({})",
                r.name,
                other.display()
            ));
        }
    }
    // A new repository's default folder is taken by nothing yet, but a
    // custom folder must not be where another slug's default folder would go.
    if let Some(s) = slug {
        if target.starts_with(&repos) && target != resolve(&repos.join(s)) {
            return Err(format!(
                "inside the repositories folder ({}) only {} can be used for this repository",
                state.cfg.repos_dir().display(),
                state.cfg.repos_dir().join(s).display()
            ));
        }
    }

    let exists = p.is_dir();
    let mut info = PathInfo {
        path: raw.trim_end_matches(['/', '\\']).to_owned(),
        exists,
        empty: true,
        files: 0,
        bytes: 0,
        repository: false,
    };
    if info.path.is_empty() || (cfg!(windows) && info.path.ends_with(':')) {
        info.path = raw.to_owned();
    }
    if exists {
        let any = std::fs::read_dir(&p)
            .map_err(|e| format!("cannot read {raw}: {e}"))?
            .next()
            .is_some();
        info.empty = !any || only_move_leftovers(&p);
        if any {
            (info.files, info.bytes) = count_content(&p);
            info.repository = p.join(".a3s").is_dir() || p.join(AXS_FOLDER).is_dir();
        }
    }
    if purpose == Purpose::Relocate && !info.empty {
        return Err(format!(
            "{raw} is not empty; move storage needs an empty or new folder"
        ));
    }
    probe_writable(&p).map_err(|e| format!("the server cannot write to {raw}: {e}"))?;
    Ok(info)
}

/// [`check_path`] off the async runtime (it walks the folder).
pub async fn check_path_async(
    state: &Arc<AppState>,
    raw: &str,
    slug: Option<&str>,
    purpose: Purpose,
) -> Result<PathInfo, String> {
    let (st, raw, slug) = (state.clone(), raw.to_owned(), slug.map(str::to_owned));
    tokio::task::spawn_blocking(move || check_path(&st, &raw, slug.as_deref(), purpose))
        .await
        .map_err(|e| e.to_string())?
}

/// Create and remove a file in `dir` (or its nearest existing parent).
fn probe_writable(dir: &Path) -> std::io::Result<()> {
    let mut d = dir;
    while !d.is_dir() {
        d = d.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no existing parent folder")
        })?;
    }
    let probe = d.join(format!(".axs-probe-{}", rand::random::<u32>()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

// ------------------------------------------------------------ move storage ----

/// Clears the repository's "relocating" flag however the job ends.
struct Relocating<'a>(&'a AtomicBool);

impl Drop for Relocating<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Every file below `root` with its size, skipping the work folder.
fn list_all(root: &Path) -> Vec<(PathBuf, u64)> {
    let work = root.join(AXS_FOLDER).join(WORK_DIR);
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            if path == work || e.file_name() == MOVE_MARKER {
                continue;
            }
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                out.push((rel, md.len()));
            }
        }
    }
    out.sort();
    out
}

/// Copy one file and keep its modification time (the hash cache is keyed by
/// size and mtime, so the moved content is not hashed again).
fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::copy(from, to)?;
    if let Ok(mt) = std::fs::metadata(from).and_then(|m| m.modified()) {
        let f = std::fs::OpenOptions::new().write(true).open(to)?;
        f.set_modified(mt)?;
    }
    Ok(())
}

/// Move a folder: rename when possible, else copy and delete.
fn move_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let mut stack = vec![from.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir)?.flatten() {
            let path = e.path();
            let dst = to.join(path.strip_prefix(from).unwrap_or(&path));
            if e.metadata()?.is_dir() {
                std::fs::create_dir_all(&dst)?;
                stack.push(path);
            } else {
                copy_file(&path, &dst)?;
            }
        }
    }
    std::fs::remove_dir_all(from)
}

/// Remove everything in `dir` (a folder that was empty before the move).
fn clear_folder(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
    }
}

/// Delete the old folder; downloads still reading files there can hold them
/// open for a while on Windows.
async fn remove_old(ctx: &JobCtx, old: &Path) {
    let mut last = None;
    for attempt in 0..24 {
        if !old.exists() {
            return;
        }
        let o = old.to_path_buf();
        match tokio::task::spawn_blocking(move || std::fs::remove_dir_all(o)).await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => last = Some(e.to_string()),
            Err(e) => last = Some(e.to_string()),
        }
        if attempt == 0 {
            ctx.log("old folder is still in use; retrying");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    ctx.log(format!(
        "could not delete the old folder {} ({}); delete it by hand",
        old.display(),
        last.unwrap_or_default()
    ));
}

/// Move a managed repository's content to `to` (None = its default folder).
pub async fn relocate_job(
    state: &Arc<AppState>,
    rt: &Arc<RepoRuntime>,
    to: Option<&str>,
    ctx: &JobCtx,
) -> anyhow::Result<serde_json::Value> {
    let rec = rt.record();
    if rec.mode != RepoMode::Managed {
        anyhow::bail!("only managed repositories can be moved");
    }
    let old = rt.root();
    if !old.is_dir() {
        anyhow::bail!("the current storage folder {} is missing", old.display());
    }
    let (new, new_db): (PathBuf, Option<String>) = match to {
        Some(p) => {
            let info = check_path_async(state, p, Some(&rec.slug), Purpose::Relocate)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            (PathBuf::from(&info.path), Some(info.path))
        }
        None => {
            if rec.path.is_none() {
                anyhow::bail!("the repository is already in its default folder");
            }
            let d = state.default_root(&rec.slug);
            check_path_async(
                state,
                &absolute(&d).to_string_lossy(),
                Some(&rec.slug),
                Purpose::Relocate,
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
            (d, None)
        }
    };
    rt.relocating.store(true, Ordering::Release);
    let _flag = Relocating(&rt.relocating);
    ctx.log(format!("moving {} → {}", old.display(), new.display()));
    let old_staging = state.staging_root(rt);
    let old_trash = state.trash_root(rt);
    let new_colocated = state.colocated_work(&new).is_some();
    let new_staging = state.staging_root_for(&rec.slug, &new);
    let created = !new.exists();
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Same filesystem: one rename under the commit lock.
    let renamed = {
        let _g = rt.commit_lock.write().await;
        if new.is_dir() {
            clear_folder(&new);
            let _ = std::fs::remove_dir(&new);
        }
        let r = if FORCE_COPY.load(Ordering::Relaxed) {
            Err(std::io::Error::other("forced copy"))
        } else {
            std::fs::rename(&old, &new)
        };
        match r {
            Ok(()) => {
                if let Err(e) = swap(state, rt, &new, new_db.clone()).await {
                    let _ = std::fs::rename(&new, &old);
                    return Err(e);
                }
                true
            }
            Err(e) => {
                tracing::debug!("rename failed ({e}); copying");
                false
            }
        }
    };

    let mut files = 0usize;
    let mut bytes = 0u64;
    if renamed {
        ctx.log("same filesystem: renamed in place");
    } else {
        // Copy without the lock: downloads keep being served from the old
        // folder, and nothing else can change it (jobs run one at a time per
        // repository; content changes are refused while relocating).
        std::fs::create_dir_all(&new)?;
        std::fs::write(new.join(MOVE_MARKER), b"")?;
        let (o, n, c) = (old.clone(), new.clone(), ctx.clone());
        let copied = tokio::task::spawn_blocking(move || -> anyhow::Result<(usize, u64)> {
            let list = list_all(&o);
            let total: u64 = list.iter().map(|(_, s)| s).sum();
            let mut done = 0u64;
            for (rel, size) in &list {
                if c.is_cancelled() {
                    anyhow::bail!("cancelled");
                }
                copy_file(&o.join(rel), &n.join(rel))
                    .map_err(|e| anyhow::anyhow!("{}: {e}", rel.display()))?;
                done += size;
                c.progress("copy", done, total);
            }
            // Empty folders are part of the repository too.
            let mut stack = vec![o.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() && p != o.join(AXS_FOLDER).join(WORK_DIR) {
                        std::fs::create_dir_all(n.join(p.strip_prefix(&o).unwrap_or(&p)))?;
                        stack.push(p);
                    }
                }
            }
            let copied = list_all(&n);
            if copied != list {
                anyhow::bail!(
                    "verification failed: {} file(s) in the old folder, {} in the new one",
                    list.len(),
                    copied.len()
                );
            }
            Ok((list.len(), total))
        })
        .await?;
        match copied {
            Ok((f, b)) => {
                files = f;
                bytes = b;
                ctx.log(format!("copied and verified {f} file(s), {b} bytes"));
            }
            Err(e) => {
                ctx.log("removing the partial copy");
                if created {
                    let _ = std::fs::remove_dir_all(&new);
                } else {
                    clear_folder(&new);
                }
                return Err(e);
            }
        }
        {
            let _g = rt.commit_lock.write().await;
            if let Err(e) = swap(state, rt, &new, new_db.clone()).await {
                // Still served from the old folder: drop the copy.
                if created {
                    let _ = std::fs::remove_dir_all(&new);
                } else {
                    clear_folder(&new);
                }
                return Err(e);
            }
        }
        let _ = std::fs::remove_file(new.join(MOVE_MARKER));
    }

    // Draft changesets' staged files follow the repository.
    let staged_from = if renamed && state.colocated_work(&old).is_some() {
        // They moved with the folder.
        new.join(AXS_FOLDER).join(WORK_DIR).join("staging")
    } else {
        old_staging.clone()
    };
    if staged_from != new_staging && staged_from.exists() {
        let (f, t) = (staged_from.clone(), new_staging.clone());
        match tokio::task::spawn_blocking(move || move_tree(&f, &t)).await? {
            Ok(()) => ctx.log("moved staged drafts"),
            Err(e) => ctx.log(format!(
                "could not move staged drafts from {}: {e}",
                staged_from.display()
            )),
        }
    }
    if !new_colocated {
        let _ = std::fs::remove_dir_all(new.join(AXS_FOLDER).join(WORK_DIR));
    }
    if state.colocated_work(&old).is_none() {
        let _ = std::fs::remove_dir_all(&old_trash);
    }
    if !renamed {
        remove_old(ctx, &old).await;
    }
    crate::audit::record(
        state,
        None,
        "repo.relocated",
        Some(&rec.slug),
        Some(
            serde_json::json!({"from": old.display().to_string(), "to": new.display().to_string()}),
        ),
        None,
    )
    .await;
    ctx.log(format!("repository now stored in {}", new.display()));
    Ok(serde_json::json!({
        "from": old.display().to_string(),
        "to": new.display().to_string(),
        "renamed": renamed,
        "files": files,
        "bytes": bytes,
    }))
}

/// Point the repository at its new folder. Called with the commit lock held.
async fn swap(
    state: &Arc<AppState>,
    rt: &RepoRuntime,
    new: &Path,
    new_db: Option<String>,
) -> anyhow::Result<()> {
    let id = rt.record().id;
    state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE repos SET path=?1 WHERE id=?2",
                rusqlite::params![new_db, id],
            )
        })
        .await?;
    rt.set_root(new.to_path_buf());
    rt.published.store(Arc::new(Published::load(new)));
    state.refresh_repo(&rt.record().slug).await?;
    Ok(())
}
