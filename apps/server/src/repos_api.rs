//! Repository management API and public repository info.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use axs_model::{EventDef, GameId};

use crate::api::{ApiError, ApiResult};
use crate::auth::Principal;
use crate::db::now;
use crate::jobs::{JobKind, JobManager};
use crate::state::{
    repo_by_slug, MirrorSettings, RepoMode, RepoRecord, RepoRuntime, RepoSettings, Shared,
    Visibility,
};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/repos", get(list).post(create))
        .route("/repos/{slug}", get(detail).patch(update).delete(remove))
        .route("/repos/{slug}/credentials", get(list_creds).post(add_cred))
        .route("/repos/{slug}/credentials/{id}", delete(delete_cred))
        .route("/repos/{slug}/events", get(get_events).put(put_events))
        .route(
            "/repos/{slug}/schedules",
            get(get_schedules).put(put_schedules),
        )
        .route(
            "/repos/{slug}/maintainers",
            get(get_maintainers).put(put_maintainers),
        )
        .route("/repos/{slug}/tree", get(tree))
        .route("/repos/{slug}/build", post(build))
        .route("/repos/{slug}/mirror", post(mirror))
        .route("/repos/{slug}/relocate", post(relocate))
        .route("/storage/check", post(check_storage))
        .route("/mirror/browse", post(browse_mirror))
}

pub fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !s.starts_with('-')
}

#[derive(Serialize)]
pub struct RepoSummary {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub game: GameId,
    pub mode: RepoMode,
    pub visibility: Visibility,
    pub revision: u32,
    pub build_date: i64,
    pub files: usize,
    pub size: u64,
    pub url: String,
    pub autoconfig_url: String,
    pub deep_link: String,
    pub bytes_served: u64,
    pub requests: u64,
    pub has_mirror: bool,
}

fn summary(state: &Shared, rt: &RepoRuntime) -> RepoSummary {
    let r = rt.record();
    let p = rt.published.load();
    let url = state.cfg.repo_url(&r.slug);
    let enc = |s: &str| {
        percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    RepoSummary {
        slug: r.slug.clone(),
        name: r.name.clone(),
        description: r.description.clone(),
        game: r.game,
        mode: r.mode,
        visibility: r.settings.visibility,
        revision: p.revision,
        build_date: p.build_date,
        files: p.file_count,
        size: p.total_size,
        autoconfig_url: format!("{url}/.a3s/autoconfig"),
        deep_link: format!("armaxsync://add?url={}&name={}", enc(&url), enc(&r.name)),
        url,
        bytes_served: rt.bytes_served.load(std::sync::atomic::Ordering::Relaxed),
        requests: rt.requests.load(std::sync::atomic::Ordering::Relaxed),
        has_mirror: r.settings.mirror.is_some(),
    }
}

fn runtime(state: &Shared, slug: &str) -> ApiResult<std::sync::Arc<RepoRuntime>> {
    state.repo(slug).ok_or_else(ApiError::not_found)
}

fn manage(state: &Shared, p: &Principal, slug: &str) -> ApiResult<std::sync::Arc<RepoRuntime>> {
    let rt = runtime(state, slug)?;
    p.require_manage(rt.record().id, slug)?;
    Ok(rt)
}

async fn list(State(state): State<Shared>, p: Principal) -> Json<Vec<RepoSummary>> {
    Json(
        state
            .repo_list()
            .iter()
            .filter(|rt| p.can_manage(rt.record().id, &rt.record().slug) || p.is_admin())
            .map(|rt| summary(&state, rt))
            .collect(),
    )
}

#[derive(Deserialize)]
pub struct NewRepo {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub game: GameId,
    #[serde(default)]
    pub mode: RepoMode,
    /// Existing folder for `external` repositories; optional storage folder
    /// for `managed` ones (existing content is adopted).
    pub path: Option<String>,
    #[serde(default)]
    pub settings: Option<RepoSettings>,
    /// Mirror password (plain text; stored encrypted).
    #[serde(default)]
    pub mirror_password: Option<String>,
}

/// Normalize mirror settings coming from a client.
fn clean_mirror(settings: &mut RepoSettings, old: Option<&MirrorSettings>) {
    let clean = |v: &[String]| -> Vec<String> {
        v.iter()
            .filter_map(|p| axs_model::paths::sanitize_rel_path(p))
            .collect()
    };
    if let Some(m) = settings.mirror.as_mut() {
        m.url = m.url.trim().to_owned();
        m.include = clean(&m.include);
        m.skip = clean(&m.skip);
        // Server-side state, never taken from the client.
        m.password_sealed = old.and_then(|o| o.password_sealed.clone());
        m.known = old.map(|o| o.known.clone()).unwrap_or_default();
        if m.url.is_empty() {
            settings.mirror = None;
        }
    }
}

pub async fn create_repo(
    state: &Shared,
    p: Option<&Principal>,
    n: NewRepo,
) -> ApiResult<RepoRecord> {
    let slug = n.slug.trim().to_lowercase();
    if !valid_slug(&slug) {
        return Err(ApiError::bad(
            "slug may contain letters, digits, '-' and '_' only",
        ));
    }
    if n.name.trim().is_empty() {
        return Err(ApiError::bad("name is required"));
    }
    if repo_by_slug(&state.db, &slug).await?.is_some() {
        return Err(ApiError::conflict("a repository with this slug exists"));
    }
    let requested = n.path.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let path: Option<String> = match (n.mode, requested) {
        (RepoMode::External, None) => {
            return Err(ApiError::bad("external repositories need a path"))
        }
        (RepoMode::External, Some(path)) => {
            if !std::path::Path::new(path).is_dir() {
                return Err(ApiError::bad(format!(
                    "{path} is not a folder on the server"
                )));
            }
            Some(path.to_owned())
        }
        (RepoMode::Managed, None) => None,
        (RepoMode::Managed, Some(path)) => {
            let info = crate::storage::check_path_async(
                state,
                path,
                Some(&slug),
                crate::storage::Purpose::Create,
            )
            .await
            .map_err(ApiError::bad)?;
            let default = crate::state::absolute(&state.default_root(&slug));
            if std::path::Path::new(&info.path) == default {
                None
            } else {
                std::fs::create_dir_all(&info.path)
                    .map_err(|e| ApiError::bad(format!("cannot create {}: {e}", info.path)))?;
                Some(info.path)
            }
        }
    };
    let mut settings = n.settings.unwrap_or_default();
    clean_mirror(&mut settings, None);
    if let (Some(m), Some(pw)) = (
        settings.mirror.as_mut(),
        n.mirror_password.filter(|p| !p.is_empty()),
    ) {
        m.password_sealed = Some(state.secrets.seal(&pw));
    }
    let js = serde_json::to_string(&settings).map_err(ApiError::internal)?;
    let (s2, name, desc, game, mode, path) = (
        slug.clone(),
        n.name.trim().to_owned(),
        n.description.clone(),
        n.game.to_string(),
        if n.mode == RepoMode::External {
            "external"
        } else {
            "managed"
        },
        path,
    );
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO repos(slug, name, description, game, mode, path, settings, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![s2, name, desc, game, mode, path, js, now()],
            )
        })
        .await?;
    state.refresh_repo(&slug).await?;
    let rec = repo_by_slug(&state.db, &slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    crate::audit::record(
        state,
        p,
        "repo.create",
        Some(&slug),
        Some(serde_json::json!({"mode": mode, "path": rec.path})),
        None,
    )
    .await;
    Ok(rec)
}

async fn create(
    State(state): State<Shared>,
    p: Principal,
    Json(n): Json<NewRepo>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    p.require_admin()?;
    let rec = create_repo(&state, Some(&p), n).await?;
    // Publish an initial (possibly empty / existing external) revision.
    let job = JobManager::submit(&state, JobKind::Build, Some(rec.id), Some(p.user_id)).await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({"slug": rec.slug, "job": job})),
    ))
}

#[derive(Serialize)]
struct RepoDetail {
    #[serde(flatten)]
    summary: RepoSummary,
    settings: RepoSettings,
    /// Folder the content is stored in.
    path: Option<String>,
    /// `default` (`<repos_dir>/<slug>`), `custom` or `external`.
    storage: &'static str,
    /// Where `default` storage puts this repository.
    default_path: String,
    /// A "Move storage" job is running.
    relocating: bool,
    created_at: i64,
}

async fn detail(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<Json<RepoDetail>> {
    let rt = manage(&state, &p, &slug)?;
    let r = rt.record();
    let mut settings = r.settings.clone();
    if let Some(m) = settings.mirror.as_mut() {
        m.password_sealed = m.password_sealed.as_ref().map(|_| "********".into());
    }
    Ok(Json(RepoDetail {
        summary: summary(&state, &rt),
        settings,
        path: Some(rt.root().display().to_string()),
        storage: crate::storage::storage_kind(&r),
        default_path: crate::state::absolute(&state.default_root(&r.slug))
            .display()
            .to_string(),
        relocating: rt.is_relocating(),
        created_at: r.created_at,
    }))
}

#[derive(Deserialize)]
struct RepoPatch {
    name: Option<String>,
    description: Option<String>,
    /// Settings to change: top-level keys present here replace the stored
    /// ones, absent keys are kept (so editors only send their own section).
    settings: Option<serde_json::Value>,
    /// New mirror password (plain text; stored encrypted). Empty clears it.
    mirror_password: Option<String>,
    /// Rebuild afterwards (default: when published metadata is affected).
    rebuild: Option<bool>,
}

async fn update(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(u): Json<RepoPatch>,
) -> ApiResult<Json<serde_json::Value>> {
    let rt = manage(&state, &p, &slug)?;
    let old = rt.record();
    let mut name = old.name.clone();
    let mut desc = old.description.clone();
    let mut settings = old.settings.clone();
    if let Some(n) = u.name.filter(|n| !n.trim().is_empty()) {
        name = n.trim().to_owned();
    }
    if let Some(d) = u.description {
        desc = d;
    }
    if let Some(patch) = u.settings {
        let serde_json::Value::Object(patch) = patch else {
            return Err(ApiError::bad("settings must be an object"));
        };
        let mut merged = serde_json::to_value(&old.settings).map_err(ApiError::internal)?;
        for (k, v) in patch {
            merged[k] = v;
        }
        let mut s: RepoSettings = serde_json::from_value(merged)
            .map_err(|e| ApiError::bad(format!("invalid settings: {e}")))?;
        // Keeps the sealed mirror password unless replaced below.
        clean_mirror(&mut s, old.settings.mirror.as_ref());
        s.connections = s.connections.clamp(1, 10);
        s.hidden = s
            .hidden
            .iter()
            .filter_map(|h| axs_model::paths::sanitize_rel_path(h))
            .collect();
        s.exclude = s
            .exclude
            .iter()
            .filter_map(|h| axs_model::paths::sanitize_rel_path(h))
            .collect();
        settings = s;
    }
    if let Some(pw) = u.mirror_password {
        let m = settings.mirror.get_or_insert_with(MirrorSettings::default);
        m.password_sealed = if pw.is_empty() {
            None
        } else {
            Some(state.secrets.seal(&pw))
        };
    }
    let affects_metadata = name != old.name
        || settings.compress != old.settings.compress
        || settings.compressed_only != old.settings.compressed_only
        || settings.connections != old.settings.connections
        || settings.partial_transfer != old.settings.partial_transfer
        || settings.embed_credentials != old.settings.embed_credentials
        || settings.hidden != old.settings.hidden
        || settings.exclude != old.settings.exclude
        || settings.servers != old.settings.servers
        || settings.events != old.settings.events;
    let js = serde_json::to_string(&settings).map_err(ApiError::internal)?;
    let id = old.id;
    let (n2, d2) = (name.clone(), desc.clone());
    state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE repos SET name=?1, description=?2, settings=?3 WHERE id=?4",
                rusqlite::params![n2, d2, js, id],
            )
        })
        .await?;
    state.refresh_repo(&slug).await?;
    crate::audit::record(&state, Some(&p), "repo.update", Some(&slug), None, None).await;
    let job = if u.rebuild.unwrap_or(affects_metadata) {
        Some(JobManager::submit(&state, JobKind::Build, Some(id), Some(p.user_id)).await?)
    } else {
        None
    };
    Ok(Json(serde_json::json!({"ok": true, "job": job})))
}

#[derive(Deserialize)]
struct DeleteQuery {
    #[serde(default)]
    delete_files: bool,
}

async fn remove(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<StatusCode> {
    p.require_admin()?;
    let rt = runtime(&state, &slug)?;
    let r = rt.record();
    let id = r.id;
    state
        .db
        .call(move |c| c.execute("DELETE FROM repos WHERE id=?1", [id]))
        .await?;
    let _ = crate::stats::forget_repo(&state, id).await;
    state.repos.write().unwrap().remove(&slug);
    if q.delete_files && r.mode == RepoMode::Managed {
        let _ = std::fs::remove_dir_all(rt.root());
        let _ = std::fs::remove_dir_all(state.cfg.staging_dir().join(&slug));
        let _ = std::fs::remove_dir_all(state.cfg.trash_dir().join(&slug));
    }
    let _ = std::fs::remove_file(state.cache_path(&slug));
    crate::audit::record(
        &state,
        Some(&p),
        "repo.delete",
        Some(&slug),
        Some(serde_json::json!({"files": q.delete_files})),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ credentials ----

#[derive(Serialize)]
struct CredOut {
    id: i64,
    login: String,
    embed: bool,
    note: String,
}

async fn list_creds(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<Json<Vec<CredOut>>> {
    let rt = manage(&state, &p, &slug)?;
    Ok(Json(
        rt.credentials
            .load()
            .iter()
            .map(|c| CredOut {
                id: c.id,
                login: c.login.clone(),
                embed: c.embed,
                note: c.note.clone(),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct NewCred {
    login: String,
    /// Generated when absent.
    password: Option<String>,
    #[serde(default)]
    embed: bool,
    #[serde(default)]
    note: String,
}

async fn add_cred(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(n): Json<NewCred>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let rt = manage(&state, &p, &slug)?;
    let login = n.login.trim().to_owned();
    if login.is_empty() || login.contains(':') || login.eq_ignore_ascii_case("anonymous") {
        return Err(ApiError::bad("invalid login"));
    }
    let password = n
        .password
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| crate::crypto::random_token(12));
    let sealed = state.secrets.seal(&password);
    let id = rt.record().id;
    let (l2, embed, note) = (login.clone(), n.embed, n.note.clone());
    state
        .db
        .call(move |c| {
            if embed {
                c.execute("UPDATE repo_credentials SET embed=0 WHERE repo_id=?1", [id])?;
            }
            c.execute(
                "INSERT INTO repo_credentials(repo_id, login, secret, embed, note, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
                rusqlite::params![id, l2, sealed, embed as i64, note, now()],
            )
        })
        .await?;
    state.refresh_repo(&slug).await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.credential.add",
        Some(&slug),
        Some(serde_json::json!({"login": login, "embed": n.embed})),
        None,
    )
    .await;
    let job = if n.embed {
        Some(JobManager::submit(&state, JobKind::Build, Some(id), Some(p.user_id)).await?)
    } else {
        None
    };
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({"login": login, "password": password, "job": job})),
    ))
}

async fn delete_cred(
    State(state): State<Shared>,
    p: Principal,
    Path((slug, cid)): Path<(String, i64)>,
) -> ApiResult<StatusCode> {
    let rt = manage(&state, &p, &slug)?;
    let id = rt.record().id;
    let was_embedded = rt.credentials.load().iter().any(|c| c.id == cid && c.embed);
    let n = state
        .db
        .call(move |c| {
            c.execute(
                "DELETE FROM repo_credentials WHERE id=?1 AND repo_id=?2",
                rusqlite::params![cid, id],
            )
        })
        .await?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    state.refresh_repo(&slug).await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.credential.delete",
        Some(&slug),
        Some(serde_json::json!({"id": cid})),
        None,
    )
    .await;
    if was_embedded {
        JobManager::submit(&state, JobKind::Build, Some(id), Some(p.user_id)).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ----------------------------------------------------------------- events ----

async fn get_events(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let rt = manage(&state, &p, &slug)?;
    let r = rt.record();
    // Addon and userconfig folder names available for selection.
    let p2 = rt.published.load();
    let manifest = p2
        .files
        .iter()
        .find(|(k, _)| k.starts_with(".axs/manifest."))
        .and_then(|(_, v)| axs_model::Manifest::from_zst(v).ok());
    let (addons, userconfig) = match manifest {
        Some(m) => (
            m.addons
                .iter()
                .map(|a| axs_model::paths::file_name(a).to_owned())
                .collect::<Vec<_>>(),
            m.dirs
                .iter()
                .filter(|d| {
                    d.to_lowercase().starts_with("userconfig/") && d.matches('/').count() == 1
                })
                .map(|d| axs_model::paths::file_name(d).to_owned())
                .collect::<Vec<_>>(),
        ),
        None => (vec![], vec![]),
    };
    Ok(Json(
        serde_json::json!({"events": r.settings.events, "addons": addons, "userconfig": userconfig}),
    ))
}

async fn put_events(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(events): Json<Vec<EventDef>>,
) -> ApiResult<Json<serde_json::Value>> {
    let rt = manage(&state, &p, &slug)?;
    let mut names = std::collections::HashSet::new();
    for e in &events {
        if e.name.trim().is_empty() || !names.insert(e.name.to_lowercase()) {
            return Err(ApiError::bad(format!(
                "event names must be unique and non-empty ({:?})",
                e.name
            )));
        }
    }
    let r = rt.record();
    let mut s = r.settings.clone();
    s.events = events;
    let js = serde_json::to_string(&s).map_err(ApiError::internal)?;
    let id = r.id;
    state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE repos SET settings=?1 WHERE id=?2",
                rusqlite::params![js, id],
            )
        })
        .await?;
    state.refresh_repo(&slug).await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.events.update",
        Some(&slug),
        None,
        None,
    )
    .await;
    let job = JobManager::submit(&state, JobKind::Build, Some(id), Some(p.user_id)).await?;
    Ok(Json(serde_json::json!({"job": job})))
}

// -------------------------------------------------------------- schedules ----

#[derive(Serialize, Deserialize)]
struct ScheduleDef {
    #[serde(default)]
    id: Option<i64>,
    kind: String,
    cron: String,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    last_run: Option<i64>,
    #[serde(default)]
    next_run: Option<i64>,
}

fn yes() -> bool {
    true
}

async fn get_schedules(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<Json<Vec<ScheduleDef>>> {
    let rt = manage(&state, &p, &slug)?;
    let id = rt.record().id;
    let rows = state
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT id, kind, cron, enabled, last_run, next_run FROM schedules WHERE repo_id=?1 ORDER BY id")?;
            let r = st.query_map([id], |r| {
                Ok(ScheduleDef { id: r.get(0)?, kind: r.get(1)?, cron: r.get(2)?, enabled: r.get::<_, i64>(3)? != 0, last_run: r.get(4)?, next_run: r.get(5)? })
            })?;
            r.collect()
        })
        .await?;
    Ok(Json(rows))
}

async fn put_schedules(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(list): Json<Vec<ScheduleDef>>,
) -> ApiResult<StatusCode> {
    let rt = manage(&state, &p, &slug)?;
    let mut rows = vec![];
    for s in list {
        if s.kind != "build" && s.kind != "mirror" {
            return Err(ApiError::bad("schedule kind must be build or mirror"));
        }
        let next = crate::scheduler::next_run(&s.cron, now())
            .ok_or_else(|| ApiError::bad(format!("invalid cron expression {:?}", s.cron)))?;
        rows.push((s.kind, s.cron, s.enabled, next));
    }
    let id = rt.record().id;
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM schedules WHERE repo_id=?1", [id])?;
            for (k, cron, en, next) in rows {
                tx.execute(
                    "INSERT INTO schedules(repo_id, kind, cron, enabled, next_run) VALUES (?1,?2,?3,?4,?5)",
                    rusqlite::params![id, k, cron, en as i64, next],
                )?;
            }
            tx.commit()
        })
        .await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.schedules.update",
        Some(&slug),
        None,
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ maintainers ----

async fn get_maintainers(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<Json<Vec<String>>> {
    let rt = manage(&state, &p, &slug)?;
    let id = rt.record().id;
    let v = state
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT u.username FROM repo_roles rr JOIN users u ON u.id=rr.user_id WHERE rr.repo_id=?1 ORDER BY u.username")?;
            let r = st.query_map([id], |r| r.get(0))?;
            r.collect()
        })
        .await?;
    Ok(Json(v))
}

async fn put_maintainers(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(users): Json<Vec<String>>,
) -> ApiResult<StatusCode> {
    p.require_admin()?;
    let rt = runtime(&state, &slug)?;
    let id = rt.record().id;
    let u2 = users.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM repo_roles WHERE repo_id=?1", [id])?;
            for u in u2 {
                tx.execute(
                    "INSERT OR IGNORE INTO repo_roles(repo_id, user_id, role) SELECT ?1, id, 'maintainer' FROM users WHERE username=?2",
                    rusqlite::params![id, u],
                )?;
            }
            tx.commit()
        })
        .await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.maintainers.update",
        Some(&slug),
        Some(serde_json::json!(users)),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ tree ----

#[derive(Deserialize)]
struct TreeQuery {
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
struct TreeEntry {
    name: String,
    dir: bool,
    size: u64,
    modified: i64,
    addon: bool,
}

async fn tree(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Query(q): Query<TreeQuery>,
) -> ApiResult<Json<Vec<TreeEntry>>> {
    let rt = manage(&state, &p, &slug)?;
    let dir = if q.path.trim_matches('/').is_empty() {
        rt.root()
    } else {
        let rel = axs_model::paths::sanitize_rel_path(&q.path)
            .ok_or_else(|| ApiError::bad("bad path"))?;
        axs_model::paths::join_rel(&rt.root(), &rel)
    };
    let entries = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<TreeEntry>> {
        let mut out = vec![];
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(md) = e.metadata() else { continue };
            if axs_build::is_excluded_name(&name, md.is_dir()) {
                continue;
            }
            let addon = md.is_dir()
                && std::fs::read_dir(e.path())
                    .map(|rd| {
                        rd.flatten().any(|c| {
                            c.file_name()
                                .to_string_lossy()
                                .eq_ignore_ascii_case("addons")
                        })
                    })
                    .unwrap_or(false);
            out.push(TreeEntry {
                name,
                dir: md.is_dir(),
                size: if md.is_dir() { 0 } else { md.len() },
                modified: md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
                addon,
            });
        }
        out.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|_| ApiError::not_found())?;
    Ok(Json(entries))
}

// ------------------------------------------------------------------- jobs ----

async fn build(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let rt = manage(&state, &p, &slug)?;
    let job = JobManager::submit(
        &state,
        JobKind::Build,
        Some(rt.record().id),
        Some(p.user_id),
    )
    .await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.build",
        Some(&slug),
        Some(serde_json::json!({"job": job})),
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({"job": job}))))
}

async fn mirror(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let rt = manage(&state, &p, &slug)?;
    if rt.record().settings.mirror.is_none() {
        return Err(ApiError::bad("no mirror source configured"));
    }
    if rt.record().mode == RepoMode::External {
        return Err(ApiError::bad(
            "external repositories cannot be mirrored into",
        ));
    }
    let job = JobManager::submit(
        &state,
        JobKind::Mirror,
        Some(rt.record().id),
        Some(p.user_id),
    )
    .await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.mirror",
        Some(&slug),
        Some(serde_json::json!({"job": job})),
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({"job": job}))))
}

#[derive(Deserialize)]
struct RelocateReq {
    /// New storage folder; null or empty = the default folder.
    path: Option<String>,
}

async fn relocate(
    State(state): State<Shared>,
    p: Principal,
    Path(slug): Path<String>,
    Json(req): Json<RelocateReq>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    p.require_admin()?;
    let rt = runtime(&state, &slug)?;
    let rec = rt.record();
    if rec.mode != RepoMode::Managed {
        return Err(ApiError::bad(
            "external repositories are not stored by the server; point them at another folder by recreating them",
        ));
    }
    if rt.is_relocating() {
        return Err(ApiError::conflict("the repository is already being moved"));
    }
    let to = req
        .path
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    // Validate now for a direct error; the job checks again when it starts.
    match &to {
        Some(path) => {
            crate::storage::check_path_async(
                &state,
                path,
                Some(&slug),
                crate::storage::Purpose::Relocate,
            )
            .await
            .map_err(ApiError::bad)?;
        }
        None if rec.path.is_none() => {
            return Err(ApiError::bad(
                "the repository is already in its default folder",
            ))
        }
        None => {}
    }
    let job = JobManager::submit(
        &state,
        JobKind::Relocate { to: to.clone() },
        Some(rec.id),
        Some(p.user_id),
    )
    .await?;
    crate::audit::record(
        &state,
        Some(&p),
        "repo.relocate",
        Some(&slug),
        Some(serde_json::json!({"to": to, "job": job})),
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({"job": job}))))
}

#[derive(Deserialize)]
struct CheckStorageReq {
    path: String,
    /// Repository the folder is for (an existing one when moving).
    #[serde(default)]
    slug: Option<String>,
    /// `create` (default; existing content is adopted) or `relocate`.
    #[serde(default)]
    purpose: Option<String>,
}

/// Validate a storage folder and describe what it holds.
#[derive(Deserialize)]
struct BrowseReq {
    /// Repository whose saved mirror settings fill in what is missing.
    repo: Option<String>,
    url: Option<String>,
    login: Option<String>,
    password: Option<String>,
}

#[derive(Serialize)]
struct BrowseDir {
    path: String,
    bytes: u64,
    files: usize,
    addon: bool,
    /// The folder exists in the repository's published content.
    local: bool,
}

/// Read an upstream repository's manifest so the admin UI can pick folders
/// to mirror.
async fn browse_mirror(
    State(state): State<Shared>,
    p: Principal,
    Json(req): Json<BrowseReq>,
) -> ApiResult<Json<serde_json::Value>> {
    let rt = match req.repo.as_deref().filter(|s| !s.is_empty()) {
        Some(slug) => Some(manage(&state, &p, slug)?),
        None => {
            p.require_admin()?;
            None
        }
    };
    let saved = rt
        .as_ref()
        .and_then(|rt| rt.record().settings.mirror.clone());
    let nonempty = |s: Option<String>| s.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let url = nonempty(req.url)
        .or_else(|| saved.as_ref().map(|m| m.url.clone()))
        .filter(|u| !u.is_empty())
        .ok_or_else(|| ApiError::bad("enter the source URL first"))?;
    let login = nonempty(req.login).or_else(|| saved.as_ref().and_then(|m| m.login.clone()));
    let password = req.password.filter(|p| !p.is_empty()).or_else(|| {
        saved
            .as_ref()
            .and_then(|m| m.password_sealed.as_deref())
            .and_then(|s| state.secrets.open(s))
    });
    let (snap, _) = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        crate::mirror::upstream_snapshot(&url, login, password),
    )
    .await
    .map_err(|_| ApiError::bad(format!("{url}: no answer within 60 s")))?
    .map_err(|e| ApiError::bad(format!("{e:#}")))?;
    let m = snap.manifest;
    let root = rt.as_ref().map(|rt| rt.root());
    let (tree, units, m) = tokio::task::spawn_blocking(move || {
        let tree: Vec<BrowseDir> = m
            .dir_sizes()
            .into_iter()
            .map(|(path, (bytes, files))| BrowseDir {
                addon: m.addons.iter().any(|a| a == &path),
                local: root
                    .as_ref()
                    .map(|r| axs_model::paths::join_rel(r, &path).is_dir())
                    .unwrap_or(false),
                path,
                bytes,
                files,
            })
            .collect();
        (tree, m.content_units(), m)
    })
    .await
    .map_err(ApiError::internal)?;
    let new: Vec<&String> = match &saved {
        Some(s) if !s.known.is_empty() => units.iter().filter(|u| !s.known.contains(u)).collect(),
        _ => vec![],
    };
    Ok(Json(serde_json::json!({
        "name": m.name,
        "revision": m.revision,
        "source": format!("{:?}", snap.source),
        "size": m.total_size(),
        "files": m.files.len(),
        "tree": tree,
        "units": units,
        "new": new,
    })))
}

async fn check_storage(
    State(state): State<Shared>,
    p: Principal,
    Json(req): Json<CheckStorageReq>,
) -> ApiResult<Json<serde_json::Value>> {
    p.require_admin()?;
    let purpose = match req.purpose.as_deref() {
        Some("relocate") => crate::storage::Purpose::Relocate,
        _ => crate::storage::Purpose::Create,
    };
    let st = state.clone();
    let slug = req
        .slug
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let r = tokio::task::spawn_blocking(move || {
        crate::storage::check_path(&st, &req.path, slug.as_deref(), purpose)
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(match r {
        Ok(info) => serde_json::json!({"ok": true, "info": info}),
        Err(e) => serde_json::json!({"ok": false, "error": e}),
    }))
}

// ----------------------------------------------------------------- public ----

pub async fn public_list(State(state): State<Shared>) -> Json<Vec<RepoSummary>> {
    Json(
        state
            .repo_list()
            .iter()
            .filter(|rt| rt.record().settings.listed)
            .map(|rt| summary(&state, rt))
            .map(|mut s| {
                s.bytes_served = 0;
                s.requests = 0;
                s
            })
            .collect(),
    )
}

pub fn manifest_of(rt: &RepoRuntime) -> Option<axs_model::Manifest> {
    let p = rt.published.load();
    let idx = p
        .files
        .get(".axs/index.json")
        .and_then(|b| axs_model::RepoIndex::parse(b).ok())?;
    p.files
        .get(&format!(".axs/{}", idx.manifest))
        .and_then(|b| axs_model::Manifest::from_zst(b).ok())
}

pub async fn public_detail(
    State(state): State<Shared>,
    Path(slug): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let rt = runtime(&state, &slug)?;
    if !rt.record().settings.listed {
        return Err(ApiError::not_found());
    }
    let mut s = summary(&state, &rt);
    s.bytes_served = 0;
    s.requests = 0;
    let m = manifest_of(&rt);
    Ok(Json(serde_json::json!({
        "repository": s,
        "addons": m.as_ref().map(|m| m.addons.clone()).unwrap_or_default(),
        "events": m.as_ref().map(|m| m.events.iter().map(|e| serde_json::json!({"name": e.name, "description": e.description, "addons": e.addons.len()})).collect::<Vec<_>>()).unwrap_or_default(),
        "changelogs": m.as_ref().map(|m| m.changelogs.clone()).unwrap_or_default(),
        "servers": m.as_ref().map(|m| m.servers.iter().map(|s| serde_json::json!({"name": s.name, "host": s.host, "port": s.port, "modset": s.modset})).collect::<Vec<_>>()).unwrap_or_default(),
    })))
}
