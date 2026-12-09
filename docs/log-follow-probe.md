# Investigating log-follow receive timeouts

[Issue #285](https://github.com/rust-works/gwi/issues/285) tracks initial-backlog
timeouts observed after the diagnostic and probe work in
[#185](https://github.com/rust-works/gwi/issues/185) and
[#243](https://github.com/rust-works/gwi/issues/243) was completed.
No production defect or need for a longer receive deadline has been established.
This opt-in tool runs the existing instrumented CLI recovery test, including its
immediate and split appends, without adding load to normal tests or CI.

## Run from a clean checkout

Requires Python 3.9 or later, Cargo and the normal build dependencies on Linux or
macOS. Each output directory must be new. Paths may be anywhere writable, preferably
outside the checkout; the output includes two complete Cargo build directories.

```sh
python3 scripts/log-follow-probe.py --output /tmp/gwi-follow-baseline --repetitions 3
python3 scripts/log-follow-probe.py --output /tmp/gwi-follow-startup \
  --repetitions 3 --cpu-workers 18 --workload startup --concurrency 4
python3 scripts/log-follow-probe.py --output /tmp/gwi-follow-harness \
  --repetitions 3 --cpu-workers 18 --workload harness --concurrency 1
```

Choose a CPU worker count appropriate for the host. The baseline adds no workload;
it does not assert the host is otherwise idle. `--features default` or `--features mcp`
selects one configuration; the default is both, measured sequentially. Builds finish
before any workload begins. Cargo JSON selects `cli_test` and its `gwi` CLI from
separate per-feature target directories, so another feature build cannot overwrite
the executable embedded in the test. No executable hash or temporary investigation
script is needed.

`startup` maintains the requested concurrent slots of repeated `gwi --help` processes.
`harness` maintains slots of the full CLI integration harness, excluding the separately
measured recovery test. It uses four libtest threads per slot by default; change this
with `--harness-threads`. Both workloads restart after exits, preserving each exit
status. CPU workers run Python integer arithmetic. Workers start before the first
focused invocation and stop after the last repetition of each feature configuration.
Ongoing harnesses are deliberately stopped; their partial activity is not a passing
full-suite verification. Completed harnesses must have a nonempty passing summary.

[Issue #300](https://github.com/rust-works/gwi/issues/300) adds two further loads.
`--workload lib --concurrency N` maintains N slots of the complete `gwi` library test
executable (`--lib-threads` libtest threads each, default four). The runner adds
`--lib` to its single Cargo `--no-run` build and selects that executable from Cargo
JSON, so the build still happens before any load. `--build-slots S --build-jobs J`
independently maintains S slots, each repeatedly running `cargo clean -p gwi` and
`cargo build --jobs J` in its own target directory under `<output>/overlap-build/`.
Those directories are warmed (dependencies compiled) before any measurement, so a
pass recompiles only this crate and never touches the measured executables or
their build-directory lock. Builds use `--locked`, so `Cargo.lock` cannot change
during a run; they still share Cargo's package-cache lock and the host with every
other Cargo process. A build-load pass is bounded by `--build-timeout`, not the
shorter `--workload-timeout`. Both are ordinary owned commands with the same
cleanup, timeouts and completed-exit checks as the other loads. Exits are observed by
the supervisor's roughly 50 ms polls, and loads are reaped and restarted just before
each focused run, so `overlap` times carry that resolution; a completed build
slot must exit zero, a completed library run must report a nonempty passing summary.

The focused test still runs `--exact` after the loads start. That is **not** the
original execution order of a full suite, in which this test starts partway through a
running libtest process; a focused follower under library and build load is a
different, controlled approximation.

[Issue #309](https://github.com/rust-works/gwi/issues/309) adds `--warm-binary`: after the
builds and before any load or measurement, the runner executes `gwi --help` once per
feature as an owned `warmup` command (same timeout, cleanup and pass requirement as any
other; its duration is kept under `warmups` in `summary.json`). Two otherwise identical
invocations, with and without the flag, compare a first execution of the freshly built
`gwi` against a pre-executed one. Every invocation builds into new target directories and
Cargo does not run the binary, so without the flag the first follower spawn is the
executable's first execution.

[Issue #313](https://github.com/rust-works/gwi/issues/313) adds `--first-spawns N`, which
replaces the follow test with a batch: after the isolated builds the runner starts N
`gwi --help` processes at once (threads released by a barrier), each an owned `first-spawn`
command with its own `GWI_STARTUP_MILESTONE_FILE`, and records every process's spawn-to-`main`
time plus a batch summary (minimum, median, maximum, sum, the spread of the `main` times, and
the counts at or over the follow fixture's ten-second receive deadline and over half of it).
`--warm-binary` makes the batch a warmed control; `--first-spawn-copies C` repeats the batch
C more times, each on a new copy of the executable at a new path, without rebuilding. The mode
excludes loads, capture and synthetic delay. It is bounded like every other run
(`--run-timeout` per command, `--max-seconds` in total, at most 256 processes per batch and
10 copies) and retries nothing. Options that only shape the follow test, such as
`--repetitions`, are ignored in this mode.

## Bounds and cleanup

The default total deadline is 2,400 seconds, including builds, with 900 seconds per
build, 60 seconds per focused repetition and 300 seconds per startup/harness command.
Override with `--max-seconds`, `--build-timeout`, `--run-timeout` and
`--workload-timeout`. These are supervision limits; the test's three ten-second
receive deadlines are unchanged. Repetitions, CPU workers, slots and harness threads
are explicitly configured; no automatic load tuning or failing-test retry occurs.

Every command has a separate POSIX session and writes directly to files, avoiding
pipe-drain waits on descendants. On completion, timeout, error, SIGINT or SIGTERM,
the runner signals the session's process group with TERM, allows up to 0.3 seconds,
then sends KILL to any remaining members and waits for the direct child. It also
checks group exit within a two-second observation window before advancing. This also
cleans inherited followers after a harness parent exits. Cleanup adds a bounded
allowance per active command beyond the total deadline. A macOS signal permission
denial triggers a `ps` group inspection (each call limited to five seconds):
a group already exiting is observed through the bounded exit window, and denial
is tolerated only after no live group member remains, and recorded in `cleanup_notes`. A denial
for a live member fails the probe; cleanup still attempts all other groups and
records the errors. Commands that deliberately
create another session escape this mechanism; the CLI fixtures do not do so.
SIGKILL of the runner itself cannot execute cleanup. Orphan zombies may briefly await
the system reaper but cannot run or retain output handles.

A failed or timed-out repetition fails the invocation even if later repetitions pass.
Workload failures, failed builds, missing exact test selections and missing phase
records fail it too. Exit status is zero only when all measured repetitions and
completed workloads pass; interruption returns 130. File output already written is
retained on failure and interruption.

## Capture a live follower before cleanup

[Issue #294](https://github.com/rust-works/gwi/issues/294) adds opt-in live capture:

```sh
python3 scripts/log-follow-probe.py --output /tmp/gwi-follow-capture \
  --features both --repetitions 1 --capture-live
python3 scripts/log-follow-probe.py --output /tmp/gwi-follow-synthetic \
  --features both --repetitions 1 --capture-live --synthetic-delay 4
```

Only the focused recovery fixture receives `GWI_FOLLOW_PROBE_DIR` and
`GWI_FOLLOW_PROBE_DELAY`. Inherited values are removed from focused runs without
capture and from startup/harness workloads. Ordinary tests create no diagnostic
files or capture processes. The fixture publishes atomic `follower-<pid>.json`
snapshots beside its invocation logs, identifying the actual follower, harness,
append scenario, pending receive, UTC epoch timestamps, synthetic delay, receive
results with reader timestamps, and final kill/wait/join diagnostics. Sink write
failures are reported in harness stderr and never bypass cleanup. The fixture
never waits for capture, and diagnostic work consumes rather than extends the
existing receive window.

The runner polls approximately every 50 milliseconds. After `--capture-after`
seconds (default two) of a pending initial receive, it checks that the follower
still belongs to this harness's process group and that the harness is live. It
starts `ps -p <pid> -o pid=,ppid=,pgid=,stat=,etime=,command=` in a separately owned
session. On macOS, after successful process inspection, it rechecks phase and
membership before starting `/usr/bin/sample <pid> 1 -file <path>`. Linux captures
process state only. The shared `--capture-timeout` budget defaults to two seconds;
process inspection consumes part of that budget rather than giving sampling a
new deadline. The configured delay plus budget must be at most eight seconds.
Late polling clamps the budget to the remaining receive window minus one second;
expired budgets do not launch a command. An owned watchdog enforces each command's
remaining budget independently of supervisor polling, including while workload cleanup is running. It signals the
capture group with KILL at expiry; its lock prevents concurrent reaping and PID
reuse during signalling. Normal completion disarms and joins the watchdog;
invocation exit or interruption cancels and joins it during command cleanup.
A command whose completion was not observed before watchdog expiry is a timeout,
even if it exited earlier. Existing TERM/KILL/reap and group-exit observation
allowances apply after command expiry; they can extend supervisor cleanup, but
cannot postpone the fixture's independent kill/wait/join.

`captures.json` and the repetition's `captures` records keep the initial snapshot,
latest observed state, PID, phase, capture start/end, budget, command directories
and results together. Each capture command directory retains raw stdout/stderr
and `command.json`; macOS sample text is `sample-<pid>.txt` beside the fixture
snapshots. The invocation-level summary supplies revision, dirty files, workload
and selected binary paths. Missing snapshots, late/exited children, exhausted
budgets, launch failures, command failures and timeouts are explicit evidence
limits. Capture failure does not replace or retry the fixture result. A fast
receive can be reported as `not-delayed-or-missed`: polling alone cannot distinguish
those cases. A missing or unsuccessful sample cannot establish a failing stage.

`--synthetic-delay` delays only the stdout reader, at most eight seconds. The real
follower runs normally, its initial output remains pending at the test receiver,
and all exact record/warning assertions run after the delay. This proves live PID
targeting before termination; it does **not** model or establish production startup
contention. A sample showing the follow loop during this synthetic delay is
consistent with deliberately held reader observation. Sampling itself can perturb
timing, and a sample describes its interval rather than the entire receive window.
PID membership checks and signalling are separate operations, so an exit/reuse race
cannot be eliminated. Poll timing uses wall-clock fixture timestamps; clock changes
can cause missed or late evidence, while each launched command retains a monotonic
budget. Use a writable local sink: filesystem stalls cannot be bounded by these
command deadlines.

## Evidence

`summary.json` records the revision, dirty-file list, platform, CPU count, configuration,
selected binary paths, repetition outcomes and durations, and all commands with PID,
UTC start time, timeout, outcome and return code. Each command directory contains
`command.json`, `stdout.log` and `stderr.log`. Build stdout is the Cargo JSON stream.
Focused stderr retains the fixture's full reader, child-state, cleanup and late-output
diagnostics. The summary copies raw events for:

- Initial backlog stdout.
- Recovered appended stdout.
- Malformed-line stderr.

Each successful repetition has six events: three for each append scenario. Event times
are relative to the fixture's follower spawn, not relative to the entire harness.
`first-focused` versus `subsequent-focused` describes invocation order within a feature
configuration; listing and workload startups may already have occurred. Filesystem
caches are neither cleared nor measured. Commands and dirty-file metadata make local
runs attributable, but retained evidence is local until explicitly shared.

With a fixture sink (`--capture-live`) each follower's `gwi` also writes a timestamp on
entering `main`, through the opt-in `GWI_STARTUP_MILESTONE_FILE` (#309), the first
statement of `main`; unset, nothing is written and nothing else changes (do not export it
in a shell: every `gwi` it reaches would overwrite that path). Each repetition
then records `followers`, one entry per follower in spawn order:
`spawn_call_seconds` (the `spawn()` call itself), `spawn_to_main_seconds` (spawn request to
`main` entry: exec, loader and runtime start-up), `main_to_initial_receive_seconds` (`main`
to the first record reaching the test), `spawn_to_initial_receive_seconds`,
`before_main_share`, the raw `main_milestone`, and `delayed` (initial receive older than
`--capture-after`). A missing or malformed milestone is reported as `missing`, never
inferred. `executable_history` gives the number of times this runner had launched that
feature's `gwi` before the repetition (warm-up, startup-load slots and earlier followers; a
launch counts when requested) and whether the run is therefore its first execution. Wall
clocks are compared, so a clock step during a run would distort a value.

Run the runner's regressions separately:

```sh
python3 scripts/test_log_follow_probe.py -v
```

These use fake Cargo/libtest executables and real process trees, including descendants
that inherit output handles and ignore TERM, parents that exit early, timeouts, and
SIGINT/SIGTERM of the actual runner.

The suite must also pass on a host that is heavily loaded, as a developer machine with
several builds running is. To check that, saturate the CPUs and repeat the suite
(bash; the subshell's `trap` stops the load when it ends):

```sh
(
  trap 'kill $(jobs -p)' EXIT
  for _ in $(seq $(( $(getconf _NPROCESSORS_ONLN) * 2 ))); do
    sh -c 'while :; do :; done' &
  done
  for _ in $(seq 20); do python3 scripts/test_log_follow_probe.py || exit 1; done
)
```

Fixtures publish files atomically (write a temporary file, then rename) and the tests
wait up to `READY_TIMEOUT` (60 s) for a fixture's state file or pidfile to be complete,
not for a fixed few seconds. Only waits for test fixtures to start, and the test
harness's own cleanup polling, use that bound. Assertions about the runner under test,
including how quickly it exits after a signal or reaps a timed-out command, keep their
original limits, and a fixture that never comes up still fails with a message naming
what it was waiting for.

The `Log Follow Probe Lifecycle` workflow runs this suite on Linux and macOS for
pull requests, merge queue entries and main pushes. Each matrix job has a
five-minute timeout and runs independently of the other platform. It exercises
fake Cargo/libtest and real process trees; actual CPU/full-harness comparisons
remain opt-in and do not run in ordinary CI.

## Linux smoke verification

Verification on 11 October 2026 (Australia/Sydney), Debian 13.7 in Docker,
`Linux-7.0.12-linuxkit-aarch64-with-glibc2.41`, Python 3.13.5 and Rust 1.99.0.
The container exposed 18 logical CPUs but was limited to four CPUs and 8 GiB RAM.
Source revision: `06ec9cbefe3e525c82fc36620678627a584e8129`.
Source and Git metadata were mounted read-only from the issue worktree; its
workflow/docs edits and transient Python bytecode are recorded in the dirty-file
metadata. No Rust or probe source changed for these measurements. Other worktree
builds were active on the host. No idle-host, cache or utilization control is claimed.

All 17 lifecycle regressions passed on this Linux environment (6.064 seconds)
and locally on macOS with Python 3.14.6 (46.601 seconds). No Linux-specific fix
or weakening of lifecycle assertions was needed.

Both invocations used fresh output directories, one repetition per feature,
and explicitly selected these bounds (seconds): total 1,800, each build 600,
each focused repetition 60 and each workload command 120. The loaded run
configured two CPU workers and one full-CLI-harness slot with four test threads.
These commands ran inside the container from the mounted worktree:

```sh
python3 scripts/log-follow-probe.py --output /evidence/baseline \
  --repetitions 1 --max-seconds 1800 --build-timeout 600 \
  --run-timeout 60 --workload-timeout 120
python3 scripts/log-follow-probe.py --output /evidence/harness \
  --repetitions 1 --max-seconds 1800 --build-timeout 600 \
  --run-timeout 60 --workload-timeout 120 \
  --cpu-workers 2 --workload harness --concurrency 1 --harness-threads 4
```

Both returned zero. All four first-focused repetitions passed their exact
test selection and retained six phase events each, three per append scenario.
Each invocation selected four distinct existing executable paths from Cargo
JSON under `/evidence/<comparison>/build/{default,mcp}`: one `gwi` and one
`cli_test` per feature, with no shared executable replacement.

Timing pairs below are **immediate / split append**, in seconds. Receive times
are relative to each follower spawn; wall time includes process cleanup.

| Workload | Features | Wall (s) | Initial backlog (s) | Recovered append (s) | Warning (s) |
| --- | --- | --- | --- | --- | --- |
| None added | default | 2.227 | 0.101 / 0.067 | 0.360 / 0.825 | 0.361 / 0.825 |
| None added | mcp | 2.002 | 0.114 / 0.046 | 0.370 / 0.554 | 0.370 / 0.554 |
| 2 CPU + 1 harness | default | 1.688 | 0.077 / 0.029 | 0.080 / 0.536 | 0.081 / 0.537 |
| 2 CPU + 1 harness | mcp | 1.934 | 0.075 / 0.035 | 0.342 / 0.549 | 0.347 / 0.550 |

Independent post-run `ps -axo pid=,pgid=,stat=,args=` snapshots were taken
inside the Linux container before it was stopped. Each recorded command PID
was audited as a process-group ID; zombie states were excluded from live
membership. Audits found no live members and every direct command had a
recorded return code after being waited for.

- Baseline: eight recorded groups, all commands passed.
- Loaded: fourteen recorded groups, eight metadata/build/listing/focused commands
  passed, four CPU workers stopped and two partial harnesses stopped.

Stopped harnesses are partial activity, not passing full-suite results.
No Linux invocation failed or was replaced by a retry. Raw summaries, command
logs, Cargo JSON, audit reports and process snapshots remain locally under
`/private/tmp/gwi-256-linux-evidence`, mapping to `/evidence` in the container.
The durable timing/status record is this guide and the
[issue evidence](https://github.com/rust-works/gwi/issues/256#issuecomment-6103986748).

This is one repetition per feature per workload on virtualized Linux; it
verifies artifact selection, phase capture and configured workload cleanup.
It does not establish sustained stress coverage, explain the historical timeout
or verify Windows behavior. Production behavior and receive deadlines are unchanged.

## macOS investigation

Measurements on 11 October 2026 (Australia/Sydney), macOS 26.5.2 arm64,
18 logical CPUs. The CLI/test source revision was `b6e535ca129df99b79a39d860549dc934df5ddbe`;
the runner and guide were under development, as recorded by each dirty-file list.
Each complete comparison ran three repetitions per feature, with both append scenarios
in each repetition. All 18 repetitions passed with six phase events apiece. No
historical receive timeout reproduced. Normal default/MCP suites and Clippy checks
also ran on this host during parts of the comparisons; other worktree builds were
observed. No host-idle, CPU-utilization or filesystem-cache control is claimed.

Raw evidence is retained locally in `/private/tmp/gwi-243-baseline`,
`/private/tmp/gwi-243-startup-fixed` and `/private/tmp/gwi-243-harness`. The exact
commands used the runner above with those output paths, `--repetitions 3`, and the
CPU/workload/concurrency arguments shown in the clean-checkout examples. Baseline
used an early runner spelling `--no-default-features`; this revision declares no
default features, so its default configuration is the same as ordinary `cargo test`.

Each timing pair below is **immediate / split append**, in seconds, read from the
labelled receive events. Wall time includes the entire focused process and cleanup;
phase times start at each scenario's follower spawn. Run 1 is first-focused, runs
2–3 are subsequent-focused. All rows have passing status.

| Workload | Features | Run | Wall (s) | Initial backlog (s) | Recovered append (s) | Warning (s) |
| --- | --- | --- | --- | --- | --- | --- |
| None added | default | 1 | 4.826 | 2.735 / 0.015 | 2.991 / 0.782 | 2.991 / 0.782 |
| None added | default | 2 | 1.881 | 0.016 / 0.033 | 0.272 / 0.535 | 0.272 / 0.535 |
| None added | default | 3 | 1.819 | 0.016 / 0.016 | 0.266 / 0.523 | 0.266 / 0.523 |
| None added | mcp | 1 | 4.507 | 2.678 / 0.016 | 2.933 / 0.525 | 2.934 / 0.525 |
| None added | mcp | 2 | 1.885 | 0.018 / 0.029 | 0.272 / 0.534 | 0.272 / 0.534 |
| None added | mcp | 3 | 1.873 | 0.015 / 0.017 | 0.270 / 0.523 | 0.270 / 0.523 |
| 18 CPU + 4 startup | default | 1 | 5.198 | 3.589 / 0.013 | 3.590 / 0.521 | 3.590 / 0.521 |
| 18 CPU + 4 startup | default | 2 | 1.886 | 0.013 / 0.014 | 0.268 / 0.592 | 0.268 / 0.592 |
| 18 CPU + 4 startup | default | 3 | 1.863 | 0.014 / 0.014 | 0.267 / 0.524 | 0.267 / 0.524 |
| 18 CPU + 4 startup | mcp | 1 | 5.181 | 3.557 / 0.017 | 3.558 / 0.527 | 3.558 / 0.527 |
| 18 CPU + 4 startup | mcp | 2 | 1.857 | 0.014 / 0.020 | 0.291 / 0.530 | 0.291 / 0.530 |
| 18 CPU + 4 startup | mcp | 3 | 1.877 | 0.013 / 0.014 | 0.268 / 0.525 | 0.268 / 0.525 |
| 18 CPU + 1 harness | default | 1 | 6.299 | 4.601 / 0.025 | 4.609 / 0.534 | 4.609 / 0.534 |
| 18 CPU + 1 harness | default | 2 | 1.965 | 0.022 / 0.021 | 0.276 / 0.530 | 0.276 / 0.531 |
| 18 CPU + 1 harness | default | 3 | 1.991 | 0.039 / 0.030 | 0.295 / 0.539 | 0.298 / 0.539 |
| 18 CPU + 1 harness | mcp | 1 | 8.379 | 6.167 / 0.020 | 6.422 / 0.784 | 6.422 / 0.784 |
| 18 CPU + 1 harness | mcp | 2 | 1.929 | 0.016 / 0.027 | 0.267 / 0.540 | 0.267 / 0.540 |
| 18 CPU + 1 harness | mcp | 3 | 1.950 | 0.022 / 0.015 | 0.274 / 0.524 | 0.274 / 0.524 |

The corrected startup comparison recorded 288 completed default startups and 280
completed MCP startups (568 total), with no startup failures. The harness comparison
completed two default harnesses and one MCP harness; a second MCP harness was
intentionally stopped after measurement. All completed harnesses passed. CPU workers
were stopped and direct children waited for at each feature boundary. A separate
post-run process-group audit found no live members for the completed comparisons.

An earlier startup invocation at `/private/tmp/gwi-243-startup` remains a **failed
invocation**, not a passing retry: its three default repetitions passed (4.969,
1.861 and 1.864 seconds), then macOS returned `PermissionError` during workload
cleanup; MCP measurement never started. An external audit found no surviving
recorded groups. Its final failure status was reconstructed in the evidence
summary because the original cleanup error interrupted the final summary write.
This was a runner lifecycle defect, not a log-follow receive timeout. The final
runner confirms group exit, distinguishes a permission denial for a live member
from one for an absent/exiting group, continues cleanup after an error, and retains
final failure status. Real and injected lifecycle regressions cover these paths.

The largest observed initial receive time in the complete comparisons was 6.167 seconds.
First-focused invocations were slower than subsequent invocations in these samples.
That observation does not identify loader, filesystem, reader scheduling or other
causes. The comparison covers a small number of CLI-harness overlaps, not repeated
full-library-suite overlaps or a controlled concurrent-build matrix. Linux runtime
execution and Windows behavior were not verified by this macOS investigation.
The historical timeout remains unexplained; no production behavior or receive
deadline changed.

If a receive timeout recurs, retain the failing directory without retrying it away.
Compare the receive timestamp with reader timestamps, late output and child state.
Late initial output motivates a spawn/readiness scheduling trace; timely initial output
followed by absent recovered output motivates a saved-offset/append handoff trace;
recovered stdout with missing warning motivates tracing stderr and malformed-line drain.
Choose the next trace from the actual failing phase rather than increasing deadlines.

## Post-instrumentation macOS comparison (#285)

[Issue #285](https://github.com/rust-works/gwi/issues/285) records three
post-instrumentation failures during unrelated PR verification: #271 / PR #281
(MCP), #208 / PR #284 (default), and #274 / PR #280 (MCP). Each initial receive
expired at about ten seconds, with the child still alive and both joined readers
reporting zero output after termination. No dependent append occurred. Passing
isolated and full-suite retries do not explain those failed invocations. They
supply evidence of absent initial output, not of an append-offset defect or a
specific startup/scanning/scheduling cause.

The following bounded comparison ran on 11 October 2026 (Australia/Sydney),
macOS 26.5.2 arm64, 18 logical CPUs, at source revision
`6fbe97454db07a0c97335ab59d272216b2cf9e66`. The existing probe and Rust source
were unchanged. Baseline and startup metadata record a clean checkout; harness
metadata records only the guide's opening-paragraph edit. Builds were isolated
per invocation and feature. First-focused still means invocation order, not a
cold cache. Host process snapshots recorded concurrent Cargo/rustc activity;
Clippy and full default/MCP verification also ran during parts of this comparison.
No host-idle, cache, CPU-utilization or controlled build-overlap claim is made.

Exact commands (the probe resolves this worktree's manifest itself):

```sh
WT=/Users/jky/wrk/work-trees/gwi/issue-285-log-follow-initial-timeout
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-285-baseline \
  --repetitions 3 --max-seconds 2400 --build-timeout 900 \
  --run-timeout 60 --workload-timeout 300
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-285-startup \
  --repetitions 3 --max-seconds 2400 --build-timeout 900 \
  --run-timeout 60 --workload-timeout 300 \
  --cpu-workers 18 --workload startup --concurrency 4
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-285-harness \
  --repetitions 3 --max-seconds 2400 --build-timeout 900 \
  --run-timeout 60 --workload-timeout 300 \
  --cpu-workers 18 --workload harness --concurrency 1 --harness-threads 4
```

All three invocations returned zero. All 18 focused repetitions passed their
exact selection, record/warning assertions and six phase events each (108 events,
36 follower scenarios). No failed measurement was replaced by a retry. Each
invocation selected distinct default/MCP CLI and test executable paths through
Cargo JSON. The table uses receive timestamps relative to each follower spawn,
with **immediate / split append** pairs in seconds. Wall time covers the full
focused process and cleanup. Run 1 is first-focused; runs 2–3 are subsequent.

| Workload | Features | Run | Wall (s) | Initial backlog (s) | Recovered append (s) | Warning (s) |
| --- | --- | --- | --- | --- | --- | --- |
| None added | default | 1 | 4.362 | 2.529 / 0.014 | 2.783 / 0.521 | 2.783 / 0.521 |
| None added | default | 2 | 1.603 | 0.015 / 0.013 | 0.015 / 0.523 | 0.015 / 0.523 |
| None added | default | 3 | 1.559 | 0.014 / 0.014 | 0.014 / 0.521 | 0.014 / 0.521 |
| None added | mcp | 1 | 6.874 | 5.060 / 0.011 | 5.316 / 0.517 | 5.316 / 0.517 |
| None added | mcp | 2 | 1.808 | 0.012 / 0.011 | 0.263 / 0.520 | 0.263 / 0.520 |
| None added | mcp | 3 | 1.862 | 0.012 / 0.018 | 0.265 / 0.526 | 0.265 / 0.526 |
| 18 CPU + 4 startup | default | 1 | 4.944 | 3.076 / 0.017 | 3.329 / 0.532 | 3.329 / 0.532 |
| 18 CPU + 4 startup | default | 2 | 2.118 | 0.016 / 0.016 | 0.275 / 0.779 | 0.275 / 0.779 |
| 18 CPU + 4 startup | default | 3 | 1.847 | 0.017 / 0.015 | 0.275 / 0.530 | 0.275 / 0.530 |
| 18 CPU + 4 startup | mcp | 1 | 5.032 | 3.406 / 0.013 | 3.407 / 0.525 | 3.407 / 0.525 |
| 18 CPU + 4 startup | mcp | 2 | 1.856 | 0.015 / 0.018 | 0.274 / 0.536 | 0.274 / 0.536 |
| 18 CPU + 4 startup | mcp | 3 | 1.881 | 0.015 / 0.017 | 0.272 / 0.542 | 0.272 / 0.542 |
| 18 CPU + 1 harness | default | 1 | 5.084 | 3.510 / 0.013 | 3.512 / 0.521 | 3.512 / 0.521 |
| 18 CPU + 1 harness | default | 2 | 1.837 | 0.017 / 0.014 | 0.277 / 0.525 | 0.277 / 0.525 |
| 18 CPU + 1 harness | default | 3 | 1.875 | 0.015 / 0.014 | 0.267 / 0.532 | 0.267 / 0.532 |
| 18 CPU + 1 harness | mcp | 1 | 4.695 | 2.821 / 0.014 | 3.078 / 0.533 | 3.078 / 0.533 |
| 18 CPU + 1 harness | mcp | 2 | 1.883 | 0.015 / 0.013 | 0.270 / 0.524 | 0.270 / 0.524 |
| 18 CPU + 1 harness | mcp | 3 | 1.835 | 0.018 / 0.014 | 0.270 / 0.524 | 0.270 / 0.524 |

The largest initial receive was 5.060 seconds, in the first baseline MCP
invocation. First-focused receives were slower than subsequent receives in all
six feature/workload combinations. Added load did not monotonically increase
these timings. These observations do not identify the delay's cause or establish
that the ten-second historical stalls have disappeared.

Post-run `ps -axo pid=,pgid=,stat=,args=` snapshots were audited against every
recorded command PID as a process-group ID, excluding zombies from live members.
All direct commands had recorded return codes; all three audits found no live
members:

- Baseline: 12 groups; all commands passed.
- Startup: 624 groups; 576 startup commands passed, 36 CPU workers stopped,
  and all metadata/build/listing/focused commands passed.
- Harness: 55 groups; six complete background CLI harnesses passed, one partial
  harness stopped, 36 CPU workers stopped, and all other commands passed.

Stopped CPU workers and the partial harness are intentional cleanup, not test
passes. Four startup CPU commands and one harness CPU command recorded macOS
signal-denial cleanup notes followed by confirmation of no live group members.
There were no cleanup errors. The separate post-run audits confirmed the result.

Raw summaries, Cargo JSON, command logs, full child/reader/late-output diagnostics,
process snapshots and `audit.json` remain locally in the three output directories
above; build-context snapshots are `/private/tmp/gwi-285-build-processes.txt` and
`/private/tmp/gwi-285-mid-processes.txt`. Scratch evidence is temporary; the timings,
status, configuration, revision and limits recorded here are the durable result.

### Remaining uncertainty and next capture

No initial-backlog timeout reproduced within these bounds, so no failing child
stack or startup milestone was captured and no stage was attributed. This covers
three repetitions per feature/workload on one macOS host. It does not test a
controlled full-library-suite/concurrent-build matrix, establish a failure rate,
or add Linux/Windows runtime coverage. The earlier failures remain valid evidence;
this comparison does not replace them with successes. Production code, exact
assertions, ten-second receives and unconditional kill/wait/join cleanup are unchanged.

The next action is a bounded live-child capture during an initial-output stall,
before the fixture's cleanup removes the process. On macOS, a supervisor should
retain a process snapshot and a one-second `sample <follower-pid> 1` of that specific
live child, with an outer command timeout below the remaining receive deadline.
Record capture start/end, PID, revision, workload and the existing receive/reader
events. Sampling may perturb timing and needs its own bound; a failed or late
capture is missing evidence, not proof of a stage. Do not delay cleanup to obtain it.

Inspect that evidence before choosing further instrumentation: a stack before
`main` motivates loader/startup tracing; a stack in argument parsing or runtime
construction motivates startup milestones; scanning or stdout-writing stacks
motivate backlog/emission tracing. A live child in the follow loop with absent
reader events motivates stdout/reader scheduling capture. A single sample shows
where the child was during that interval, not necessarily where it spent the
whole receive deadline. If sampling cannot distinguish the stages, add opt-in
milestones at main entry, dispatch, scan start and first successful output write,
with a separate diagnostic sink so the exact stderr assertion remains intact.
No deadline or concurrency change is justified by this non-reproduction.

The live-capture proposal above is now implemented by the opt-in tool described
in this guide. Production milestones remain deferred pending evidence that
process state and sampling cannot distinguish the stages.

## Live-capture validation on macOS (#294)

On 2026-10-11, macOS 26.5.2 arm64, two bounded invocations used base revision
`36d876b3ec0c84d70602faddfc49b8c3ccd5172d` with this issue's uncommitted fixture/runner
changes (dirty-file lists retained). Both used one repetition per feature, no CPU
workers or added workload, two-second capture delay/budget, 60-second focused limit
and a 1,500-second invocation limit. Concurrent worktree verification/builds were
present; CPU utilization and caches were not controlled.

```sh
WT=/Users/jky/wrk/work-trees/gwi/issue-294-live-follower-capture
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-294-observation \
  --features both --repetitions 1 --capture-live --max-seconds 1500
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-294-synthetic \
  --features both --repetitions 1 --capture-live --synthetic-delay 4 --max-seconds 1500
```

Both returned zero, with six exact receive events per feature. Normal initial
receives were 1.813/0.008 seconds (default, immediate/split) and 1.477/0.009 seconds
(MCP). All were below the capture threshold; four follower records report
`not-delayed-or-missed`, and no historical initial timeout or failing stack was
captured. The focused test durations were 3.632 seconds (default) and 3.319 seconds
(MCP).

Synthetic initial receives were 4.004/4.006 seconds (default) and 4.006/4.006 seconds
(MCP), followed by the unchanged recovered-record and warning assertions. Capture
started at initial-receive ages 2.039/2.024 seconds (default) and 2.015/2.053 seconds
(MCP). All four process inspections and one-second samples returned zero. Process
output identified followers 15072/16496 under harness 15069 (default) and
17951/19437 under harness 17949 (MCP), with the correct per-feature `gwi log --follow`
path and harness process group. Sample reports identify those same child/parent
PIDs. The retained stacks show the log follow loop sleeping during the deliberate
reader delay, consistent with the injection rather than evidence of startup delay.
Every sample command completed before its fixture's cleanup timestamp; the first
sample consumed 1.938 seconds of its 1.943-second remaining budget. Capture can
span readiness while the follower remains live, so its whole interval is not
necessarily a pending initial receive.

Independent `ps -axo pid=,pgid=,stat=` audits found no live member of any of the eight
normal or sixteen synthetic command groups and no live observed follower PID.
Raw summaries, command output, fixture snapshots, sample text and `audit.json` are
retained in the two scratch directories above. These are temporary local artifacts;
the measurements and limits here are the durable record. Subsequent regressions
also validate an independent watchdog while supervisor polling is withheld,
shared process/sample budgets, failed/unavailable/hung tools, phase revalidation,
SIGINT/SIGTERM cleanup and diagnostic sink failure.

The additional default-suite failure in
[#205 / PR #288](https://github.com/rust-works/gwi/issues/294#issuecomment-6108865582)
occurred before PR #290 merged: all 5,180 library tests passed, then the CLI fixture
timed out waiting for initial output with a live child and zero reader/late output.
No live stack or startup milestone was captured there. Full-suite context remains
distinct from this focused observation. Neither these passes nor the synthetic
capture explain that historical timeout; no production stage, contention cause,
failure rate or deadline change is established.

A final synthetic validation with the independent watchdog and review fixes used
revision `7e93e32be9046d31a9fb901bf3b45ae629fc51ac` plus uncommitted runner/regression
fixes, with the same host, feature, workload and time bounds:

```sh
python3 "$WT/scripts/log-follow-probe.py" --output /private/tmp/gwi-294-watchdog \
  --features both --repetitions 1 --capture-live --synthetic-delay 4 --max-seconds 1500
```

Both focused selections passed (9.633/9.811 seconds, default/MCP). All four captures
passed and recorded `completed_before_fixture_cleanup: true`: followers
28631/28655 (default) and 30727/30877 (MCP). Initial-receive capture ages were
2.019/2.003 and 2.002/2.049 seconds; sample command durations were 1.246/1.238 and
1.456/1.192 seconds. An independent audit found no live follower or member of the
sixteen command groups. Raw evidence and `audit.json` are under
`/private/tmp/gwi-294-watchdog`. This validates watchdog-enabled tooling with a
known reader delay and does not add a historical-stall reproduction.

## Library-suite and concurrent-build overlap (#300)

[Issue #300](https://github.com/rust-works/gwi/issues/300) asked for the comparison
#285 and #294 deferred: a focused follower captured live under full library-suite
load and under library load plus a concurrent build. Run on 11 November 2026
(Australia/Sydney), macOS 26.5.2 arm64, 18 logical CPUs, Python 3.15.0, Rust 1.99.0,
revision `d27cfea8477e` (the tooling commit before this branch was rebased onto
main; identical content, now the probe-loads commit of the same change) with a clean tree
(`git_status` empty in all three summaries).
Bounds were fixed before starting and not tuned: six repetitions per feature per
condition, `--capture-live` with the default two-second capture age and budget, 60
seconds per focused run, 300 per load command, 1,500 per build, 5,400 total.

```sh
COMMON="--features both --repetitions 6 --capture-live --run-timeout 60 \
  --workload-timeout 300 --build-timeout 1500 --max-seconds 5400"
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-300-baseline $COMMON
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-300-lib $COMMON \
  --workload lib --concurrency 2 --lib-threads 4
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-300-lib-build $COMMON \
  --workload lib --concurrency 2 --lib-threads 4 --build-slots 1 --build-jobs 4
```

Conditions: **baseline** adds no load; **lib** keeps two slots of the complete library
test executable (four libtest threads each) running; **lib+build** adds one slot
repeatedly recompiling this crate with `--jobs 4`. All three invocations exited zero:
36 of 36 focused repetitions passed, each with its six phase events, and nothing was
retried or replaced. Each summary's `overlap` record shows the loads live at the start
and end of every repetition (2 library slots, plus 1 build slot in lib+build) and
that they overlapped each focused run. Host load average (one-minute, from
`os.getloadavg()`) before each repetition was 27-37 (baseline), 37-43 (lib) and
57-94 (lib+build); other sessions' builds and test runs shared the host throughout.

First-focused (run 1) and the slowest subsequent initial receive, in seconds, by
condition, for the immediate-append scenario. In runs 2-6 every initial receive
(both scenarios) was 0.008-0.029 seconds, and the slowest recovered append or warning
was 0.792. Run 1's recovered append followed its delayed initial output, up to 6.970.

| Condition | Features | Run 1 initial | Run 1 wall | Max initial, runs 2-6 |
| --- | --- | --- | --- | --- |
| baseline | default | 3.242 | 5.09 | 0.013 |
| baseline | mcp | 2.919 | 4.74 | 0.013 |
| lib | default | 6.718 | 8.61 | 0.025 |
| lib | mcp | 4.667 | 6.75 | 0.029 |
| lib+build | default | 6.300 | 8.14 | 0.014 |
| lib+build | mcp | 3.974 | 5.83 | 0.014 |

(The split-append scenario's initial receive was 0.008-0.023 in all 36 repetitions,
including run 1: only the first follower spawn of each invocation was delayed.)

### What the live captures show

Each invocation's first focused run, in every condition and feature, had an initial
receive older than two seconds, so the runner captured the live follower (process
inspection, then `sample`); both captures passed and finished before fixture cleanup
in all six cases. No other repetition was old enough to capture (`not-delayed-or-missed`).
Every sample describes the correct `gwi` follower, a child of this harness:

- **baseline:** the main thread was inside dyld startup (`dyld4::prepare`), with a
  6 MB footprint.
- **lib and lib+build:** the main thread was at `_dyld_start + 0`, the first
  instruction of the process, with a 112 KB footprint, about two seconds after the
  process's launch time. The process had made no progress into dyld.

So the observed first-focused delay is before the follower's `main`, and under library
load it is before dyld has run at all. The samples describe one interval each and
cannot say why exec or dyld was slow (for example first execution of a newly built
executable, security assessment or scheduling); the runner does not record whether
a run is the executable's first execution, only invocation order. The delay occurred
in the baseline too, and was longer under load, so load amplifies it without being
required for it. Later repetitions started in tens of milliseconds, so it was not a
steady-state cost.

### What this does not establish

- **The historical stall did not reproduce.** No phase approached the ten-second
  deadline (longest initial receive 6.718 seconds; longest recovered append or warning
  6.970, relative to follower spawn), and no repetition failed. The historical failures
  occurred with a long-running full-suite harness whose follower had presumably
  executed `gwi` many times before; these delays occur at an invocation's first
  focused run. The pre-main stage seen here is a candidate worth a startup milestone
  if a failure recurs, not an attributed cause of the historical failures.
- **The loads were partial.** Each feature's measurement window lasted 15-18 seconds.
  The library slots had passed about 550 of 5,184 tests when stopped, and the build
  slot was inside `Compiling gwi` after `cargo clean -p gwi` (removing 1.4-1.6 GiB).
  Stopped loads are partial activity; no complete library-suite pass overlapped a
  measurement, and a longer window (more repetitions) was not attempted.
- **The library executable is run directly, as the harness load is.** Run alone the
  same way (`--test-threads 4`, `INSTA_WORKSPACE_ROOT` set, from the repository
  root) on this revision's default build it passed all 5,184 tests in 87.8 seconds;
  no probe-managed pass completed, because of the window above.
- **The measured runs predate `--locked`.** The warm and build-load commands recorded
  in the three summaries omit it, and `Cargo.lock` was unchanged (clean tree
  afterwards). The runner now passes it; load shape is otherwise identical.
- **It is not the original execution order.** The focused test ran `--exact` after the
  loads started, not partway through a library or full suite.
- **Uncontrolled:** host idleness (the host was heavily loaded by other sessions),
  CPU utilization beyond the load averages, filesystem and compiler caches, and
  whether Spotlight, security scanning or other system services were active. Each
  summary lists these under `uncontrolled`.
- Windows and Linux were not run. No production behavior or deadline changed.

Cleanup: after the last invocation an independent `ps -axo pid=,pgid=,stat=,args=`
audit matched every recorded command PID as a process group and found no live member
(22, 26 and 30 groups) and no process referencing the evidence directories; every
command had a recorded return code. The 4 library and 2 build-slot commands were
stopped by design; all metadata, build, listing, warm-build, focused and capture
commands passed. Raw evidence stays local (4.4, 6.7 and 8.6 GiB, mostly Cargo
targets) under `/private/tmp/gwi-300-baseline`, `-lib` and `-lib-build`.

The next probe proposed here, recording first execution and a spawn-to-`main`
milestone, is the next section (#309).

## First-run pre-main delay (#309)

[Issue #309](https://github.com/rust-works/gwi/issues/309) asked what the 2.9-6.7 s delay
at each invocation's first focused follower (above) is, and whether it precedes `main` for a
warmed binary too. Run on 13 November 2026 (Australia/Sydney), macOS 26.5.2 arm64, 18
logical CPUs, Python 3.15.0, Rust 1.99.0, revision `50b49d5ef3d4` with a clean tree
(`git_status` empty in all four summaries). Bounds were fixed beforehand and not tuned:
six repetitions per feature, `--capture-live` at the default two-second age and budget, 60
seconds per focused run, 300 per load command, 1,500 per build, 5,400 total. Nothing was
retried or replaced.

```sh
COMMON="--features both --repetitions 6 --capture-live --run-timeout 60 \
  --workload-timeout 300 --build-timeout 1500 --max-seconds 5400"
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-309-baseline-first $COMMON
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-309-baseline-warm $COMMON --warm-binary
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-309-lib-first $COMMON \
  --workload lib --concurrency 2 --lib-threads 4
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-309-lib-warm $COMMON \
  --workload lib --concurrency 2 --lib-threads 4 --warm-binary
```

All four exited zero: 48 of 48 focused repetitions passed with six phase events each, and
all 96 followers recorded a `main` milestone. The table gives seconds for the
repetition-1 immediate-append follower, which is the first spawn of `gwi` in an invocation
without `--warm-binary`, and the maxima over the other 11 followers of the same feature.

| Condition | Features | Warm-up `gwi --help` | Run 1 spawn to `main` | `main` to first record | Run 1 initial receive | Other followers: max spawn to `main` / max initial receive |
| --- | --- | --- | --- | --- | --- | --- |
| baseline, first execution | default | none | 4.057 | 0.017 | 4.074 | 0.013 / 0.021 |
| baseline, first execution | mcp | none | 2.167 | 0.023 | 2.189 | 0.011 / 0.019 |
| baseline, warmed | default | 2.38 | 0.009 | 0.010 | 0.019 | 0.014 / 0.023 |
| baseline, warmed | mcp | 2.46 | 0.009 | 0.011 | 0.020 | 0.016 / 0.024 |
| lib load, first execution | default | none | 5.470 | 0.015 | 5.484 | 0.008 / 0.029 |
| lib load, first execution | mcp | none | 4.222 | 0.014 | 4.236 | 0.008 / 0.014 |
| lib load, warmed | default | 2.42 | 0.011 | 0.011 | 0.022 | 0.012 / 0.024 |
| lib load, warmed | mcp | 2.64 | 0.009 | 0.011 | 0.019 | 0.014 / 0.045 |

"lib load" is two library-suite slots (four libtest threads each). The host was heavily
loaded by other sessions throughout: the one-minute load average before each repetition was
149-154 (baseline, first), 44-56 (baseline, warmed), 115-120 (lib, first) and 157-160 (lib,
warmed). Every `spawn()` call itself returned in 2-5 ms.

### What this shows

- **The delay is before `main`, and is essentially all of the delay.** In the four delayed
  followers (the first spawn of each feature in the two first-execution invocations),
  99.0-99.7 % of the initial receive was spawn-to-`main`; `main` to the first record took
  14-23 ms, like every other follower. The `spawn()` call returned in
  milliseconds, so the wait is after the process was created: the exec or loader stage that
  the earlier `sample` showed at `_dyld_start` and `dyld4::prepare`.
- **It is the executable's first execution, not a property of every start.** The follower
  that was the first launch of its binary took 2.2-5.5 s to reach `main`. The invocation's
  second follower, spawned later in the same test, took 7-9 ms, as did every later one: the
  other 92 followers that were not a first launch never exceeded 16 ms. With `--warm-binary`
  the first follower started in 9-11 ms. One earlier `gwi --help` run removed the delay from
  the follower and took it on itself: that run lasted 2.4-2.6 s. So a pre-executed binary does
  **not** show the delay before `main`; the cost is paid once per freshly built executable,
  by whichever execution comes first.
- **Load changes its size, not its presence.** It occurred in the baseline (2.2-4.1 s) and
  under library load (4.2-5.5 s), and in neither warmed invocation, including the one at the
  highest host load recorded. These runs cannot rank the loads: host load differed more
  between invocations than the designed load did.

### Whether it can affect the full-suite fixture

It can, whenever the follow test is among the first to execute a newly built `gwi`; this
investigation did not test the rest. The library and binary unit tests do not run `gwi`, and
`cargo test` rebuilds it after any source change, so the first integration test to spawn it
meets this cost, and the focused runs show the follow test then spends 2.2-5.5 s of its
ten-second receive deadline before `main`. This corrects the assumption in the #300 section
that the historical failures came after `gwi` "had presumably executed many times": in a
freshly built tree the long-running harness need not have executed it yet.

Not shown: that this causes the historical ten-second stalls (#285, #294). The largest delay
measured is 5.5 s, below the deadline. A full suite starts many test threads at once, and
whether concurrent first spawns of one executable add up or wait on each other was not
tested here (the "Concurrent first spawns (#313)" section below measures it). The #285
comparison, whose first focused runs had startup workloads running and still showed the
delay, is consistent with a shared one-off cost but does not demonstrate it.
Why the first execution is slow (for example first-use assessment of a new executable) is
also unestablished: the milestone separates before-`main` from after-`main`, and the samples
that could separate exec from loader did not complete (below).

### Limits

- **No live-capture milestone.** These runs did not record whether `main` had been reached
  at the two-second capture: the snapshot the capture reads is refreshed only when the test
  publishes one, so it cannot show that. The conclusion above rests on the final
  spawn-to-`main` and `main`-to-record timings. The runner now also reads the milestone file
  itself at capture time (`main_milestone_at_capture`, `absent` until `main` is entered); that
  field was added after these runs.
- **Samples did not complete.** The four delayed followers' `sample` commands started at
  about two seconds and were killed by the capture watchdog after 1.9-2.0 s while
  symbolicating (their output ends at "Sampling completed, processing symbols..."), so no
  stack was kept in this round. The milestone, not a stack, carries the result. Three of the
  four capture commands finished before fixture cleanup; the fourth (baseline, first
  execution, mcp) did not.
- One macOS host and six repetitions per cell, with one first-execution sample per cell. An
  idle host, other file systems and other macOS versions were not measured. Caches and
  system services, including any first-use assessment of new executables, were not
  controlled.
- The library-suite load was partial, as in #300: the slots were stopped, not completed.
- `executable_history` counts only this runner's launches: the warm-up, startup-load slots
  and followers that published a snapshot (a follower that never published is missed). Cargo
  does not run `gwi`, so this is the whole history in these runs, none of which used the
  harness workload; with `--workload harness`, whose tests spawn `gwi` uncounted,
  `first_execution` is null. The field cannot see another process executing the path.
- Windows and Linux were not run. No follow code, receive deadline or retry changed; the only
  production change is the inert, opt-in `main`-entry milestone.

Raw evidence remains local (4.3-6.7 GiB each, mostly Cargo targets) in
`/private/tmp/gwi-309-baseline-first`, `-baseline-warm`, `-lib-first` and `-lib-warm`. After
the runs, a process audit found no live process referencing those directories.

## Concurrent first spawns (#313)

[Issue #313](https://github.com/rust-works/gwi/issues/313) asked whether many concurrent first
spawns of one new executable, as in a full `cargo test` with many test threads, share the
first-execution delay of the #309 section, add up, or queue, and whether any reaches the
follow fixture's ten-second receive deadline. Run on 15 November 2026 (Australia/Sydney),
macOS 26.5.2 arm64, 18 logical CPUs, Python 3.15.0, Rust 1.99.0, revision `d2fc354ecf5e` with a
clean tree (`git_status` empty in all four summaries). Bounds were fixed beforehand and not
tuned: both features, 60 seconds per command, 1,500 per build, 3,000 total, no loads, nothing
retried or replaced. N is 18 (this host's logical CPUs, so libtest's default thread count), 64
(more spawners than CPUs) and 1 (a single-spawn baseline on the same host).

```sh
COMMON="--features both --run-timeout 60 --build-timeout 1500 --max-seconds 3000"
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-313-A-first-18 $COMMON \
  --first-spawns 18 --first-spawn-copies 2
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-313-B-warm-18 $COMMON \
  --first-spawns 18 --warm-binary
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-313-C-single $COMMON \
  --first-spawns 1 --first-spawn-copies 2
python3 scripts/log-follow-probe.py --output /private/tmp/gwi-313-D-first-64 $COMMON \
  --first-spawns 64
```

All four exited zero; every one of the 278 measured processes exited zero and wrote its `main`
milestone, and none reached the deadline. Seconds from the spawn request to `main`, per batch. "built" is the Cargo-built
executable, which nothing had run (the runner counts its launches; Cargo does not run `gwi`);
"copy" is a new copy of it at a new path.

| Batch | N | Features | Min | Median | Max | Spread of `main` times | Spawn window |
| --- | --- | --- | --- | --- | --- | --- | --- |
| built | 18 | default | 1.408 | 1.418 | 1.428 | 0.002 | 0.020 |
| built | 18 | mcp | 1.191 | 1.203 | 1.213 | 0.002 | 0.020 |
| copy 1 | 18 | default / mcp | 0.599 / 0.546 | 0.612 / 0.558 | 0.623 / 0.571 | 0.002 / 0.003 | 0.024 / 0.026 |
| copy 2 | 18 | default / mcp | 0.630 / 0.530 | 0.641 / 0.541 | 0.651 / 0.552 | 0.002 / 0.001 | 0.021 / 0.022 |
| built | 64 | default | 1.144 | 1.185 | 1.238 | 0.033 | 0.078 |
| built | 64 | mcp | 1.172 | 1.228 | 1.276 | 0.035 | 0.082 |
| built | 1 | default / mcp | 1.157 / 1.283 | | | 0 | 0 |
| copy 1 | 1 | default / mcp | 0.601 / 0.570 | | | 0 | 0 |
| copy 2 | 1 | default / mcp | 0.560 / 0.554 | | | 0 | 0 |
| warmed control | 18 | default | 0.005 | 0.005 | 0.007 | 0.023 | 0.025 |
| warmed control | 18 | mcp | 0.005 | 0.005 | 0.007 | 0.024 | 0.026 |

"Spawn window" is the span of the processes' spawn requests; "spread" is the span of their
`main` times. The warmed control's warm-up `gwi --help` itself took 1.29 s (default) and
1.24 s (mcp). Host load average before the runs was about 11-19; other sessions shared the host.

### What this shows

- **Concurrent first spawns share one delay.** Eighteen processes started within 20-26 ms
  reached `main` within 1-3 ms of each other, and the slowest took what the single-spawn
  baseline took (1.19-1.43 s against 1.16-1.28 s). Sixty-four processes behaved the same
  (spread 33-35 ms, maximum 1.24-1.28 s). They did not add up (summed over a batch the delays
  were 21.6-25.5 s at 18 processes and 75.9-78.6 s at 64, which no process experienced) and did
  not queue (a queue would stagger the `main` times over a span near that sum). The processes
  appear to wait on one event and are released together.
- **The delay is not near the deadline here.** The largest spawn-to-`main` of any of the
  278 processes was 1.43 s, 14 % of the ten-second deadline; none reached half of it. This does not contradict #309's 2.2-5.5 s: those were single spawns on a
  much busier host (load averages 44-160), and it shows the size of the delay varies several-fold
  between runs of the same measurement, which these runs did not control.
- **A copy still pays, but less.** A new copy at a new path took 0.53-0.65 s to reach `main` for
  one spawn or eighteen, against 1.16-1.43 s for the built executable and 5 ms for a warmed
  one. So the cost is not only per file path or per fresh build, and a copy is not a free
  stand-in for a rebuilt binary: later batches here are a repeat on a related but different
  executable.
- **The delay is after the process exists.** Each `Popen` of the 278 processes returned in
  1-51 ms (`spawn_call_seconds` in each summary), so
  the wait is before `main`, as in #309, not in creating the process.

### Decision on a test-side mitigation

**Not warranted on this evidence, which is light-load only.** Concurrent first spawns do not add up, so a full
`cargo test` with many threads does not multiply the delay by the thread count, and the delay
measured here is a small fraction of the follow test's ten-second deadline. Executing `gwi`
once before the follow fixture's timed receive would only move the delay onto that first
execution (as the #309 warm-up showed: it took 1.2-2.6 s itself) and hide a cost that is
already shared. Nothing here is a reason to raise the deadline or change follow code. The heavy-load case
below was not measured, so this is a decision not to act yet, not a finding that it cannot
matter. Revisit it if a stall recurs with a startup milestone recorded, or if a future measurement under heavy
load shows a shared delay approaching the deadline.

### What this does not establish

- **Heavy load.** These runs had no designed load and moderate host load; #309's larger delays
  came with load averages of 44-160. Whether a shared delay of 5.5 s or more also stays shared
  under load, or becomes longer under many concurrent spawns, was not measured.
- **The historical ten-second stalls (#285, #294)** are not explained: nothing here approaches
  the deadline, and a full suite's mix of different commands, library tests and a build was not
  reproduced. N `gwi --help` isolates the exec and load stage; it is not the CLI harness.
- **Why the first execution is slow** is still unknown. No stack was taken: the optional third
  item of the issue, a `sample` with a longer symbolication budget, was not attempted. The
  existing capture budget is tied to the fixture's own deadline.
- One macOS host, one batch per cell, and a Cargo-built binary that the runner's launch count
  shows nothing ran (it cannot see another process executing the path). Windows and Linux were
  not run. No follow code, receive deadline or retry changed.

Raw evidence remains local (4.4-4.7 GiB each, mostly Cargo targets) in
`/private/tmp/gwi-313-A-first-18`, `-B-warm-18`, `-C-single` and `-D-first-64`. After the runs
a process audit found no live process referencing those directories.
