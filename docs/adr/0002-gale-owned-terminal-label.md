# gale owns one terminal label: `agent-startup-failed`

spindrift's labels stay the source of truth for Run state, and gale normally never writes them. The one exception is a failure spindrift can't record on the issue: spindrift missing, the Consumer flake broken, or the same issue declined three times in a row. For these, gale swaps on `agent-startup-failed`, creating the label if it doesn't exist. Otherwise the issue would stay eligible and gale would pick it forever. A second consecutive Startup failure on one Consumer marks the Consumer Unhealthy instead of labelling more issues.

## Consequences

- gale writes no other labels. Lost Runs and Stranded issues stay on `agent-in-progress` until the Operator fixes them. For a lost Run it started, gale only removes the leftover Box container.
- gale doesn't add its own recover breaker. Recover attempts and give-up belong to spindrift (`recover.json`).
