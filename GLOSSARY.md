# gale

gale orchestrates spindrift across many projects from one place: it schedules and controls **Runs** for many **Consumers**, taking the place of spindrift's per-Consumer daemon.

## Language

**Consumer**:
A repo on one **Forge** that gale monitors and that carries its own spindrift Consumer flake. It is identified by its **Forge** and its `owner/name` there, and gale gives it a short name of its own, unique across every **Forge**. gale works it from a **Clone** it owns.
_Avoid_: project, repo, job

**Forge**:
Where a **Consumer**'s issues and code both live: GitHub, or one Forgejo instance identified by its base URL. Each Forge also has a short name the **Operator** picks, fixed once chosen; GitHub's is `github`. Each **Consumer** is on exactly one Forge.
_Avoid_: host (that is **Host**), provider, tracker, remote

**Clone**:
gale's own clean checkout of a **Consumer** on one **Host**, kept apart from any working copy the **Operator** has.
_Avoid_: checkout, workspace, mirror

**Prepare**:
The step that readies one commit of a **Consumer**'s default branch for **Runs**: gale checks that its spindrift is one gale supports, reads its **Footprint** and builds its Box image. It happens once per commit, ahead of any **Run** that uses it.
_Avoid_: build, warm-up, bootstrap

**Prepared revision**:
A commit of a **Consumer** that has passed **Prepare**. Every **Run** is pinned to the newest one at its launch, and a **Consumer** with none launches nothing.
_Avoid_: good tip, current version

**Run**:
One issue that gale picks from a **Consumer**'s **Queue** and launches spindrift to work under one **Kind**. It ends when spindrift settles the issue, or when it is stopped. It is gale's unit of work. Working the same issue again is a new Run.
_Avoid_: job, task, attempt

**Kind**:
Which spindrift queue a **Run** belongs to, named as spindrift names it: dispatch, research or recover.
_Avoid_: type, mode, work (for dispatch)

**Queue**:
A **Consumer**'s issues that spindrift's labels mark as eligible for a **Kind**. The Consumer's repo is the queue, so gale keeps no queue of its own.
_Avoid_: backlog, inbox

**Blocked**:
An issue in a **Queue** that has an open blocker. It is not picked, so no **Run** starts for it.

**Touch-gated**:
An issue in a **Queue** whose declared touches overlap those of an issue already being worked, or of one picked alongside it. It waits without a **Run** until the overlap clears.
_Avoid_: skipped, deferred

**Declined**:
How a **Run** ends when spindrift will not take the issue gale picked, for example because someone else claimed it first. Nothing failed, and the issue stays in its **Queue**.
_Avoid_: skipped, failed

**Startup failure**:
A **Run** that fails in a way spindrift never records on the issue, such as spindrift being missing, or the same issue being **Declined** three times in a row. gale makes the terminal call for it so the issue is not picked forever.

**Lost**:
How a **Run** ends when its work stops after spindrift claimed the issue but before spindrift settled it. The issue stays claimed until the **Operator** frees it.

**Stranded**:
An issue spindrift shows as being worked, but which nothing on any **Host** is working and gale did not start. gale treats it as locked and leaves it for the **Operator**.

**Unhealthy**:
A **Consumer** gale has stopped launching for after repeated **Startup failures**, until the **Operator** fixes it.

**Footprint**:
The memory one **Run** is counted as using: its Box's memory limit plus the fixed overhead of the launcher around it. Every **Run** of a **Consumer** has the same Footprint, whatever its **Kind**.
_Avoid_: size, cost, slot

**Capacity**:
The memory gale may give to **Runs** on one **Host**. Each **Host** has its own. gale launches a **Run** only when its **Footprint** fits in the Capacity the running **Runs** leave free.
_Avoid_: budget (spindrift's Start budget), slots (the daemon's fixed count), headroom

**Secret**:
A credential a **Run** needs, such as a forge token or the agent's credential. It is set gale-wide or for one **Consumer**, and the **Consumer**'s own entry wins. A forge token is never gale-wide: it is set on its **Forge**, or for one **Consumer** on that **Forge**.
_Avoid_: env, token (alone), harness.env

**gale credential**:
The credential gale itself holds for one **Forge**; each **Forge** has exactly one. For GitHub it is a personal token or a GitHub App, and for a Forgejo instance it is always a personal token. gale always polls with it. Only a GitHub App also gives **Runs** tokens, a short-lived one for each **Run** whose **Consumer** it covers. It is never a **Secret**.
_Avoid_: read token, polling secret

**Forge credential**:
Where a **Run**'s access to its **Forge** comes from: the **Consumer**'s own token **Secret**, else, on GitHub, the **gale credential**'s App, else its **Forge**'s token **Secret**. The **Consumer**'s Clone fetches use the same one.
_Avoid_: GH_TOKEN or FORGEJO_TOKEN (alone), run token

**Secrets unavailable**:
A **Consumer** whose **Secrets** gale cannot currently resolve. gale skips it without touching any issue, and it clears on its own once they resolve.
_Avoid_: unhealthy (that is **Unhealthy**), auth failure

**Unreachable**:
A **Consumer** whose repo its **Forge**'s **gale credential** cannot see, though it still works for the other **Consumers**. gale cannot poll its **Queue**, and it clears on its own once access returns.
_Avoid_: unhealthy, secrets unavailable, offline, down (that is **Down**)

**Down**:
A **Forge** gale cannot get answers from at all, whatever the repo: it does not respond, or it answers only with errors. This is unlike a **gale credential** that the Forge refuses, and unlike a single **Unreachable** **Consumer**. No new **Runs** start for its **Consumers** while it is Down, and it clears on its own once the Forge answers again.
_Avoid_: unreachable (that is one **Consumer**), offline, outage

**Operator**:
The person who drives gale through its web app. v1 has exactly one.
_Avoid_: user, admin

**Actor**:
Who took an action in gale: the **Operator**, or gale itself acting on its own, as in an automatic recover. Every control and change records its Actor.
_Avoid_: user, principal

**Action**:
Something an **Actor** did that gale recorded: a control or change by the **Operator**, or a decision gale took on its own, such as launching a **Run**, an automatic recover or a re-**Prepare**. An outcome, such as a **Run** settling or a **Prepare** failing, is not an Action.
_Avoid_: activity, event

**Notice**:
Something gale decided the **Operator** should know about: a **Run** ending, an issue that needs the **Operator**, or a **Consumer** or **Host** gaining a condition that stops work. It is a problem or an ending. Unlike an **Action**, it is usually an outcome, and the **Operator**'s own **Actions** never raise one.
_Avoid_: alert, event, notification (that is how a Notice is shown)

**Host**:
A machine gale runs **Runs** on. It holds the **Clones**, **Prepares** revisions and has its own **Capacity**. v1 has exactly one, the machine gale itself runs on.
_Avoid_: node, worker, executor, runner

**No Linux builder**:
A **Host** that cannot build Linux software itself, so spindrift would build from a **Clone**'s working copy rather than the revision it is pinned to. Nothing is **Prepared** or launched on it until a builder is available.
_Avoid_: not ready, unhealthy, broken host
