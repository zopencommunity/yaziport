//! z/OS stub of signal-hook-tokio: OS signal delivery is unreliable on
//! z/OS LE. The Signals stream never yields (terminal input arrives via
//! the crossterm event stream instead). Graceful shutdown on
//! SIGTERM/SIGHUP and job-control (Ctrl-Z) are not supported.
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

#[derive(Debug)]
pub struct Signals {
    _signals: Vec<i32>,
}

impl Signals {
    pub fn new<I: IntoIterator<Item = libc::c_int>>(signals: I) -> io::Result<Self> {
        Ok(Self {
            _signals: signals.into_iter().collect(),
        })
    }

    pub fn close(&mut self) {}
}

impl futures_core::stream::Stream for Signals {
    type Item = libc::c_int;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // z/OS: never yields
        Poll::Pending
    }
}
