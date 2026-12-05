// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicUsize;

use tokio::sync::{Semaphore, mpsc};

use super::*;
use crate::clock::FakeClock;
use crate::install::tests::Mojang;
use crate::launch::Os;
use crate::launch::rules::tests::ALL;
use crate::net::Client;
use crate::testing::{TestDir, run};

type WeakReport = Weak<dyn Fn(Progress) + Send + Sync>;

#[derive(Clone, Copy)]
enum Outcome {
    Succeed,
    Fail,
    Panic,
}

/// Runs nothing real. Each job waits for a permit, then ends as told.
struct Fake {
    gate: Arc<Semaphore>,
    outcomes: Mutex<VecDeque<Outcome>>,
    active: AtomicUsize,
    peak: AtomicUsize,
    started: Mutex<Option<mpsc::UnboundedSender<Job>>>,
    /// Weak, so that the fake does not keep the task from ending.
    progress: Mutex<Option<WeakReport>>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(0)),
            outcomes: Mutex::default(),
            active: AtomicUsize::default(),
            peak: AtomicUsize::default(),
            started: Mutex::default(),
            progress: Mutex::default(),
        }
    }
}

impl Runner for Arc<Fake> {
    fn run(&self, job: Job, control: Control) -> Work {
        let fake = self.clone();
        Box::pin(async move {
            let active = fake.active.fetch_add(1, Ordering::SeqCst) + 1;
            fake.peak.fetch_max(active, Ordering::SeqCst);
            *fake.progress.lock().unwrap() = Some(Arc::downgrade(&control.progress));
            if let Some(started) = &*fake.started.lock().unwrap() {
                let _ = started.send(job);
            }
            let permit = fake.gate.acquire().await.unwrap();
            permit.forget();
            fake.active.fetch_sub(1, Ordering::SeqCst);
            let outcome = fake.outcomes.lock().unwrap().pop_front();
            match outcome.unwrap_or(Outcome::Succeed) {
                Outcome::Succeed => Ok(()),
                // Long, to check that messages are cut short.
                Outcome::Fail => Err(Error::UnsafePath("x".repeat(1000))),
                Outcome::Panic => panic!("the job broke"),
            }
        })
    }
}

struct Setup {
    dir: TestDir,
    instances: Instances,
    clock: Arc<FakeClock>,
    fake: Arc<Fake>,
    events: Arc<Mutex<Vec<TaskInfo>>>,
    started: mpsc::UnboundedReceiver<Job>,
}

impl Setup {
    fn new() -> Self {
        let dir = TestDir::new();
        let clock = Arc::new(FakeClock::default());
        let root = dir.path().join("instances");
        let instances = Instances::open(&root, Os::Linux, clock.clone()).unwrap();
        let fake = Arc::new(Fake::default());
        let (send, started) = mpsc::unbounded_channel();
        *fake.started.lock().unwrap() = Some(send);
        Self {
            dir,
            instances,
            clock,
            fake,
            events: Arc::default(),
            started,
        }
    }

    /// Must be called inside the runtime.
    fn queue(&self) -> Queue {
        let events = self.events.clone();
        Queue::with_runner(
            self.instances.clone(),
            Arc::new(self.fake.clone()),
            self.dir.path().join("tasks.json"),
            self.clock.clone(),
            Handle::current(),
            move |info| events.lock().unwrap().push(info.clone()),
        )
    }

    fn instance(&self, name: &str) -> InstanceId {
        self.instances.create(name, "1.21.4").unwrap().id().clone()
    }

    fn install(&self, queue: &Queue, name: &str) -> TaskId {
        let instance = self.instance(name);
        queue.submit(Job::Install { instance }).unwrap()
    }

    fn release(&self, jobs: usize) {
        self.fake.gate.add_permits(jobs);
    }

    fn progress_events(&self, id: TaskId) -> usize {
        let events = self.events.lock().unwrap();
        let progress = events
            .iter()
            .filter(|info| info.id == id && info.progress.is_some());
        progress
            .filter(|info| info.state == TaskState::Running)
            .count()
    }
}

fn state(queue: &Queue, id: TaskId) -> TaskState {
    let tasks = queue.tasks();
    tasks.iter().find(|info| info.id == id).unwrap().state
}

#[test]
fn at_most_two_tasks_run_and_finished_ones_survive_a_restart() {
    let mut setup = Setup::new();
    run(async {
        let queue = setup.queue();
        let ids: Vec<_> = (0..4)
            .map(|n| setup.install(&queue, &n.to_string()))
            .collect();
        setup.started.recv().await;
        setup.started.recv().await;
        let states: Vec<_> = ids.iter().map(|id| state(&queue, *id)).collect();
        use TaskState::{Queued, Running};
        assert_eq!(states, [Running, Running, Queued, Queued]);

        setup.release(4);
        queue.wait_idle().await;
        assert_eq!(setup.fake.peak.load(Ordering::SeqCst), MAX_WORKERS);
        assert!(
            queue
                .tasks()
                .iter()
                .all(|info| info.state == TaskState::Done)
        );
    });
    run(async {
        let queue = setup.queue();
        assert_eq!(queue.tasks().len(), 4);
        let next = setup.install(&queue, "after restart");
        assert_eq!(next, TaskId(5));
        setup.release(1);
        queue.wait_idle().await;
    });
}

#[test]
fn queued_and_running_tasks_can_be_cancelled() {
    let mut setup = Setup::new();
    run(async {
        let queue = setup.queue();
        let (a, b, c) = (
            setup.install(&queue, "a"),
            setup.install(&queue, "b"),
            setup.install(&queue, "c"),
        );
        setup.started.recv().await;
        setup.started.recv().await;

        assert!(queue.cancel(c));
        assert_eq!(state(&queue, c), TaskState::Cancelled);
        assert!(queue.cancel(a));
        // B finishes; A never gets its permit, so only cancelling ends it.
        setup.release(1);
        queue.wait_idle().await;
        assert_eq!(state(&queue, a), TaskState::Cancelled);
        assert_eq!(state(&queue, b), TaskState::Done);
        assert!(!queue.cancel(b));
        assert_eq!(setup.fake.peak.load(Ordering::SeqCst), 2);

        // Nothing holds the instances any more.
        for info in queue.tasks() {
            setup.instances.rename(info.job.instance(), "free").unwrap();
        }
    });
}

#[test]
fn failed_and_broken_tasks_can_be_retried_also_after_a_restart() {
    let setup = Setup::new();
    let failed = run(async {
        let queue = setup.queue();
        setup
            .fake
            .outcomes
            .lock()
            .unwrap()
            .extend([Outcome::Fail, Outcome::Panic]);
        let failed = setup.install(&queue, "a");
        let broken = setup.install(&queue, "b");
        setup.release(2);
        queue.wait_idle().await;
        let tasks = queue.tasks();
        assert_eq!(tasks[0].state, TaskState::Failed);
        let message = tasks[0].error.as_deref().unwrap();
        assert!(message.starts_with("unsafe path refused"));
        assert_eq!(message.chars().count(), MAX_ERROR);
        assert_eq!(
            tasks[1].error.as_deref(),
            Some("the task stopped unexpectedly")
        );
        assert!(matches!(queue.retry(TaskId(99)), Err(Error::NotRetryable)));

        queue.retry(broken).unwrap();
        setup.release(1);
        queue.wait_idle().await;
        assert_eq!(state(&queue, broken), TaskState::Done);
        assert!(matches!(queue.retry(broken), Err(Error::NotRetryable)));
        failed
    });
    run(async {
        let queue = setup.queue();
        assert_eq!(state(&queue, failed), TaskState::Failed);
        queue.retry(failed).unwrap();
        setup.release(1);
        queue.wait_idle().await;
        assert_eq!(state(&queue, failed), TaskState::Done);
        assert_eq!(queue.tasks().last().unwrap().id, failed);
    });
}

#[test]
fn progress_reaches_observers_at_most_ten_times_a_second() {
    let mut setup = Setup::new();
    run(async {
        let queue = setup.queue();
        let id = setup.install(&queue, "a");
        setup.started.recv().await;
        let report = setup.fake.progress.lock().unwrap().clone().unwrap();
        let report = report.upgrade().unwrap();
        let progress = |files| Progress {
            files,
            total_files: 1000,
            ..Progress::default()
        };

        for files in 0..50 {
            report(progress(files));
        }
        assert_eq!(setup.progress_events(id), 1);
        setup.clock.advance(Duration::from_millis(99));
        report(progress(50));
        assert_eq!(setup.progress_events(id), 1);
        setup.clock.advance(Duration::from_millis(1));
        report(progress(51));
        report(progress(52));
        assert_eq!(setup.progress_events(id), 2);

        // The last update arrives with the final state.
        drop(report);
        setup.release(1);
        queue.wait_idle().await;
        let last = setup.events.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            (last.state, last.progress),
            (TaskState::Done, Some(progress(52)))
        );
    });
}

#[test]
fn the_history_keeps_the_newest_fifty_without_paths() {
    let setup = Setup::new();
    run(async {
        let queue = setup.queue();
        setup.release(MAX_HISTORY + 10);
        setup.fake.outcomes.lock().unwrap().push_back(Outcome::Fail);
        let instance = setup.instance("Survival");
        let mut ids = Vec::new();
        for _ in 0..MAX_HISTORY + 10 {
            ids.push(
                queue
                    .submit(Job::Install {
                        instance: instance.clone(),
                    })
                    .unwrap(),
            );
            queue.wait_idle().await;
        }
        let kept: Vec<_> = queue.tasks().iter().map(|info| info.id).collect();
        assert_eq!(kept, ids[10..]);

        let file = fs::read_to_string(setup.dir.path().join("tasks.json")).unwrap();
        let root = setup.dir.path().to_string_lossy().into_owned();
        assert!(!file.contains(&root) && !file.contains(&root.replace('\\', "\\\\")));
        assert_eq!(
            history::load(&setup.dir.path().join("tasks.json")),
            queue.tasks()
        );

        assert!(queue.remove(ids[20]));
        assert!(!queue.remove(ids[20]));
        assert_eq!(
            history::load(&setup.dir.path().join("tasks.json")).len(),
            MAX_HISTORY - 1
        );
        queue.clear_finished();
        assert!(history::load(&setup.dir.path().join("tasks.json")).is_empty());
    });
}

#[test]
fn a_damaged_or_newer_history_starts_empty() {
    let setup = Setup::new();
    for content in ["{ half", r#"{"schema": 2, "tasks": []}"#] {
        fs::write(setup.dir.path().join("tasks.json"), content).unwrap();
        run(async {
            let queue = setup.queue();
            assert!(queue.tasks().is_empty());
        });
    }
}

#[test]
fn an_instance_with_a_task_cannot_be_deleted_renamed_or_copied() {
    let mut setup = Setup::new();
    run(async {
        let queue = setup.queue();
        let instance = setup.instance("A");
        let ahead = [setup.install(&queue, "B"), setup.install(&queue, "C")];
        let id = queue
            .submit(Job::Install {
                instance: instance.clone(),
            })
            .unwrap();
        let duplicate = Job::Duplicate {
            source: instance.clone(),
            name: "Copy".to_owned(),
        };
        let refuses_all = || {
            let results = [
                setup.instances.delete(&instance).map(drop),
                setup.instances.rename(&instance, "B").map(drop),
                queue.submit(duplicate.clone()).map(drop),
            ];
            results
                .iter()
                .all(|result| matches!(result, Err(Error::InstanceBusy)))
        };
        setup.started.recv().await;
        setup.started.recv().await;
        assert_eq!(state(&queue, id), TaskState::Queued);
        assert!(refuses_all());

        setup.release(1);
        setup.started.recv().await;
        assert_eq!(state(&queue, id), TaskState::Running);
        assert!(refuses_all());
        // A second install of the same instance is allowed.
        let second = queue
            .submit(Job::Install {
                instance: instance.clone(),
            })
            .unwrap();
        assert!(queue.cancel(second));

        setup.release(2);
        queue.wait_idle().await;
        assert!(
            ahead
                .iter()
                .chain([&id])
                .all(|id| state(&queue, *id) == TaskState::Done)
        );
        let copy = queue.submit(duplicate.clone()).unwrap();
        setup.release(1);
        queue.wait_idle().await;
        assert_eq!(state(&queue, copy), TaskState::Done);
        setup.instances.rename(&instance, "B").unwrap();
        setup.instances.delete(&instance).unwrap();
    });
}

#[test]
fn tasks_for_one_instance_run_one_after_another() {
    let mut setup = Setup::new();
    run(async {
        let queue = setup.queue();
        let instance = setup.instance("A");
        let install = || {
            queue
                .submit(Job::Install {
                    instance: instance.clone(),
                })
                .unwrap()
        };
        let (first, second) = (install(), install());
        // A worker is free, but the instance is not.
        assert_eq!(state(&queue, first), TaskState::Running);
        assert_eq!(state(&queue, second), TaskState::Queued);
        setup.started.recv().await;
        let other = setup.install(&queue, "B");
        assert_eq!(state(&queue, other), TaskState::Running);
        setup.started.recv().await;

        // The gate lets the first job through first.
        setup.release(1);
        setup.started.recv().await;
        assert_eq!(state(&queue, first), TaskState::Done);
        assert_eq!(state(&queue, second), TaskState::Running);
        setup.release(2);
        queue.wait_idle().await;
        assert_eq!(setup.fake.peak.load(Ordering::SeqCst), 2);
    });
}

/// Every file below `folder`.
fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => found.extend(files(&path)),
            false => found.push(path),
        }
    }
    found
}

#[test]
fn an_install_cancelled_while_extracting_ends_cleanly_and_can_be_retried() {
    const NATIVES: usize = 1000;
    let mojang = Mojang::with_natives(NATIVES);
    let dir = TestDir::new();
    let clock = Arc::new(FakeClock::default());
    let instances = Instances::open(&dir.path().join("i"), Os::Windows, clock.clone()).unwrap();
    let jobs = Jobs::new(
        Mojang::client(),
        &dir.path().join("game"),
        ALL[0],
        instances.clone(),
    )
    .unwrap()
    .with_sources(mojang.sources());
    let instance = instances.create("A", "test").unwrap();
    let natives = instance.natives_dir();
    run(async {
        let history = dir.path().join("tasks.json");
        let queue = Queue::new(jobs, history, clock, Handle::current(), |_| {});
        let id = queue
            .submit(Job::Install {
                instance: instance.id().clone(),
            })
            .unwrap();
        while !natives.join("more").exists() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(queue.cancel(id));
        queue.wait_idle().await;
        assert_eq!(state(&queue, id), TaskState::Cancelled);

        // Nothing is left running: no file is half-written, and none appears later.
        let extracted = files(&natives);
        for file in &extracted {
            assert_eq!(fs::read(file).unwrap(), b"native", "{}", file.display());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(files(&natives).len(), extracted.len());

        queue.retry(id).unwrap();
        queue.wait_idle().await;
        assert_eq!(state(&queue, id), TaskState::Done);
        assert_eq!(files(&natives).len(), NATIVES + 1);
    });
}

#[test]
fn install_and_duplicate_run_for_real() {
    let mojang = Mojang::new();
    let dir = TestDir::new();
    let clock = Arc::new(FakeClock::default());
    let instances =
        Instances::open(&dir.path().join("instances"), Os::Windows, clock.clone()).unwrap();
    let jobs = Jobs::new(
        Mojang::client(),
        &dir.path().join("game"),
        ALL[0],
        instances.clone(),
    )
    .unwrap()
    .with_sources(mojang.sources());
    let original = instances.create("Original", "test").unwrap();
    fs::create_dir_all(original.folder().join("saves/World")).unwrap();
    fs::write(original.folder().join("saves/World/level.dat"), b"world").unwrap();

    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();
    run(async {
        let observer = move |info: &TaskInfo| log.lock().unwrap().push(info.clone());
        let history = dir.path().join("tasks.json");
        let queue = Queue::new(jobs, history, clock, Handle::current(), observer);
        let install = queue
            .submit(Job::Install {
                instance: original.id().clone(),
            })
            .unwrap();
        queue.wait_idle().await;
        let copy = Job::Duplicate {
            source: original.id().clone(),
            name: "Copy".to_owned(),
        };
        let duplicate = queue.submit(copy).unwrap();
        queue.wait_idle().await;

        let tasks = queue.tasks();
        assert_eq!(
            (tasks[0].id, tasks[0].state, &*tasks[0].name),
            (install, TaskState::Done, "Original")
        );
        assert_eq!(
            (tasks[1].id, tasks[1].state, &*tasks[1].name),
            (duplicate, TaskState::Done, "Copy")
        );
        let progress = tasks[0].progress.unwrap();
        assert_eq!(progress.files, progress.total_files);
    });
    assert!(original.natives_dir().join("lwjgl.dll").is_file());
    assert!(dir.path().join("game/versions/test.jar").is_file());
    let listed: Vec<_> = instances
        .list()
        .unwrap()
        .into_iter()
        .map(|i| i.unwrap())
        .collect();
    assert_eq!(listed.len(), 2);
    let copy = &listed[1];
    assert_eq!(copy.settings.name, "Copy");
    assert_eq!(
        fs::read(copy.folder().join("saves/World/level.dat")).unwrap(),
        b"world"
    );
    assert!(!copy.natives_dir().exists());
    let states: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .map(|info| info.state)
        .collect();
    assert_eq!(states.first(), Some(&TaskState::Queued));
}

#[test]
fn the_game_folder_is_checked_on_every_platform() {
    let dir = TestDir::new();
    let instances = Instances::open(
        &dir.path().join("i"),
        Os::Linux,
        Arc::new(FakeClock::default()),
    )
    .unwrap();
    for platform in ALL {
        let jobs = Jobs::new(
            Client::new().unwrap(),
            &dir.path().join("日本"),
            platform,
            instances.clone(),
        );
        assert_eq!(jobs.is_ok(), platform.os != Os::Windows, "{platform:?}");
    }
}
