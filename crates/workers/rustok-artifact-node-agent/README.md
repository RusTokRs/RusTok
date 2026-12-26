# rustok-artifact-node-agent

`rustok-artifact-node-agent` is the independently deployed operations process
that materializes owner-issued dynamic module assignments on one execution
node. It never selects topology, resolves releases, reads the owner database,
or receives tenant identity, policies, grants, secrets, AI, Alloy, or product
infrastructure.

The same signed executable supports explicit
`RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_preparation`. It claims only
unprepared native roles, verifies the already staged bytes under the instance
root, and reports `prepared` or a bounded failure to the owner. It does not
launch native processes, probe health, or switch traffic. The separate
`native_startup_probe` mode on Linux and Windows adds a bounded offline
process check, not a readiness check. Unset keeps dynamic behavior.

Native supervision separates termination from clean drain evidence. On Linux
all stock native role launches use their own process group; status observation
does not reap its leader. A clean drain checks the group for surviving
executing members before reaping the leader. Residual members trigger bounded
group cleanup and an error, not a clean exit receipt. Post-spawn failure,
lease loss during an offline probe, and drain timeout terminate the exact
retained group (Windows retains direct-child termination in this slice).
Cancellation signals the owned Linux group before the direct-child fallback;
no numeric group is addressed after its leader is reaped. A forced or
uncertain stop never clears the launch fence or produces a clean exit receipt. Local ingress closure joins the acceptor and every
forwarding task before a planned EOF, and rechecks the original stop budget.
Cancellation without an acknowledged close cannot free the fence. Every
local ingress now has a conservative monotonic window, including first
install: the acceptor and each connection expire independently of the
supervisor coroutine. Only an accepted heartbeat or exact Healthy-to-Active
handoff may renew this window while still live; the same owner expiry cannot
extend it. For a first-install native Core, a dedicated task owns the sole
worker/traffic control-pipe writer before worker admission. Accepted
Prepared, Healthy and Active heartbeats renew its bounded window; the
Prepared-to-Healthy handoff must finish before the incumbent deadline.
Expiry or cancelled admission withdraws the writer even if the supervisor
is awaiting IO, requesting ordinary host shutdown. A planned stop requires
an explicit EOF acknowledged within the original authority window, followed
by independently verified process exit. Watchdog EOF cannot free the launch
fence; failure cleanup requests a bounded ordinary drain before forcing
termination.
The same sole-writer guard now covers stock Update and Recovery. Boot
uses the earlier launch and local hold deadlines; only the exact boot
receipt transfers it to the original bounded hold. The Update worker hold
narrows to the temporary traffic and ingress budgets, then renews only
with exact serving adoption or next-generation owner evidence. Recovery
has a non-renewable diagnostic hold and a separately bounded temporary
traffic/ingress subwindow by default. An optional fresh absolute
`ingress.serving_handoff_file` lets the exact retained process acknowledge
a separately approved Recovery lease on its private control pipe. The
agent renews only through Recovery-specific execution mTLS RPCs using the
same observed process and listener; successful acknowledgement switches
both local deadlines to the independently bounded serving lease. Partial
frames, missing host acknowledgement,
lost owner authority and watchdog EOF cannot certify clean stop.
Closing any stock managed control writer now also triggers a separately
scheduled 15-second ordinary-shutdown grace period. If the owner has not
settled and reaped the exact child when that period elapses, the escalation
task signals the still-pinned Linux group (with bounded retries) or the
duplicated Windows direct-process handle. Signal and final reap share one
short ownership lock; the raw child cannot escape the owner, and force
intent is irreversible even if the original leader exited with status zero.
The watchdog signals but never reaps or certifies clean exit. Before
executing any stock Linux native role, the shared command builder installs
a kernel parent-thread-death SIGKILL and verifies the original parent PID.
Setup failure or reparenting before setup aborts execution. This stops the
direct trusted role when its spawning agent thread dies, including abrupt
agent termination without Rust Drop. The managed launch fence is
quarantined before the first spawn attempt, not after a Child is returned:
async process registration can fail after OS process creation. Stock
native launches use the shared `rustok-runtime` native process owner (also
used by pinned storage maintenance), retaining the standard OS child handle directly, establishing
its exact stop guard before converting the individual stdin/stdout pipes
to Tokio adapters. A partial registration failure triggers bounded forced
settlement without losing the process handle. The abandonment reaper is
started before OS creation; it owns unreaped handles after cancellation
without blocking the async runtime. A spawn error cannot release the fence
or authorize another attempt.

The agent authenticates to `rustok-artifact-node-controller` with mTLS, reads
only the exact admitted payload digest from platform CAS, writes it atomically
under the canonical portable instance cache, and rehashes every cache reuse.
It reports `prepared` after non-executing local payload preparation and
`healthy` only after the exact runtime check succeeds. The control-plane owner
alone promotes all healthy assignments to `active` and advances convergence.

Dynamic protocol revision 2 requires the database issue sample and expiry
on each claim and heartbeat. The agent deducts the full round trip and a
clock precision margin from the remaining window using monotonic time,
checks exact claim identity, and refuses new local steps after lease loss.
Drain old agents and upgrade the controller and dynamic agents together.
On heartbeat failure or timeout the agent waits for the in-flight materializer
future and does not start a new report; if a report is already in flight, it
awaits its outcome. Waiting does not cancel materialization or prove that local
or external effects have stopped; shutdown or process termination can interrupt
the wait. The agent handles pending and prepared assignments and checks
the exact payload and runtime of Healthy/Active assignments. A successful
monitor reports Healthy evidence without authoring Active; after one
retryable monitor failure it retries, then reports unavailable health if
still unsuccessful. It checks the exact owner receipt and waits at least five
seconds between monitoring iterations rather than busy-looping. Lease loss
still requires reconciliation and a physical execution fence before treating
a node lease as a lifecycle safety boundary.

## Known Limitations / Pending Implementation

The Linux parent-death setting stops only the direct trusted role; forked
descendants do not inherit it. Privileged exec or credential changes that
clear the setting are outside this trusted-role contract. Process-group
inspection is bounded observational evidence and requires cooperating roles
that stay in the group and remain visible to the supervisor. There is no
hard real-time guarantee during a live runtime/host freeze. Linux kernel
cgroup containment, Windows Job Objects, complete host/agent-loss
quiescence, external provider effects and sustained Recovery remain
unproved. A failed stop, unavailable/disconnected reaper or uninterruptible
child remains unconfirmed; the independent reaper retains waitable handles
until exit and never authorizes clean drain. Managed spawn errors require
deliberate reconciliation, not automatic restart. See the [deployment contract](./docs/README.md) and the
[module control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).
