use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

/// Thread-safe FIFO queue paired with a single [`Waker`] under one mutex so `push` and
/// `poll_pop` never suffer from a lost-wakeup race.
pub(crate) struct WakerQueue<T> {
    inner: Arc<Mutex<(VecDeque<T>, Option<Waker>)>>,
}

impl<T> Clone for WakerQueue<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> Default for WakerQueue<T> {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new((VecDeque::new(), None))),
        }
    }
}

impl<T> WakerQueue<T> {
    pub(crate) fn push(&self, item: T) {
        let waker = {
            let mut guard = self.inner.lock().unwrap();
            guard.0.push_back(item);
            guard.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub(crate) fn poll_pop(&self, cx: &mut Context<'_>) -> Poll<T> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(item) = guard.0.pop_front() {
            return Poll::Ready(item);
        }
        guard.1 = Some(cx.waker().clone());
        Poll::Pending
    }
}
