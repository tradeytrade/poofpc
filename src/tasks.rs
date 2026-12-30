//! Background work. The UI thread only ever polls; it never waits.

use crate::job::Job;
use eframe::egui;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// At most 30 screen updates per second come from background work.
const UPDATE_INTERVAL: Duration = Duration::from_millis(33);
/// A task that produces events faster than the UI takes them has to wait.
const MAX_PENDING: usize = 5_000;

/// Starts tasks and can cancel all of them when the app closes.
#[derive(Clone)]
pub struct Tasks {
    ctx: egui::Context,
    running: Arc<Mutex<Vec<Weak<Job>>>>,
}

struct Shared<E> {
    pending: Mutex<Vec<E>>,
    done: AtomicBool,
}

pub struct Task<E> {
    pub job: Arc<Job>,
    shared: Arc<Shared<E>>,
}

/// Marks the task as done even if its thread panics.
struct DoneGuard<E>(Arc<Shared<E>>, egui::Context);

impl<E> Drop for DoneGuard<E> {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Release);
        self.1.request_repaint();
    }
}

impl Tasks {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            ctx,
            running: Arc::default(),
        }
    }

    /// Runs `work` on its own thread. It reports events through the given function.
    pub fn start<E: Send + 'static>(
        &self,
        work: impl FnOnce(&Job, &mut dyn FnMut(E)) + Send + 'static,
    ) -> io::Result<Task<E>> {
        let job = Arc::new(Job::new()?);
        let mut running = self.running.lock().unwrap();
        running.retain(|j| j.strong_count() > 0);
        running.push(Arc::downgrade(&job));
        drop(running);

        let shared = Arc::new(Shared {
            pending: Mutex::new(Vec::new()),
            done: AtomicBool::new(false),
        });
        let guard = DoneGuard(shared.clone(), self.ctx.clone());
        let task = Task {
            job: job.clone(),
            shared: shared.clone(),
        };
        let ctx = self.ctx.clone();
        std::thread::Builder::new().spawn(move || {
            let _guard = guard;
            work(&job, &mut |event| {
                let mut pending = shared.pending.lock().unwrap();
                while pending.len() >= MAX_PENDING && !job.is_cancelled() {
                    drop(pending);
                    std::thread::sleep(Duration::from_millis(2));
                    pending = shared.pending.lock().unwrap();
                }
                if pending.is_empty() {
                    ctx.request_repaint_after(UPDATE_INTERVAL);
                }
                pending.push(event);
            });
        })?;
        Ok(task)
    }

    /// Waits until every task has ended. Returns whether that happened in time.
    pub fn wait(&self, patience: Duration) -> bool {
        let start = Instant::now();
        loop {
            let mut running = self.running.lock().unwrap();
            running.retain(|job| job.strong_count() > 0);
            if running.is_empty() {
                return true;
            }
            drop(running);
            if start.elapsed() > patience {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn cancel_all(&self) {
        for job in self.running.lock().unwrap().iter() {
            if let Some(job) = job.upgrade() {
                job.cancel();
            }
        }
    }
}

impl<E> Task<E> {
    /// The events since the last call, and whether the task has ended.
    pub fn poll(&self) -> (Vec<E>, bool) {
        // Read `done` first: events that arrive in between are then taken by this call.
        let done = self.shared.done.load(Ordering::Acquire);
        (
            std::mem::take(&mut self.shared.pending.lock().unwrap()),
            done,
        )
    }

    /// The only event of a task that reports one at its end. Stays empty until the task has ended, so
    /// that the event cannot get lost if it arrives a moment earlier.
    pub fn result(&self) -> Option<Option<E>> {
        let done = self.shared.done.load(Ordering::Acquire);
        done.then(|| self.shared.pending.lock().unwrap().pop())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect<E>(task: &Task<E>) -> Vec<E> {
        let end = Instant::now() + Duration::from_secs(10);
        let mut all = Vec::new();
        while Instant::now() < end {
            let (events, done) = task.poll();
            all.extend(events);
            if done {
                return all;
            }
        }
        panic!("the task did not end");
    }

    #[test]
    fn every_event_arrives_in_order_even_with_back_pressure() {
        let tasks = Tasks::new(egui::Context::default());
        let task = tasks
            .start(|_, emit| (0..20_000).for_each(&mut *emit))
            .unwrap();
        assert!(collect(&task).into_iter().eq(0..20_000));
    }

    #[test]
    fn a_result_that_arrives_before_the_end_is_not_lost() {
        let tasks = Tasks::new(egui::Context::default());
        let (reported, has_reported) = std::sync::mpsc::channel();
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        let task = tasks.start(move |_, emit| {
            emit("saved");
            reported.send(()).unwrap();
            let _ = wait.recv();
        });
        let task = task.unwrap();
        has_reported.recv().unwrap();
        assert_eq!(task.result(), None);
        drop(go_on);
        let start = Instant::now();
        loop {
            if let Some(result) = task.result() {
                break assert_eq!(result, Some("saved"));
            }
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn cancel_all_reaches_running_tasks() {
        let tasks = Tasks::new(egui::Context::default());
        let task: Task<()> = tasks
            .start(|job, _| {
                while !job.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
            .unwrap();
        tasks.cancel_all();
        collect(&task);
    }
}
