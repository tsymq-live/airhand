use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const DURABLE_CAP: usize = 4096;

pub struct Queue<T> {
    st: Mutex<State<T>>,
    cv: Condvar,
    cap: usize,
}

struct State<T> {
    durable: VecDeque<T>,
    lossy: VecDeque<T>,
    closed: bool,
}

impl<T> Queue<T> {
    pub fn new(cap: usize) -> Self {
        Self {
            st: Mutex::new(State {
                durable: VecDeque::new(),
                lossy: VecDeque::new(),
                closed: false,
            }),
            cv: Condvar::new(),
            cap,
        }
    }

    pub fn push(&self, v: T) -> bool {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed {
            return false;
        }
        if st.durable.len() >= DURABLE_CAP {
            st.durable.pop_front();
            tracing::error!(
                cap = DURABLE_CAP,
                "durable event queue exceeded capacity, dropping oldest event"
            );
        }
        st.durable.push_back(v);
        drop(st);
        self.cv.notify_one();
        true
    }

    pub fn push_lossy(&self, v: T) -> bool {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed || self.cap == 0 {
            return false;
        }
        if st.lossy.len() >= self.cap {
            st.lossy.pop_front();
            tracing::warn!("lossy queue full ({} items), dropping the oldest", self.cap);
        }
        st.lossy.push_back(v);
        drop(st);
        self.cv.notify_one();
        true
    }

    pub fn pop(&self, timeout: Duration) -> Option<T> {
        let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let (mut st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |s| {
                s.durable.is_empty() && s.lossy.is_empty() && !s.closed
            })
            .unwrap_or_else(|e| e.into_inner());
        st.durable.pop_front().or_else(|| st.lossy.pop_front())
    }

    pub fn close(&self) {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.cv.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn push_pop_close() {
        let q = Queue::new(2);
        assert!(q.push_lossy(1));
        assert!(q.push_lossy(2));
        assert!(q.push_lossy(3));
        assert_eq!(q.pop(Duration::ZERO), Some(2));
        assert_eq!(q.pop(Duration::ZERO), Some(3));
        assert_eq!(q.pop(Duration::from_millis(10)), None);
        q.close();
        assert!(!q.push(4));
        assert!(!q.push_lossy(5));
        assert!(q.is_closed());
    }

    #[test]
    fn durable_events_survive_lossy_flood() {
        let q = Queue::new(2);
        assert!(q.push("durable-1"));
        assert!(q.push("durable-2"));
        for i in 0..10 {
            assert!(q.push_lossy(match i {
                0 => "lossy-0",
                8 => "lossy-8",
                9 => "lossy-9",
                _ => "lossy-mid",
            }));
        }
        assert_eq!(q.pop(Duration::ZERO), Some("durable-1"));
        assert_eq!(q.pop(Duration::ZERO), Some("durable-2"));
        assert_eq!(q.pop(Duration::ZERO), Some("lossy-8"));
        assert_eq!(q.pop(Duration::ZERO), Some("lossy-9"));
        assert_eq!(q.pop(Duration::ZERO), None);
    }

    #[test]
    fn close_wakes_waiters() {
        let q = Arc::new(Queue::<u32>::new(4));
        let q2 = q.clone();
        let t = std::thread::spawn(move || {
            let start = Instant::now();
            let r = q2.pop(Duration::from_secs(10));
            (r, start.elapsed())
        });
        std::thread::sleep(Duration::from_millis(50));
        q.close();
        let (r, waited) = t.join().unwrap();
        assert_eq!(r, None);
        assert!(waited < Duration::from_secs(5));
    }
}
