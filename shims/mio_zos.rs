//! z/OS implementation of the mio 1.x API over libc::poll().
//!
//! mio upstream needs epoll/kqueue/IOCP, none of which z/OS has. This
//! overlay provides the exact API surface tokio uses (Poll, Registry,
//! Events, Event, Interest, Token, Waker, unix::SourceFd, net stubs)
//! implemented with a registration table + libc::poll().
//!
//! Notes:
//! - Level-triggered semantics (poll is level-triggered). Tokio works
//!   with this; readiness may re-report until data is drained.
//! - Waker is a self-pipe registered under the given token.
//! - mio::net types are stubs that error at runtime; tokio's net
//!   feature should be disabled by the port (z/OS has no socket
//!   bindings in libc-zos for this purpose).

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Token
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Token(pub usize);

impl From<usize> for Token {
    fn from(v: usize) -> Self {
        Token(v)
    }
}

impl From<Token> for usize {
    fn from(v: Token) -> Self {
        v.0
    }
}

// ---------------------------------------------------------------------------
// Interest
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Interest(Option<u8>);

impl Interest {
    pub const READABLE: Interest = Interest(Some(1));
    pub const WRITABLE: Interest = Interest(Some(2));
    pub const AIO: Interest = Interest(Some(4));
    pub const LIO: Interest = Interest(Some(8));
    pub const PRIORITY: Interest = Interest(Some(16));

    pub const fn add(self, other: Interest) -> Interest {
        match (self.0, other.0) {
            (Some(a), Some(b)) => Interest(Some(a | b)),
            _ => Interest(None),
        }
    }

    pub fn remove(self, other: Interest) -> Option<Interest> {
        let (Some(a), Some(b)) = (self.0, other.0) else {
            return Some(self);
        };
        let v = a & !b;
        if v == 0 {
            None
        } else {
            Some(Interest(Some(v)))
        }
    }

    pub const fn is_readable(self) -> bool {
        matches!(self.0, Some(v) if v & 1 != 0)
    }

    pub const fn is_writable(self) -> bool {
        matches!(self.0, Some(v) if v & 2 != 0)
    }

    pub const fn is_aio(self) -> bool {
        false
    }

    pub const fn is_lio(self) -> bool {
        false
    }

    pub const fn is_priority(self) -> bool {
        matches!(self.0, Some(v) if v & 16 != 0)
    }

    pub(crate) fn to_poll(self) -> libc::c_short {
        let mut events = 0;
        if let Some(v) = self.0 {
            if v & 1 != 0 {
                events |= libc::POLLIN;
            }
            if v & 2 != 0 {
                events |= libc::POLLOUT;
            }
            if v & 16 != 0 {
                events |= libc::POLLPRI;
            }
        }
        events
    }
}

// Re-export everything tokio expects under `mio::event`
pub mod event {
    pub use crate::{Event, Events};
    pub use crate::Source;
}

impl std::ops::BitOr for Interest {
    type Output = Interest;
    fn bitor(self, rhs: Interest) -> Interest {
        self.add(rhs)
    }
}

impl std::ops::BitOrAssign for Interest {
    fn bitor_assign(&mut self, rhs: Interest) {
        *self = self.add(rhs);
    }
}

// ---------------------------------------------------------------------------
// Source trait
// ---------------------------------------------------------------------------
pub trait Source {
    fn register(
        &mut self,
        registry: &Registry,
        token: Token,
        interests: Interest,
    ) -> io::Result<()>;
    fn reregister(
        &mut self,
        registry: &Registry,
        token: Token,
        interests: Interest,
    ) -> io::Result<()>;
    fn deregister(&mut self, registry: &Registry) -> io::Result<()>;
}

// ---------------------------------------------------------------------------
// Registration table (shared between Poll / Registry / Waker)
// ---------------------------------------------------------------------------
#[derive(Default)]
struct Inner {
    // fd -> (token, interest)
    registrations: HashMap<i32, (Token, Interest)>,
    // read end of waker pipes -> write end
    wakers: HashMap<i32, i32>,
}

impl Inner {
    fn add(&mut self, fd: i32, token: Token, interest: Interest) {
        self.registrations.insert(fd, (token, interest));
    }
}

// ---------------------------------------------------------------------------
// Poll / Registry
// ---------------------------------------------------------------------------
pub struct Poll {
    registry: Registry,
}

#[derive(Clone)]
pub struct Registry {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for Poll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Poll").finish()
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").finish()
    }
}

impl Poll {
    pub fn new() -> io::Result<Poll> {
        Ok(Poll {
            registry: Registry {
                inner: Arc::new(Mutex::new(Inner::default())),
            },
        })
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn poll(&mut self, events: &mut Events, timeout: Option<Duration>) -> io::Result<()> {
        events.clear();

        let mut pfds: Vec<libc::pollfd> = {
            let inner = self.registry.inner.lock().unwrap();
            inner
                .registrations
                .iter()
                .map(|(&fd, &(_, interest))| libc::pollfd {
                    fd,
                    events: interest.to_poll(),
                    revents: 0,
                })
                .collect()
        };

        let timeout_ms = match timeout {
            Some(d) => {
                if d.is_zero() {
                    0
                } else {
                    d.as_millis().min(i32::MAX as u128) as i32
                }
            }
            None => -1,
        };

        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as _, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(());
        }

        // map ready fds back to tokens
        let inner = self.registry.inner.lock().unwrap();
        for pfd in pfds {
            if pfd.revents == 0 {
                continue;
            }
            if let Some(&(token, _)) = inner.registrations.get(&pfd.fd) {
                // drain waker pipes so the token does not re-fire forever
                if let Some(&wfd) = inner.wakers.get(&pfd.fd) {
                    let mut buf = [0u8; 64];
                    unsafe {
                        let _ = libc::read(pfd.fd, buf.as_mut_ptr() as *mut _, 64);
                        let _ = wfd; // write end unused on read side
                    }
                }
                events.push(Event {
                    token,
                    readable: pfd.revents & (libc::POLLIN | libc::POLLPRI | libc::POLLHUP) != 0,
                    writable: pfd.revents & libc::POLLOUT != 0,
                    error: pfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0,
                    read_closed: pfd.revents & libc::POLLHUP != 0,
                    write_closed: pfd.revents & (libc::POLLERR) != 0,
                });
            }
        }
        Ok(())
    }
}

impl Registry {
    pub fn register<S: Source>(
        &self,
        source: &mut S,
        token: Token,
        interests: Interest,
    ) -> io::Result<()> {
        source.register(self, token, interests)
    }

    pub fn reregister<S: Source>(
        &self,
        source: &mut S,
        token: Token,
        interests: Interest,
    ) -> io::Result<()> {
        source.reregister(self, token, interests)
    }

    pub fn deregister<S: Source>(&self, source: &mut S) -> io::Result<()> {
        source.deregister(self)
    }

    pub fn try_clone(&self) -> io::Result<Registry> {
        Ok(self.clone())
    }

    // ----- internal API used by Source impls and Waker -----

    pub(crate) fn add_fd(&self, fd: i32, token: Token, interest: Interest) -> io::Result<()> {
        self.inner.lock().unwrap().add(fd, token, interest);
        Ok(())
    }

    pub(crate) fn remove_fd(&self, fd: i32) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        inner.registrations.remove(&fd);
        if let Some(wfd) = inner.wakers.remove(&fd) {
            unsafe {
                libc::close(wfd);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Events / Event
// ---------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct Event {
    token: Token,
    readable: bool,
    writable: bool,
    error: bool,
    read_closed: bool,
    write_closed: bool,
}

impl Event {
    pub fn token(&self) -> Token {
        self.token
    }
    pub fn is_readable(&self) -> bool {
        self.readable
    }
    pub fn is_writable(&self) -> bool {
        self.writable
    }
    pub fn is_error(&self) -> bool {
        self.error
    }
    pub fn is_read_closed(&self) -> bool {
        self.read_closed
    }
    pub fn is_write_closed(&self) -> bool {
        self.write_closed
    }
    pub fn is_priority(&self) -> bool {
        false
    }
    pub fn is_aio(&self) -> bool {
        false
    }
    pub fn is_lio(&self) -> bool {
        false
    }
}

#[derive(Debug, Default)]
pub struct Events {
    inner: Vec<Event>,
}

impl Events {
    pub fn with_capacity(_capacity: usize) -> Events {
        Events::default()
    }

    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Event> {
        self.inner.iter()
    }

    fn push(&mut self, event: Event) {
        self.inner.push(event);
    }
}

impl<'a> IntoIterator for &'a Events {
    type Item = &'a Event;
    type IntoIter = std::slice::Iter<'a, Event>;
    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter()
    }
}

// ---------------------------------------------------------------------------
// Waker (self-pipe)
// ---------------------------------------------------------------------------
#[derive(Debug)]
pub struct Waker {
    write_fd: i32,
    read_fd: i32,
}

impl Waker {
    pub fn new(registry: &Registry, token: Token) -> io::Result<Waker> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let (rfd, wfd) = (fds[0], fds[1]);
        // non-blocking write end so concurrent wakes never block
        unsafe {
            let flags = libc::fcntl(wfd, libc::F_GETFL, 0);
            libc::fcntl(wfd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        registry.add_fd(rfd, token, Interest::READABLE)?;
        registry.inner.lock().unwrap().wakers.insert(rfd, wfd);
        Ok(Waker {
            write_fd: wfd,
            read_fd: rfd,
        })
    }

    pub fn wake(&self) -> io::Result<()> {
        let byte = [1u8; 1];
        let rc = unsafe {
            libc::write(self.write_fd, byte.as_ptr() as *const libc::c_void, 1)
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            // EAGAIN means the pipe is full: a wake is already pending
            if err.kind() == io::ErrorKind::WouldBlock {
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn reset(&self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Waker {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.write_fd);
            libc::close(self.read_fd);
        }
    }
}

// ---------------------------------------------------------------------------
// unix module: SourceFd + Source impls for std types
// ---------------------------------------------------------------------------
pub mod unix {
    use super::*;

    #[derive(Debug)]
    pub struct SourceFd<'a>(pub &'a i32);

    impl Source for SourceFd<'_> {
        fn register(
            &mut self,
            registry: &Registry,
            token: Token,
            interests: Interest,
        ) -> io::Result<()> {
            registry.add_fd(*self.0, token, interests)
        }

        fn reregister(
            &mut self,
            registry: &Registry,
            token: Token,
            interests: Interest,
        ) -> io::Result<()> {
            registry.add_fd(*self.0, token, interests)
        }

        fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
            registry.remove_fd(*self.0)
        }
    }

    // convenience: impl Source for common std fd-holders tokio registers
    macro_rules! impl_source_for_fd {
        ($($t:ty),* $(,)?) => {
            $(
                impl Source for $t {
                    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                        use std::os::fd::AsRawFd as _;
                        registry.add_fd(self.as_raw_fd(), token, interests)
                    }
                    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                        use std::os::fd::AsRawFd as _;
                        registry.add_fd(self.as_raw_fd(), token, interests)
                    }
                    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
                        use std::os::fd::AsRawFd as _;
                        registry.remove_fd(self.as_raw_fd())
                    }
                }
            )*
        };
    }

    impl_source_for_fd!(
        std::fs::File,
        std::process::ChildStdin,
        std::process::ChildStdout,
        std::process::ChildStderr,
    );

    // ----- mio::unix::pipe: tokio's process driver uses these -----
    pub mod pipe {
        use super::*;
        use std::io::{Read, Write};
        use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd};

        pub fn new() -> io::Result<(Sender, Receiver)> {
            let mut fds = [0i32; 2];
            if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe {
                (
                    Sender::from_raw_fd(fds[1]),
                    Receiver::from_raw_fd(fds[0]),
                )
            })
        }

        #[derive(Debug)]
        pub struct Sender {
            fd: RawFd,
        }

        impl Sender {
            pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
                set_nonblocking(self.fd, nonblocking)
            }
            pub fn try_io<F, T>(&self, f: F) -> io::Result<T>
            where
                F: FnOnce() -> io::Result<T>,
            {
                f()
            }
        }

        impl Source for Sender {
            fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                registry.add_fd(self.fd, token, interests)
            }
            fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                registry.add_fd(self.fd, token, interests)
            }
            fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
                registry.remove_fd(self.fd)
            }
        }

        impl From<std::process::ChildStdin> for Sender {
            fn from(s: std::process::ChildStdin) -> Sender {
                unsafe { Sender::from_raw_fd(s.into_raw_fd()) }
            }
        }

        impl FromRawFd for Sender {
            unsafe fn from_raw_fd(fd: RawFd) -> Sender {
                Sender { fd }
            }
        }

        impl AsRawFd for Sender {
            fn as_raw_fd(&self) -> RawFd {
                self.fd
            }
        }

        impl IntoRawFd for Sender {
            fn into_raw_fd(self) -> RawFd {
                self.fd
            }
        }

        impl std::os::fd::AsFd for Sender {
            fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
                unsafe { std::os::fd::BorrowedFd::borrow_raw(self.fd) }
            }
        }

        impl From<Sender> for std::os::fd::OwnedFd {
            fn from(s: Sender) -> std::os::fd::OwnedFd {
                unsafe { std::os::fd::OwnedFd::from_raw_fd(s.fd) }
            }
        }

        impl Write for Sender {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                unsafe {
                    let rc = libc::write(self.fd, buf.as_ptr() as *const _, buf.len());
                    if rc < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(rc as usize)
                    }
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl Write for &Sender {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                unsafe {
                    let rc = libc::write(self.fd, buf.as_ptr() as *const _, buf.len());
                    if rc < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(rc as usize)
                    }
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        #[derive(Debug)]
        pub struct Receiver {
            fd: RawFd,
        }

        impl Receiver {
            pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
                set_nonblocking(self.fd, nonblocking)
            }
            pub fn try_io<F, T>(&self, f: F) -> io::Result<T>
            where
                F: FnOnce() -> io::Result<T>,
            {
                f()
            }
        }

        impl Source for Receiver {
            fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                registry.add_fd(self.fd, token, interests)
            }
            fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
                registry.add_fd(self.fd, token, interests)
            }
            fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
                registry.remove_fd(self.fd)
            }
        }

        impl From<std::process::ChildStdout> for Receiver {
            fn from(s: std::process::ChildStdout) -> Receiver {
                unsafe { Receiver::from_raw_fd(s.into_raw_fd()) }
            }
        }

        impl From<std::process::ChildStderr> for Receiver {
            fn from(s: std::process::ChildStderr) -> Receiver {
                unsafe { Receiver::from_raw_fd(s.into_raw_fd()) }
            }
        }

        impl FromRawFd for Receiver {
            unsafe fn from_raw_fd(fd: RawFd) -> Receiver {
                Receiver { fd }
            }
        }

        impl AsRawFd for Receiver {
            fn as_raw_fd(&self) -> RawFd {
                self.fd
            }
        }

        impl IntoRawFd for Receiver {
            fn into_raw_fd(self) -> RawFd {
                self.fd
            }
        }

        impl std::os::fd::AsFd for Receiver {
            fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
                unsafe { std::os::fd::BorrowedFd::borrow_raw(self.fd) }
            }
        }

        impl From<Receiver> for std::os::fd::OwnedFd {
            fn from(s: Receiver) -> std::os::fd::OwnedFd {
                unsafe { std::os::fd::OwnedFd::from_raw_fd(s.fd) }
            }
        }

        impl Read for Receiver {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                unsafe {
                    let rc = libc::read(self.fd, buf.as_mut_ptr() as *mut _, buf.len());
                    if rc < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(rc as usize)
                    }
                }
            }
        }

        impl Read for &Receiver {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                unsafe {
                    let rc = libc::read(self.fd, buf.as_mut_ptr() as *mut _, buf.len());
                    if rc < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(rc as usize)
                    }
                }
            }
        }

        fn set_nonblocking(fd: RawFd, nonblocking: bool) -> io::Result<()> {
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL, 0);
                let flags = if nonblocking {
                    flags | libc::O_NONBLOCK
                } else {
                    flags & !libc::O_NONBLOCK
                };
                if libc::fcntl(fd, libc::F_SETFL, flags) < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// net module: compile-time stubs (tokio's net feature should be disabled
// by the port; these exist so dependent code can still typecheck)
// ---------------------------------------------------------------------------
pub mod net {
    use super::{Interest, Registry, Source, Token};
    use std::io;
    use std::io::{Read as _, Write as _};

    // Real implementation over std::os::unix::net (z/OS std supports
    // AF_UNIX); tokio's signal driver uses a UnixStream pair as a wakeup
    // pipe and it MUST initialize successfully.
    #[derive(Debug)]
    pub struct UnixStream {
        std: std::os::unix::net::UnixStream,
    }

    impl UnixStream {
        pub fn connect(path: &std::path::Path) -> io::Result<UnixStream> {
            Ok(UnixStream {
                std: std::os::unix::net::UnixStream::connect(path)?,
            })
        }

        pub fn pair() -> io::Result<(UnixStream, UnixStream)> {
            let (a, b) = std::os::unix::net::UnixStream::pair()?;
            // non-blocking, like upstream mio: tokio's signal driver drains
            // the pipe until WouldBlock - a blocking stream would hang the
            // drain loop forever (and never broadcast signals)
            a.set_nonblocking(true)?;
            b.set_nonblocking(true)?;
            Ok((UnixStream { std: a }, UnixStream { std: b }))
        }

        pub fn from_std(std: std::os::unix::net::UnixStream) -> UnixStream {
            UnixStream { std }
        }

        pub fn peer_addr(&self) -> io::Result<std::os::unix::net::SocketAddr> {
            self.std.peer_addr()
        }

        pub fn local_addr(&self) -> io::Result<std::os::unix::net::SocketAddr> {
            self.std.local_addr()
        }

        pub fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
            (&self.std).read(buf)
        }

        pub fn try_write(&self, buf: &[u8]) -> io::Result<usize> {
            (&self.std).write(buf)
        }

        pub fn shutdown(&self, how: std::net::Shutdown) -> io::Result<()> {
            self.std.shutdown(how)
        }
    }

    impl Source for UnixStream {
        fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
            use std::os::fd::AsRawFd as _;
            registry.add_fd(self.std.as_raw_fd(), token, interests)
        }
        fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
            use std::os::fd::AsRawFd as _;
            registry.add_fd(self.std.as_raw_fd(), token, interests)
        }
        fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
            use std::os::fd::AsRawFd as _;
            registry.remove_fd(self.std.as_raw_fd())
        }
    }

    impl std::os::fd::AsRawFd for UnixStream {
        fn as_raw_fd(&self) -> std::os::fd::RawFd {
            self.std.as_raw_fd()
        }
    }

    impl From<UnixStream> for std::os::fd::OwnedFd {
        fn from(s: UnixStream) -> std::os::fd::OwnedFd {
            use std::os::fd::{FromRawFd as _, IntoRawFd as _};
            unsafe { std::os::fd::OwnedFd::from_raw_fd(s.std.into_raw_fd()) }
        }
    }

    impl From<std::os::unix::net::UnixStream> for UnixStream {
        fn from(std: std::os::unix::net::UnixStream) -> UnixStream {
            UnixStream { std }
        }
    }

    impl std::io::Read for UnixStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.std.read(buf)
        }
    }

    impl std::io::Write for UnixStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.std.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.std.flush()
        }
    }

    impl std::io::Read for &UnixStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (&self.std).read(buf)
        }
    }

    impl std::io::Write for &UnixStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            (&self.std).write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            (&self.std).flush()
        }
    }

    macro_rules! net_stub {
        ($name:ident) => {
            #[derive(Debug)]
            pub struct $name;

            impl Source for $name {
                fn register(&mut self, _: &Registry, _: Token, _: Interest) -> io::Result<()> {
                    unsupported()
                }
                fn reregister(&mut self, _: &Registry, _: Token, _: Interest) -> io::Result<()> {
                    unsupported()
                }
                fn deregister(&mut self, _: &Registry) -> io::Result<()> {
                    unsupported()
                }
            }


        };
    }

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "mio::net is not available on z/OS",
        ))
    }
}
