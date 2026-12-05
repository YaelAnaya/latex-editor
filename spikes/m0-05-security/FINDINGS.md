# M0-05 findings: process security, paths and the Trust model

Issue: #6 · Status: **macOS done** (Windows Job Objects pending, see the end). Throwaway spike; nothing here is production code.

## What was built

```text
spikes/m0-05-security/
├── guard/                         # Rust crate `security-guard`
│   ├── src/paths.rs               # lexical policy + ProjectFs on cap-std capability handles (+ naive baseline)
│   ├── src/procs.rs               # process-tree termination: group + frozen descendant snapshot
│   ├── src/lock.rs                # per-Project-Folder OS lock in the app data dir
│   ├── src/toolchain.rs           # detect tools by running them (ready / missing / invalid)
│   ├── src/trust.rs               # Trust state machine and capabilities (ADR-0011/0015)
│   ├── src/bin/lockholder.rs      # helper: another process holding the lock
│   └── tests/                     # paths, procs, lock_and_toolchain, tex_env (real TeX Live)
├── app/                           # minimal Tauri app: tauri-plugin-single-instance + ProjectLock
└── scripts/single-instance.sh     # launches the app twice
tests/fixtures/malicious-path/     # attacks.json: lexical attacks + symlinks created at runtime
tests/fixtures/missing-tool/       # fake texbin: ready, missing, broken, non-executable, hanging tools
```

## Versions

cap-std / cap-fs-ext 4.0.3, tauri-plugin-single-instance 2.5.5, Tauri 2.13.0, TeX Live 2026 (LuaHBTeX 1.24.0, luaotfload 3.29), macOS 27.2.1 arm64, Rust 1.100.1.

## Results

**16/16 tests** ([`reports/guard-tests-macos-arm64.log`](reports/guard-tests-macos-arm64.log)) plus the single-instance run ([`reports/single-instance-macos-arm64.log`](reports/single-instance-macos-arm64.log)).

| Area | Check | Result |
|---|---|---|
| Paths | 23 attacks from `malicious-path` (`..`, absolute, UNC, drive, `:` streams, `.git`/`.Git`, device names, backslash, control chars, symlinked dir/file/absolute/inside/loop) | all refused for read and write; nothing outside changed |
| | Check-then-use (canonicalize + prefix + `std::fs`) with the swap inside the window | **write lands outside**: the naive pattern is exploitable |
| | `ProjectFs` with the same swap | a handle opened before the swap still writes inside; the path through the swapped symlink is refused |
| | 3 s symlink-swap race (~10 000 swaps): `ProjectFs` | 0 escaped reads, 0 escaped writes, legitimate writes still succeed |
| | Unicode and spaces (`capítulos/sección con espacios.tex`) | allowed |
| Processes | child → grandchild → great-grandchild ignoring SIGTERM | killed by group and by tree strategy |
| | grandchild that calls `setsid()` and ignores SIGTERM | **survives the process-group kill**; killed by the tree snapshot |
| | double-forked daemon (intermediate exits at once) | survives both (documented limit) |
| Lock | second process on the same folder, same folder via a symlinked path | refused (`Held`) |
| | holder killed with SIGKILL | lock free again: no stale locks; nothing written to the Project Folder |
| Single instance | second launch with `--open <file>` | exits 0 in 156 ms; the first instance receives argv and cwd and focuses its window |
| | Project Folder lock held by another copy | the app detects it at open (`held by another process`) |
| Toolchain | `missing-tool` fixture | ready / missing / invalid (exit 1, not executable) / invalid (no answer in 1 s) |
| | real TeX Live 2026 | all ready except **biber: invalid** (the M0-03 lipo breakage) |
| Trust | state machine | untrusted ⇒ no Build, no Git, TexLab without PATH; restricted shell-escape needs Trust + confirmation; Locate, Open folder and Revoke reset to untrusted; template Projects start trusted without shell-escape |
| TeX env | `\input{$LEAKME}` (kpathsea) | no leak, even if the variable were inherited |
| | LuaTeX `os.getenv` | no leak with the sanitized env; **leaks if inherited**, so `env_clear` is required |
| | LuaTeX `os.execute` / `io.popen`, shell-escape off and restricted | nothing runs |
| | LuaTeX file operations outside the snapshot with `openout_any=p` | `io.open` write, `os.remove`, `os.rename`, `lfs.mkdir/rmdir/touch` all **refused**; reads succeed |
| | same with `openout_any=a` (control) | **all of them succeed** |
| | `lualatex --safer` | luaotfload aborts (`can't run with option --safer`): unusable |

## Decisions and recommendations

- **File access goes through capability handles (cap-std).** Lexical validation alone, or canonicalize-and-compare, loses to a symlink swap. `ProjectFs` resolves every component relative to a directory handle. It refuses symlinks (non-editable in the MVP), best effort for intermediate components and with `O_NOFOLLOW` for the final one. Writes are a temp file plus a rename inside the same parent handle. On macOS cap-std resolves paths manually with `openat`; on Linux it can use `openat2(RESOLVE_BENEATH)`.
- **Lexical rules are portable, not macOS-specific.** They also forbid `:`, Windows device names (`CON`, `NUL`, `AUX.*`…), a trailing dot or space, control characters, and `.git` in any case. A project created on macOS therefore never has paths that break on Windows or that hide behind case-insensitive APFS.
- **Build cancellation:**
  - Freeze (`SIGSTOP`) and snapshot the descendant tree, then signal the group plus every snapshot pid with `SIGTERM`, wait the grace period, then `SIGKILL`.
  - The M0-03 group-only kill misses `setsid()` descendants.
  - A double-forked daemon is still out of reach on macOS; no cgroups. Without shell-escape, TeX can't spawn anything (verified for Lua too). With restricted shell-escape only the allowlisted tools run, and none of them daemonize.
- **`openout_any=p` must be set explicitly, never inherited from texmf.cnf.** It's the only thing stopping Lua code in a Trusted Project from deleting or overwriting the user's files. A user's texmf.cnf can set `a`, and the control run shows what happens then.
- **The Project Folder lock** is an OS advisory lock (`File::try_lock`), not a pid file, so it can't go stale. It lives at `<app data>/locks/<sha256(canonical path)>.lock`, never inside the Project Folder. Single instance comes from `tauri-plugin-single-instance`, which must be the first plugin registered.
- **Toolchain states** are decided by running each tool with fixed arguments, an empty environment and a timeout. A tool that exists but fails, isn't executable, or hangs is *invalid*, with the reason shown.

## Known limits (TeX is not sandboxed)

1. **Reads aren't confined.** Neither kpathsea (`\input`, `\openin`; M0-03) nor Lua (`io.open` in read mode) can stop a Trusted Project from reading any file the user can read and putting it in the PDF.
2. **Writes are confined only by kpathsea's `openout_any=p`.** That covers TeX and Lua file operations, but it's a TeX setting, not an OS boundary.
3. **A double-forked daemon survives Build cancellation.** Unreachable without shell-escape; with restricted shell-escape the allowlisted tools don't daemonize.
4. **`lualatex --safer` can't be used** (luaotfload refuses it).
5. **No OS sandbox in v1.0.** Untrusted Projects never execute anything (Build and Git are gated), and that's the boundary that matters.

## Not covered

- **Windows Job Objects.** Plan: spawn suspended, `AssignProcessToJobObject` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (and no breakaway), resume, `TerminateJobObject` on cancel. Path tests needed there: reparse points/junctions, 8.3 short names, `\\?\` prefixes and ADS. Runs on the Windows machine.
- Linux (`openat2` path and `/proc` tree walk instead of `proc_listchildpids`).
- Git policy (hooks, filters): Git is v1.1 (ADR-0014). The Trust gate for it is covered.
