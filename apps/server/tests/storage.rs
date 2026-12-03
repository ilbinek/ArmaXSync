//! Storage folders: custom folders for managed repositories, `repos_dir`,
//! adopting existing content and "Move storage".

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use armaxsync_server::auth::{create_user, Role};
use armaxsync_server::state::Shared;
use armaxsync_server::{api, build_state, config::Config};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

struct Srv {
    base: String,
    http: reqwest::Client,
    token: String,
    st: Shared,
    data: tempfile::TempDir,
}

impl Srv {
    async fn start(repos_dir: Option<PathBuf>) -> Srv {
        let data = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = Config {
            data_dir: data.path().to_path_buf(),
            repos_dir,
            public_url: format!("http://127.0.0.1:{port}"),
            ..Default::default()
        };
        let st = build_state(cfg).await.unwrap();
        create_user(&st, "owner", "correct horse", Role::Owner)
            .await
            .unwrap();
        let app = api::router(st.clone());
        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();
        let r = http
            .post(format!("{base}/api/v1/auth/login"))
            .json(&json!({"username":"owner","password":"correct horse"}))
            .send()
            .await
            .unwrap();
        let cookie = r.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let me: Value = r.json().await.unwrap();
        let t: Value = http
            .post(format!("{base}/api/v1/tokens"))
            .header("cookie", &cookie)
            .header("x-csrf-token", me["csrf"].as_str().unwrap())
            .json(&json!({"name":"tests","scopes":["admin"]}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        Srv {
            base,
            http,
            token: t["token"].as_str().unwrap().to_owned(),
            st,
            data,
        }
    }

    fn req(&self, m: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(m, format!("{}/api/v1{path}", self.base))
            .bearer_auth(&self.token)
    }

    async fn call(&self, m: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let r = self.req(m, path).json(&body).send().await.unwrap();
        let st = r.status();
        (st, r.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, m: Method, path: &str, body: Value) -> Value {
        let (st, v) = self.call(m, path, body).await;
        assert!(st.is_success(), "{path}: {st} {v}");
        v
    }

    async fn wait_job(&self, id: i64) -> Value {
        for _ in 0..600 {
            let j = self
                .ok(Method::GET, &format!("/jobs/{id}"), Value::Null)
                .await;
            match j["status"].as_str().unwrap() {
                "queued" | "running" => tokio::time::sleep(Duration::from_millis(50)).await,
                "succeeded" => return j,
                other => panic!("job {id} {other}: {j}"),
            }
        }
        panic!("job {id} timed out");
    }

    async fn create(&self, slug: &str, path: Option<&Path>) -> Value {
        let v = self
            .ok(
                Method::POST,
                "/repos",
                json!({"slug": slug, "name": slug, "mode": "managed", "path": path}),
            )
            .await;
        self.wait_job(v["job"].as_i64().unwrap()).await;
        self.ok(Method::GET, &format!("/repos/{slug}"), Value::Null)
            .await
    }

    async fn draft(&self, slug: &str, files: &[(&str, &[u8])], deletes: &[&str]) -> i64 {
        let cs = self
            .ok(
                Method::POST,
                &format!("/repos/{slug}/changesets"),
                json!({}),
            )
            .await["id"]
            .as_i64()
            .unwrap();
        for (p, data) in files {
            let r = self
                .req(Method::PUT, &format!("/changesets/{cs}/files/{p}"))
                .body(data.to_vec())
                .send()
                .await
                .unwrap();
            assert!(r.status().is_success(), "{p}: {}", r.text().await.unwrap());
        }
        if !deletes.is_empty() {
            let ops: Vec<Value> = deletes
                .iter()
                .map(|d| json!({"op":"delete","path": d}))
                .collect();
            self.ok(Method::POST, &format!("/changesets/{cs}/ops"), json!(ops))
                .await;
        }
        cs
    }

    async fn commit(&self, cs: i64) {
        let j = self
            .ok(Method::POST, &format!("/changesets/{cs}/commit"), json!({}))
            .await["job"]
            .as_i64()
            .unwrap();
        self.wait_job(j).await;
    }

    async fn get(&self, slug: &str, path: &str) -> (StatusCode, Vec<u8>) {
        let r = self
            .http
            .get(format!("{}/r/{slug}/{path}", self.base))
            .send()
            .await
            .unwrap();
        (r.status(), r.bytes().await.unwrap().to_vec())
    }

    async fn relocate(&self, slug: &str, path: Option<&Path>) -> Value {
        let j = self
            .ok(
                Method::POST,
                &format!("/repos/{slug}/relocate"),
                json!({"path": path}),
            )
            .await["job"]
            .as_i64()
            .unwrap();
        self.wait_job(j).await
    }
}

fn write(p: &Path, data: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn custom_folder_adopts_content_and_keeps_work_next_to_it() {
    let s = Srv::start(None).await;
    let store = tempfile::tempdir().unwrap();
    let root = store.path().join("mods");
    write(&root.join("@cba/addons/cba.pbo"), b"existing pbo");
    write(&root.join("@cba/mod.cpp"), b"name = CBA;");

    // The check endpoint reports what will be adopted.
    let c = s
        .ok(
            Method::POST,
            "/storage/check",
            json!({"path": root, "slug": "main"}),
        )
        .await;
    assert_eq!(c["ok"], true, "{c}");
    assert_eq!(c["info"]["files"], 2);
    assert_eq!(c["info"]["empty"], false);

    let d = s.create("main", Some(&root)).await;
    assert_eq!(d["storage"], "custom");
    assert_eq!(d["revision"], 1);
    assert_eq!(d["files"], 2);
    assert_eq!(
        s.get("main", "@cba/addons/cba.pbo").await.1,
        b"existing pbo"
    );

    // Staging lives in <root>/.axs/work and is never served.
    let cs = s
        .draft(
            "main",
            &[("@ace/addons/ace.pbo", b"new pbo")],
            &["@cba/mod.cpp"],
        )
        .await;
    let staged = root.join(format!(".axs/work/staging/{cs}/files/@ace/addons/ace.pbo"));
    assert!(staged.is_file(), "{}", staged.display());
    assert_eq!(
        s.get(
            "main",
            &format!(".axs/work/staging/{cs}/files/@ace/addons/ace.pbo")
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    s.commit(cs).await;
    assert_eq!(s.get("main", "@ace/addons/ace.pbo").await.1, b"new pbo");
    assert_eq!(s.get("main", "@cba/mod.cpp").await.0, StatusCode::NOT_FOUND);
    // The deleted file went to the trash next to the content.
    let trash = root.join(".axs/work/trash");
    assert!(std::fs::read_dir(&trash).unwrap().next().is_some());
    assert!(!s
        .data
        .path()
        .join("staging/main")
        .join(cs.to_string())
        .exists());

    // The file manager does not show the work folder.
    let tree = s
        .ok(Method::GET, "/repos/main/tree?path=", Value::Null)
        .await;
    let names: Vec<&str> = tree
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["@ace", "@cba"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn storage_folders_are_validated() {
    let s = Srv::start(None).await;
    let store = tempfile::tempdir().unwrap();
    let a = store.path().join("a");
    s.create("a", Some(&a)).await;

    let bad = |path: Value| {
        let s = &s;
        async move {
            let (st, v) = s
                .call(
                    Method::POST,
                    "/repos",
                    json!({"slug": "b", "name": "b", "path": path}),
                )
                .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{path}: {v}");
            v["error"].as_str().unwrap_or_default().to_owned()
        }
    };
    bad(json!("relative/folder")).await;
    bad(json!(s.data.path().join("elsewhere"))).await; // inside the data folder
    bad(json!(s.data.path().parent().unwrap())).await; // contains the data folder
    let e = bad(json!(a.join("nested"))).await;
    assert!(e.contains("overlaps"), "{e}");
    bad(json!(store.path())).await; // contains repository a
    bad(json!(s.data.path().join("repos/other"))).await; // another slug's default folder

    // The repository's own default folder is fine and stored as "default".
    let ok = s.data.path().join("repos").join("b");
    let d = s.create("b", Some(&ok)).await;
    assert_eq!(d["storage"], "default");

    // Move storage needs an empty folder.
    let full = store.path().join("full");
    write(&full.join("x.txt"), b"x");
    let (st, _) = s
        .call(Method::POST, "/repos/a/relocate", json!({"path": full}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let c = s
        .ok(
            Method::POST,
            "/storage/check",
            json!({"path": full, "slug": "a", "purpose": "relocate"}),
        )
        .await;
    assert_eq!(c["ok"], false);
    // Already in the default folder.
    let (st, _) = s
        .call(Method::POST, "/repos/b/relocate", json!({"path": null}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn move_storage_by_rename_and_by_copy() {
    let s = Srv::start(None).await;
    let store = tempfile::tempdir().unwrap();
    s.create("main", None).await;
    let cs = s
        .draft(
            "main",
            &[("@a/addons/a.pbo", b"aaaa"), ("@b/addons/b.pbo", b"bbbbbb")],
            &[],
        )
        .await;
    s.commit(cs).await;
    let default_root = s.data.path().join("repos/main");
    let rev = s.ok(Method::GET, "/repos/main", Value::Null).await["revision"].clone();
    let mtime = std::fs::metadata(default_root.join("@a/addons/a.pbo"))
        .unwrap()
        .modified()
        .unwrap();
    // An unpublished draft follows the repository.
    let draft = s.draft("main", &[("@c/addons/c.pbo", b"cc")], &[]).await;

    // Default → custom (same filesystem: rename).
    let custom = store.path().join("moved");
    let j = s.relocate("main", Some(&custom)).await;
    assert_eq!(j["summary"]["renamed"], true, "{j}");
    assert!(!default_root.exists());
    let d = s.ok(Method::GET, "/repos/main", Value::Null).await;
    assert_eq!(d["storage"], "custom");
    assert_eq!(d["revision"], rev);
    assert_eq!(s.get("main", "@a/addons/a.pbo").await.1, b"aaaa");
    assert!(custom
        .join(format!(".axs/work/staging/{draft}/files/@c/addons/c.pbo"))
        .is_file());

    // Content changes are refused while a move runs.
    let rt = s.st.repo("main").unwrap();
    rt.relocating.store(true, Ordering::Release);
    let (st, _) = s
        .call(Method::POST, "/repos/main/changesets", json!({}))
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let r = s
        .req(Method::PUT, &format!("/changesets/{draft}/files/x.txt"))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    rt.relocating.store(false, Ordering::Release);

    // Custom → default, forcing the copy path (as across filesystems).
    armaxsync_server::storage::FORCE_COPY.store(true, Ordering::Relaxed);
    let j = s.relocate("main", None).await;
    armaxsync_server::storage::FORCE_COPY.store(false, Ordering::Relaxed);
    assert_eq!(j["summary"]["renamed"], false, "{j}");
    assert!(j["summary"]["files"].as_u64().unwrap() >= 2);
    assert!(!custom.exists(), "old folder left behind");
    let d = s.ok(Method::GET, "/repos/main", Value::Null).await;
    assert_eq!(d["storage"], "default");
    assert_eq!(d["revision"], rev);
    assert_eq!(s.get("main", "@b/addons/b.pbo").await.1, b"bbbbbb");
    let mtime2 = std::fs::metadata(default_root.join("@a/addons/a.pbo"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(mtime, mtime2, "copy must keep modification times");
    assert!(s
        .data
        .path()
        .join(format!("staging/main/{draft}/files/@c/addons/c.pbo"))
        .is_file());

    // The draft still publishes after both moves.
    s.commit(draft).await;
    assert_eq!(s.get("main", "@c/addons/c.pbo").await.1, b"cc");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repos_dir_moves_default_folders() {
    let other = tempfile::tempdir().unwrap();
    let repos = other.path().join("repos");
    let s = Srv::start(Some(repos.clone())).await;
    let d = s.create("main", None).await;
    assert_eq!(d["storage"], "default");
    let cs = s.draft("main", &[("@a/a.pbo", b"a")], &[]).await;
    // Outside the data folder: work folders sit next to the content.
    assert!(repos.join(format!("main/.axs/work/staging/{cs}")).is_dir());
    s.commit(cs).await;
    assert!(repos.join("main/@a/a.pbo").is_file());
    assert!(!s.data.path().join("repos/main").exists());
    assert_eq!(s.get("main", "@a/a.pbo").await.1, b"a");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirror_into_existing_copy_downloads_only_differences() {
    let s = Srv::start(None).await;
    // The source repository.
    s.create("source", None).await;
    let big = vec![7u8; 300_000];
    let cs = s
        .draft(
            "source",
            &[("@a/addons/a.pbo", &big), ("@b/addons/b.pbo", b"bee")],
            &[],
        )
        .await;
    s.commit(cs).await;

    // An old copy of it, with one file out of date.
    let store = tempfile::tempdir().unwrap();
    let copy = store.path().join("copy");
    write(&copy.join("@a/addons/a.pbo"), &big);
    write(&copy.join("@b/addons/b.pbo"), b"old");
    let url = format!("{}/r/source", s.base);
    let v = s
        .ok(
            Method::POST,
            "/repos",
            json!({"slug": "mirror", "name": "mirror", "path": copy, "settings": {"mirror": {"url": url}}}),
        )
        .await;
    s.wait_job(v["job"].as_i64().unwrap()).await;
    let j = s.ok(Method::POST, "/repos/mirror/mirror", json!({})).await["job"]
        .as_i64()
        .unwrap();
    let j = s.wait_job(j).await;
    let log = j["log"].as_str().unwrap_or_default();
    assert!(log.contains("1 file(s) to download"), "{log}");
    assert_eq!(s.get("mirror", "@b/addons/b.pbo").await.1, b"bee");
    assert_eq!(s.get("mirror", "@a/addons/a.pbo").await.1.len(), big.len());
}
