//! Threads for everything that takes longer than the window may stand still.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

type Job = Box<dyn FnOnce() + Send>;

pub struct Workers(Arc<Shared>);

#[derive(Default)]
struct Shared {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    now: VecDeque<Job>,
    later: VecDeque<Job>,
    closed: bool,
}

impl Workers {
    /// Starts `count` threads. They step back whenever the window or another program needs the
    /// processor.
    pub fn new(count: usize) -> Workers {
        let shared = Arc::new(Shared::default());
        for _ in 0..count {
            let shared = shared.clone();
            std::thread::spawn(move || {
                step_back();
                while let Some(job) = shared.next() {
                    // It has said on stderr what went wrong; the others go on.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            });
        }
        Workers(shared)
    }

    /// Work somebody is waiting for on the screen: it goes before all that waits.
    pub fn now(&self, job: impl FnOnce() + Send + 'static) {
        self.0.waiting.lock().unwrap().now.push_back(Box::new(job));
        self.0.changed.notify_one();
    }

    /// Work that is done in turn.
    pub fn later(&self, job: impl FnOnce() + Send + 'static) {
        self.0.waiting.lock().unwrap().later.push_back(Box::new(job));
        self.0.changed.notify_one();
    }
}

/// A thread for work that is soon out of date. While it is busy only the last wish is kept.
pub struct Latest {
    worker: Workers,
    wish: Arc<Mutex<Option<Job>>>,
}

impl Latest {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Latest {
        Latest { worker: Workers::new(1), wish: Default::default() }
    }

    pub fn ask(&self, job: impl FnOnce() + Send + 'static) {
        let overtaken = self.wish.lock().unwrap().replace(Box::new(job));
        if overtaken.is_none() {
            let wish = self.wish.clone();
            self.worker.now(move || {
                let job = wish.lock().unwrap().take();
                if let Some(job) = job {
                    job();
                }
            });
        }
    }
}

/// A thread for what there is only one of at a time, like a window that asks the user something. While
/// it is there, further wishes are dropped.
#[derive(Default)]
pub struct Single(Arc<AtomicBool>);

impl Single {
    /// Whether the job was begun.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) -> bool {
        struct Done(Arc<AtomicBool>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Relaxed);
            }
        }
        if self.0.swap(true, Ordering::Relaxed) {
            return false;
        }
        let done = Done(self.0.clone());
        std::thread::spawn(move || {
            let _done = done;
            job();
        });
        true
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.0.waiting.lock().unwrap().closed = true;
        self.0.changed.notify_all();
    }
}

impl Shared {
    fn next(&self) -> Option<Job> {
        let mut waiting = self.waiting.lock().unwrap();
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(job) = waiting.now.pop_front().or_else(|| waiting.later.pop_front()) {
                return Some(job);
            }
            waiting = self.changed.wait(waiting).unwrap();
        }
    }
}

/// Lets the window and other programs go first on this thread's processor.
pub fn step_back() {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    #[test]
    fn what_is_needed_now_goes_first() {
        let workers = Workers::new(1);
        let (open, gate) = channel::<()>();
        let (tell, told) = channel();
        // The only thread is busy while the others queue up.
        workers.later(move || gate.recv().unwrap());
        for (name, now) in [("a", false), ("b", false), ("c", true), ("d", true)] {
            let tell = tell.clone();
            let job = move || tell.send(name).unwrap();
            if now { workers.now(job) } else { workers.later(job) }
        }
        open.send(()).unwrap();
        let order: Vec<&str> = (0..4).map(|_| told.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(order, ["c", "d", "a", "b"]);
    }

    #[test]
    fn only_the_latest_wish_counts() {
        let latest = Latest::new();
        let (open, gate) = channel::<()>();
        let (tell, told) = channel();
        let begun = tell.clone();
        latest.ask(move || {
            begun.send("busy").unwrap();
            gate.recv().unwrap();
        });
        assert_eq!(told.recv_timeout(Duration::from_secs(5)), Ok("busy"));
        for name in ["a", "b", "c"] {
            let tell = tell.clone();
            latest.ask(move || tell.send(name).unwrap());
        }
        drop(tell);
        open.send(()).unwrap();
        // Nobody who could say anything else is left after that.
        let rest: Vec<&str> = told.iter().collect();
        assert_eq!(rest, ["c"]);
    }

    #[test]
    fn there_is_only_one_at_a_time() {
        let single = Single::default();
        let (open, gate) = channel::<()>();
        assert!(single.run(move || gate.recv().unwrap()));
        assert!(!single.run(|| {}), "the first is still there");
        open.send(()).unwrap();
        // Then there is room for the next, also after one that failed.
        let start = Instant::now();
        for job in [|| panic!("expected in this test"), || {}] {
            while !single.run(job) {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn a_failing_job_costs_no_thread() {
        let workers = Workers::new(1);
        let (tell, told) = channel();
        workers.now(|| panic!("expected in this test"));
        workers.now(move || tell.send(()).unwrap());
        told.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn several_jobs_run_at_once() {
        let workers = Workers::new(2);
        let (there, back) = (channel(), channel());
        // Each waits for the other.
        workers.later(move || there.0.send(back.1.recv_timeout(Duration::from_secs(5)).is_ok()).unwrap());
        let (tell, told) = channel();
        workers.later(move || {
            back.0.send(()).unwrap();
            tell.send(there.1.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        });
        assert!(told.recv_timeout(Duration::from_secs(5)).unwrap());
    }
}
