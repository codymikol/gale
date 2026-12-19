# gale

gale orchestrates spindrift across many projects from one place: it schedules and controls **Runs** for many **Consumers**, taking the place of spindrift's per-Consumer daemon.

## Language

**Consumer**:
A GitHub repo gale monitors that carries its own spindrift Consumer flake. gale works it from a **Clone** it owns.
_Avoid_: project, repo, job

**Clone**:
gale's own clean checkout of a **Consumer**, kept apart from any working copy the **Operator** has.
_Avoid_: checkout, workspace, mirror

**Run**:
One issue worked end to end for one **Consumer**: a Box does the work, then the merge gate decides the outcome. It is gale's unit of work.
_Avoid_: job, task, dispatch

**Operator**:
The person who drives gale through its web app. v1 has exactly one.
_Avoid_: user, admin
