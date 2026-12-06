//! A fixed-size pool of long-lived background workers.
//!
//! The scheduler decides which job may start; the pool decides on which
//! thread it runs. Keeping the threads alive avoids one thread-pool work item
//! per job and makes the configured background-task limit match the number of
//! worker threads that can actually run at once.

use crate::scheduler::Priority;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use vice_core::MAX_BACKGROUND_JOBS;

type Task = Box<dyn FnOnce() + Send>;

struct State {
    /// One queue per scheduler lane, highest priority last.
    queues: [VecDeque<Task>; 4],
    /// Threads that exist, including idle ones.
    workers: usize,
    /// Threads currently running a task.
    busy: usize,
    /// Threads to keep once work is available.
    target: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// WorkerPool handles, not worker threads.
    handles: AtomicUsize,
    next_worker: AtomicUsize,
}

/// One background task cannot poison scheduling for every later task.
fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct WorkerPool {
    shared: Arc<Shared>,
}

impl Clone for WorkerPool {
    fn clone(&self) -> Self {
        self.shared.handles.fetch_add(1, Ordering::SeqCst);
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        if self.shared.handles.fetch_sub(1, Ordering::SeqCst) == 1 {
            let mut state = lock(&self.shared);
            state.shutdown = true;
            self.shared.wake.notify_all();
        }
    }
}

impl WorkerPool {
    /// Creates a pool that will keep `threads` workers. Threads start when the
    /// first job arrives, so an idle pool costs nothing.
    pub fn new(threads: usize) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    queues: std::array::from_fn(|_| VecDeque::new()),
                    workers: 0,
                    busy: 0,
                    target: threads.clamp(1, MAX_BACKGROUND_JOBS),
                    shutdown: false,
                }),
                wake: Condvar::new(),
                handles: AtomicUsize::new(1),
                next_worker: AtomicUsize::new(0),
            }),
        }
    }

    /// Changes the number of worker threads. Growing starts the new workers;
    /// shrinking lets idle workers exit and the rest exit as their queue drains.
    pub fn resize(&self, threads: usize) {
        let target = threads.clamp(1, MAX_BACKGROUND_JOBS);
        let mut state = lock(&self.shared);
        state.target = target;
        ensure_workers(&self.shared, &mut state, true);
        self.shared.wake.notify_all();
    }

    /// The closure handed to [`crate::scheduler::Scheduler::new`].
    pub fn spawner(&self) -> impl Fn(Task, Priority) + Send + Sync + 'static {
        let shared = Arc::clone(&self.shared);
        move |task, priority| {
            let mut state = lock(&shared);
            if state.shutdown {
                return;
            }
            state.queues[priority as usize].push_back(task);
            ensure_workers(&shared, &mut state, false);
            drop(state);
            shared.wake.notify_all();
        }
    }

    #[cfg(test)]
    fn snapshot(&self) -> (usize, usize, usize) {
        let state = lock(&self.shared);
        let queued = state.queues.iter().map(VecDeque::len).sum();
        (state.workers, state.target, queued)
    }
}

fn ensure_workers(shared: &Arc<Shared>, state: &mut State, spawn_idle: bool) {
    let queued = state.queues.iter().map(VecDeque::len).sum::<usize>();
    // Growing the pool on a settings change keeps idle workers ready. New
    // work only creates the threads it can actually use, so one job does not
    // wake the whole pool.
    let demand = if spawn_idle {
        state.target
    } else {
        state.busy.saturating_add(queued)
    };
    while state.workers < state.target && state.workers < demand && !state.shutdown {
        let index = shared.next_worker.fetch_add(1, Ordering::Relaxed);
        let worker = Arc::clone(shared);
        match std::thread::Builder::new()
            .name(format!("vice-bg-{index}"))
            .spawn(move || worker_loop(worker))
        {
            Ok(_) => state.workers += 1,
            Err(_) => break,
        }
    }
}

fn lane_priority(index: usize) -> Priority {
    match index {
        0 => Priority::Low,
        1 => Priority::Normal,
        2 => Priority::High,
        _ => Priority::Critical,
    }
}

fn pop_highest(state: &mut State) -> Option<(Task, Priority)> {
    state
        .queues
        .iter_mut()
        .enumerate()
        .rev()
        .find_map(|(index, queue)| queue.pop_front().map(|task| (task, lane_priority(index))))
}

/// Maps a scheduler lane to an OS thread priority. The UI thread and the OS
/// keep their normal priority; `Critical` work is not raised to time-critical,
/// which can starve input.
#[cfg(windows)]
fn set_thread_priority(priority: Priority) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL,
    };
    let priority = match priority {
        Priority::Low => THREAD_PRIORITY_BELOW_NORMAL,
        Priority::Normal => THREAD_PRIORITY_NORMAL,
        Priority::High => THREAD_PRIORITY_ABOVE_NORMAL,
        Priority::Critical => THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: the pseudo-handle names the calling thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), priority);
    }
}

#[cfg(not(windows))]
fn set_thread_priority(_priority: Priority) {}

fn worker_loop(shared: Arc<Shared>) {
    loop {
        let (task, priority) = {
            let mut state = lock(&shared);
            state.busy = state.busy.saturating_sub(1);
            loop {
                if state.shutdown {
                    state.workers = state.workers.saturating_sub(1);
                    return;
                }
                if let Some(job) = pop_highest(&mut state) {
                    state.busy += 1;
                    break job;
                }
                if state.workers > state.target {
                    state.workers = state.workers.saturating_sub(1);
                    return;
                }
                state = shared.wake.wait(state).unwrap();
            }
        };
        let boosted = priority != Priority::Normal;
        if boosted {
            set_thread_priority(priority);
        }
        // A start closure handles panics from the job itself. Keep this worker
        // alive even if something outside that guard panics.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
        if boosted {
            set_thread_priority(Priority::Normal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !condition() {
            assert!(Instant::now() < deadline, "condition timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn tasks_run_on_named_worker_threads() {
        let pool = WorkerPool::new(2);
        let spawner = pool.spawner();
        let (sender, receiver) = mpsc::channel();
        for _ in 0..2 {
            let sender = sender.clone();
            spawner(
                Box::new(move || {
                    sender
                        .send(std::thread::current().name().map(str::to_owned))
                        .unwrap();
                }),
                Priority::Normal,
            );
        }
        drop(sender);
        let names = receiver.iter().flatten().collect::<Vec<_>>();
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|name| name.starts_with("vice-bg-")));
    }

    #[test]
    fn higher_priority_tasks_run_first_when_workers_are_busy() {
        let pool = WorkerPool::new(1);
        let spawner = pool.spawner();
        let (started_sender, started_receiver) = mpsc::channel();
        let (release_sender, release_receiver) = mpsc::channel::<()>();
        spawner(
            Box::new(move || {
                started_sender.send(()).unwrap();
                release_receiver.recv().unwrap();
            }),
            Priority::Normal,
        );
        started_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("the blocking worker started");
        let (order_sender, order_receiver) = mpsc::channel();
        let low_sender = order_sender.clone();
        spawner(
            Box::new(move || low_sender.send("low").unwrap()),
            Priority::Low,
        );
        let high_sender = order_sender.clone();
        spawner(
            Box::new(move || high_sender.send("critical").unwrap()),
            Priority::Critical,
        );
        drop(order_sender);
        release_sender.send(()).unwrap();
        assert_eq!(
            order_receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            "critical"
        );
        assert_eq!(
            order_receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            "low"
        );
    }

    #[test]
    fn the_scheduler_runs_jobs_on_pool_workers() {
        use crate::scheduler::{Scheduler, SchedulerConfig};
        let pool = WorkerPool::new(2);
        let scheduler = Scheduler::new(
            pool.spawner(),
            SchedulerConfig {
                max_running: 2,
                aging: Duration::from_secs(1),
            },
        );
        let (sender, receiver) = mpsc::channel();
        let first_sender = sender.clone();
        let first = scheduler.submit(Priority::Normal, None, move |_| {
            first_sender
                .send(std::thread::current().name().map(str::to_owned))
                .unwrap();
        });
        let second = scheduler.submit(Priority::Normal, None, move |_| {
            sender
                .send(std::thread::current().name().map(str::to_owned))
                .unwrap();
        });
        let names = [
            receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
        ];
        assert!(
            names
                .iter()
                .flatten()
                .all(|name| name.starts_with("vice-bg-"))
        );
        drop((first, second));
    }

    #[test]
    fn resizing_grows_and_shrinks_the_worker_count() {
        let pool = WorkerPool::new(1);
        pool.resize(3);
        assert_eq!(pool.snapshot().0, 3);
        assert_eq!(pool.snapshot().1, 3);
        pool.resize(1);
        wait_for(|| pool.snapshot().0 == 1);
    }

    #[test]
    fn dropping_every_handle_stops_the_workers() {
        let pool = WorkerPool::new(2);
        pool.resize(2);
        let shared = Arc::clone(&pool.shared);
        drop(pool);
        wait_for(|| {
            let state = lock(&shared);
            state.shutdown && state.workers == 0
        });
    }
}
