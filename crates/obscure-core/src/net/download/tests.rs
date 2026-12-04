// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! These run against a server on this computer. Nothing is sent to the internet.

use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::*;
use crate::hash::Algorithm;
use crate::net::client::MAX_PARALLEL;
use crate::testing::TestDir;

const ALLOWED: &str = "cdn.modrinth.com";
const ALSO_ALLOWED: &str = "api.modrinth.com";
const MODPACK_ONLY: &str = "github.com";
const BANNED: &str = "mc-heads.net";

/// Answers for every test host and records who was asked for what.
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// `respond` gets "host/path", how often that was asked before, and the connection.
    fn start(respond: impl Fn(&str, usize, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (respond, log) = (Arc::new(respond), seen.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (respond, log) = (respond.clone(), log.clone());
                thread::spawn(move || {
                    let mut stream = stream.unwrap();
                    let Some(target) = read_target(&stream) else {
                        return;
                    };
                    let before = {
                        let mut log = log.lock().unwrap();
                        log.push(target.clone());
                        log.iter().filter(|seen| **seen == target).count() - 1
                    };
                    respond(&target, before, &mut stream);
                });
            }
        });
        Self { port, seen }
    }

    fn url(&self, target: &str) -> String {
        let (host, path) = target.split_once('/').unwrap();
        format!("http://{host}:{}/{path}", self.port)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn read_target(stream: &TcpStream) -> Option<String> {
    let mut lines = BufReader::new(stream).lines().map_while(io::Result::ok);
    let path = lines.next()?.split(' ').nth(1)?.to_owned();
    let mut host = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("host") {
            host = value.trim().split(':').next().map(str::to_owned);
        }
    }
    Some(host? + &path)
}

fn send(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {length}\r\n{headers}\r\n"
    );
    let _ = stream.write_all(&[head.as_bytes(), body].concat());
}

fn redirect(stream: &mut TcpStream, target: &str) {
    let (host, path) = target.split_once('/').unwrap();
    let port = stream.local_addr().unwrap().port();
    let location = format!("Location: http://{host}:{port}/{path}\r\n");
    send(stream, "302 Found", &location, b"");
}

fn sha1(data: &[u8]) -> Checksum {
    let mut hasher = Hasher::new(Algorithm::Sha1);
    hasher.update(data);
    hasher.finish()
}

fn file(server: &Server, target: &str, dir: &TestDir, name: &str, body: &[u8]) -> Download {
    Download {
        url: server.url(target),
        dest: dir.path().join(name),
        checksum: sha1(body),
        size: None,
    }
}

fn run<T>(future: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

fn download(profile: Profile, files: Vec<Download>) -> Result<()> {
    let client = Client::for_tests(&[ALLOWED, ALSO_ALLOWED, MODPACK_ONLY, BANNED]);
    run(client.download_all(profile, files, |_| {}))
}

fn is_empty(dir: &TestDir) -> bool {
    fs::read_dir(dir.path()).unwrap().next().is_none()
}

#[test]
fn a_banned_host_is_never_contacted() {
    let dir = TestDir::new();
    let server = Server::start(|_, _, stream| send(stream, "200 OK", "", b"data"));
    for profile in [Profile::Default, Profile::ModpackInstall] {
        let head = file(&server, "mc-heads.net/head", &dir, "a", b"data");
        let result = download(profile, vec![head]);
        assert!(matches!(result, Err(Error::HostRefused(host)) if host == BANNED));
    }
    assert!(server.seen().is_empty());
    assert!(is_empty(&dir));
}

#[test]
fn a_redirect_from_an_allowed_host_to_a_banned_host_is_refused() {
    let dir = TestDir::new();
    // The banned host would deliver exactly the expected file.
    let server = Server::start(|target, _, stream| match target {
        "cdn.modrinth.com/start" => redirect(stream, "api.modrinth.com/next"),
        "api.modrinth.com/next" => redirect(stream, "mc-heads.net/file"),
        _ => send(stream, "200 OK", "", b"data"),
    });
    let start = file(&server, "cdn.modrinth.com/start", &dir, "a", b"data");
    let result = download(Profile::ModpackInstall, vec![start]);

    assert!(matches!(result, Err(Error::HostRefused(host)) if host == BANNED));
    // Two allowed hops were followed. The third was never sent.
    assert_eq!(
        server.seen(),
        ["cdn.modrinth.com/start", "api.modrinth.com/next"]
    );
    assert!(is_empty(&dir));
}

#[test]
fn a_redirect_to_github_needs_the_modpack_profile() {
    let dir = TestDir::new();
    let server = Server::start(|target, _, stream| match target {
        "cdn.modrinth.com/start" => redirect(stream, "github.com/file"),
        _ => send(stream, "200 OK", "", b"data"),
    });
    let start = || vec![file(&server, "cdn.modrinth.com/start", &dir, "a", b"data")];

    let result = download(Profile::Default, start());
    assert!(matches!(result, Err(Error::HostRefused(host)) if host == MODPACK_ONLY));
    assert!(is_empty(&dir));

    download(Profile::ModpackInstall, start()).unwrap();
    assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"data");
}

#[test]
fn endless_redirects_stop() {
    let dir = TestDir::new();
    let server = Server::start(|target, _, stream| redirect(stream, target));
    let start = file(&server, "cdn.modrinth.com/loop", &dir, "a", b"data");
    let result = download(Profile::Default, vec![start]);
    assert!(matches!(result, Err(Error::TooManyRedirects)));
}

#[test]
fn the_real_client_refuses_plain_http() {
    let client = Client::new().unwrap();
    let result = run(client.get(Profile::Default, "http://cdn.modrinth.com/"));
    assert!(matches!(result, Err(Error::HostRefused(_))));
}

#[test]
fn a_wrong_hash_is_retried_and_never_replaces_the_old_file() {
    let dir = TestDir::new();
    fs::write(dir.path().join("a"), b"old").unwrap();
    let server = Server::start(|_, _, stream| send(stream, "200 OK", "", b"tampered"));
    let result = download(
        Profile::Default,
        vec![file(&server, "cdn.modrinth.com/a", &dir, "a", b"data")],
    );

    assert!(matches!(result, Err(Error::HashMismatch { .. })));
    assert_eq!(server.seen().len(), MAX_ATTEMPTS as usize);
    assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"old");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn server_errors_and_cut_off_downloads_are_retried() {
    let dir = TestDir::new();
    let server = Server::start(|_, before, stream| match before {
        0 => send(stream, "503 Service Unavailable", "Retry-After: 0\r\n", b""),
        1 => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nda");
        }
        _ => send(stream, "200 OK", "", b"data"),
    });
    let a = file(&server, "cdn.modrinth.com/a", &dir, "a", b"data");
    download(Profile::Default, vec![a]).unwrap();
    assert_eq!(server.seen().len(), 3);
    assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"data");
}

#[test]
fn a_missing_file_is_not_retried() {
    let dir = TestDir::new();
    let server = Server::start(|_, _, stream| send(stream, "404 Not Found", "", b"secret"));
    let a = file(&server, "cdn.modrinth.com/a", &dir, "a", b"data");
    let result = download(Profile::Default, vec![a]);
    assert!(matches!(result, Err(Error::HttpStatus { status: 404, .. })));
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn a_file_larger_than_declared_is_stopped() {
    let dir = TestDir::new();
    let server = Server::start(|_, _, stream| send(stream, "200 OK", "", b"data"));
    let mut a = file(&server, "cdn.modrinth.com/a", &dir, "a", b"data");
    a.size = Some(3);
    let result = download(Profile::Default, vec![a]);
    assert!(matches!(result, Err(Error::TooLarge { limit: 3 })));
    assert!(is_empty(&dir));
}

#[test]
fn cancelling_leaves_nothing_behind() {
    let dir = TestDir::new();
    let server = Server::start(|_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nda");
        thread::sleep(Duration::from_secs(5));
    });
    let a = file(&server, "cdn.modrinth.com/a", &dir, "a", b"data");
    let client = Client::for_tests(&[ALLOWED]);
    run(async {
        let download = client.download_all(Profile::Default, vec![a], |_| {});
        let wait = Duration::from_millis(500);
        assert!(tokio::time::timeout(wait, download).await.is_err());
        // The half-written temporary file existed until now.
        assert!(!is_empty(&dir));
    });
    assert!(is_empty(&dir));
}

#[test]
fn downloads_run_in_parallel_up_to_the_limit_and_report_progress() {
    let dir = TestDir::new();
    let (active, most) = (AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
    let peak = most.clone();
    let server = Server::start(move |_, _, stream| {
        peak.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(20));
        active.fetch_sub(1, Ordering::SeqCst);
        send(stream, "200 OK", "", b"data");
    });
    let files = || {
        (0..40)
            .map(|n| Download {
                size: Some(4),
                ..file(&server, "cdn.modrinth.com/a", &dir, &n.to_string(), b"data")
            })
            .collect::<Vec<_>>()
    };
    let client = Client::for_tests(&[ALLOWED]);
    let reports = Arc::new(Mutex::new(Vec::new()));
    // The second round finds every file in place and downloads nothing.
    for _ in 0..2 {
        let log = reports.clone();
        let report = move |progress| log.lock().unwrap().push(progress);
        run(client.download_all(Profile::Default, files(), report)).unwrap();

        let done = Progress {
            files: 40,
            total_files: 40,
            bytes: 160,
            total_bytes: 160,
        };
        assert_eq!(reports.lock().unwrap().last(), Some(&done));
        assert_eq!(server.seen().len(), 40);
    }
    let most = most.load(Ordering::SeqCst);
    assert!((2..=MAX_PARALLEL).contains(&most), "{most}");
}

#[test]
fn two_different_files_for_one_name_are_refused() {
    let dir = TestDir::new();
    let server = Server::start(|_, _, stream| send(stream, "200 OK", "", b"data"));
    let a = file(&server, "cdn.modrinth.com/a", &dir, "Mod.jar", b"data");
    let b = file(&server, "cdn.modrinth.com/b", &dir, "mod.jar", b"other");
    let result = download(Profile::Default, vec![a.clone(), b]);
    assert!(matches!(result, Err(Error::UnsafePath(name)) if name == "mod.jar"));
    assert!(server.seen().is_empty());

    download(Profile::Default, vec![a.clone(), a]).unwrap();
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn requests_say_nothing_about_the_user() {
    let dir = TestDir::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let request = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let lines = BufReader::new(&stream).lines().map_while(io::Result::ok);
        let mut headers: Vec<_> = lines.skip(1).take_while(|line| !line.is_empty()).collect();
        send(&mut stream, "200 OK", "", b"data");
        headers.sort();
        headers
    });
    let a = Download {
        url: format!("http://{ALLOWED}:{port}/a"),
        dest: dir.path().join("a"),
        checksum: sha1(b"data"),
        size: None,
    };
    download(Profile::Default, vec![a]).unwrap();

    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        request.join().unwrap(),
        [
            "accept: */*".to_owned(),
            format!("host: {ALLOWED}:{port}"),
            format!("user-agent: Obscure/{version}"),
        ]
    );
}
