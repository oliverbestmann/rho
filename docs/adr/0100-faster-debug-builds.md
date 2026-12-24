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
