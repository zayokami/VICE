//! A small background scheduler with priority lanes, cooperative preemption,
//! cancellation, and keyed replacement.
//!
//! Jobs run on the GPUI background executor. The scheduler decides when a job
//! may start, so a burst of low-priority hashing cannot delay the archive or
//! texture work the user is looking at. Running jobs are cancelled through a
//! token; CPU-bound work must check the token to stop early.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
pub enum Priority {
    Low = 0,
    Normal = 1,
    High = 2,
    Critical = 3,
}

const LANES: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct SchedulerConfig {
    pub max_running: usize,
    /// A waiting job gains one priority level per interval, so low-priority
    /// work cannot starve behind a steady stream of previews.
    pub aging: Duration,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_running: auto_max_running(),
            aging: Duration::from_secs(2),
        }
    }
}

/// The slot count used when the user has not picked one.
pub fn auto_max_running() -> usize {
    let cpus = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(2);
    cpus.saturating_sub(1).clamp(2, 4)
}

#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn never() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled {
    /// The task panicked instead of being preempted or cancelled.
    pub panicked: bool,
}

impl Cancelled {
    pub const CANCELLED: Self = Self { panicked: false };
    pub const PANICKED: Self = Self { panicked: true };
}

impl std::fmt::Display for Cancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the background task was cancelled")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedulerStats {
    pub queued: usize,
    /// Running jobs, including ones that have already been cancelled.
    pub running: usize,
    /// Running jobs that still occupy a scheduling slot.
    pub active: usize,
    pub completed: u64,
    pub cancelled: u64,
    pub preempted: u64,
}

type Spawn = dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync;
type Start = Box<dyn FnOnce() + Send>;
type CancelCompletion = Box<dyn FnOnce() + Send>;

struct QueuedJob {
    id: u64,
    priority: Priority,
    key: Option<String>,
    enqueued: Instant,
    cancel: CancelToken,
    start: Start,
    cancel_completion: CancelCompletion,
}

struct RunningJob {
    priority: Priority,
    key: Option<String>,
    cancel: CancelToken,
    active: bool,
    cancel_completion: Option<CancelCompletion>,
}

struct State {
    queues: [VecDeque<QueuedJob>; LANES],
    running: HashMap<u64, RunningJob>,
    active: usize,
    completed: u64,
    cancelled: u64,
    preempted: u64,
}

struct Inner {
    spawn: Arc<Spawn>,
    max_running: AtomicUsize,
    aging: Duration,
    next_id: AtomicU64,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct Scheduler {
    inner: Arc<Inner>,
}

impl Scheduler {
    pub fn new(
        spawn: impl Fn(Box<dyn FnOnce() + Send>) + Send + Sync + 'static,
        config: SchedulerConfig,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                spawn: Arc::new(spawn),
                max_running: AtomicUsize::new(config.max_running.max(1)),
                aging: config.aging,
                next_id: AtomicU64::new(1),
                state: Mutex::new(State {
                    queues: std::array::from_fn(|_| VecDeque::new()),
                    running: HashMap::new(),
                    active: 0,
                    completed: 0,
                    cancelled: 0,
                    preempted: 0,
                }),
            }),
        }
    }

    /// Enqueues a blocking job and returns a future for its result. Dropping
    /// the future cancels the job. A job with the same key replaces queued work
    /// and running non-Critical work that carries it.
    pub fn submit<T, F>(&self, priority: Priority, key: Option<String>, work: F) -> Job<T>
    where
        T: Send + 'static,
        F: FnOnce(CancelToken) -> T + Send + 'static,
    {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = CancelToken::default();
        let state = Arc::new(JobState::new());
        let start_state = state.clone();
        let start_cancel = cancel.clone();
        let start_scheduler = self.clone();
        let start: Start = Box::new(move || {
            if start_cancel.is_cancelled() {
                start_state.complete(Err(Cancelled::CANCELLED));
                start_scheduler.finish(id);
                return;
            }
            crate::crash::set_job_panic_suppressed(true);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                work(start_cancel.clone())
            }));
            crate::crash::set_job_panic_suppressed(false);
            match outcome {
                Ok(value) if !start_cancel.is_cancelled() => start_state.complete(Ok(value)),
                Ok(_) => start_state.complete(Err(Cancelled::CANCELLED)),
                Err(_) => start_state.complete(Err(Cancelled::PANICKED)),
            }
            start_scheduler.finish(id);
        });
        let cancel_state = state.clone();
        let cancel_completion: CancelCompletion =
            Box::new(move || cancel_state.complete(Err(Cancelled::CANCELLED)));
        let job = Job {
            id,
            state: state.clone(),
            scheduler: self.clone(),
        };

        let (cancels, starts) = {
            let mut state = self.inner.state.lock().unwrap();
            let mut cancels = Vec::new();

            if let Some(key) = key.as_deref() {
                let mut replaced = 0;
                for queue in &mut state.queues {
                    let mut index = 0;
                    while index < queue.len() {
                        if queue[index].key.as_deref() == Some(key) {
                            let old = queue.remove(index).expect("a queued job");
                            old.cancel.0.store(true, Ordering::Relaxed);
                            replaced += 1;
                            cancels.push(old.cancel_completion);
                        } else {
                            index += 1;
                        }
                    }
                }
                state.cancelled += replaced;
                let running: Vec<u64> = state
                    .running
                    .iter()
                    .filter(|(_, job)| {
                        job.key.as_deref() == Some(key)
                            && job.priority < Priority::Critical
                            && job.cancel_completion.is_some()
                    })
                    .map(|(id, _)| *id)
                    .collect();
                for running_id in running {
                    let mut was_active = false;
                    let mut completion = None;
                    if let Some(job) = state.running.get_mut(&running_id) {
                        was_active = job.active;
                        job.active = false;
                        job.cancel.0.store(true, Ordering::Relaxed);
                        completion = job.cancel_completion.take();
                    }
                    if was_active {
                        state.active = state.active.saturating_sub(1);
                    }
                    state.cancelled += 1;
                    if let Some(completion) = completion {
                        cancels.push(completion);
                    }
                }
            }

            let max_running = self.inner.max_running.load(Ordering::Relaxed).max(1);
            while state.active >= max_running {
                let preempt = state
                    .running
                    .iter()
                    .filter(|(_, job)| {
                        job.active && job.priority < priority && job.cancel_completion.is_some()
                    })
                    .min_by_key(|(_, job)| job.priority)
                    .map(|(id, _)| *id);
                let Some(preempt) = preempt else {
                    break;
                };
                let mut completion = None;
                if let Some(job) = state.running.get_mut(&preempt) {
                    job.active = false;
                    job.cancel.0.store(true, Ordering::Relaxed);
                    completion = job.cancel_completion.take();
                }
                state.active = state.active.saturating_sub(1);
                state.cancelled += 1;
                state.preempted += 1;
                if let Some(completion) = completion {
                    cancels.push(completion);
                }
            }

            state.queues[priority as usize].push_back(QueuedJob {
                id,
                priority,
                key,
                enqueued: Instant::now(),
                cancel: cancel.clone(),
                start,
                cancel_completion,
            });
            let starts = dispatch(&self.inner, &mut state);
            (cancels, starts)
        };

        for cancel in cancels {
            cancel();
        }
        for start in starts {
            (self.inner.spawn)(start);
        }
        job
    }

    /// Cancels queued and running jobs whose key matches exactly.
    pub fn cancel_key(&self, key: &str) {
        self.cancel_matching(|job_key| job_key == Some(key));
    }

    /// Cancels queued and running jobs whose key starts with `prefix`.
    pub fn cancel_prefix(&self, prefix: &str) {
        self.cancel_matching(|job_key| job_key.is_some_and(|key| key.starts_with(prefix)));
    }

    fn cancel_matching(&self, matches: impl Fn(Option<&str>) -> bool) {
        let (cancels, starts) = {
            let mut state = self.inner.state.lock().unwrap();
            let mut cancels = Vec::new();
            let mut removed = 0;
            for queue in &mut state.queues {
                let mut index = 0;
                while index < queue.len() {
                    if matches(queue[index].key.as_deref()) {
                        let job = queue.remove(index).expect("a queued job");
                        job.cancel.0.store(true, Ordering::Relaxed);
                        removed += 1;
                        cancels.push(job.cancel_completion);
                    } else {
                        index += 1;
                    }
                }
            }
            state.cancelled += removed;
            let running: Vec<u64> = state
                .running
                .iter()
                .filter(|(_, job)| job.cancel_completion.is_some() && matches(job.key.as_deref()))
                .map(|(id, _)| *id)
                .collect();
            for running_id in running {
                let mut was_active = false;
                let mut completion = None;
                if let Some(job) = state.running.get_mut(&running_id) {
                    was_active = job.active;
                    job.active = false;
                    job.cancel.0.store(true, Ordering::Relaxed);
                    completion = job.cancel_completion.take();
                }
                if was_active {
                    state.active = state.active.saturating_sub(1);
                    state.cancelled += 1;
                }
                if let Some(completion) = completion {
                    cancels.push(completion);
                }
            }
            let starts = dispatch(&self.inner, &mut state);
            (cancels, starts)
        };
        for cancel in cancels {
            cancel();
        }
        for start in starts {
            (self.inner.spawn)(start);
        }
    }

    /// Changes the number of jobs that may run at once. Lowering the limit
    /// lets current jobs finish but starts nothing new until a slot is free.
    pub fn set_max_running(&self, max: usize) {
        self.inner.max_running.store(max.max(1), Ordering::Relaxed);
        let starts = {
            let mut state = self.inner.state.lock().unwrap();
            dispatch(&self.inner, &mut state)
        };
        for start in starts {
            (self.inner.spawn)(start);
        }
    }

    pub fn max_running(&self) -> usize {
        self.inner.max_running.load(Ordering::Relaxed)
    }

    pub fn stats(&self) -> SchedulerStats {
        let state = self.inner.state.lock().unwrap();
        SchedulerStats {
            queued: state.queues.iter().map(VecDeque::len).sum(),
            running: state.running.len(),
            active: state.active,
            completed: state.completed,
            cancelled: state.cancelled,
            preempted: state.preempted,
        }
    }

    fn finish(&self, id: u64) {
        let starts = {
            let mut state = self.inner.state.lock().unwrap();
            let Some(job) = state.running.remove(&id) else {
                return;
            };
            if job.active {
                state.active = state.active.saturating_sub(1);
            }
            state.completed += 1;
            dispatch(&self.inner, &mut state)
        };
        for start in starts {
            (self.inner.spawn)(start);
        }
    }

    fn cancel(&self, id: u64) {
        let (cancels, starts) = {
            let mut state = self.inner.state.lock().unwrap();
            let mut cancels = Vec::new();
            let mut found = false;
            for queue in &mut state.queues {
                if let Some(index) = queue.iter().position(|job| job.id == id) {
                    let job = queue.remove(index).expect("a queued job");
                    job.cancel.0.store(true, Ordering::Relaxed);
                    state.cancelled += 1;
                    cancels.push(job.cancel_completion);
                    found = true;
                    break;
                }
            }
            if !found {
                let mut was_active = false;
                let mut completion = None;
                if let Some(job) = state.running.get_mut(&id) {
                    was_active = job.active;
                    job.active = false;
                    job.cancel.0.store(true, Ordering::Relaxed);
                    completion = job.cancel_completion.take();
                }
                if was_active {
                    state.active = state.active.saturating_sub(1);
                    state.cancelled += 1;
                }
                if let Some(completion) = completion {
                    cancels.push(completion);
                }
            }
            let starts = dispatch(&self.inner, &mut state);
            (cancels, starts)
        };
        for cancel in cancels {
            cancel();
        }
        for start in starts {
            (self.inner.spawn)(start);
        }
    }
}

fn effective_priority(
    priority: Priority,
    enqueued: Instant,
    now: Instant,
    aging: Duration,
) -> usize {
    if aging.is_zero() {
        return LANES - 1;
    }
    let levels =
        (now.duration_since(enqueued).as_nanos() / aging.as_nanos().max(1)).min(3) as usize;
    (priority as usize).saturating_add(levels).min(LANES - 1)
}

fn pick(state: &State, aging: Duration, now: Instant) -> Option<usize> {
    let mut best: Option<(usize, usize, Priority, Instant)> = None;
    for (index, queue) in state.queues.iter().enumerate() {
        let Some(job) = queue.front() else {
            continue;
        };
        let effective = effective_priority(job.priority, job.enqueued, now, aging);
        let better = match best {
            None => true,
            Some((_, best_effective, best_priority, best_enqueued)) => {
                effective > best_effective
                    || (effective == best_effective
                        && (job.enqueued < best_enqueued
                            || (job.enqueued == best_enqueued && job.priority > best_priority)))
            }
        };
        if better {
            best = Some((index, effective, job.priority, job.enqueued));
        }
    }
    best.map(|(index, ..)| index)
}

fn dispatch(inner: &Inner, state: &mut State) -> Vec<Start> {
    let now = Instant::now();
    let mut starts = Vec::new();
    while state.active < inner.max_running.load(Ordering::Relaxed).max(1) {
        let Some(index) = pick(state, inner.aging, now) else {
            break;
        };
        let job = state.queues[index].pop_front().expect("a queued job");
        if job.cancel.is_cancelled() {
            continue;
        }
        state.active += 1;
        state.running.insert(
            job.id,
            RunningJob {
                priority: job.priority,
                key: job.key,
                cancel: job.cancel,
                active: true,
                cancel_completion: Some(job.cancel_completion),
            },
        );
        starts.push(job.start);
    }
    starts
}

struct JobInner<T> {
    result: Option<Result<T, Cancelled>>,
    waker: Option<Waker>,
    done: bool,
}

struct JobState<T> {
    inner: Mutex<JobInner<T>>,
}

impl<T> JobState<T> {
    fn new() -> Self {
        Self {
            inner: Mutex::new(JobInner {
                result: None,
                waker: None,
                done: false,
            }),
        }
    }

    fn complete(&self, result: Result<T, Cancelled>) {
        let waker = {
            let mut inner = self.inner.lock().unwrap();
            if inner.done {
                return;
            }
            inner.done = true;
            inner.result = Some(result);
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn is_done(&self) -> bool {
        self.inner.lock().unwrap().done
    }
}

/// The result of a scheduled job. Dropping it before completion cancels work
/// that has not started and asks running work to stop.
pub struct Job<T> {
    id: u64,
    state: Arc<JobState<T>>,
    scheduler: Scheduler,
}

impl<T> Future for Job<T> {
    type Output = Result<T, Cancelled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut inner = self.state.inner.lock().unwrap();
        if let Some(result) = inner.result.take() {
            return Poll::Ready(result);
        }
        inner.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        if !self.state.is_done() {
            self.scheduler.cancel(self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type ManualJobs = Arc<Mutex<VecDeque<Box<dyn FnOnce() + Send>>>>;

    #[derive(Clone, Default)]
    struct ManualSpawner {
        jobs: ManualJobs,
    }

    impl ManualSpawner {
        fn closure(&self) -> impl Fn(Box<dyn FnOnce() + Send>) + Send + Sync + 'static {
            let jobs = self.jobs.clone();
            move |job| jobs.lock().unwrap().push_back(job)
        }

        fn run_next(&self) -> bool {
            let job = self.jobs.lock().unwrap().pop_front();
            match job {
                Some(job) => {
                    job();
                    true
                }
                None => false,
            }
        }

        fn run_all(&self) {
            while self.run_next() {}
        }
    }

    fn scheduler(max_running: usize) -> (Scheduler, ManualSpawner) {
        let spawner = ManualSpawner::default();
        let scheduler = Scheduler::new(
            spawner.closure(),
            SchedulerConfig {
                max_running,
                aging: Duration::from_secs(3600),
            },
        );
        (scheduler, spawner)
    }

    fn drive<T>(job: &mut Job<T>, spawner: &ManualSpawner) -> Result<T, Cancelled> {
        let mut context = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(result) = Pin::new(&mut *job).poll(&mut context) {
                return result;
            }
            assert!(spawner.run_next(), "the job never started");
        }
    }

    #[test]
    fn a_panicking_job_is_reported_as_panicked() {
        let (scheduler, spawner) = scheduler(1);
        let mut job = scheduler.submit(Priority::Normal, None, |_| -> () {
            panic!("scheduled panic");
        });
        spawner.run_all();
        assert_eq!(drive(&mut job, &spawner), Err(Cancelled::PANICKED));
    }

    #[test]
    fn higher_priority_preempts_a_lower_running_job() {
        let (scheduler, spawner) = scheduler(1);
        let mut low = scheduler.submit(Priority::Low, None, |_| "low");
        let mut high = scheduler.submit(Priority::High, None, |_| "high");
        let stats = scheduler.stats();
        assert_eq!(stats.preempted, 1);
        assert_eq!(stats.cancelled, 1);
        spawner.run_all();
        assert_eq!(drive(&mut high, &spawner), Ok("high"));
        assert_eq!(drive(&mut low, &spawner), Err(Cancelled::CANCELLED));
    }

    #[test]
    fn same_priority_jobs_run_in_order_and_respect_the_slot_limit() {
        let (scheduler, spawner) = scheduler(1);
        let mut first = scheduler.submit(Priority::Normal, None, |_| 1);
        let mut second = scheduler.submit(Priority::Normal, None, |_| 2);
        assert_eq!(scheduler.stats().queued, 1);
        spawner.run_all();
        assert_eq!(drive(&mut first, &spawner), Ok(1));
        assert_eq!(drive(&mut second, &spawner), Ok(2));
    }

    #[test]
    fn a_repeated_key_replaces_the_previous_job() {
        let (scheduler, spawner) = scheduler(1);
        let mut old = scheduler.submit(Priority::High, Some("headers".into()), |_| "old");
        let mut new = scheduler.submit(Priority::High, Some("headers".into()), |_| "new");
        spawner.run_all();
        assert_eq!(drive(&mut new, &spawner), Ok("new"));
        assert_eq!(drive(&mut old, &spawner), Err(Cancelled::CANCELLED));
    }

    #[test]
    fn a_dropped_job_is_removed_from_the_queue() {
        let (scheduler, spawner) = scheduler(1);
        let running = scheduler.submit(Priority::High, None, |_| 1);
        let queued = scheduler.submit(Priority::Low, None, |_| 2);
        drop(queued);
        assert_eq!(scheduler.stats().queued, 0);
        spawner.run_all();
        drop(running);
    }

    #[test]
    fn critical_work_is_not_preempted() {
        let (scheduler, spawner) = scheduler(1);
        let mut critical = scheduler.submit(Priority::Critical, None, |_| "critical");
        let mut high = scheduler.submit(Priority::High, None, |_| "high");
        assert_eq!(scheduler.stats().preempted, 0);
        spawner.run_all();
        assert_eq!(drive(&mut critical, &spawner), Ok("critical"));
        assert_eq!(drive(&mut high, &spawner), Ok("high"));
    }

    #[test]
    fn the_slot_limit_bounds_concurrent_jobs() {
        let (scheduler, spawner) = scheduler(2);
        let mut first = scheduler.submit(Priority::Normal, None, |_| 1);
        let mut second = scheduler.submit(Priority::Normal, None, |_| 2);
        let mut third = scheduler.submit(Priority::Normal, None, |_| 3);
        let stats = scheduler.stats();
        assert_eq!(stats.running, 2);
        assert_eq!(stats.active, 2);
        assert_eq!(stats.queued, 1);
        spawner.run_all();
        assert_eq!(drive(&mut first, &spawner), Ok(1));
        assert_eq!(drive(&mut second, &spawner), Ok(2));
        assert_eq!(drive(&mut third, &spawner), Ok(3));
    }

    #[test]
    fn raising_the_slot_limit_starts_queued_work() {
        let (scheduler, spawner) = scheduler(1);
        let mut first = scheduler.submit(Priority::Normal, None, |_| 1);
        let mut second = scheduler.submit(Priority::Normal, None, |_| 2);
        assert_eq!(scheduler.stats().queued, 1);
        scheduler.set_max_running(2);
        assert_eq!(scheduler.max_running(), 2);
        assert_eq!(scheduler.stats().queued, 0);
        assert_eq!(scheduler.stats().running, 2);
        spawner.run_all();
        assert_eq!(drive(&mut first, &spawner), Ok(1));
        assert_eq!(drive(&mut second, &spawner), Ok(2));
    }

    #[test]
    fn cancelling_by_key_frees_the_slot_for_other_work() {
        let (scheduler, spawner) = scheduler(1);
        let mut surface = scheduler.submit(Priority::High, Some("focus".into()), |_| 1);
        let mut other = scheduler.submit(Priority::Normal, Some("other".into()), |_| 2);
        scheduler.cancel_key("focus");
        assert_eq!(scheduler.stats().queued, 0);
        spawner.run_all();
        assert_eq!(drive(&mut surface, &spawner), Err(Cancelled::CANCELLED));
        assert_eq!(drive(&mut other, &spawner), Ok(2));
    }

    #[test]
    fn cancelling_a_running_job_lets_the_next_one_start() {
        let (scheduler, spawner) = scheduler(1);
        let running = scheduler.submit(Priority::Normal, None, |_| 1);
        let mut next = scheduler.submit(Priority::Normal, None, |_| 2);
        drop(running);
        assert!(scheduler.stats().active <= 1);
        spawner.run_all();
        assert_eq!(drive(&mut next, &spawner), Ok(2));
    }
}
