//! Local snapshot + pure planner.

use std::collections::{BTreeMap, HashMap, HashSet};

use std::path::Path;

use serde::Serialize;

use axs_build::{CachedHash, HashCache};
use axs_model::paths::{is_under, join_rel, parent};
use axs_model::{FileEntry, Manifest};

/// What the user wants synced.
#[derive(Debug, Clone, Default)]
pub struct PlanOptions {
    /// Only these repository sub-paths (event / modset selection); `None` = all.
    pub selection: Option<Vec<String>>,
    /// Repository sub-paths the user chose not to download. Their local
    /// copies are neither updated nor deleted.
    pub skip: Vec<String>,
    /// Remove extra files at the destination root as well (legacy "exact match").
    pub exact_match: bool,
    /// Folders whose extra local content is kept (user "hide extra content").
    pub keep_extras: Vec<String>,
    /// Compare names case-insensitively (Windows).
    pub case_insensitive: bool,
    /// Make the destination hold exactly the selected content: everything
    /// outside the selection (unselected or skipped folders, root extras) is
    /// deleted, and `keep_extras` / hidden paths only protect selected
    /// content. Used by server mirrors.
    pub prune_unselected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Mkdir {
        path: String,
    },
    Fetch {
        path: String,
        size: u64,
        sha1: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        blake3: Option<String>,
        zsync: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        zip_size: Option<u64>,
        /// Size of the existing local file (delta seed), if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        local_size: Option<u64>,
    },
    Delete {
        path: String,
        dir: bool,
    },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncPlan {
    pub revision: u32,
    pub ops: Vec<Op>,
    pub fetch_count: usize,
    pub fetch_bytes: u64,
    pub delete_count: usize,
}

impl SyncPlan {
    pub fn is_empty(&self) -> bool {
        self.fetch_count == 0
            && self.delete_count == 0
            && !self.ops.iter().any(|o| matches!(o, Op::Mkdir { .. }))
    }
}

/// Local state of the entries relevant to a plan.
#[derive(Debug, Clone, Default)]
pub struct LocalSnapshot {
    /// Relative path (as on disk) → entry.
    pub entries: BTreeMap<String, LocalEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    pub dir: bool,
    pub size: u64,
    /// Present for files whose size matches the remote file.
    pub sha1: Option<String>,
}

fn fold(s: &str, ci: bool) -> String {
    if ci {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

fn in_selection(p: &str, opts: &PlanOptions) -> bool {
    match &opts.selection {
        None => true,
        Some(s) => s.iter().any(|pre| is_under(p, pre, opts.case_insensitive)),
    }
}

fn skipped(p: &str, opts: &PlanOptions) -> bool {
    opts.skip
        .iter()
        .any(|pre| is_under(p, pre, opts.case_insensitive))
}

/// Repository files and directories targeted by a selection.
fn targets<'a>(m: &'a Manifest, opts: &PlanOptions) -> (Vec<&'a FileEntry>, Vec<String>) {
    let sel = |p: &str| in_selection(p, opts) && !skipped(p, opts);
    let files: Vec<&FileEntry> = m.files.iter().filter(|f| sel(&f.path)).collect();
    let mut dirs: HashSet<String> = HashSet::new();
    for d in &m.dirs {
        if sel(d) {
            dirs.insert(d.clone());
        }
    }
    for f in &files {
        let mut p = parent(&f.path);
        while !p.is_empty() {
            dirs.insert(p.to_owned());
            p = parent(p);
        }
    }
    let mut dirs: Vec<String> = dirs.into_iter().collect();
    dirs.sort();
    (files, dirs)
}

/// Gather the local state needed to plan (I/O). Files whose size equals the
/// remote size are hashed (with the cache keyed by absolute path).
pub fn snapshot_local(
    root: &Path,
    m: &Manifest,
    opts: &PlanOptions,
    cache: &mut dyn HashCache,
) -> std::io::Result<LocalSnapshot> {
    let (files, dirs) = targets(m, opts);
    let ci = opts.case_insensitive;
    let remote_sizes: HashMap<String, u64> =
        files.iter().map(|f| (fold(&f.path, ci), f.size)).collect();
    let mut snap = LocalSnapshot::default();
    let mut list_dirs: Vec<String> = vec![String::new()];
    list_dirs.extend(dirs.iter().cloned());
    for d in list_dirs {
        let abs = if d.is_empty() {
            root.to_path_buf()
        } else {
            join_rel(root, &d)
        };
        let Ok(rd) = std::fs::read_dir(&abs) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if d.is_empty() {
                name.clone()
            } else {
                format!("{d}/{name}")
            };
            let Ok(md) = std::fs::metadata(e.path()) else {
                continue;
            };
            if md.is_dir() {
                snap.entries.insert(
                    rel,
                    LocalEntry {
                        dir: true,
                        size: 0,
                        sha1: None,
                    },
                );
                continue;
            }
            let size = md.len();
            let sha1 = match remote_sizes.get(&fold(&rel, ci)) {
                Some(&rs) if rs == size => {
                    let key = e.path().to_string_lossy().into_owned();
                    let mtime = axs_build_mtime(&md);
                    match cache
                        .get(&key)
                        .filter(|c| c.size == size && c.mtime_ns == mtime)
                    {
                        Some(c) => Some(c.sha1),
                        None => {
                            let h = axs_build::hash_file(&e.path(), None)?;
                            cache.put(
                                &key,
                                CachedHash {
                                    size,
                                    mtime_ns: mtime,
                                    sha1: h.sha1.clone(),
                                    blake3: h.blake3,
                                    zsync_sha1: None,
                                    zip_sha1: None,
                                },
                            );
                            Some(h.sha1)
                        }
                    }
                }
                _ => None,
            };
            snap.entries.insert(
                rel,
                LocalEntry {
                    dir: false,
                    size,
                    sha1,
                },
            );
        }
    }
    Ok(snap)
}

fn axs_build_mtime(md: &std::fs::Metadata) -> i128 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0)
}

/// Names never treated as "extra" local content.
fn ignorable(name: &str) -> bool {
    name.ends_with(".axs-part")
        || name.contains(".axs-part.")
        || name.ends_with(".part")
        || name.contains(".pbo.zip")
        || name.ends_with(".axs-tmp")
}

/// Compute the operations turning `local` into the selected remote content.
pub fn plan(m: &Manifest, local: &LocalSnapshot, opts: &PlanOptions) -> SyncPlan {
    let ci = opts.case_insensitive;
    let (files, dirs) = targets(m, opts);
    let by_fold: HashMap<String, (&String, &LocalEntry)> = local
        .entries
        .iter()
        .map(|(k, v)| (fold(k, ci), (k, v)))
        .collect();
    let mut ops = vec![];
    let mut plan = SyncPlan {
        revision: m.revision,
        ..Default::default()
    };

    // Directories.
    for d in &dirs {
        match by_fold.get(&fold(d, ci)) {
            Some((_, e)) if e.dir => {}
            Some((k, _)) => {
                ops.push(Op::Delete {
                    path: (*k).clone(),
                    dir: false,
                });
                plan.delete_count += 1;
                ops.push(Op::Mkdir { path: d.clone() });
            }
            None => ops.push(Op::Mkdir { path: d.clone() }),
        }
    }

    // Files.
    for f in &files {
        let local_e = by_fold.get(&fold(&f.path, ci));
        let up_to_date = matches!(local_e, Some((_, e)) if !e.dir && e.size == f.size && e.sha1.as_deref() == Some(f.sha1.as_str()));
        if up_to_date {
            continue;
        }
        let mut local_size = None;
        if let Some((k, e)) = local_e {
            if e.dir {
                ops.push(Op::Delete {
                    path: (*k).clone(),
                    dir: true,
                });
                plan.delete_count += 1;
            } else {
                local_size = Some(e.size);
            }
        }
        plan.fetch_count += 1;
        plan.fetch_bytes += f.size;
        ops.push(Op::Fetch {
            path: f.path.clone(),
            size: f.size,
            sha1: f.sha1.clone(),
            blake3: Some(f.blake3.clone()).filter(|b| !b.is_empty()),
            zsync: f.zsync,
            zip_size: f.zip_size,
            local_size,
        });
    }

    // Extra local content.
    let remote_names: HashSet<String> = files
        .iter()
        .map(|f| fold(&f.path, ci))
        .chain(dirs.iter().map(|d| fold(d, ci)))
        .collect();
    let mut keep: Vec<&str> = m.hidden_paths.iter().map(String::as_str).collect();
    keep.extend(opts.keep_extras.iter().map(String::as_str));
    let prune = opts.prune_unselected;
    if !prune {
        // Skipped content is left alone wherever it sits.
        keep.extend(opts.skip.iter().map(String::as_str));
    }
    // Only folders inside the selection are cleaned: an ancestor added because
    // it holds a selected entry (`group` for `group/@ace`) may contain
    // unselected siblings. Pruning cleans everything.
    let mut scan_dirs: Vec<&str> = dirs
        .iter()
        .map(String::as_str)
        .filter(|d| prune || in_selection(d, opts))
        .collect();
    if prune || (opts.exact_match && opts.selection.is_none()) {
        scan_dirs.insert(0, "");
    }
    let deletable_dir = |d: &str| {
        !keep.iter().any(|k| is_under(d, k, ci))
            || (prune && !(in_selection(d, opts) && !skipped(d, opts)))
    };
    let mut children: HashMap<&str, Vec<(&String, &LocalEntry)>> = HashMap::new();
    for (k, e) in &local.entries {
        children.entry(parent(k)).or_default().push((k, e));
    }
    let mut deleted_dirs: Vec<String> = vec![];
    for d in scan_dirs {
        if !d.is_empty() && !deletable_dir(d) {
            continue;
        }
        // Local folder names may differ in case from the remote ones.
        let local_dir = if ci {
            by_fold
                .get(&fold(d, ci))
                .map(|(k, _)| k.as_str())
                .unwrap_or(d)
        } else {
            d
        };
        for (k, e) in children.get(local_dir).cloned().unwrap_or_default() {
            let name = axs_model::paths::file_name(k);
            if ignorable(name) || remote_names.contains(&fold(k, ci)) {
                continue;
            }
            if !deletable_dir(k) {
                continue;
            }
            if deleted_dirs.iter().any(|dd| is_under(k, dd, ci)) {
                continue;
            }
            if e.dir {
                deleted_dirs.push(k.clone());
            }
            ops.push(Op::Delete {
                path: k.clone(),
                dir: e.dir,
            });
            plan.delete_count += 1;
        }
    }
    plan.ops = ops;
    plan
}

/// Fingerprint of the content a selection targets: blake3 over the sorted
/// `(path, sha1)` of its files and its directories. Equal digests mean a sync
/// with these options has nothing new to fetch.
pub fn selection_digest(m: &Manifest, opts: &PlanOptions) -> String {
    let (files, dirs) = targets(m, opts);
    let mut items: Vec<String> = files
        .iter()
        .map(|f| format!("f\0{}\0{}", fold(&f.path, opts.case_insensitive), f.sha1))
        .chain(
            dirs.iter()
                .map(|d| format!("d\0{}", fold(d, opts.case_insensitive))),
        )
        .collect();
    items.sort();
    let mut h = blake3::Hasher::new();
    for i in &items {
        h.update(i.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

/// Delete the local copies of `paths` (repository-relative) that exist under
/// `root`. Callers validate the paths; this only plans.
pub fn purge_plan(root: &Path, revision: u32, paths: &[String]) -> SyncPlan {
    let mut plan = SyncPlan {
        revision,
        ..Default::default()
    };
    let mut done: Vec<&str> = vec![];
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort_by_key(|p| p.len());
    for p in sorted {
        if p.is_empty() || done.iter().any(|d| is_under(p, d, true)) {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(join_rel(root, p)) else {
            continue;
        };
        done.push(p);
        plan.ops.push(Op::Delete {
            path: p.clone(),
            dir: md.is_dir(),
        });
        plan.delete_count += 1;
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fe(path: &str, size: u64, sha1: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size,
            sha1: sha1.into(),
            blake3: String::new(),
            zsync: true,
            zip_size: None,
        }
    }

    fn manifest() -> Manifest {
        Manifest {
            format: axs_model::MANIFEST_FORMAT.into(),
            game: axs_model::GameId::Arma3,
            name: "t".into(),
            revision: 5,
            build_date: 0,
            content_updated: true,
            connections: 2,
            partial_transfer: true,
            compressed_only: false,
            block_size: 8192,
            hidden_paths: vec!["userconfig".into()],
            dirs: vec![
                "@a".into(),
                "@a/addons".into(),
                "@b".into(),
                "@b/addons".into(),
                "userconfig".into(),
            ],
            files: vec![
                fe("@a/addons/a.pbo", 10, "aa"),
                fe("@b/addons/b.pbo", 20, "bb"),
                fe("readme.txt", 1, "rr"),
            ],
            addons: vec!["@a".into(), "@b".into()],
            events: vec![],
            changelogs: vec![],
            servers: vec![],
            mods: vec![],
            signature: None,
        }
    }

    fn le(dir: bool, size: u64, sha1: Option<&str>) -> LocalEntry {
        LocalEntry {
            dir,
            size,
            sha1: sha1.map(str::to_owned),
        }
    }

    #[test]
    fn fresh_destination() {
        let p = plan(
            &manifest(),
            &LocalSnapshot::default(),
            &PlanOptions::default(),
        );
        assert_eq!(p.fetch_count, 3);
        assert_eq!(p.fetch_bytes, 31);
        assert_eq!(p.delete_count, 0);
        assert_eq!(
            p.ops
                .iter()
                .filter(|o| matches!(o, Op::Mkdir { .. }))
                .count(),
            5
        );
    }

    #[test]
    fn update_delete_and_hidden() {
        let mut l = LocalSnapshot::default();
        for d in [
            "@a",
            "@a/addons",
            "@b",
            "@b/addons",
            "userconfig",
            "@old",
            "@b/keys",
        ] {
            l.entries.insert(d.into(), le(true, 0, None));
        }
        l.entries
            .insert("@a/addons/a.pbo".into(), le(false, 10, Some("aa")));
        l.entries
            .insert("@b/addons/b.pbo".into(), le(false, 20, Some("XX")));
        l.entries
            .insert("@b/addons/extra.pbo".into(), le(false, 5, None));
        l.entries
            .insert("@b/addons/x.pbo.axs-part".into(), le(false, 5, None));
        l.entries
            .insert("userconfig/mine.hpp".into(), le(false, 5, None));
        l.entries.insert("rootextra.txt".into(), le(false, 5, None));
        let p = plan(&manifest(), &l, &PlanOptions::default());
        let fetched: Vec<_> = p
            .ops
            .iter()
            .filter_map(|o| {
                if let Op::Fetch {
                    path, local_size, ..
                } = o
                {
                    Some((path.as_str(), *local_size))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            fetched,
            [("@b/addons/b.pbo", Some(20)), ("readme.txt", None)]
        );
        let deleted: Vec<_> = p
            .ops
            .iter()
            .filter_map(|o| {
                if let Op::Delete { path, .. } = o {
                    Some(path.as_str())
                } else {
                    None
                }
            })
            .collect();
        // Extras inside synced folders are removed; root extras and hidden
        // folders are kept without exact match.
        assert_eq!(deleted, ["@b/keys", "@b/addons/extra.pbo"]);

        let p = plan(
            &manifest(),
            &l,
            &PlanOptions {
                exact_match: true,
                ..Default::default()
            },
        );
        let deleted: Vec<_> = p
            .ops
            .iter()
            .filter_map(|o| {
                if let Op::Delete { path, .. } = o {
                    Some(path.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            deleted,
            ["@old", "rootextra.txt", "@b/keys", "@b/addons/extra.pbo"]
        );
    }

    #[test]
    fn selection_and_case() {
        let mut l = LocalSnapshot::default();
        l.entries.insert("@A".into(), le(true, 0, None));
        l.entries.insert("@A/Addons".into(), le(true, 0, None));
        l.entries
            .insert("@A/Addons/A.PBO".into(), le(false, 10, Some("aa")));
        let opts = PlanOptions {
            selection: Some(vec!["@a".into()]),
            case_insensitive: true,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        assert!(p.is_empty(), "{:?}", p.ops);
        let opts = PlanOptions {
            selection: Some(vec!["@a".into()]),
            case_insensitive: false,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        assert_eq!(p.fetch_count, 1);
    }

    fn deletes(p: &SyncPlan) -> Vec<&str> {
        p.ops
            .iter()
            .filter_map(|o| match o {
                Op::Delete { path, .. } => Some(path.as_str()),
                _ => None,
            })
            .collect()
    }

    fn fetches(p: &SyncPlan) -> Vec<&str> {
        p.ops
            .iter()
            .filter_map(|o| match o {
                Op::Fetch { path, .. } => Some(path.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn skipped_addon_is_neither_fetched_nor_deleted() {
        let mut l = LocalSnapshot::default();
        for d in ["@b", "@b/addons"] {
            l.entries.insert(d.into(), le(true, 0, None));
        }
        l.entries
            .insert("@b/addons/old.pbo".into(), le(false, 3, None));
        let opts = PlanOptions {
            skip: vec!["@B".into()],
            exact_match: true,
            case_insensitive: true,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        assert_eq!(fetches(&p), ["@a/addons/a.pbo", "readme.txt"]);
        assert!(deletes(&p).is_empty(), "{:?}", p.ops);
        assert!(!p
            .ops
            .iter()
            .any(|o| matches!(o, Op::Mkdir { path } if path.starts_with("@b"))));
    }

    #[test]
    fn skipped_subfolder_inside_addon() {
        let mut m = manifest();
        m.dirs.push("@a/optionals".into());
        m.files.push(fe("@a/optionals/o.pbo", 7, "oo"));
        let mut l = LocalSnapshot::default();
        for d in ["@a", "@a/addons", "@a/optionals"] {
            l.entries.insert(d.into(), le(true, 0, None));
        }
        l.entries
            .insert("@a/optionals/mine.pbo".into(), le(false, 1, None));
        let opts = PlanOptions {
            skip: vec!["@a/optionals".into()],
            ..Default::default()
        };
        let p = plan(&m, &l, &opts);
        assert_eq!(
            fetches(&p),
            ["@a/addons/a.pbo", "@b/addons/b.pbo", "readme.txt"]
        );
        assert!(deletes(&p).is_empty(), "{:?}", p.ops);
    }

    #[test]
    fn nested_selection_keeps_siblings() {
        let mut m = manifest();
        m.dirs = vec![
            "group".into(),
            "group/@ace".into(),
            "group/@ace/addons".into(),
            "group/@cba".into(),
            "group/@cba/addons".into(),
        ];
        m.files = vec![
            fe("group/@ace/addons/ace.pbo", 1, "a"),
            fe("group/@cba/addons/cba.pbo", 1, "c"),
        ];
        m.addons = vec!["group/@ace".into(), "group/@cba".into()];
        let mut l = LocalSnapshot::default();
        for d in ["group", "group/@cba", "group/@cba/addons", "group/other"] {
            l.entries.insert(d.into(), le(true, 0, None));
        }
        let opts = PlanOptions {
            selection: Some(vec!["group/@ace".into()]),
            ..Default::default()
        };
        let p = plan(&m, &l, &opts);
        assert_eq!(fetches(&p), ["group/@ace/addons/ace.pbo"]);
        assert!(deletes(&p).is_empty(), "{:?}", p.ops);
        // Same through a skip list.
        let opts = PlanOptions {
            skip: vec!["group/@cba".into()],
            ..Default::default()
        };
        let p = plan(&m, &l, &opts);
        assert_eq!(deletes(&p), ["group/other"]);
    }

    fn local(entries: &[(&str, bool)]) -> LocalSnapshot {
        let mut l = LocalSnapshot::default();
        for (p, dir) in entries {
            l.entries.insert((*p).into(), le(*dir, 1, None));
        }
        l
    }

    #[test]
    fn prune_include_list() {
        // Local @b (unselected), a stale folder inside @a and a root extra.
        let l = local(&[
            ("@a", true),
            ("@a/addons", true),
            ("@a/old", true),
            ("@b", true),
            ("@b/addons", true),
            ("stale", true),
            ("rootextra.txt", false),
        ]);
        let opts = PlanOptions {
            selection: Some(vec!["@a".into()]),
            prune_unselected: true,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        assert_eq!(fetches(&p), ["@a/addons/a.pbo"]);
        let mut d = deletes(&p);
        d.sort();
        assert_eq!(d, ["@a/old", "@b", "rootextra.txt", "stale"]);
    }

    #[test]
    fn prune_skip_list_and_hidden() {
        // userconfig is hidden upstream: kept when selected, removed when not.
        let l = local(&[
            ("@b", true),
            ("@b/addons", true),
            ("userconfig", true),
            ("userconfig/mine.hpp", false),
        ]);
        let opts = PlanOptions {
            skip: vec!["@b".into()],
            prune_unselected: true,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        assert_eq!(deletes(&p), ["@b"]);
        let opts = PlanOptions {
            skip: vec!["@b".into(), "userconfig".into()],
            prune_unselected: true,
            ..Default::default()
        };
        let p = plan(&manifest(), &l, &opts);
        let mut d = deletes(&p);
        d.sort();
        assert_eq!(d, ["@b", "userconfig"]);
    }

    #[test]
    fn prune_nested_selection_removes_siblings() {
        let mut m = manifest();
        m.dirs = vec!["group".into(), "group/@ace".into(), "group/@cba".into()];
        m.files = vec![
            fe("group/@ace/ace.pbo", 1, "a"),
            fe("group/@cba/cba.pbo", 1, "c"),
        ];
        m.addons = vec!["group/@ace".into(), "group/@cba".into()];
        m.hidden_paths = vec![];
        let l = local(&[
            ("group", true),
            ("group/@cba", true),
            ("group/@cba/cba.pbo", false),
        ]);
        let opts = PlanOptions {
            selection: Some(vec!["group/@ace".into()]),
            prune_unselected: true,
            ..Default::default()
        };
        let p = plan(&m, &l, &opts);
        assert_eq!(deletes(&p), ["group/@cba"]);
    }

    #[test]
    fn purge_only_existing_paths() {
        let dir = std::env::temp_dir().join(format!("axs-purge-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("@b/addons")).unwrap();
        std::fs::write(dir.join("@b/addons/b.pbo"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("@a")).unwrap();
        let p = purge_plan(
            &dir,
            1,
            &["@b/addons".into(), "@b".into(), "@missing".into()],
        );
        assert_eq!(deletes(&p), ["@b"]);
        let r = crate::exec::execute_deletes(&p, &dir, std::sync::Arc::new(|_| {}));
        assert!(r.ok());
        assert!(!dir.join("@b").exists());
        assert!(dir.join("@a").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
