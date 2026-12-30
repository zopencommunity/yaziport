# SESSION STATE — yaziport (Rust async/tokio on z/OS)

**Date:** 2026-12-21 (late night session)
**Working dir:** `~/code/yaziport`
**Mission:** Port **yazi** (Rust file manager) to z/OS — which required
solving the **tokio/mio blocker** first. tokio now RUNS on z/OS.

---

## 🏆 The Big Achievement (this session)

**TOKIO WORKS ON z/OS.** Verified by a linked+run test binary on z/OS:

```
$ LIBPATH=$ZOSLIB/lib /tmp/tokiolink/tokiotest
received 42
TOKIO_OK                                     <- first run (spawn/channel/timer)
read_dir entries: 4277                       <- fs::read_dir (rewritten)
spawn_blocking: 7                            <- blocking pool
(exit=124 at the process-spawn step — see Open Work Item 3)
```

Validated on z/OS: multi-threaded runtime, `tokio::spawn`, mpsc channels,
**timer driver** (sleep), **poll()-based mio IO driver + self-pipe Waker**,
signal-driver init, `tokio::fs::read_dir` (4277 entries), `spawn_blocking`.

## What Was Built

### 1. `mio-zos` overlay (LoP: `~/rust_overlays/mio-zos/`, v1.2.6)
A from-scratch implementation of mio's API over `libc::poll()`:
- `Poll`/`Registry` with a registration table (fd → token+interest),
  `Events`/`Event`, `Interest` (+ BitOr/BitOrAssign), `Token`
- `Waker` = self-pipe (nonblocking write end, drained on poll)
- `mio::event::Source` re-export path (tokio imports `mio::event::Source`)
- `mio::unix::SourceFd` + Source impls for File/ChildStdin/Out/Err
- `mio::unix::pipe` module (Sender/Receiver, new(), set_nonblocking,
  try_io, Read/Write, AsRawFd/IntoRawFd/AsFd/From<OwnedFd>) — tokio's
  process driver needs it
- `mio::net::UnixStream` — **real implementation** over
  `std::os::unix::net::UnixStream` (z/OS std supports AF_UNIX; the signal
  driver MUST initialize successfully or the whole runtime dies).
  Other `mio::net` types are erroring stubs (tokio "net" feature should
  be disabled by ports).
- Level-triggered semantics (poll); tokio works with it.
- Local source of truth: `~/code/yaziport/shims/mio_zos.rs` (pushed to LoP)

### 2. `tokio-zos` overlay (LoP: `~/rust_overlays/tokio-zos/`, v1.55.0)
- **`src/fs/read_dir.rs` REWRITTEN** (local copy:
  `~/code/yaziport/shims/tokio_read_dir_zos.rs`): std's DirEntry is not Send on
  z/OS (vendored libc dirent has a raw pointer) → entries are eagerly
  converted to plain Send data; each chunk re-scans the directory and
  skips already-returned entries (index-based). `metadata()` re-stats
  from path. API-compatible with upstream.
- **`src/signal/unix.rs` PATCHED (IN FLIGHT, UNTESTED)**: z/OS LE does
  not reliably deliver SIGCHLD → added `spawn_sigchld_poller()` (a
  std::thread ticking `action(globals, SIGCHLD)` every 10ms once a
  SIGCHLD listener registers; reapers just try_wait+resleep so spurious
  ticks are harmless). Added in `signal_enable()` under
  `#[cfg(target_os = "zos")]`. **This patch has NOT been compile-tested
  or run yet** — the validation run was aborted mid-script.

### 3. `libc-zos` extended (LoP)
- `unsafe impl Send/Sync for dirent / DIR` appended at END of
  `src/unix/zos/mod.rs` (needed by tokio fs). CAREFUL: these structs
  live inside an `s! {}` macro block — inserting INSIDE the macro breaks
  the file (did that once; repaired). Only append at file top-level.

### 4. Validation harness
- `~/code/yaziport/tokiotest_run.sh` — full loop: builds the test crate
  on LoP (`/tmp/tokiotest`, clean rebuild!), collects GOFF objects
  (deps rlibs + **sysroot rlibs** + rcgu.o; llc `-relocation-model=pic`),
  base64-transfers, links on z/OS in `/tmp/tokiolink` with
  `rust_alloc_shims.o + zos_shims + user_shims + mlock_shims +
  libunwind.x`, runs it.
- Test source lives on LoP at `/tmp/tokiotest/src/main.rs` (tests spawn,
  channel, timer, read_dir, spawn_blocking, `/bin/sh` process spawn).
  NOTE: use **absolute `/bin/sh`** — `"sh"` fails PATH lookup (EDC5135).
- `/tmp/tokiolink/rust_alloc_shims.c` — the shims source used for links.

## ⚠️ Gotchas Learned (this session)

1. **Stale rcgu.o poison links**: after editing the test, cargo leaves OLD
   rcgu.o in deps/ → duplicate symbols → linker picks the stale one
   (manifested as "received 42" from the old binary's closure). ALWAYS
   `rm -rf target` before rebuilding+collecting.
2. z/OS tar can't gunzip (gzip child missing): use python gzip → tar xf.
3. `timeout` needs absolute command paths on z/OS.
4. `$HOME`-relative LOP_* vars must be absolute (meta lop_check single-
   quotes them) — use `/home/Harithamma-D/...`.
5. tokio "process" feature implies signal-driver code — signal driver
   init MUST succeed → mio::net::UnixStream must be REAL (std AF_UNIX).
6. The IBM rustc's std has its own vendored libc — its dirent is !Send
   and CANNOT be patched; fix at the tokio layer (done in read_dir.rs).

## ✅ TOKIO FULLY VALIDATED ON z/OS (2026-12-25)

The full test binary now passes ALL steps:
```
STEP1_OK (spawn/channel/timer)  STEP2_OK (read_dir, 4781 entries)
STEP3_OK (spawn_blocking)       STEP4_OK process=PROC_OK (SIGCHLD reap!)  exit=0
```

**The two fixes that completed the unlock:**
1. SIGCHLD poller in tokio-zos signal/unix.rs (ticks action() every
   10ms — z/OS LE never delivers SIGCHLD to the handler)
2. **mio-zos UnixStream::pair() must set_nonblocking(true)** — tokio's
   signal-driver drain loop reads until WouldBlock; a blocking pipe
   made it sleep-then-read forever and broadcast() never ran. THIS was
   the actual hang.

**Gotchas learned in this session (add to the skill):**
- A link that "succeeds" with the bin crate's rcgu.o MISSING produces a
  binary with no main → instant SIGKILL (0.07s). Always verify the
  collection contains the bin crate's own rcgu.o (grep the binary name).
- tokio::signal is behind the "signal" feature; SignalKind::sigchld()
  may be absent — use SignalKind::from_raw(libc::SIGCHLD) (correct
  z/OS numbering — NOT the Linux number 17).
- Debug env var MIO_ZOS_DEBUG=1 in mio-zos logs every poll (fds,
  timeouts, ready events); the tokio-zos signal driver has matching
  eprintln instrumentation (remove before yazi final or leave, it's
  env-gated).

## 🎉 YAZI 25.12.29 RUNS ON z/OS (2026-12-26)

Linked (164MB, zero unresolved symbols) and executed:
```
$ ./yazi --version
Yazi 25.12.29 (VERGEN_IDEMPOTENT_OUTPUT 2026-12-26)
$ ./yazi --help     # full clap help output, exit=0
```

**The full surgery stack (see git diff in ~/code/yaziport/yazi):**
- workspace: lto/abort/strip off; tokio features trimmed (+io-std);
  syntect regex-fancy; twox-hash pinned 2.1.2 (single getrandom 0.3);
  vergen pinned; image avif dropped
- SFTP: yazi-sftp crate emptied; yazi-vfs sftp provider + deadpool +
  russh cfg-out/stubbed (no sockets on z/OS)
- yazi-dds (IPC): Stream stubbed (connect/bind error) - single-instance
- jemalloc removed; casefold z/OS identity impl
- nightly gates on all 13 workspace crates
- New overlays: crossterm event-stream (bg-thread Stream) + use-dev-tty,
  mio-zos UnixStream::pair() NONBLOCKING (tokio signal drain), russh
  stub, deadpool stub, signal-hook-tokio stub, uzers (libc getpw/getgr
  impl), image/quantette/gimli gates
- Lua 5.4.7 built NATIVELY on z/OS (liblua54.a, ascii mode) + LoP
  headers for mlua-sys (LUA_LIB/LUA_INC/LUA_LIB_NAME=lua env)
- Link: 2192 GOFF objects + shims (rust_alloc, _Unwind_* stubs in
  unwind_shims.c - backtrace crate, zos/user/mlock) + liblua54.a

**Next: formalize the port** (buildenv wiring, zos.patch, smoke test,
repo/PR/release) then interactive TUI testing.

## 🔓 Open Work Items (in order)

1. ~~tokio validation~~ **DONE** ✅
2. ~~yazi compiles + links + runs~~ **DONE** ✅
3. → formalize: zopen_generate metadata, buildenv full pipeline,
   zos.patch from git diff, interactive TUI test, repo/PR/release
   - Pick version: HEAD is 26.9.1 (MSRV 1.100 — too new); older tags
     (v25.x, v0.4.2) declare no rust-version. Clone a v25.x tag,
     survey, decide.
   - Surgery list (skim/gitui playbook): tokio features "full" → drop
     net (+ maybe signal where yazi-fm uses signal-hook-tokio directly —
     replace with stub), notify → polling watcher (gitui pattern),
     image decoding (pure Rust `image` crate — check), ratatui ✓
     (crossterm-zos 0.29 exists), zbus/uds features off, MSRV feature
     gates as they surface, lto=false, overlay patch section.
   - Reuse: gituiport/deltaport buildenv templates (yazi needs NO
     native C libs — pure Rust if oniguruma-free).
3. Publish as yaziport (zopen-generate → zos.patch → zopen build -vv →
   repo/PR/release, GitHub token from the user, org rules: new branch
   per update, PR flow).

## Key Paths

| Item | Path |
|---|---|
| Port dir | `~/code/yaziport` |
| mio-zos source of truth | `~/code/yaziport/shims/mio_zos.rs` (push to LoP `~/rust_overlays/mio-zos/src/lib.rs`) |
| tokio read_dir source | `~/code/yaziport/shims/tokio_read_dir_zos.rs` (→ LoP `~/rust_overlays/tokio-zos/src/fs/read_dir.rs`) |
| Validation script | `~/code/yaziport/tokiotest_run.sh` |
| LoP test crate | `/tmp/tokiotest` (on fxcomp9-01) |
| z/OS link dir | `/tmp/tokiolink` (shims + binary) |
| LoP host | `Harithamma-D@fxcomp9-01.dev.fyre.ibm.com` (rsa-sha2-256) |
| Cross rustc | `/gsa/rtpgsa-p11/09/rustcross/v186/lop/rustcross/260610/usr/local/bin/rustc` (1.86-nightly) |
| cargo 1.86 | `~/.rustup/toolchains/1.86.0-powerpc64le-unknown-linux-gnu/bin/cargo` |
| llvm-ar/llc | `/gsa/rtpgsa-p11/09/rustcross/v186/lop/llvm/bin/` |
| z/OS clang | `/home/haritha/install_test/usr/lpp/IBM/oelcpp/v3r0/bin/clang{,++}` |
| zoslib | `/home/haritha/zopen_23may/zopen/usr/local/zopen/zoslib/zoslib-v4.0.5.20260618_120743.zos` |

## Prior Ports (context, all released)

stylua 2.7.0, skim 5.9.0, gitui 0.28.1 (native libgit2), delta 0.25.0
(native libgit2+oniguruma), tokei 15.0.0. All in `~/code/<name>port` +
github.com/zopencommunity/<name>port with PRs + releases. The zopen-lop-lib
+ buildenv template lives in each port dir; gituiport is the most complete
(native C lib link pattern).

## Resume Procedure

1. `cd ~/code/yaziport && pi --continue` (or resume by this file)
2. Read Open Work Item 1 above — validate the SIGCHLD poller:
   `bash tokiotest_run.sh` (expect `ALL_TOKIO_FEATURES_OK`)
3. Then proceed to the yazi port proper (Open Work Item 2).
