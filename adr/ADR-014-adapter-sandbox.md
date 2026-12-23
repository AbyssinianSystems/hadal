# ADR-014: Adapters Run in an OS Sandbox and Get User Files as Granted Handles

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: `docs/decisions.md` row of 2026-12-18 ("Adapter sandbox for 0.1"), its clause that network and out-of-grant folder access are declared and logged, not blocked. The rest of that row (scrubbed environment, per-adapter temp dir, memory and process limits) stands.

## Context

- Adapters wrap C engines that parse untrusted files. An engine bug that runs code ran it with the user's full rights: every file the user can reach, the network, any process. The manifest's `declared.network` and `declared.folders` were logged only (`design-engine-ports.md` 3.8). Security review 2026-12-19, issue 71.
- The 2026-12-18 decision deferred per-OS sandboxes, "each with a spike". The owner chose on 2026-12-20 (archive issue #71 thread) to do all three OS sandboxes in one change.
- Requests carried file paths. A sandbox that blocks user folders then needs a path rule per file, and a compromised adapter could ask for paths the host never meant to share.
- The shared pool's slot table lived in the shared mapping, so a compromised adapter could rewrite it and steer what the host read (archive issue #71, part 3).
- Landlock and seccomp apply to the calling thread and threads it starts later. A thread started before lockdown stays unconfined, so the adapter must lock down while single-threaded.
- `std` cannot pass `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` on stable Rust, so the host cannot spawn straight into an AppContainer through tokio's `Command`.
- Cloud sessions can only build and run Linux. The macOS and Windows layers compile and pass clippy there but have not run.

## Decision

- Every out-of-process adapter confines itself after the handshake and pool open, before its first request, while it still has one thread (`port_harness::sandbox`):
  - Linux: `no_new_privs`; Landlock handling every right the kernel's ABI knows, with read on `declared.folders`, read and write (no execute) on the adapter's private temp dir and nothing else; Landlock TCP deny unless network is declared (ABI 4+); Landlock scopes for abstract sockets and signals (ABI 6+); a seccomp deny list (exec, ptrace, mount, namespaces, bpf, io_uring, keyrings, kernel modules, handle-based opens) and, unless network is declared, `socket()` for anything but `AF_UNIX`.
  - macOS: `sandbox_init` with a deny-by-default profile: system libraries, `declared.folders` and the temp dir; network only if declared; signals to itself only.
  - Windows: the adapter relaunches itself into an AppContainer (`hadal.<manifest id>`), same arguments, inside the same job. The container SID gets read on the binary, its folder and `declared.folders`, modify on the temp dir (with a low label), and the `internetClient` capability only if network is declared. The link pipe's DACL admits the user, SYSTEM and that container SID.
- User files cross as handles, not paths. The host opens each file (read for sources, a temp file from `atomic-file` for exports) and sends it with the request: `SCM_RIGHTS` over a socketpair inherited as fd 3 on Unix, `DuplicateHandle` into the adapter on Windows. `Frame::Request` gains `files`; `WIRE_VERSION` becomes 2. Handlers read them with `RequestCtx::file(FileRef)`.
- The host keeps the authoritative pool lease table and copies slot bytes out before using them (`HostPool::read` returns a copy). The shared table is a hint for the adapter only.
- Enforcement level from `HADAL_SANDBOX`:
  - unset: best effort. Every layer the OS has is applied; missing ones are named in the adapter's `sandbox:` log line.
  - `require`: an adapter that cannot apply every layer exits instead of running.
  - `off`: no sandbox (debugging); the host logs a warning.
- Best effort is the default for 0.1 because kernels and OS versions vary (Landlock off, old ABI) and 0.1 is internal feasibility testing. The end-to-end test runs with `require`.

## Consequences and Tradeoffs

- An engine bug can no longer read the user's home folder, write outside its temp dir, open network sockets (unless declared), start processes or attach to other processes, on systems where each layer applies.
- Engines that load plugins, fonts or data from outside their declared folders, or start helper processes, fail until their manifest declares the folders. Each real adapter needs a manifest review.
- Windows leaves persistent ACEs for the container SID on the adapter binary, its folder and declared folders, and a persistent AppContainer profile. They are harmless (a container that cannot otherwise run) but are not cleaned up.
- Windows runs two adapter processes per port (outer launcher, inner confined copy); the job's process limit is raised by one to fit.
- The seccomp filter is a deny list, not an allow list: an allow list would break on libc updates. Landlock carries the filesystem side.
- The stub port's message schema changed (requests carry `FileRef`s), so its schema hash changed. Any adapter built against the old wire version is refused at handshake.
- `HostPool::read` copies every read. The stub's tiles are 1 MiB; the cost was not measurable in the conformance run, but bigger pools should be measured.
- macOS and Windows confinement are unverified until run on the owner's machines. Until then those layers may fail to apply; under best effort the adapter then runs unconfined and says so in its log.

## Open Questions

- When to make `require` the default (before any public build at the latest).
- Whether GPU-using adapters (Octo, Trench) can run under these profiles, or need device rules per OS. Settled by ADR-050.

## Related

- Archive issue #71 (this change), archive issue #72 (peer pid check on the port link), archive issue #84 (atomic writes).
- `docs/design-engine-ports.md` 3.8; `docs/decisions.md` row of 2026-12-18.
- ADR-005 (port engine placement), ADR-009 (image codec port: the first real decoder to run confined).
