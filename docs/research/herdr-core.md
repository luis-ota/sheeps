# herdr-core study

**Research date:** 24/11/2026  
**Method:** public documentation and accessible repositories. No experiment with the runtime was run at this stage.

## 1. Conclusion

sheeps should use **`herdr-core` (`hc`) as its execution runtime**, not the Herdr TUI.

The correct separation is:

- **Herdr Core:** keeps processes, terminals, PTYs, events and communication between agents.
- **sheeps:** control plane responsible for bots, runs, queues, permissions, approvals, memory, connectors, audit and the interface.
- **Agents/providers:** run inside the terminals created by the Core.

The Core is a good foundation, but **it is not a sandbox, permission system, queue, scheduler, memory database or normalizer of agent protocols**. Those responsibilities must exist in sheeps.

## 2. Core, TUI and App are distinct products

| Component | Role | Recommended use in sheeps |
|---|---|---|
| `herdr-core` / `hc` | Headless runtime for persistent terminals | **Required foundation** |
| Herdr TUI / `herdr` | Multiplexer with workspaces, screen-based agent detection and plugins | Optional as a client; avoid as a core dependency |
| Herdr App | Desktop/mobile client built on the Core | UX reference, not a dependency |

The documentation confirms that the TUI and the App run separate servers, and agents started in one are not shared with the other. [10]

## 3. Documented Core capabilities

| Area | What exists | Important limit |
|---|---|---|
| **CLI** | `hc run`, `ls`, `get`, `attach`, `read`, `send`, `keys`, `wait`, `kill`, `label`, `keep`, `exec`, `file`, `put`, `events`, `machine`, `server`, `schema` | The CLI is convenient but spawns extra processes; use the API on the hot path |
| **API** | JSON-RPC 2.0 over a Unix socket, a named pipe on Windows, or stdin/stdout via `hc connect`; OpenRPC schema | Local API without per-client authentication |
| **Runtime** | Background server and “holder” processes that keep terminals alive | Processes run as the Core's user |
| **Sessions** | `HC_SESSION` separates terminals and the state directory | Sessions are not a security boundary |
| **Terminals** | Create, name, label, read, send input, wait, interrupt, attach and observe | `blocked` does not prevent forced calls |
| **Delegation** | Child terminals; parents receive messages, and children end with the parent by default | `--outlive-parent` allows a wider scope |
| **Status** | Only what the program reports via OSC 7501 | The Core does not interpret screens nor know agent markers |
| **Events** | Creation, status, exit, title, foreground, size, documents, etc. | Event history is not durable; reconnection requires reconciliation |
| **Persistence** | Records of terminals, screens, history, machines, peers, documents and logs | State is not encrypted; it may contain secrets |
| **Documents** | `doc.get`/`doc.set` with CAS, up to 1 MiB per value | Does not replace a relational database |
| **Machines** | Federation of cores over SSH or a custom connection | SSH provides transport/authentication; the Core adds no other layer |
| **Updates** | `server.restart` and updates keep running programs alive through the holders | Recovery after losing the program opens a new shell; it does not re-run the task |
| **License** | Apache 2.0 | Allows building and distributing on top of the Core |

Sources: Core README, commands, API, security and changelog. [1–9]

## 4. What the Core does not offer

- A database of bots, threads, runs or approvals.
- A durable queue or scheduler.
- RBAC, API authentication or per-agent isolation.
- Semantic memory or search.
- A tool catalog or credential broker.
- A general guarantee of resuming an agent's internal conversation after a reboot.
- Plugin API, workspaces and screen detection: these capabilities belong to the **TUI**, not the Core.

## 5. Critical nuances

1. **Status is not completion.**  
   `idle`, `done`, `blocked`, `error` and a missing status have different meanings. Exit with code zero also does not prove that the task was completed.

2. **Events are not a durable log.**  
   The Core may send `missed`/`events_lost`. The sequence restarts when the Core process restarts. sheeps' database must be the source of truth. [4][5]

3. **A session is not isolation.**  
   Any process of the same user can select the same session and control its terminals. [3]

4. **`hc kill` does not guarantee that all processes end.**  
   On Unix, processes deliberately detached with `nohup`/`setsid` may survive. Sandboxes must be destroyed as a unit. [2]

5. **The API is a 0.x preview.**  
   The protocol is on generation 1, but methods and fields may evolve. Pinning the version and testing the contract are mandatory. [4][9]

## 6. Implications for sheeps

- The Core adapter must be narrow and replaceable.
- The canonical state of runs, policies and approvals lives outside Herdr.
- sheeps must reconcile snapshots after reconnection.
- No automation should infer success from `idle` or exit zero alone.
- One terminal per run simplifies isolation and audit.
- sheeps approvals must protect structured external actions; internal provider prompts go to humans in the MVP.
- Multiple machines can be added later via SSH, without changing the domain.

## 7. Required validations

| Hypothesis | Experiment | Acceptance criterion |
|---|---|---|
| The provider conversation can be resumed after a cold restart | Run a task, capture the session ID, stop the Core and restart the host | Same context recovered, or an explicit fallback without rerun |
| OSC 7501 status is reliable in the chosen providers | Test success, blocking, cancellation and error in each CLI | No false `idle` treated as authorization to send input |
| `terminal.wait` distinguishes turns correctly | Send several prompts and observe `turn`, `started` and status | Each prompt matches the expected turn |
| The Core works well in a container | Start `hc` and connect via `hc connect`/stdio | Attach, events, upload and cancellation work |
| Reconciliation covers event loss | Drop the subscriber, delay reading and reconnect | Final state equals the authoritative snapshot |
| Updates do not break the adapter | Test minimum, current and preview versions | Contract passes or degrades with an explicit error |

The full list of experiments is in the [target architecture](../architecture/target.md#12-uncertainties-and-required-experiments).

## 8. Sources

Accessed on **24/11/2026**, unless otherwise indicated:

1. [Herdr Core — overview](https://herdr.dev/core/)
2. [herdr-core README](https://github.com/herdrdev/herdr-core)
3. [herdr-core security and trust](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md)
4. [herdr-core API](https://github.com/herdrdev/herdr-core/blob/master/schema/README.md)
5. [herdr-core OpenRPC schema](https://github.com/herdrdev/herdr-core/blob/master/schema/hc.openrpc.json)
6. [Command reference](https://github.com/herdrdev/herdr-core/blob/master/docs/commands.md)
7. [Agent templates](https://github.com/herdrdev/herdr-core/blob/master/docs/templates.md)
8. [Machines and SSH](https://github.com/herdrdev/herdr-core/blob/master/docs/machines.md)
9. [Core changelog — 0.1.22, 22/11/2026](https://github.com/herdrdev/herdr-core/blob/master/CHANGELOG.md)
10. [Herdr — distinction between App, Core and TUI](https://herdr.dev/)
11. [Herdr TUI documentation](https://herdr.dev/tui/docs/)
12. [Program Status Protocol — OSC 7501](https://www.superlogical.com/rex/docs/build/program-status)
