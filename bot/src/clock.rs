//! The time a run lives in.
//!
//! In the app every function here is the standard library's own. In tests a thread can join a
//! [`virtual_time::Domain`]: a clock that jumps to the next wake-up as soon as every thread in
//! the domain sleeps, so a script that waits for an hour finishes in moments and in the same
//! order. Threads outside a domain keep real time.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(not(test))]
pub use std::thread::{Builder, sleep};
#[cfg(test)]
pub use virtual_time::{Builder, sleep};

/// The current moment.
#[must_use]
pub fn now() -> Instant {
    #[cfg(test)]
    if let Some(at) = virtual_time::now() {
        return at;
    }
    Instant::now()
}

/// The time since this was first asked (in a test's domain, since the domain began).
#[must_use]
pub fn uptime() -> Duration {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    #[cfg(test)]
    if let Some(gone) = virtual_time::elapsed() {
        return gone;
    }
    START.get_or_init(Instant::now).elapsed()
}

/// The time since `at`.
#[must_use]
pub fn since(at: Instant) -> Duration {
    now().saturating_duration_since(at)
}

/// A pause on `cv` that ends when it is notified or after `time`.
pub fn wait_for<T>(
    cv: &parking_lot::Condvar,
    guard: &mut parking_lot::MutexGuard<'_, T>,
    time: Duration,
) {
    #[cfg(test)]
    if virtual_time::now().is_some() {
        parking_lot::MutexGuard::unlocked(guard, || sleep(time.min(Duration::from_millis(5))));
        return;
    }
    cv.wait_for(guard, time);
}

/// `rx.recv_timeout(time)`.
///
/// # Errors
/// When nothing arrives in time or the sender is gone.
pub fn recv_timeout<T>(rx: &Receiver<T>, time: Duration) -> Result<T, RecvTimeoutError> {
    #[cfg(test)]
    if virtual_time::now().is_some() {
        return virtual_time::recv_timeout(rx, time);
    }
    rx.recv_timeout(time)
}

/// `rx.recv()`.
///
/// # Errors
/// When the sender is gone.
pub fn recv<T>(rx: &Receiver<T>) -> Result<T, std::sync::mpsc::RecvError> {
    #[cfg(test)]
    while virtual_time::now().is_some() {
        match virtual_time::recv_timeout(rx, Duration::from_secs(1)) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(std::sync::mpsc::RecvError),
        }
    }
    rx.recv()
}

/// `thread.join()`.
///
/// # Errors
/// When the thread panicked.
pub fn join<T>(thread: JoinHandle<T>) -> std::thread::Result<T> {
    #[cfg(test)]
    while virtual_time::now().is_some() && !thread.is_finished() {
        sleep(Duration::from_millis(1));
    }
    thread.join()
}

#[cfg(test)]
pub(crate) mod virtual_time {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
    use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    /// How long nothing may happen, in real time, before the clock moves on although a thread
    /// still counts as working. That thread waits for a lock which a sleeping thread holds.
    const BLOCKED: Duration = Duration::from_millis(25);

    static BASE: LazyLock<Instant> = LazyLock::new(Instant::now);

    thread_local! {
        static DOMAIN: RefCell<Option<Arc<Domain>>> = const { RefCell::new(None) };
    }

    #[derive(Default)]
    struct Inner {
        now: Duration,
        working: usize,
        next_id: u64,
        sleepers: BTreeMap<(Duration, u64), ()>,
        steps: u64,
        forced: u64,
    }

    /// One clock and the threads that live by it.
    #[derive(Default)]
    pub(crate) struct Domain {
        inner: Mutex<Inner>,
        woken: Condvar,
    }

    /// Leaves the domain when the thread's work ends, also on a panic.
    struct Member(Arc<Domain>);

    impl Drop for Member {
        fn drop(&mut self) {
            DOMAIN.with(|d| *d.borrow_mut() = None);
            let mut inner = self.0.lock();
            inner.working -= 1;
            Domain::advance_if_idle(&mut inner);
            self.0.woken.notify_all();
        }
    }

    impl Domain {
        fn lock(&self) -> MutexGuard<'_, Inner> {
            self.inner.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn join_in(self: &Arc<Self>) {
            self.lock().working += 1;
        }

        fn enter(self: Arc<Self>) -> Member {
            DOMAIN.with(|d| *d.borrow_mut() = Some(Arc::clone(&self)));
            Member(self)
        }

        /// Runs `f` on this thread inside the domain.
        pub(crate) fn run<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
            self.join_in();
            let _member = Arc::clone(self).enter();
            f()
        }

        /// The virtual time gone by.
        pub(crate) fn elapsed(&self) -> Duration {
            self.lock().now
        }

        /// How often the clock had to move on although a thread was still at work.
        pub(crate) fn forced(&self) -> u64 {
            self.lock().forced
        }

        fn advance(inner: &mut Inner) {
            let Some((&(at, _), ())) = inner.sleepers.first_key_value() else {
                return;
            };
            inner.now = inner.now.max(at);
            inner.steps += 1;
            while let Some(entry) = inner.sleepers.first_entry().filter(|e| e.key().0 <= at) {
                entry.remove();
                inner.working += 1;
            }
        }

        fn advance_if_idle(inner: &mut Inner) {
            if inner.working == 0 {
                Self::advance(inner);
            }
        }

        fn sleep(&self, time: Duration) {
            let mut inner = self.lock();
            inner.next_id += 1;
            let key = (
                inner.now + time.max(Duration::from_micros(1)),
                inner.next_id,
            );
            inner.sleepers.insert(key, ());
            inner.steps += 1;
            inner.working -= 1;
            Self::advance_if_idle(&mut inner);
            self.woken.notify_all();
            while inner.sleepers.contains_key(&key) {
                let before = inner.steps;
                let (next, timed) = self
                    .woken
                    .wait_timeout(inner, BLOCKED)
                    .unwrap_or_else(PoisonError::into_inner);
                inner = next;
                if timed.timed_out() && inner.steps == before && inner.sleepers.contains_key(&key) {
                    inner.forced += 1;
                    Self::advance(&mut inner);
                    self.woken.notify_all();
                }
            }
        }
    }

    fn current() -> Option<Arc<Domain>> {
        DOMAIN.with(|d| d.borrow().clone())
    }

    pub(super) fn elapsed() -> Option<Duration> {
        current().map(|d| d.elapsed())
    }

    pub(super) fn now() -> Option<Instant> {
        elapsed().map(|gone| *BASE + gone)
    }

    pub fn sleep(time: Duration) {
        match current() {
            Some(domain) => domain.sleep(time),
            None => std::thread::sleep(time),
        }
    }

    pub(super) fn recv_timeout<T>(rx: &Receiver<T>, time: Duration) -> Result<T, RecvTimeoutError> {
        let end = super::now() + time;
        loop {
            match rx.try_recv() {
                Ok(got) => return Ok(got),
                Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
                Err(TryRecvError::Empty) => {}
            }
            let left = end.saturating_duration_since(super::now());
            if left.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            sleep(left.min(Duration::from_millis(50)));
        }
    }

    /// `std::thread::Builder` whose threads share the parent's clock.
    pub struct Builder(std::thread::Builder);

    impl Builder {
        #[must_use]
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            Self(std::thread::Builder::new())
        }

        #[must_use]
        pub fn name(self, name: String) -> Self {
            Self(self.0.name(name))
        }

        pub fn spawn<T: Send + 'static>(
            self,
            f: impl FnOnce() -> T + Send + 'static,
        ) -> io::Result<JoinHandle<T>> {
            let Some(domain) = current() else {
                return self.0.spawn(f);
            };
            domain.join_in();
            let theirs = Arc::clone(&domain);
            let spawned = self.0.spawn(move || {
                let _member = theirs.enter();
                f()
            });
            if spawned.is_err() {
                domain.lock().working -= 1;
            }
            spawned
        }
    }

    #[test]
    fn threads_in_a_domain_wait_without_real_time() {
        let domain = Arc::new(Domain::default());
        let real = Instant::now();
        let order = Arc::new(Mutex::new(Vec::new()));
        domain.run(|| {
            let from = super::now();
            let threads: Vec<_> = [30u64, 10, 20]
                .into_iter()
                .map(|mins| {
                    let order = Arc::clone(&order);
                    Builder::new()
                        .spawn(move || {
                            super::sleep(Duration::from_secs(mins * 60));
                            order.lock().unwrap().push(mins);
                        })
                        .unwrap()
                })
                .collect();
            for t in threads {
                super::join(t).unwrap();
            }
            assert!(super::since(from) >= Duration::from_secs(30 * 60));
        });
        assert_eq!(*order.lock().unwrap(), [10, 20, 30]);
        // Far below the half hour the threads wait, with room for a slow computer.
        assert!(real.elapsed() < Duration::from_secs(60));
        assert!(current().is_none());
    }
}
