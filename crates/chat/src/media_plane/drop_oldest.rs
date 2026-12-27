use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use futures::future;

struct DropOldestInner {
    cap: usize,
    queue: VecDeque<Vec<u8>>,
    closed: bool,
    waker: Option<Waker>,
}

pub(super) struct DropOldestSender {
    inner: Arc<Mutex<DropOldestInner>>,
}

pub(super) struct DropOldestReceiver {
    inner: Arc<Mutex<DropOldestInner>>,
}

pub(super) fn drop_oldest_channel(cap: usize) -> (DropOldestSender, DropOldestReceiver) {
    let inner = Arc::new(Mutex::new(DropOldestInner {
        cap: cap.max(1),
        queue: VecDeque::with_capacity(cap.max(1) + 1),
        closed: false,
        waker: None,
    }));
    (
        DropOldestSender {
            inner: inner.clone(),
        },
        DropOldestReceiver { inner },
    )
}

impl DropOldestSender {
    pub(super) fn send(&self, frame: Vec<u8>) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if guard.closed {
            return false;
        }
        while guard.queue.len() >= guard.cap {
            guard.queue.pop_front();
        }
        guard.queue.push_back(frame);
        if let Some(w) = guard.waker.take() {
            w.wake();
        }
        true
    }

    fn close(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.closed = true;
        guard.queue.clear();
        if let Some(w) = guard.waker.take() {
            w.wake();
        }
    }
}

impl Drop for DropOldestSender {
    fn drop(&mut self) {
        self.close();
    }
}

impl DropOldestReceiver {
    pub(super) async fn recv(&mut self) -> Option<Vec<u8>> {
        future::poll_fn(|cx| {
            let mut guard = self.inner.lock().unwrap();
            if let Some(frame) = guard.queue.pop_front() {
                return Poll::Ready(Some(frame));
            }
            if guard.closed {
                return Poll::Ready(None);
            }
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

impl Drop for DropOldestReceiver {
    fn drop(&mut self) {
        let mut guard = self.inner.lock().unwrap();
        guard.closed = true;
        guard.queue.clear();
    }
}
