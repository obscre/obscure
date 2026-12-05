// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! One queue for every long operation, with a short history of finished tasks.
//!
//! The task model follows Modrinth App's install jobs, and a task that stops
//! unexpectedly is marked failed, as in OneLauncher's progress sessions. No
//! code was copied. See ATTRIBUTION.md.

mod history;
mod jobs;

use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};
use tokio::task::{AbortHandle, JoinError};

pub use self::jobs::Jobs;
use crate::clock::Clock;
use crate::content::check_files;
use crate::instance::{Busy, InstanceId, Instances, clean_name};
use crate::modrinth::{ModFile, Target};
use crate::net::Progress;
use crate::{Error, Result};

/// Tasks that run at the same time.
pub const MAX_WORKERS: usize = 2;
/// Finished tasks that are kept.
pub const MAX_HISTORY: usize = 50;
/// Progress reaches observers at most this often for each task.
const REPORT_EVERY: Duration = Duration::from_millis(100);
const MAX_ERROR: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskId(pub u64);

/// What a task does. Plain data, so a task can be retried after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Job {
    /// Installs the instance's Minecraft version and Java.
    Install { instance: InstanceId },
    /// Copies an instance into a new one with this name.
    Duplicate { source: InstanceId, name: String },
    /// Installs mods and their dependencies, from a plan.
    InstallMods {
        instance: InstanceId,
        target: Target,
        files: Vec<ModFile>,
    },
    /// Replaces mods with newer versions, from an update check.
    UpdateMods {
        instance: InstanceId,
        target: Target,
        files: Vec<ModFile>,
    },
}

impl Job {
    /// The instance the task works on.
    pub fn instance(&self) -> &InstanceId {
        match self {
            Self::Install { instance }
            | Self::InstallMods { instance, .. }
            | Self::UpdateMods { instance, .. } => instance,
            Self::Duplicate { source, .. } => source,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// What observers and the history see. It never holds a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub id: TaskId,
    pub job: Job,
    /// The instance's name, or the copy's for a duplicate.
    pub name: String,
    pub state: TaskState,
    pub progress: Option<Progress>,
    /// A short message, set when the task failed.
    pub error: Option<String>,
    /// When the task last changed state, in seconds since 1970.
    pub updated: u64,
}

impl TaskInfo {
    /// The instance whose icon stands for the task.
    pub fn icon(&self) -> Option<&InstanceId> {
        Some(self.job.instance())
    }
}

/// What a running task gets from the queue.
pub(crate) struct Control {
    pub cancel: Arc<AtomicBool>,
    pub progress: Report,
}

pub(crate) type Report = Arc<dyn Fn(Progress) + Send + Sync>;

type Work = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// Runs jobs. Tests use a fake one.
pub(crate) trait Runner: Send + Sync + 'static {
    fn run(&self, job: Job, control: Control) -> Work;
}

/// Clones share the queue.
#[derive(Clone)]
pub struct Queue {
    inner: Arc<Inner>,
}

struct Inner {
    tasks: Mutex<Tasks>,
    /// Keeps two history writes from overtaking each other.
    saving: Mutex<()>,
    history: PathBuf,
    instances: Instances,
    runner: Arc<dyn Runner>,
    clock: Arc<dyn Clock>,
    runtime: Handle,
    observer: Box<dyn Fn(&TaskInfo) + Send + Sync>,
    idle: Notify,
}

#[derive(Default)]
struct Tasks {
    list: Vec<Entry>,
    next_id: u64,
    running: usize,
}

struct Entry {
    info: TaskInfo,
    /// Held while the task is queued or running.
    busy: Option<Busy>,
    cancel: Option<Arc<AtomicBool>>,
    abort: Option<AbortHandle>,
    last_report: Option<Instant>,
}

impl Queue {
    /// Loads the history from `history`. A missing or damaged file starts an
    /// empty one. `observer` hears about every change, and about progress at
    /// most 10 times per second for each task.
    pub fn new(
        jobs: Jobs,
        history: PathBuf,
        clock: Arc<dyn Clock>,
        runtime: Handle,
        observer: impl Fn(&TaskInfo) + Send + Sync + 'static,
    ) -> Self {
        let instances = jobs.instances().clone();
        Self::with_runner(instances, Arc::new(jobs), history, clock, runtime, observer)
    }

    pub(crate) fn with_runner(
        instances: Instances,
        runner: Arc<dyn Runner>,
        history: PathBuf,
        clock: Arc<dyn Clock>,
        runtime: Handle,
        observer: impl Fn(&TaskInfo) + Send + Sync + 'static,
    ) -> Self {
        let finished = history::load(&history);
        let next_id = finished.iter().map(|info| info.id.0 + 1).max().unwrap_or(1);
        let list = finished.into_iter().map(Entry::finished).collect();
        let tasks = Tasks {
            list,
            next_id,
            running: 0,
        };
        Self {
            inner: Arc::new(Inner {
                tasks: Mutex::new(tasks),
                saving: Mutex::new(()),
                history,
                instances,
                runner,
                clock,
                runtime,
                observer: Box::new(observer),
                idle: Notify::new(),
            }),
        }
    }

    /// Queued and running tasks, then the history, oldest first.
    pub fn tasks(&self) -> Vec<TaskInfo> {
        self.inner
            .lock()
            .list
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// Queues a task. Duplicating is refused while another task is queued or
    /// running for the source instance. Tasks for one instance run one after
    /// another.
    pub fn submit(&self, job: Job) -> Result<TaskId> {
        let instances = &self.inner.instances;
        let (job, name, alone) = match job {
            Job::Install { instance } => {
                let name = instances.load(&instance)?.settings.name;
                (Job::Install { instance }, name, false)
            }
            Job::InstallMods {
                ref instance,
                ref files,
                ..
            }
            | Job::UpdateMods {
                ref instance,
                ref files,
                ..
            } => {
                let name = instances.load(instance)?.settings.name;
                check_files(files)?;
                (job, name, false)
            }
            Job::Duplicate { source, name } => {
                instances.load(&source)?;
                let name = clean_name(&name)?;
                let job = Job::Duplicate {
                    source,
                    name: name.clone(),
                };
                (job, name, true)
            }
        };
        let busy = instances.mark_busy(job.instance(), alone)?;
        let info = {
            let mut tasks = self.inner.lock();
            let id = TaskId(tasks.next_id);
            tasks.next_id += 1;
            let info = TaskInfo {
                id,
                job,
                name,
                state: TaskState::Queued,
                progress: None,
                error: None,
                updated: self.inner.unix_time(),
            };
            let mut entry = Entry::finished(info.clone());
            entry.busy = Some(busy);
            tasks.list.push(entry);
            info
        };
        (self.inner.observer)(&info);
        self.start_next();
        Ok(info.id)
    }

    /// Returns whether the task could be cancelled. A running task stops soon
    /// after, and is reported as cancelled once nothing of it is left running.
    pub fn cancel(&self, id: TaskId) -> bool {
        let mut tasks = self.inner.lock();
        let Some(entry) = tasks.find(id) else {
            return false;
        };
        match entry.info.state {
            TaskState::Queued => {
                entry.busy = None;
                let info = entry.set_state(TaskState::Cancelled, None, self.inner.unix_time());
                tasks.prune();
                drop(tasks);
                self.finished(&info);
                true
            }
            TaskState::Running => {
                if let Some(cancel) = &entry.cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                if let Some(abort) = &entry.abort {
                    abort.abort();
                }
                true
            }
            _ => false,
        }
    }

    /// Queues a failed or cancelled task again, also one from before a restart.
    pub fn retry(&self, id: TaskId) -> Result<()> {
        let info = {
            let mut tasks = self.inner.lock();
            let index = tasks.position(id).ok_or(Error::NotRetryable)?;
            let entry = &tasks.list[index];
            if !matches!(entry.info.state, TaskState::Failed | TaskState::Cancelled) {
                return Err(Error::NotRetryable);
            }
            let alone = matches!(entry.info.job, Job::Duplicate { .. });
            let busy = self
                .inner
                .instances
                .mark_busy(entry.info.job.instance(), alone)?;
            let mut entry = tasks.list.remove(index);
            entry.busy = Some(busy);
            entry.info.progress = None;
            entry.last_report = None;
            let info = entry.set_state(TaskState::Queued, None, self.inner.unix_time());
            tasks.list.push(entry);
            info
        };
        (self.inner.observer)(&info);
        self.inner.save_history();
        self.start_next();
        Ok(())
    }

    /// Removes a finished task from the history.
    pub fn remove(&self, id: TaskId) -> bool {
        let mut tasks = self.inner.lock();
        let Some(index) = tasks.position(id) else {
            return false;
        };
        if !tasks.list[index].info.state.is_finished() {
            return false;
        }
        tasks.list.remove(index);
        drop(tasks);
        self.inner.save_history();
        true
    }

    pub fn clear_finished(&self) {
        let mut tasks = self.inner.lock();
        tasks.list.retain(|entry| !entry.info.state.is_finished());
        drop(tasks);
        self.inner.save_history();
    }

    /// Waits until no task is queued or running.
    pub async fn wait_idle(&self) {
        loop {
            let mut notified = pin!(self.inner.idle.notified());
            notified.as_mut().enable();
            if self.inner.lock().is_idle() {
                return;
            }
            notified.await;
        }
    }

    /// Starts queued tasks while fewer than [`MAX_WORKERS`] are running, never two
    /// for the same instance.
    /// Nothing runs and no thread waits while the queue is empty.
    fn start_next(&self) {
        loop {
            let (info, cancel) = {
                let mut tasks = self.inner.lock();
                if tasks.running >= MAX_WORKERS {
                    return;
                }
                let now = self.inner.unix_time();
                // One task at a time for each instance.
                let running: Vec<InstanceId> = (tasks.list.iter())
                    .filter(|entry| entry.info.state == TaskState::Running)
                    .map(|entry| entry.info.job.instance().clone())
                    .collect();
                let Some(entry) = tasks.list.iter_mut().find(|entry| {
                    entry.info.state == TaskState::Queued
                        && !running.contains(entry.info.job.instance())
                }) else {
                    return;
                };
                let cancel = Arc::new(AtomicBool::new(false));
                entry.cancel = Some(cancel.clone());
                let info = entry.set_state(TaskState::Running, None, now);
                tasks.running += 1;
                (info, cancel)
            };
            (self.inner.observer)(&info);
            self.spawn(info, cancel);
        }
    }

    fn spawn(&self, info: TaskInfo, cancel: Arc<AtomicBool>) {
        let (id, weak) = (info.id, Arc::downgrade(&self.inner));
        // Work that outlives the task, such as extraction after a cancel, holds
        // the callback. The receiver hears when the last copy is gone.
        let (running, released) = oneshot::channel::<()>();
        let progress = Arc::new(move |progress| {
            let _ = &running;
            if let Some(inner) = Weak::upgrade(&weak) {
                inner.progress(id, progress);
            }
        });
        let control = Control {
            cancel: cancel.clone(),
            progress,
        };
        let work = self
            .inner
            .runtime
            .spawn(self.inner.runner.run(info.job, control));
        let abort = work.abort_handle();
        if let Some(entry) = self.inner.lock().find(id) {
            entry.abort = Some(abort.clone());
        }
        // A cancel that came before the abort handle was stored.
        if cancel.load(Ordering::Relaxed) {
            abort.abort();
        }
        let queue = self.clone();
        self.inner.runtime.spawn(async move {
            let result = work.await;
            // Only then is it safe to retry, or to free the instance.
            let _ = released.await;
            queue.finish(id, result);
        });
    }

    fn finish(&self, id: TaskId, result: std::result::Result<Result<()>, JoinError>) {
        let info = {
            let mut tasks = self.inner.lock();
            tasks.running -= 1;
            let now = self.inner.unix_time();
            let Some(entry) = tasks.find(id) else {
                return;
            };
            let cancelled = entry
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::Relaxed));
            let (state, error) = match result {
                Ok(Ok(())) => (TaskState::Done, None),
                _ if cancelled => (TaskState::Cancelled, None),
                Ok(Err(error)) => (TaskState::Failed, Some(short_message(&error))),
                Err(error) if error.is_cancelled() => (TaskState::Cancelled, None),
                Err(_) => (
                    TaskState::Failed,
                    Some("the task stopped unexpectedly".to_owned()),
                ),
            };
            entry.busy = None;
            let info = entry.set_state(state, error, now);
            tasks.prune();
            info
        };
        self.finished(&info);
        self.start_next();
    }

    fn finished(&self, info: &TaskInfo) {
        (self.inner.observer)(info);
        self.inner.save_history();
        if self.inner.lock().is_idle() {
            self.inner.idle.notify_waiters();
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Tasks> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unix_time(&self) -> u64 {
        self.clock.unix_millis() / 1000
    }

    fn progress(&self, id: TaskId, progress: Progress) {
        let now = self.clock.now();
        let info = {
            let mut tasks = self.lock();
            let Some(entry) = tasks.find(id) else {
                return;
            };
            if entry.info.state != TaskState::Running {
                return;
            }
            entry.info.progress = Some(progress);
            let due = entry
                .last_report
                .is_none_or(|last| now.duration_since(last) >= REPORT_EVERY);
            if !due {
                return;
            }
            entry.last_report = Some(now);
            entry.info.clone()
        };
        (self.observer)(&info);
    }

    /// Failing to save the history never fails a task.
    fn save_history(&self) {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let finished: Vec<TaskInfo> = (self.lock().list.iter())
            .filter(|entry| entry.info.state.is_finished())
            .map(|entry| entry.info.clone())
            .collect();
        let _ = history::save(&self.history, &finished);
    }
}

impl Tasks {
    fn position(&self, id: TaskId) -> Option<usize> {
        self.list.iter().position(|entry| entry.info.id == id)
    }

    fn find(&mut self, id: TaskId) -> Option<&mut Entry> {
        self.list.iter_mut().find(|entry| entry.info.id == id)
    }

    fn is_idle(&self) -> bool {
        self.list.iter().all(|entry| entry.info.state.is_finished())
    }

    /// Drops the oldest finished tasks beyond [`MAX_HISTORY`].
    fn prune(&mut self) {
        let finished = self
            .list
            .iter()
            .filter(|entry| entry.info.state.is_finished());
        let mut extra = finished.count().saturating_sub(MAX_HISTORY);
        self.list.retain(|entry| {
            let drop = extra > 0 && entry.info.state.is_finished();
            extra -= usize::from(drop);
            !drop
        });
    }
}

impl Entry {
    fn finished(info: TaskInfo) -> Self {
        Self {
            info,
            busy: None,
            cancel: None,
            abort: None,
            last_report: None,
        }
    }

    fn set_state(&mut self, state: TaskState, error: Option<String>, now: u64) -> TaskInfo {
        self.info.state = state;
        self.info.error = error;
        self.info.updated = now;
        if state.is_finished() {
            self.cancel = None;
            self.abort = None;
        }
        self.info.clone()
    }
}

/// Error messages never include paths, but are cut short to be safe.
fn short_message(error: &Error) -> String {
    error.to_string().chars().take(MAX_ERROR).collect()
}

#[cfg(test)]
mod tests;
