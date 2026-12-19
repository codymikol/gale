# gale launches greedily in priority order within declared memory Capacity

Each pass, gale sorts every eligible issue across all Consumers and walks the list once. It launches each candidate whose Footprint fits the free Capacity, whose Consumer is under its cap and not paused, and which passes the touch gate. The sort is: **Run next**, then Kind (recover > research > dispatch), then spindrift's Dispatch priority tier, then the Consumer launched least recently, then oldest issue.

A Footprint is the Consumer's declared Box memory limit, which gale reads with `nix eval` and caches per pinned revision, plus a fixed per-Run overhead (default 1 GiB). If the Consumer leaves the limit unset, gale assumes 5g and enforces it with `--memory-limit`. Capacity is the container runtime's total memory minus a 512 MiB reserve, or a figure the Operator sets. gale never overcommits. Observed memory only acts as a brake: if available memory drops below the reserve, gale launches nothing new.

When the front candidate has been passed over for capacity for longer than a configurable wait (default 10 min), gale holds Capacity for it: it stops backfilling past it until it fits. Run next gets this hold straight away.

## Considered Options

- **Largest non-overlapping set** (ADR 0001 as first written). Rejected: counting Runs favours Consumers with small Footprints and starves large ones, and the result is hard for the Operator to predict.
- **Observed memory for launching.** Rejected: Runs grow over their life, so a host that looks idle at launch can OOM-kill Runs later. Declared limits are what the runtime enforces.
- **gale always sets `--memory-limit`.** Rejected: it overrides the Box resources the Consumer flake declares. gale sets it only when the flake leaves it unset.
- **Overcommit ratio.** Deferred: hitting a cap means an OOM kill and a Lost Run.
- **Honour each Consumer's `RESEARCH_RESERVATION` and Awake window.** Rejected for v1: gale applies one order rule to every Consumer.

## Consequences

- Kind outranks Dispatch priority: a Low research issue launches before a Critical dispatch issue. research goes before dispatch because it is usually much faster.
- Run next overrides Pause and the per-Consumer cap, but never Capacity or the touch gate.
- If the eval of a Footprint fails, that is a Startup failure of the candidate issue (ADR 0002), and the eval error goes in that Run's log.
- gale reads the memory limit through spindrift internals until spindrift exposes a public `spindrift.limits` output.
- A pass runs after every poll, whenever a Run ends, and after any Operator control.
- The fixed overhead covers the launcher and, when a Run loads a Connector, its Connector sandbox, which spindrift caps at 512 MiB. A Run's Footprint is the same whether or not it loads a Connector.
