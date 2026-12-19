# gale picks issues and launches `spindrift <kind> <N>`

spindrift's daemon launches kind children without naming an issue and lets each launcher discover and claim one. gale instead picks the issues itself and launches `spindrift <kind> <N>` for each, so that it can choose the largest set of non-overlapping issues that fits capacity and launch them together. gale therefore applies the touch gate across each batch, using a Rust port of spindrift's `glob.Overlap` with identical semantics, and spindrift's own gate only catches races with claimants outside gale.

## Considered Options

- **Launch kind children without an issue number, as the daemon does.** The launcher then handles discovery, the claim and the overlap gate. This was rejected because gale could not pack a batch of non-overlapping issues: launches would have to run one at a time per Consumer until each child claimed.

## Consequences

- If gale's overlap semantics drift from spindrift's, spindrift will decline issues gale judged safe. The port must keep in step with test vectors from spindrift's tests.
- Selective launches bypass the label filter, so gale must only pick issues that carry the Kind's eligible label.
- A launch spindrift declines ends the Run as Declined. After three consecutive declines of the same issue, gale records a Startup failure so the issue isn't picked forever.

## Amendment

[ADR 0003](0003-greedy-launch-within-capacity.md) replaces "the largest set of non-overlapping issues" with a greedy walk in priority order. The touch gate across each batch, the Rust port of `glob.Overlap` and the three-declines rule all stand.
