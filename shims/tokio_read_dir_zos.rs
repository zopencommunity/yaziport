use crate::fs::asyncify;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{FileType, Metadata};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};

#[cfg(test)]
use super::mocks::spawn_blocking;
#[cfg(test)]
use super::mocks::JoinHandle;
#[cfg(not(test))]
use crate::blocking::spawn_blocking;
#[cfg(not(test))]
use crate::blocking::JoinHandle;

const CHUNK_SIZE: usize = 32;

// z/OS: std::fs::DirEntry is not Send on this platform (the vendored libc
// dirent contains a raw pointer), so entries are eagerly converted into
// plain data inside the blocking closure. Because the std ReadDir handle
// cannot be moved to the blocking pool either, each chunk re-scans the
// directory and skips already-returned entries (tracked by index).

#[derive(Debug)]
struct EntryData {
    path: PathBuf,
    file_name: OsString,
    file_type: Option<FileType>,
    ino: u64,
}

fn convert(std: std::fs::DirEntry, parent: &Path) -> EntryData {
    let file_name = std.file_name();
    let path = parent.join(&file_name);
    let file_type = std.file_type().ok();
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::DirEntryExt as _;
        std.ino()
    };
    #[cfg(not(unix))]
    let ino = 0;
    EntryData {
        path,
        file_name,
        file_type,
        ino,
    }
}

/// Returns a stream over the entries within a directory.
///
/// This is an async version of [`std::fs::read_dir`].
///
/// This operation is implemented by running the equivalent blocking
/// operation on a separate thread pool using [`spawn_blocking`].
///
/// [`spawn_blocking`]: crate::task::spawn_blocking
pub async fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
    let path = path.as_ref().to_owned();
    asyncify(|| -> io::Result<ReadDir> {
        let std = std::fs::read_dir(path.clone())?;
        let mut buf = VecDeque::with_capacity(CHUNK_SIZE);
        let taken = ReadDir::fill_chunk(&mut buf, std, &path, 0);

        Ok(ReadDir(State::Idle(Some(Scan {
            buf,
            path,
            taken,
            done: taken == usize::MAX,
        }))))
    })
    .await
}

#[derive(Debug)]
struct Scan {
    buf: VecDeque<io::Result<DirEntry>>,
    path: PathBuf,
    taken: usize,
    done: bool,
}

/// Reads the entries in a directory.
///
/// This struct is returned from the [`read_dir`] function of this module and
/// will yield instances of [`DirEntry`]. Through a [`DirEntry`] information
/// like the entry's path and possibly other metadata can be learned.
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct ReadDir(State);

#[derive(Debug)]
enum State {
    Idle(Option<Scan>),
    Pending(JoinHandle<Scan>),
}

impl ReadDir {
    /// Returns the next entry in the directory stream.
    ///
    /// # Cancel safety
    ///
    /// This method is cancel safe.
    pub async fn next_entry(&mut self) -> io::Result<Option<DirEntry>> {
        use std::future::poll_fn;
        poll_fn(|cx| self.poll_next_entry(cx)).await
    }

    /// Polls for the next directory entry in the stream.
    pub fn poll_next_entry(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Option<DirEntry>>> {
        loop {
            match self.0 {
                State::Idle(ref mut data) => {
                    let scan = data.as_mut().unwrap();

                    if let Some(ent) = scan.buf.pop_front() {
                        return Poll::Ready(ent.map(Some));
                    } else if scan.done {
                        return Poll::Ready(Ok(None));
                    }

                    let scan = data.take().unwrap();

                    self.0 = State::Pending(spawn_blocking(move || {
                        let Scan {
                            mut buf,
                            path,
                            taken,
                            ..
                        } = scan;
                        // z/OS: the std ReadDir handle is not Send; re-scan
                        match std::fs::read_dir(path.clone()) {
                            Ok(std) => {
                                let new_taken = ReadDir::fill_chunk(&mut buf, std, &path, taken);
                                Scan {
                                    buf,
                                    path,
                                    taken: new_taken,
                                    done: new_taken == usize::MAX,
                                }
                            }
                            Err(e) => Scan {
                                buf: VecDeque::from([Err(e)]),
                                path,
                                taken: usize::MAX,
                                done: true,
                            },
                        }
                    }));
                }
                State::Pending(ref mut rx) => {
                    self.0 = State::Idle(Some(ready!(Pin::new(rx).poll(cx))?));
                }
            }
        }
    }

    // Collects up to CHUNK_SIZE entries starting at index `taken`.
    // Returns the new taken-index, or usize::MAX when the directory is
    // exhausted (or an error was hit - matching upstream semantics of
    // surfacing one error then ending the stream).
    fn fill_chunk(
        buf: &mut VecDeque<io::Result<DirEntry>>,
        std: std::fs::ReadDir,
        parent: &Path,
        taken: usize,
    ) -> usize {
        let mut n = 0usize;
        for ret in std {
            let ok = ret.is_ok();
            if n >= taken {
                buf.push_back(ret.map(|std| DirEntry {
                    data: Arc::new(convert(std, parent)),
                }));
                if buf.len() >= CHUNK_SIZE {
                    return taken + buf.len();
                }
                if !ok {
                    return usize::MAX;
                }
            }
            n += 1;
        }
        usize::MAX
    }
}

/// Entries returned by the [`ReadDir`] stream.
///
/// This is a specialized version of [`std::fs::DirEntry`] for usage from the
/// Tokio runtime.
#[derive(Debug)]
pub struct DirEntry {
    data: Arc<EntryData>,
}

impl DirEntry {
    /// Returns the full path to the file that this entry represents.
    pub fn path(&self) -> PathBuf {
        self.data.path.clone()
    }

    /// Returns the bare file name of this directory entry without any other
    /// leading path component.
    pub fn file_name(&self) -> OsString {
        self.data.file_name.clone()
    }

    fn as_inner(&self) -> &EntryData {
        &self.data
    }

    /// Returns the metadata for the file that this entry points at.
    ///
    /// z/OS note: performs a fresh `symlink_metadata` on the entry path
    /// (the std entry handle cannot be retained across the pool).
    pub async fn metadata(&self) -> io::Result<Metadata> {
        let path = self.data.path.clone();
        asyncify(move || std::fs::symlink_metadata(path)).await
    }

    /// Returns the file type for the file that this entry points at.
    ///
    /// If the entry points to a symbolic link, this will return the type of
    /// the link rather than the target.
    pub async fn file_type(&self) -> io::Result<FileType> {
        match self.data.file_type {
            Some(ft) => Ok(ft),
            None => {
                let path = self.data.path.clone();
                asyncify(move || std::fs::symlink_metadata(path).map(|m| m.file_type())).await
            }
        }
    }
}

feature! {
    #![unix]

    impl DirEntry {
        /// Returns the underlying `d_ino` field in the contained `dirent`
        /// structure.
        pub fn ino(&self) -> u64 {
            self.as_inner().ino
        }
    }
}
