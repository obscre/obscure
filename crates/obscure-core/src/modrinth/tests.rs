// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::sync::Mutex;

use reqwest::Url;
use serde_json::Value;
use tokio::runtime::Handle;

use super::*;
use crate::clock::FakeClock;
use crate::content;
use crate::hash::Algorithm;
use crate::instance::{Instance, Instances};
use crate::launch::Os;
use crate::launch::rules::tests::ALL;
use crate::loader::Loader;
use crate::loader::tests::sha;
use crate::task::{Job, Jobs, Queue, TaskState};
use crate::testing::{Server, TestDir, run, send};

const HOSTS: [&str; 5] = [
    "api.modrinth.com",
    "cdn.modrinth.com",
    // Must never be contacted.
    "launcher-meta.modrinth.com",
    "mc-heads.net",
    // Allowed for loaders, but never for mods.
    "maven.fabricmc.net",
];

pub(crate) const SODIUM: &str = "AAAAAAAA";
const IRIS: &str = "BBBBBBBB";
const MODMENU: &str = "CCCCCCCC";
const OPTIFABRIC: &str = "DDDDDDDD";
const LIB_A: &str = "EEEEEEEE";
const LIB_B: &str = "FFFFFFFF";
const PACK: &str = "GGGGGGGG";
const OLD_IRIS: &str = "HHHHHHHH";

type Reply = (String, String, Vec<u8>);
type Replies = Arc<Mutex<HashMap<String, VecDeque<Reply>>>>;

/// A stand-in for Modrinth's API and file server.
pub(crate) struct FakeModrinth {
    pub server: Server,
    replies: Replies,
}

impl FakeModrinth {
    pub(crate) fn new() -> Self {
        let replies: Replies = Arc::default();
        let served = replies.clone();
        let server = Server::start(move |target, _, stream| {
            let path = target.split('?').next().unwrap_or_default();
            let reply = {
                let mut replies = served.lock().unwrap();
                match replies.get_mut(path) {
                    Some(queue) if queue.len() > 1 => queue.pop_front(),
                    Some(queue) => queue.front().cloned(),
                    None => None,
                }
            };
            match reply {
                Some((status, headers, body)) => send(stream, &status, &headers, &body),
                None => send(stream, "404 Not Found", "", b""),
            }
        });
        let fake = Self { server, replies };
        fake.publish();
        fake
    }

    /// Replaces every reply for `path`.
    pub(crate) fn reply(&self, path: &str, status: &str, headers: &str, body: &[u8]) {
        let reply = (status.to_owned(), headers.to_owned(), body.to_vec());
        self.replies
            .lock()
            .unwrap()
            .insert(path.to_owned(), VecDeque::from([reply]));
    }

    /// Adds a reply for `path`, used once the earlier ones are used up.
    fn then(&self, path: &str, status: &str, headers: &str, body: &[u8]) {
        let reply = (status.to_owned(), headers.to_owned(), body.to_vec());
        let mut replies = self.replies.lock().unwrap();
        replies.entry(path.to_owned()).or_default().push_back(reply);
    }

    pub(crate) fn json(&self, path: &str, value: &Value) {
        self.reply(
            path,
            "200 OK",
            "Content-Type: application/json\r\n",
            value.to_string().as_bytes(),
        );
    }

    /// Puts a file on the file server and describes it as Modrinth does.
    fn file(&self, name: &str, data: &[u8]) -> Value {
        let target = format!("cdn.modrinth.com/data/{name}");
        self.reply(&target, "200 OK", "", data);
        json!({
            "hashes": { "sha1": sha(Algorithm::Sha1, data), "sha512": sha(Algorithm::Sha512, data) },
            "url": self.server.url(&target),
            "filename": name,
            "primary": true,
            "size": data.len(),
            "file_type": null,
        })
    }

    pub(crate) fn modrinth(&self) -> Modrinth {
        let clock = Arc::new(FakeClock::default());
        Modrinth::with_api(client(), clock, self.server.url("api.modrinth.com/"))
    }

    fn publish(&self) {
        let mut projects = Vec::new();
        let mut all_versions = Vec::new();
        let mut add = |id: &str, slug: &str, title: &str, kind: &str, versions: Vec<Value>| {
            let project = json!({
                "id": id, "slug": slug, "project_type": kind, "title": title,
                "description": "", "body": "", "categories": [], "loaders": [],
                "game_versions": [], "icon_url": null, "downloads": 1, "updated": "",
            });
            self.json(&format!("api.modrinth.com/v2/project/{id}"), &project);
            self.json(&format!("api.modrinth.com/v2/project/{slug}"), &project);
            self.json(
                &format!("api.modrinth.com/v2/project/{id}/version"),
                &json!(versions),
            );
            for version in &versions {
                self.json(
                    &format!(
                        "api.modrinth.com/v2/version/{}",
                        version["id"].as_str().unwrap()
                    ),
                    version,
                );
            }
            projects.push(project);
            all_versions.extend(versions);
        };
        let v = |fake: &Self,
                 id: &str,
                 project: &str,
                 slug: &str,
                 number: &str,
                 kind: &str,
                 loaders: Value,
                 games: Value,
                 date: &str,
                 deps: Value| {
            let name = format!("{slug}-{number}.jar");
            json!({
                "id": id, "project_id": project, "name": format!("{slug} {number}"),
                "version_number": number, "version_type": kind, "loaders": loaders,
                "game_versions": games, "dependencies": deps,
                "files": [fake.file(&name, format!("{slug} {number}").as_bytes())],
                "date_published": date, "status": "listed", "featured": false,
            })
        };
        let none = json!([]);
        let fabric = json!(["fabric"]);
        let game = json!(["1.21.4"]);
        add(
            SODIUM,
            "sodium",
            "Sodium",
            "mod",
            vec![
                v(
                    self,
                    "sodium01",
                    SODIUM,
                    "sodium",
                    "0.1",
                    "release",
                    fabric.clone(),
                    game.clone(),
                    "2025-01-01T00:00:00.000000Z",
                    none.clone(),
                ),
                v(
                    self,
                    "sodium02",
                    SODIUM,
                    "sodium",
                    "0.2",
                    "release",
                    json!(["fabric", "quilt"]),
                    game.clone(),
                    "2025-03-01T00:00:00.000000Z",
                    none.clone(),
                ),
                v(
                    self,
                    "sodium03",
                    SODIUM,
                    "sodium",
                    "0.3",
                    "beta",
                    fabric.clone(),
                    game.clone(),
                    "2025-04-01T00:00:00.000000Z",
                    none.clone(),
                ),
                v(
                    self,
                    "sodium00",
                    SODIUM,
                    "sodium",
                    "0.0",
                    "release",
                    fabric.clone(),
                    json!(["1.20.1"]),
                    "2025-05-01T00:00:00.000000Z",
                    none.clone(),
                ),
            ],
        );
        let iris_deps = json!([
            { "version_id": "sodium01", "project_id": SODIUM, "file_name": null, "dependency_type": "required" },
            { "version_id": null, "project_id": MODMENU, "file_name": null, "dependency_type": "optional" },
            { "version_id": null, "project_id": OPTIFABRIC, "file_name": null, "dependency_type": "incompatible" },
            { "version_id": null, "project_id": "ZZZZZZZZ", "file_name": null, "dependency_type": "embedded" },
            { "version_id": null, "project_id": null, "file_name": "x.jar", "dependency_type": "required" },
            { "version_id": null, "project_id": "YYYYYYYY", "file_name": null, "dependency_type": "something-new" },
        ]);
        add(
            IRIS,
            "iris",
            "Iris",
            "mod",
            vec![v(
                self,
                "iris0001",
                IRIS,
                "iris",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                iris_deps,
            )],
        );
        add(
            MODMENU,
            "modmenu",
            "Mod Menu",
            "mod",
            vec![v(
                self,
                "modmenu1",
                MODMENU,
                "modmenu",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                none.clone(),
            )],
        );
        add(
            OPTIFABRIC,
            "optifabric",
            "OptiFabric",
            "mod",
            vec![v(
                self,
                "optifab1",
                OPTIFABRIC,
                "optifabric",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                none.clone(),
            )],
        );
        let requires = |project: &str| json!([{ "version_id": null, "project_id": project, "file_name": null, "dependency_type": "required" }]);
        add(
            LIB_A,
            "lib-a",
            "Library A",
            "mod",
            vec![v(
                self,
                "libaaaa1",
                LIB_A,
                "lib-a",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                requires(LIB_B),
            )],
        );
        add(
            LIB_B,
            "lib-b",
            "Library B",
            "mod",
            vec![v(
                self,
                "libbbbb1",
                LIB_B,
                "lib-b",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                requires(LIB_A),
            )],
        );
        add(PACK, "pack", "A Pack", "resourcepack", vec![]);
        let pinned_old = json!([{ "version_id": "sodium00", "project_id": SODIUM, "file_name": null, "dependency_type": "required" }]);
        add(
            OLD_IRIS,
            "old-iris",
            "Old Iris",
            "mod",
            vec![v(
                self,
                "oldiris1",
                OLD_IRIS,
                "old-iris",
                "1.0",
                "release",
                fabric.clone(),
                game.clone(),
                "2025-02-01T00:00:00.000000Z",
                pinned_old,
            )],
        );
        self.json("api.modrinth.com/v2/projects", &json!(projects));
        self.json("api.modrinth.com/v2/versions", &json!(all_versions));
    }

    /// Changes one version of a project.
    fn edit_version(&self, project: &str, version: &str, edit: impl FnOnce(&mut Value)) {
        let path = format!("api.modrinth.com/v2/project/{project}/version");
        let mut replies = self.replies.lock().unwrap();
        let reply = replies.get_mut(&path).unwrap().front_mut().unwrap();
        let mut versions: Value = serde_json::from_slice(&reply.2).unwrap();
        let found = versions.as_array_mut().unwrap().iter_mut();
        let found = found.into_iter().find(|v| v["id"] == version).unwrap();
        edit(found);
        reply.2 = versions.to_string().into_bytes();
    }

    pub(crate) fn banned_hosts_untouched(&self) {
        for seen in self.server.seen() {
            let host = seen.split('/').next().unwrap();
            assert!(
                !matches!(host, "launcher-meta.modrinth.com" | "mc-heads.net"),
                "{seen}"
            );
            for banned in ["analytics", "surveys", "appCriticalAnnouncement"] {
                assert!(!seen.contains(banned), "{seen}");
            }
        }
    }
}

pub(crate) fn client() -> Client {
    Client::for_tests(&HOSTS)
}

pub(crate) fn setup(
    dir: &TestDir,
    loader: Option<LoaderKind>,
    minecraft: &str,
) -> (Instances, Instance) {
    let clock = Arc::new(FakeClock::default());
    let instances = Instances::open(&dir.path().join("instances"), Os::Linux, clock).unwrap();
    let instance = instances.create("Test", minecraft).unwrap();
    let loader = loader.map(|kind| Loader {
        kind,
        version: "0.16.9".to_owned(),
    });
    let (instance, conflicts) = instances.set_loader(instance.id(), loader).unwrap();
    assert!(conflicts.is_empty());
    (instances, instance)
}

fn install(instances: &Instances, instance: &Instance, files: Vec<ModFile>) -> Result<()> {
    let target = Target::of(&instance.settings)?;
    run(content::install_files(
        &client(),
        instances,
        instance,
        &target,
        files,
        |_| {},
    ))
}

fn plan(fake: &FakeModrinth, instance: &Instance, project: &str) -> Result<InstallPlan> {
    run(fake.modrinth().plan_install(instance, project, None))
}

fn names(files: &[ModFile]) -> Vec<&str> {
    files.iter().map(|file| file.file_name.as_str()).collect()
}

fn on_disk(instance: &Instance) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(instance.mods_dir()) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

#[test]
fn search_sends_the_filters_and_reads_the_results() {
    let fake = FakeModrinth::new();
    let hit = json!({
        "project_id": SODIUM, "project_type": "mod", "slug": "sodium", "author": "someone",
        "title": "Sodium", "description": "Fast", "categories": ["fabric"], "versions": ["1.21.4"],
        "downloads": 5, "follows": 1, "icon_url": null, "date_modified": "2026-01-01",
        "gallery": [], "license": "x",
    });
    fake.json(
        "api.modrinth.com/v2/search",
        &json!({ "hits": [hit], "offset": 0, "limit": 20, "total_hits": 1 }),
    );
    let search = Search {
        query: "sod ium&limit=1000".to_owned(),
        project_type: Some("mod".to_owned()),
        game_version: Some("1.21.4".to_owned()),
        loaders: vec!["fabric".to_owned(), "quilt".to_owned()],
        categories: vec!["optimization".to_owned()],
        sort: Sort::Downloads,
        ..Search::default()
    };
    let page = run(fake.modrinth().search(&search)).unwrap();
    assert_eq!((page.total_hits, &*page.hits[0].slug), (1, "sodium"));

    let request = &fake.server.requests()[0];
    let url = Url::parse(&format!("http://{}", request.target)).unwrap();
    assert_eq!(url.path(), "/v2/search");
    let pairs: HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs["query"], "sod ium&limit=1000");
    assert_eq!(pairs["index"], "downloads");
    assert_eq!(pairs["limit"], "20");
    assert_eq!(
        pairs["facets"],
        r#"[["project_type:mod"],["versions:1.21.4"],["categories:fabric","categories:quilt"],["categories:optimization"]]"#
    );
    let page = Search {
        limit: 1000,
        ..Search::default()
    };
    let pairs: HashMap<_, _> = page.query_pairs().into_iter().collect();
    assert_eq!(pairs["limit"], "100");
    assert!(!pairs.contains_key("facets"));
}

fn versions(json: Value) -> Vec<ProjectVersion> {
    serde_json::from_value(json).unwrap()
}

fn version(id: &str, kind: &str, loaders: &[&str], games: &[&str], date: &str) -> Value {
    json!({
        "id": id, "project_id": "p", "name": id, "version_number": id, "version_type": kind,
        "loaders": loaders, "game_versions": games, "dependencies": [], "files": [],
        "date_published": date,
    })
}

#[test]
fn the_best_compatible_version_is_picked() {
    let fabric = Target {
        minecraft: "1.21.4".to_owned(),
        loader: LoaderKind::Fabric,
    };
    let quilt = Target {
        loader: LoaderKind::Quilt,
        ..fabric.clone()
    };
    let list = versions(json!([
        version(
            "beta",
            "beta",
            &["fabric"],
            &["1.21.4"],
            "2025-09-01T00:00:00Z"
        ),
        version(
            "other-game",
            "release",
            &["fabric"],
            &["1.21.3"],
            "2025-08-01T00:00:00Z"
        ),
        version(
            "forge",
            "release",
            &["forge"],
            &["1.21.4"],
            "2025-08-01T00:00:00Z"
        ),
        version(
            "new-fabric",
            "release",
            &["fabric"],
            &["1.21.4"],
            "2025-07-01T00:00:00.123456Z"
        ),
        version(
            "new-quilt",
            "release",
            &["quilt"],
            &["1.21.4"],
            "2025-07-01T00:00:00Z"
        ),
        version(
            "old",
            "release",
            &["fabric", "quilt"],
            &["1.21.4", "1.21.3"],
            "2025-01-01T00:00:00Z"
        ),
    ]));
    let picked =
        |target: &Target, list: &[ProjectVersion]| pick(list, target).map(|v| v.id.clone());
    assert_eq!(picked(&fabric, &list).as_deref(), Some("new-fabric"));
    // Quilt runs both, and prefers its own build when they are as new.
    assert_eq!(picked(&quilt, &list).as_deref(), Some("new-quilt"));
    let betas = versions(json!([
        version(
            "alpha",
            "alpha",
            &["fabric"],
            &["1.21.4"],
            "2025-09-01T00:00:00Z"
        ),
        version(
            "beta",
            "beta",
            &["fabric"],
            &["1.21.4"],
            "2025-01-01T00:00:00Z"
        ),
    ]));
    assert_eq!(picked(&fabric, &betas).as_deref(), Some("beta"));
    let none = versions(json!([version(
        "forge",
        "release",
        &["forge"],
        &["1.21.4"],
        "2025-01-01T00:00:00Z"
    )]));
    assert_eq!(picked(&fabric, &none), None);
    assert_eq!(picked(&quilt, &none), None);
}

#[test]
fn a_mod_comes_with_its_required_dependencies_and_suggests_optional_ones() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let plan = plan(&fake, &instance, "iris").unwrap();
    // The pinned Sodium, not the newest one.
    assert_eq!(names(&plan.files), ["iris-1.0.jar", "sodium-0.1.jar"]);
    assert_eq!(
        plan.files.iter().map(|f| f.requested).collect::<Vec<_>>(),
        [true, false]
    );
    assert_eq!(plan.files[0].title, "Iris");
    assert_eq!(
        plan.optional,
        [Suggestion {
            project_id: MODMENU.to_owned(),
            title: "Mod Menu".to_owned(),
        }]
    );
    install(&instances, &instance, plan.files).unwrap();
    assert_eq!(on_disk(&instance), ["iris-1.0.jar", "sodium-0.1.jar"]);
    let listed = content::list(&instance).unwrap();
    let records: Vec<_> = listed
        .iter()
        .map(|m| m.origin.record().unwrap().clone())
        .collect();
    assert_eq!(records[0].project_id, IRIS);
    assert_eq!(records[1].version_id, "sodium01");
    assert_eq!(records[1].sha1, sha(Algorithm::Sha1, b"sodium 0.1"));
    assert!(records[0].requested && !records[1].requested);

    // Installed again: Iris replaces itself, and Sodium is already there.
    let again = run(fake
        .modrinth()
        .plan_install(&instance, IRIS, Some("iris0001")))
    .unwrap();
    assert_eq!(names(&again.files), ["iris-1.0.jar"]);
    assert_eq!(again.files[0].replaces.as_deref(), Some("iris-1.0.jar"));
    install(&instances, &instance, again.files).unwrap();
    assert_eq!(on_disk(&instance), ["iris-1.0.jar", "sodium-0.1.jar"]);
    fake.banned_hosts_untouched();
}

#[test]
fn a_pinned_dependency_that_does_not_fit_is_replaced_by_the_best_that_does() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (_, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let plan = plan(&fake, &instance, "old-iris").unwrap();
    assert_eq!(names(&plan.files), ["old-iris-1.0.jar", "sodium-0.2.jar"]);
}

#[test]
fn incompatible_mods_and_cycles_and_other_project_types() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let cycle = plan(&fake, &instance, LIB_A).unwrap();
    assert_eq!(names(&cycle.files), ["lib-a-1.0.jar", "lib-b-1.0.jar"]);

    let optifabric = plan(&fake, &instance, OPTIFABRIC).unwrap();
    install(&instances, &instance, optifabric.files).unwrap();
    let error = plan(&fake, &instance, IRIS).unwrap_err();
    assert_eq!(
        error.to_string(),
        r#""Iris" cannot be installed together with "OptiFabric""#
    );

    let error = plan(&fake, &instance, PACK).unwrap_err();
    assert!(
        matches!(error, Error::NotAMod(ref kind) if kind == "resourcepack"),
        "{error}"
    );
}

#[test]
fn nothing_compatible_is_reported_clearly() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (_, instance) = setup(&dir, Some(LoaderKind::Quilt), "1.19");
    let error = plan(&fake, &instance, "sodium").unwrap_err();
    assert_eq!(
        error.to_string(),
        r#"no version of "Sodium" works with Minecraft 1.19 and Quilt"#
    );
    let error = run(fake
        .modrinth()
        .plan_install(&instance, SODIUM, Some("sodium02")))
    .unwrap_err();
    assert!(
        matches!(error, Error::NoCompatibleVersion { .. }),
        "{error}"
    );

    let dir = TestDir::new();
    let (_, vanilla) = setup(&dir, None, "1.21.4");
    assert!(matches!(
        plan(&fake, &vanilla, "sodium"),
        Err(Error::NoLoader)
    ));
}

#[test]
fn hostile_names_hosts_and_hashes_from_the_api_are_refused() {
    type Edit = fn(&mut Value, &FakeModrinth);
    let cases: [(&str, Edit); 7] = [
        ("traversal", |v, _| {
            v["files"][0]["filename"] = "../../evil.jar".into()
        }),
        ("device name", |v, _| {
            v["files"][0]["filename"] = "CON.jar".into()
        }),
        ("not a jar", |v, _| {
            v["files"][0]["filename"] = "evil.exe".into()
        }),
        ("banned host", |v, fake| {
            v["files"][0]["url"] = fake.server.url("launcher-meta.modrinth.com/x.jar").into()
        }),
        ("loader host", |v, fake| {
            v["files"][0]["url"] = fake.server.url("maven.fabricmc.net/x.jar").into()
        }),
        ("no SHA-512", |v, _| {
            v["files"][0]["hashes"] = json!({ "sha1": "a".repeat(40) })
        }),
        ("too large", |v, _| {
            v["files"][0]["size"] = json!(1u64 << 40)
        }),
    ];
    for (what, edit) in cases {
        let (fake, dir) = (FakeModrinth::new(), TestDir::new());
        let (_, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
        fake.edit_version(SODIUM, "sodium02", |v| edit(v, &fake));
        assert!(plan(&fake, &instance, SODIUM).is_err(), "{what}");
        assert!(on_disk(&instance).is_empty(), "{what}");
        let seen = fake.server.seen();
        assert!(
            seen.iter()
                .all(|seen| seen.starts_with("api.modrinth.com/")),
            "{what}: {seen:?}"
        );
    }
    // A plan edited afterwards, for example in the task history, is checked again.
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let mut files = plan(&fake, &instance, SODIUM).unwrap().files;
    files[0].file_name = "..\\evil.jar".to_owned();
    let error = install(&instances, &instance, files).unwrap_err();
    assert!(matches!(error, Error::InvalidFileName(_)), "{error}");
    fake.banned_hosts_untouched();
}

#[test]
fn a_name_taken_by_another_file_is_refused_whatever_its_case() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    fs::create_dir_all(instance.mods_dir()).unwrap();
    fs::write(
        instance.mods_dir().join("SODIUM-0.2.JAR.disabled"),
        b"by hand",
    )
    .unwrap();
    let files = plan(&fake, &instance, SODIUM).unwrap().files;
    let error = install(&instances, &instance, files).unwrap_err();
    assert!(matches!(error, Error::NameTaken(_)), "{error}");
    assert_eq!(
        fs::read(instance.mods_dir().join("SODIUM-0.2.JAR.disabled")).unwrap(),
        b"by hand"
    );
}

#[test]
fn a_download_that_does_not_match_its_hash_leaves_nothing() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let files = plan(&fake, &instance, MODMENU).unwrap().files;
    fake.reply(
        "cdn.modrinth.com/data/modmenu-1.0.jar",
        "200 OK",
        "",
        b"modmenu 6.6",
    );
    let error = install(&instances, &instance, files).unwrap_err();
    assert!(matches!(error, Error::HashMismatch { .. }), "{error}");
    assert!(on_disk(&instance).is_empty());
    assert!(content::list(&instance).unwrap().is_empty());
}

#[test]
fn oversized_answers_are_refused() {
    let fake = FakeModrinth::new();
    fake.reply(
        "api.modrinth.com/v2/search",
        "200 OK",
        "",
        &vec![b' '; MAX_RESPONSE + 1],
    );
    let error = run(fake.modrinth().search(&Search::default())).unwrap_err();
    assert!(matches!(error, Error::TooLarge { .. }), "{error}");
    // A file larger than Modrinth said.
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let files = plan(&fake, &instance, MODMENU).unwrap().files;
    fake.reply(
        "cdn.modrinth.com/data/modmenu-1.0.jar",
        "200 OK",
        "",
        &[b'x'; 1000],
    );
    let error = install(&instances, &instance, files).unwrap_err();
    assert!(matches!(error, Error::TooLarge { .. }), "{error}");
}

#[test]
fn redirects_to_banned_hosts_and_paths_are_refused() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let files = plan(&fake, &instance, MODMENU).unwrap().files;
    for (host, target) in [
        ("mc-heads.net", "mc-heads.net/x.jar"),
        (
            "launcher-meta.modrinth.com",
            "launcher-meta.modrinth.com/x.jar",
        ),
        // On the allowlist for loaders, but not for mods.
        ("maven.fabricmc.net", "maven.fabricmc.net/x.jar"),
    ] {
        let location = format!("Location: {}\r\n", fake.server.url(target));
        fake.reply(
            "cdn.modrinth.com/data/modmenu-1.0.jar",
            "302 Found",
            &location,
            b"",
        );
        let error = install(&instances, &instance, files.clone()).unwrap_err();
        assert!(
            matches!(error, Error::HostRefused(ref refused) if refused == host),
            "{error}"
        );
    }
    assert!(
        !fake
            .server
            .seen()
            .iter()
            .any(|seen| seen.starts_with("maven."))
    );

    let modrinth = fake.modrinth();
    for target in [
        "api.modrinth.com/analytics/event",
        "api.modrinth.com/v2/surveys",
        "api.modrinth.com/appCriticalAnnouncement.json",
        "api.modrinth.com/v2/project/../../analytics",
    ] {
        let location = format!("Location: {}\r\n", fake.server.url(target));
        fake.reply(
            &format!("api.modrinth.com/v2/project/{SODIUM}"),
            "301 Moved",
            &location,
            b"",
        );
        let error = run(modrinth.project(SODIUM)).unwrap_err();
        assert!(matches!(error, Error::PathRefused(_)), "{target}: {error}");
    }
    let location = format!(
        "Location: {}\r\n",
        fake.server.url("launcher-meta.modrinth.com/v2/project/x")
    );
    fake.reply(
        &format!("api.modrinth.com/v2/project/{SODIUM}"),
        "302 Found",
        &location,
        b"",
    );
    assert!(matches!(
        run(modrinth.project(SODIUM)),
        Err(Error::HostRefused(_))
    ));
    // A POST is never sent on to another address, even an allowed one.
    let location = format!(
        "Location: {}\r\n",
        fake.server.url("api.modrinth.com/v2/search")
    );
    fake.reply(
        "api.modrinth.com/v2/version_files/update",
        "307 Temporary Redirect",
        &location,
        b"",
    );
    let target = Target {
        minecraft: "1.21.4".to_owned(),
        loader: LoaderKind::Fabric,
    };
    let error = run(modrinth.latest_for_hashes(&["a".repeat(40)], &target)).unwrap_err();
    assert!(
        matches!(error, Error::HttpStatus { status: 307, .. }),
        "{error}"
    );
    assert!(
        !fake
            .server
            .seen()
            .iter()
            .any(|seen| seen.contains("/v2/search"))
    );
    fake.banned_hosts_untouched();
}

#[test]
fn the_banned_modrinth_paths_are_never_requested() {
    let fake = FakeModrinth::new();
    let client = client();
    for path in [
        "analytics/event",
        "v2/analytics",
        "v2/surveys",
        "appCriticalAnnouncement.json",
        "v2/project/%2e%2e/%2e%2e/analytics",
        "v2/project/.%2E/.%2e/surveys",
        "v2/search/../../appCriticalAnnouncement.json",
        "v2/project/%2fanalytics",
    ] {
        let url = fake.server.url(&format!("api.modrinth.com/{path}"));
        for body in [None, Some(b"{}".to_vec())] {
            let error = run(client.api(Profile::Modrinth, &url, body, 1000)).unwrap_err();
            assert!(matches!(error, Error::PathRefused(_)), "{path}: {error}");
        }
    }
    // IDs from outside are checked before any address is built.
    let modrinth = fake.modrinth();
    for id in [
        "../analytics",
        "a/b",
        "%2e%2e",
        "",
        "a?b",
        "a#b",
        &"a".repeat(65),
    ] {
        let error = run(modrinth.project(id)).unwrap_err();
        assert!(matches!(error, Error::InvalidId(_)), "{id}: {error}");
        assert!(
            run(modrinth.versions_by_id(&[id.to_owned()])).is_err(),
            "{id}"
        );
    }
    assert!(fake.server.seen().is_empty(), "{:?}", fake.server.seen());
}

#[test]
fn rate_limits_and_server_errors_are_retried_with_a_limit() {
    let fake = FakeModrinth::new();
    let modrinth = fake.modrinth();
    let path = format!("api.modrinth.com/v2/project/{SODIUM}");
    let project = fake.server.requests().len();
    fake.reply(&path, "429 Too Many Requests", "Retry-After: 0\r\n", b"");
    fake.then(&path, "200 OK", "", br#"{"id":"AAAAAAAA","slug":"sodium","project_type":"mod","title":"Sodium","description":""}"#);
    assert_eq!(run(modrinth.project(SODIUM)).unwrap().title, "Sodium");
    assert_eq!(fake.server.requests().len() - project, 2);

    let seen = fake.server.seen().len();
    fake.reply(&path, "503 Service Unavailable", "", b"");
    let error = run(modrinth.project(SODIUM)).unwrap_err();
    assert!(
        matches!(error, Error::HttpStatus { status: 503, .. }),
        "{error}"
    );
    assert_eq!(fake.server.seen().len() - seen, MAX_ATTEMPTS as usize);

    let seen = fake.server.seen().len();
    fake.reply(&path, "404 Not Found", "", b"");
    assert!(run(modrinth.project(SODIUM)).is_err());
    assert_eq!(fake.server.seen().len() - seen, 1);

    // Modrinth says no requests are left.
    let headers = "X-Ratelimit-Limit: 300\r\nX-Ratelimit-Remaining: 0\r\nX-Ratelimit-Reset: 7\r\n";
    fake.reply(
        &path,
        "200 OK",
        headers,
        br#"{"id":"AAAAAAAA","slug":"s","project_type":"mod","title":"S","description":""}"#,
    );
    run(modrinth.project(SODIUM)).unwrap();
    assert!(modrinth.limiter.reserve() > Duration::from_secs(6));
}

fn hashes_sent(fake: &FakeModrinth) -> Vec<Value> {
    let requests = fake.server.requests();
    let posts = requests.iter().filter(|request| request.method == "POST");
    posts
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

#[test]
fn update_checks_send_only_the_hashes_of_unchanged_modrinth_files_by_default() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    let modrinth = fake.modrinth();
    let sodium = run(modrinth.plan_install(&instance, SODIUM, Some("sodium01"))).unwrap();
    let modmenu = plan(&fake, &instance, MODMENU).unwrap();
    install(
        &instances,
        &instance,
        [sodium.files, modmenu.files].concat(),
    )
    .unwrap();
    let mods = instance.mods_dir();
    // Changed since, with the same size, and one added by hand.
    fs::write(mods.join("modmenu-1.0.jar"), b"modmenu 9.9").unwrap();
    fs::write(mods.join("hand.jar"), b"by hand").unwrap();

    let sodium_hash = sha(Algorithm::Sha1, b"sodium 0.1");
    let newer = fake.server.requests().len();
    let sodium02 = {
        let replies = fake.replies.lock().unwrap();
        let body = &replies[&format!("api.modrinth.com/v2/project/{SODIUM}/version")][0].2;
        let versions: Vec<Value> = serde_json::from_slice(body).unwrap();
        versions
            .into_iter()
            .find(|v| v["id"] == "sodium02")
            .unwrap()
    };
    let mut answer = serde_json::Map::new();
    answer.insert(sodium_hash.clone(), sodium02);
    fake.json(
        "api.modrinth.com/v2/version_files/update",
        &Value::Object(answer),
    );

    let updates = run(modrinth.check_updates(&instance, false)).unwrap();
    let requests = fake.server.requests()[newer..].to_vec();
    let post = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert_eq!(post.target, "api.modrinth.com/v2/version_files/update");
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(
        body,
        json!({ "hashes": [sodium_hash], "algorithm": "sha1", "loaders": ["fabric"], "game_versions": ["1.21.4"] })
    );
    let headers: HashSet<&str> = post.headers.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        headers,
        HashSet::from([
            "accept",
            "content-length",
            "content-type",
            "host",
            "user-agent"
        ])
    );
    let agent = post
        .headers
        .iter()
        .find(|(name, _)| name == "user-agent")
        .unwrap();
    assert_eq!(agent.1, concat!("Obscure/", env!("CARGO_PKG_VERSION")));
    assert_eq!(updates.len(), 1);
    assert_eq!(
        (&*updates[0].current, &*updates[0].file.file_name),
        ("sodium-0.1.jar", "sodium-0.2.jar")
    );

    // Only when asked: the hashes of files added by hand or changed.
    let before = hashes_sent(&fake).len();
    run(modrinth.check_updates(&instance, true)).unwrap();
    let sent = &hashes_sent(&fake)[before];
    let expected = [b"by hand".as_slice(), b"modmenu 9.9", b"sodium 0.1"]
        .map(|data| sha(Algorithm::Sha1, data));
    assert_eq!(sent["hashes"], json!(expected));

    // A disabled mod stays disabled when it is updated.
    content::set_enabled(&instances, instance.id(), "sodium-0.1.jar", false).unwrap();
    let updates = run(modrinth.check_updates(&instance, false)).unwrap();
    assert_eq!(updates[0].current, "sodium-0.1.jar.disabled");
    install(&instances, &instance, vec![updates[0].file.clone()]).unwrap();
    let on_disk = on_disk(&instance);
    assert!(
        on_disk.contains(&"sodium-0.2.jar.disabled".to_owned()),
        "{on_disk:?}"
    );
    assert!(
        !on_disk.iter().any(|name| name.starts_with("sodium-0.1")),
        "{on_disk:?}"
    );
    let sodium = content::list(&instance)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "sodium-0.2.jar")
        .unwrap();
    assert!(!sodium.enabled);
    let record = sodium.origin.record().unwrap();
    assert_eq!((&*record.version_id, record.requested), ("sodium02", true));
    fake.banned_hosts_untouched();
}

#[test]
fn an_update_check_with_nothing_to_check_sends_nothing() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (_, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    fs::create_dir_all(instance.mods_dir()).unwrap();
    fs::write(instance.mods_dir().join("hand.jar"), b"by hand").unwrap();
    assert!(
        run(fake.modrinth().check_updates(&instance, false))
            .unwrap()
            .is_empty()
    );
    assert!(fake.server.seen().is_empty());
}

#[test]
fn mods_install_as_tasks_and_the_instance_guard_applies() {
    let (fake, dir) = (FakeModrinth::new(), TestDir::new());
    let (instances, instance) = setup(&dir, Some(LoaderKind::Fabric), "1.21.4");
    fs::create_dir_all(instance.mods_dir()).unwrap();
    fs::write(instance.mods_dir().join("hand.jar"), b"by hand").unwrap();
    let plan = plan(&fake, &instance, IRIS).unwrap();
    let jobs = Jobs::new(
        client(),
        &dir.path().join("game"),
        ALL[0],
        instances.clone(),
    )
    .unwrap();
    let clock = Arc::new(FakeClock::default());
    run(async {
        let queue = Queue::new(
            jobs,
            dir.path().join("tasks.json"),
            clock,
            Handle::current(),
            |_| {},
        );
        let id = queue
            .submit(Job::InstallMods {
                instance: instance.id().clone(),
                target: plan.target.clone(),
                files: plan.files.clone(),
            })
            .unwrap();
        // Queued, so changes to the mods are refused until it is done.
        let busy = content::set_enabled(&instances, instance.id(), "hand.jar", false);
        assert!(matches!(busy, Err(Error::InstanceBusy)));
        assert!(matches!(
            content::remove(&instances, instance.id(), "hand.jar"),
            Err(Error::InstanceBusy)
        ));
        let loader = instances.set_loader(instance.id(), None);
        assert!(matches!(loader, Err(Error::InstanceBusy)));
        queue.wait_idle().await;
        let task = queue
            .tasks()
            .into_iter()
            .find(|task| task.id == id)
            .unwrap();
        assert_eq!(task.state, TaskState::Done, "{:?}", task.error);
        let progress = task.progress.unwrap();
        assert_eq!((progress.files, progress.total_files), (2, 2));

        // A plan made before the loader changed is refused.
        instances
            .set_loader(
                instance.id(),
                Some(Loader {
                    kind: LoaderKind::Quilt,
                    version: "0.27.1".to_owned(),
                }),
            )
            .unwrap();
        let stale = Job::UpdateMods {
            instance: instance.id().clone(),
            target: plan.target.clone(),
            files: plan.files.clone(),
        };
        let id = queue.submit(stale).unwrap();
        queue.wait_idle().await;
        let task = queue
            .tasks()
            .into_iter()
            .find(|task| task.id == id)
            .unwrap();
        assert_eq!(task.state, TaskState::Failed);
        assert_eq!(
            task.error.as_deref(),
            Some(Error::InstanceChanged.to_string().as_str())
        );

        // A file name that could never come from a plan is refused at once.
        let mut files = plan.files.clone();
        files[0].file_name = "../x.jar".to_owned();
        let job = Job::InstallMods {
            instance: instance.id().clone(),
            target: plan.target.clone(),
            files,
        };
        assert!(matches!(queue.submit(job), Err(Error::InvalidFileName(_))));
    });
    content::set_enabled(&instances, instance.id(), "hand.jar", false).unwrap();
    assert_eq!(
        on_disk(&instance),
        ["hand.jar.disabled", "iris-1.0.jar", "sodium-0.1.jar"]
    );
}
