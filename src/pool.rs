//! A few background threads for previews and facts. The newest request runs
//! first, so what is on screen now comes before what was scrolled past.

use std::sync::{Condvar, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send>;
struct Pool {
    jobs: Mutex<Vec<Job>>,
    wake: Condvar,
}

pub async fn run<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    static P: OnceLock<Pool> = OnceLock::new();
    static START: std::sync::Once = std::sync::Once::new();
    let p = P.get_or_init(|| Pool { jobs: Mutex::new(vec![]), wake: Condvar::new() });
    START.call_once(|| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)) {
            std::thread::spawn(move || loop {
                let mut q = p.jobs.lock().unwrap();
                while q.is_empty() {
                    q = p.wake.wait(q).unwrap();
                }
                let j = q.pop().unwrap();
                drop(q);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(j));
            });
        }
    });
    let (tx, rx) = async_channel::bounded(1);
    p.jobs.lock().unwrap().push(Box::new(move || {
        // nobody is waiting any more: skip the work
        if !tx.is_closed() {
            let _ = tx.send_blocking(f());
        }
    }));
    p.wake.notify_one();
    rx.recv().await.ok()
}
