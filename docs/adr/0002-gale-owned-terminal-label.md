# gale owns one terminal label: `agent-startup-failed`

spindrift's labels stay the source of truth for Run state, and gale normally never writes them. The one exception is a failure spindrift can't record on the issue: spindrift missing, the Consumer flake broken, or the same issue declined three times in a row. For these, gale swaps on `agent-startup-failed`, creating the label if it doesn't exist. Otherwise the issue would stay eligible and gale would pick it forever. A second consecutive Startup failure on one Consumer marks the Consumer Unhealthy instead of labelling more issues.

## Consequences

- gale writes no other labels. Lost Runs and Stranded issues stay on `agent-in-progress` until the Operator fixes them. For a lost Run it started, gale only removes the leftover Box container.
- gale caps its automatic recovers of an `agent-failed` issue at three in a row, and then leaves the issue under Needs attention for the Operator. spindrift's give-up (`recover.json` `gave_up`) still stops it sooner. gale needs a limit of its own because `spindrift recover <N>`, the only form gale runs, never writes `recover.json`: only queue-mode recover counts attempts there. Without the cap, a recover that keeps failing with an unexpected reason would be relaunched on every poll. The count lives in gale's own records (Runs and Actions), not on the issue, so gale still writes no other label. It resets when the Operator acts on the issue (Recover, Retry, Run next) or a dispatch Run of it settles.
