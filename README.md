# yaziport

zopen community port of [yazi](https://github.com/sxyazi/yazi) — a
blazing fast terminal file manager written in Rust.

## Building

Cross-compiles on LoP (Linux on Power) with IBM's `s390x-ibm-zos` rustc,
links natively on z/OS with clang++.

```
zopen build -vv
```

## z/OS specifics

- **tokio** runs on z/OS via the `mio-zos` (poll-based) + `tokio-zos`
  overlays — multi-threaded runtime, timers, fs, process spawn, and
  SIGCHLD reaping all work
- **Lua 5.4.7** (plugin runtime) built natively on z/OS
- **SFTP/SSH** unavailable (no socket bindings); remote browsing disabled
- **IPC (yazi-dds)** disabled — single-instance mode only
- **jemalloc** removed (system allocator)
- Sixel/kitty image protocols disabled (no GPU)

## Environment configuration

All machine-specific configuration comes from environment variables —
nothing is hardcoded. Copy `lop-env.example` to `lop-env.local`
(gitignored) and fill in your site's values, or export them before
running `zopen build`:

| Variable | Purpose | Default |
|---|---|---|
| `LOP_HOST` | `user@host` of the LoP build machine | **none — required** |
| `LOP_CARGO` | cargo matching the cross rustc version | **none — required** |
| `LOP_CARGO_HOME_BIN` | dir containing that cargo | **none — required** |
| `LOP_PYTHON` | z/OS python3 for binary-safe transfers | `python3` from PATH |
| `LOP_RUSTC` | IBM s390x-ibm-zos cross rustc | shared GSA install |
| `LOP_LLVM_BIN` | rustcross llvm tools (llvm-ar, llc) | shared GSA install |
| `ZOS_CLANG` / `ZOS_CLANGXX` | z/OS clang for the native link | `clang` / `clang++` from PATH¹ |
| `RUST_TARGET` | Rust target triple | `s390x-ibm-zos` |
| `RUST_OVERLAYS` | LoP crate-overlay directory | `$HOME/rust_overlays` |

¹ zopen-build resets PATH for the build environment, so an absolute path
in `lop-env.local` is usually needed.

See `lop-env.example` for a ready-to-copy template.

