# yaziport patches

## zos.patch
Applied to the yazi v25.12.29 source for z/OS cross-compilation (56 files):

1. **Workspace Cargo.toml**: lto/panic-abort/strip off; tokio features
   trimmed (no net; +io-std); syntect regex-fancy; twox-hash pinned 2.1.2
   (single getrandom 0.3); vergen pinned; avif dropped from image
2. **SFTP removed** (no socket bindings on z/OS): yazi-sftp crate
   emptied; yazi-vfs sftp provider cfg-out; russh + deadpool stubbed
3. **yazi-dds (IPC) disabled**: Stream connect/bind error (single
   instance only)
4. **jemalloc removed** (system allocator); casefold z/OS identity impl
5. **Nightly feature gates** on all 13 workspace crates (rustc 1.86
   vs edition-2024 idioms); 3 source-level API fixes (const PathBuf,
   offset_from, Path==str)
6. **vendored-lua defaults off** in all plugin-consuming crates

## Native C dependency
**Lua** comes from the zopen `lua` dependency (luaport) — linked as
`${LUA_HOME}/lib/liblua.a` at the final z/OS link. Headers for mlua-sys
on the LoP leg use a separate LoP-side Lua build (LUA_LIB, LUA_INC,
LUA_LIB_NAME=lua env vars).

## New z/OS crate overlays (on LoP, ~/rust_overlays/)
- crossterm-zos: event-stream feature (background-thread Stream),
  use-dev-tty (no-op; our source opens /dev/tty already)
- mio-zos: UnixStream::pair() sets nonblocking (tokio signal drain fix)
- russh-zos, deadpool-zos, signal-hook-tokio-zos (stubs)
- uzers-zos: libc getpwuid_r/getgrgid_r implementation
- image-zos, quantette-zos, gimli-zos: feature gates

## Link shims (lop-support/)
- rust_alloc_shims.c (GOFF drops weak __rust_alloc family)
- unwind_shims.c (backtrace crate _Unwind_* — no z/OS unwinder)
- zos_shims.c, user_shims.c, mlock_shims.c

## smoke_test.sh
Runs `yazi --version` and validates the output prefix.
