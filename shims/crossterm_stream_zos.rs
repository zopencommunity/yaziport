use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

use futures_core::stream::Stream;

use crate::event::{sys, Event, InternalEvent};
use crate::event::source::EventSource as _;

/// A `Stream` over `crossterm` `Event`s.
///
/// z/OS implementation: a dedicated background thread polls the
/// (poll()-based) internal event source and forwards events over a
/// waker-notified queue. Dropping the stream stops the thread.
#[derive(Debug)]
pub struct EventStream {
    receiver: Receiver,
    _keep: std::sync::Arc<()>,
}

mod shim {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::task::Waker;

    pub struct Receiver {
        inner: Arc<Inner>,
    }

    impl std::fmt::Debug for Receiver {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Receiver").finish()
        }
    }

    pub struct Sender {
        inner: Arc<Inner>,
    }

    struct Inner {
        queue: Mutex<VecDeque<crate::event::Event>>,
        waker: Mutex<Option<Waker>>,
        closed: std::sync::atomic::AtomicBool,
    }

    impl Inner {
        fn wake(&self) {
            if let Some(w) = self.waker.lock().unwrap().take() {
                w.wake();
            }
        }
    }

    pub fn unbounded() -> (Sender, Receiver) {
        let inner = Arc::new(Inner {
            queue: Mutex::new(VecDeque::new()),
            waker: Mutex::new(None),
            closed: std::sync::atomic::AtomicBool::new(false),
        });
        (Sender { inner: inner.clone() }, Receiver { inner })
    }

    impl Sender {
        pub fn send(&self, ev: crate::event::Event) {
            if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            self.inner.queue.lock().unwrap().push_back(ev);
            self.inner.wake();
        }
    }

    impl Drop for Sender {
        fn drop(&mut self) {
            self.inner
                .closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.inner.wake();
        }
    }

    impl Receiver {
        pub fn poll_recv(
            &self,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<crate::event::Event>> {
            let mut q = self.inner.queue.lock().unwrap();
            if let Some(ev) = q.pop_front() {
                return std::task::Poll::Ready(Some(ev));
            }
            if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return std::task::Poll::Ready(None);
            }
            *self.inner.waker.lock().unwrap() = Some(cx.waker().clone());
            std::task::Poll::Pending
        }
    }
}

use shim::Receiver;

impl Default for EventStream {
    fn default() -> Self {
        Self::new()
    }
}

impl EventStream {
    pub fn new() -> Self {
        let (tx, rx) = shim::unbounded();
        let keep = std::sync::Arc::new(());
        let guard = keep.clone();
        std::thread::Builder::new()
            .name("crossterm-zos-eventstream".to_string())
            .spawn(move || {
                let mut source = sys::InternalEventSource::new().ok();
                let mut poll_dur = std::time::Duration::from_millis(16);
                loop {
                    if std::sync::Arc::strong_count(&guard) == 1 {
                        // only this thread holds it: EventStream was dropped
                        break;
                    }
                    if let Some(src) = source.as_mut() {
                        match src.try_read(Some(poll_dur)) {
                            Ok(Some(InternalEvent::Event(ev))) => tx.send(ev),
                            Ok(_) => {}
                            Err(_) => poll_dur = std::time::Duration::from_millis(100),
                        }
                    } else {
                        // no event source (no tty): idle
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            })
            .ok();
        EventStream {
            receiver: rx,
            _keep: keep,
        }
    }
}

impl Stream for EventStream {
    type Item = io::Result<Event>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.receiver.poll_recv(cx) {
            Poll::Ready(Some(ev)) => Poll::Ready(Some(Ok(ev))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}
