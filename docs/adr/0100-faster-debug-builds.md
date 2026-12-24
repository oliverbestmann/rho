# 100. Faster debug builds: mold and line tables

- Status: Accepted
- Date: 2026-12-24

## Context

After a one-line edit, `cargo build -p rho` took 9 s and
`cargo test -p rho --no-run` 26 s. Measured on aarch64 with 10 cores, in
seconds ("shift" is an edit that moves all lines of `engine/agent.rs`):

| Setup | Clean | Constant | Shift | Tests |
|---|---|---|---|---|
| rustc 1.99.1, GNU ld, full debug info | 68 | 9.2 | 16.5 | 26 |
| GNU ld, line tables | - | 7.2 | 8.7 | - |
| mold 3.0.0, line tables | - | 2.4 | 3.9 | - |
| wild 0.11.0, line tables | 47 | 2.4 | 3.9 | 4.1 |
| nightly 2026-12-21, wild, line tables | 35 | 2.0 | 3.1 | 3.7 |
| the same with cranelift | 32 | 2.0 | 2.7 | 4.0 |

## Decision

- The dev shell links with mold on Linux, through `RUSTFLAGS`. wild is as
  fast, but `gcc -fuse-ld=wild` did not work in the dev shell.
- The dev profile writes only line tables as debug info.
- No cranelift. It needs a nightly compiler, saves at most 0.4 s per
  rebuild, and its build aborts when `zune-jpeg` decodes a JPEG with NEON
  code (test `image_checks`).

## Consequences

- A debugger shows no variables. `CARGO_PROFILE_DEV_DEBUG=full` brings
  them back for one build.
- Release builds (`nix build`) do not change.
- The nightly compiler alone saves 0.4 to 0.8 s per rebuild; the dev
  shell stays on the stable one from nixpkgs.

## Amendment (2026-12-24): system libraries, and what a trace shows

The dev shell links aws-lc, sqlite and oniguruma from nixpkgs, like
`nix build` does, instead of compiling their C code. A clean build drops
from 46 s to 39 s: `aws-lc-sys` alone took 21 s and held up `rustls`,
`rmcp` and rho.

Other settings, measured on rustc 1.99.1 with mold (seconds). Settings
marked * need `RUSTC_BOOTSTRAP=1`:

| Setting | Clean | Constant | Shift | Check |
|---|---|---|---|---|
| Current | 46.2 | 2.35 | 3.8 | 1.3 |
| `--jobs-frontend=8` * | 43.0 | 2.6 | 4.4 | 1.4 |
| `debug = false` | 42.8 | 2.3 | 3.5 | 1.3 |
| `debug = false` for dependencies | 44.3 | 2.3 | 3.8 | 1.3 |
| `split-debuginfo = "unpacked"` | 46.6 | 2.4 | 3.9 | 1.3 |
| `-Zembed-metadata=no` * | 46.1 | 2.4 | 3.9 | 1.3 |
| `-Zmir-opt-level=0` * | 46.6 | 2.4 | 3.9 | 1.3 |
| `-Zcache-proc-macros` * | 46.3 | 2.3 | 3.7 | 1.2 |
| `build-override.opt-level = 3` | 85.5 | 2.3 | 3.8 | 1.2 |

None is used. The parallel frontend makes rebuilds slower, and with the
system libraries it saves only 1 s of a clean build.

`-Zself-profile` shows that a rebuild after a changed constant runs almost
entirely on one thread: 2.1 s for the library, then 0.4 s for the binary,
0.2 s of it mold. The library's time goes to walks over the whole crate:
collecting and partitioning the functions to compile 0.7 s, macros and
name resolution 0.3 s, analysis 0.4 s, saving the incremental cache 0.2 s.
