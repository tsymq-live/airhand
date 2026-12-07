use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use bytes::Bytes;
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limit {
    pub messages: usize,
    pub bytes: usize,
}

pub(crate) struct Item<M> {
    pub bytes: Bytes,
    pub before: Option<usize>,
    pub meta: M,
}

pub(crate) struct Mail<M> {
    slots: Vec<Option<Bytes>>,
    held: Vec<usize>,
    items: VecDeque<Item<M>>,
    tail: Option<Bytes>,
    bytes: usize,
    pub closed: bool,
    pub finished: bool,
}

impl<M> Mail<M> {
    fn new(slots: usize) -> Self {
        Self {
            slots: vec![None; slots],
            held: vec![0; slots],
            items: VecDeque::new(),
            tail: None,
            bytes: 0,
            closed: false,
            finished: false,
        }
    }

    pub fn set(&mut self, slot: usize, bytes: Bytes) {
        self.slots[slot] = Some(bytes);
    }

    pub fn set_tail(&mut self, bytes: Bytes) {
        self.tail = Some(bytes);
    }

    pub fn full(&self, limit: Limit, extra: usize) -> bool {
        self.items.len() >= limit.messages
            || (self.bytes + extra > limit.bytes && !self.items.is_empty())
    }

    pub fn push_back(&mut self, item: Item<M>) {
        if let Some(i) = item.before {
            self.slots[i] = None;
            self.held[i] += 1;
        }
        self.bytes += item.bytes.len();
        self.items.push_back(item);
    }

    pub fn push_front(&mut self, bytes: Bytes, meta: M) {
        self.bytes += bytes.len();
        self.items.push_front(Item {
            bytes,
            before: None,
            meta,
        });
    }

    pub fn back(&self) -> Option<&Item<M>> {
        self.items.back()
    }

    pub fn pop_back(&mut self) -> Option<Item<M>> {
        let item = self.items.pop_back()?;
        self.taken(&item);
        Some(item)
    }

    pub fn items(&self) -> impl Iterator<Item = &Item<M>> {
        self.items.iter()
    }

    #[cfg(test)]
    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut Item<M>> {
        self.items.iter_mut()
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Item<M>) -> bool) -> usize {
        let before = self.items.len();
        let mut removed = Vec::new();
        self.items.retain(|i| {
            let k = keep(i);
            if !k {
                removed.push((i.bytes.len(), i.before));
            }
            k
        });
        for (len, slot) in removed {
            self.bytes -= len;
            if let Some(s) = slot {
                self.held[s] -= 1;
            }
        }
        before - self.items.len()
    }

    pub fn pop(&mut self) -> Option<Bytes> {
        for i in 0..self.slots.len() {
            if self.held[i] == 0
                && let Some(b) = self.slots[i].take()
            {
                return Some(b);
            }
        }
        if let Some(item) = self.items.pop_front() {
            self.taken(&item);
            return Some(item.bytes);
        }
        self.tail.take()
    }

    fn taken(&mut self, item: &Item<M>) {
        self.bytes -= item.bytes.len();
        if let Some(i) = item.before {
            self.held[i] -= 1;
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.items.clear();
        self.slots.iter_mut().for_each(|s| *s = None);
        self.tail = None;
        self.held.iter_mut().for_each(|h| *h = 0);
        self.bytes = 0;
    }
}

pub(crate) struct Mailbox<M> {
    state: Mutex<Mail<M>>,
    ready: Notify,
}

impl<M> Mailbox<M> {
    pub fn new(slots: usize) -> Self {
        Self {
            state: Mutex::new(Mail::new(slots)),
            ready: Notify::new(),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Mail<M>> {
        self.state.lock().unwrap()
    }

    pub fn wake(&self) {
        self.ready.notify_one();
    }

    pub async fn recv(&self, mut prepare: impl FnMut(&mut Mail<M>)) -> Option<Bytes> {
        loop {
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut m = self.lock();
                if m.closed {
                    return None;
                }
                prepare(&mut m);
                if let Some(b) = m.pop() {
                    return Some(b);
                }
                if m.finished {
                    return None;
                }
            }
            notified.await;
        }
    }

    pub fn try_recv(&self) -> Option<Bytes> {
        self.lock().pop()
    }

    pub fn finish(&self) {
        self.lock().finished = true;
        self.wake();
    }

    pub fn close(&self) {
        self.lock().close();
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(b: &'static [u8], before: Option<usize>) -> Item<()> {
        Item {
            bytes: Bytes::from_static(b),
            before,
            meta: (),
        }
    }

    #[test]
    fn slots_go_first_unless_held() {
        let q = Mailbox::<()>::new(2);
        let mut m = q.lock();
        m.push_back(item(b"a", None));
        m.set(1, Bytes::from_static(b"s1"));
        m.push_back(item(b"hello", Some(0)));
        m.set(0, Bytes::from_static(b"s0"));
        assert_eq!(m.pop().unwrap(), "s1");
        assert_eq!(m.pop().unwrap(), "a");
        assert_eq!(m.pop().unwrap(), "hello");
        assert_eq!(m.pop().unwrap(), "s0");
        assert!(m.pop().is_none());
        assert_eq!(m.bytes, 0);
    }

    #[test]
    fn limits_and_retain() {
        let q = Mailbox::<u8>::new(1);
        let mut m = q.lock();
        let limit = Limit {
            messages: 3,
            bytes: 4,
        };
        assert!(
            !m.full(limit, 100),
            "an empty queue takes one oversized message"
        );
        for (i, b) in [&b"ab"[..], b"cd"].into_iter().enumerate() {
            m.push_back(Item {
                bytes: Bytes::from(b),
                before: (i == 1).then_some(0),
                meta: i as u8,
            });
        }
        assert!(m.full(limit, 1));
        assert_eq!(m.retain(|i| i.meta == 0), 1);
        assert_eq!((m.bytes, m.held[0]), (2, 0));
        m.push_front(Bytes::from_static(b"z"), 9);
        assert_eq!(m.items().map(|i| i.meta).collect::<Vec<_>>(), [9, 0]);
        assert_eq!(m.pop_back().unwrap().meta, 0);
        m.close();
        assert!(m.closed && m.pop().is_none());
    }

    #[tokio::test]
    async fn the_writer_drains_then_ends() {
        let q = std::sync::Arc::new(Mailbox::<()>::new(0));
        let w = {
            let q = q.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                while let Some(b) = q.recv(|_| {}).await {
                    got.push(b);
                }
                got
            })
        };
        tokio::task::yield_now().await;
        q.lock().push_back(item(b"x", None));
        q.wake();
        q.lock().push_back(item(b"y", None));
        q.finish();
        assert_eq!(w.await.unwrap(), ["x", "y"]);
    }
}
