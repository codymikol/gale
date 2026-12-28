# How a launcher calls spindrift for a Forgejo Run

Research for "How does a launcher call spindrift for a Forgejo Run?"
(codymikol/gale#77), part of "Map: Forgejo support alongside GitHub"
(codymikol/gale#76). This file reports facts only; it makes no decisions.

**Sources.** spindrift is read at `jordansmall/spindrift` `origin/main`
[`0702e73`](https://github.com/jordansmall/spindrift/tree/0702e73d5f28ef09bbd2628f79a954e13a221ae9)
(release `v0.40.1`, connectors `forgejo-v0.4.5`, `github-v0.6.8`). Paths
below such as `docs/reference.md` and `CHANGELOG.md` are in that tree, and
`reference.md:N` is a line number at that commit. gale is read at `origin/main`
`edc6352`.

## Short answer

- **Release floor.** Forgejo first shipped in spindrift **`v0.10.0`**
  (2026-08-15). Its current shape, with the Connector only and `FORGEJO_TOKEN`
  as the one credential, dates from **`v0.36.0`**. Both are older than gale's
  current floor of `v0.39.1` (`crates/gale/src/spindrift.rs:33`), so Forgejo
  support needs no rise in the floor just to exist. One later fix may matter:
  `v0.39.2` fixed the checkout-remote match for a `FORGEJO_BASE_URL` that has a
  subpath.
- **Selection.** Forgejo is selected by three knobs: `ISSUE_TRACKER=forgejo`,
  `CODE_FORGE=forgejo` and `FORGEJO_BASE_URL`, which defaults to
  `https://codeberg.org`. Each one can be baked into the Consumer flake
  (`issues.tracker`, `forge.backend`, `issues.forgejo.baseURL`) or passed per
  launch as a flag (`--tracker`, `--forge-backend`, `--forgejo-base-url`).
  None of them may be set as an env var: spindrift exits 6 if one is.
  `REPO_SLUG` (`forge.repoSlug`) is still the `owner/repo`.
- **Token.** The token is **`FORGEJO_TOKEN`**, a secret that can only be passed
  in the environment (or through `FORGEJO_TOKEN_CMD`, `--forgejo-token-cmd` or
  `--forgejo-token-file`). It is the one credential of a Forgejo Run: it
  authorizes every Connector request and every host-side git call, and it
  never reaches the Box. A Run that is all Forgejo does not need `GH_TOKEN`.
- **No refresh file.** Forgejo has no equivalent of `--gh-token-refresh-file`.
  ADR 0038 rejects one on purpose, because Forgejo PATs do not expire and
  there is no App model. The launcher runs a `_CMD` once per launch. Even so,
  the token is read from its credential source at each use.
- **Claim, settle and exit codes.** The claim and settle logic is the same
  core logic as on GitHub. The label lifecycle and label knobs are the same,
  and so are the claim race (`ErrAlreadyClaimed`), the exit codes and the
  research, recover and butler kinds. Forgejo differs in the forge's own
  behaviour, listed below: drafts are `WIP:` titles, merges are rebase only,
  comments are untrusted, cross-repo blockers cannot be resolved, version
  gates apply, and the base URL must be the https origin of `ROOT_URL`.

## 1. First release with Forgejo, and the floor

| Release | What it shipped for Forgejo | Source |
| --- | --- | --- |
| `v0.10.0` (2026-08-15) | First Forgejo backend: Issue Tracker REST adapter, Code Forge and PRForge over REST, read-only mode, `FORGEJO_TOKEN`/`FORGEJO_BASE_URL`, `forgejo` added to the `CODE_FORGE` choices | `CHANGELOG.md` §0.10.0 ("wire the forgejo Code Forge backend", "wire the forgejo Issue Tracker backend", "register forgejo in the CODE_FORGE choice set") |
| `v0.33.0` | Native forgejo tracker deleted; the Connector only | `CHANGELOG.md` §0.33.0 ("delete the native forgejo tracker") |
| `v0.36.0` | **BREAKING:** `SPINDRIFT_FORGEJO_CONNECTOR_TOKEN` removed; `FORGEJO_TOKEN` (or `FORGEJO_TOKEN_CMD`) now authorizes both Connector requests and git | `CHANGELOG.md` §0.36.0 BREAKING CHANGES |
| `v0.38.2` | PR review feedback on Forgejo (review threads, in-thread replies); refused below Forgejo v15 | `CHANGELOG.md` §0.38.2; ADR 0081 |
| `v0.39.0` | `forge.securityAlerts` answers not-enabled on Forgejo | `CHANGELOG.md` §0.39.0 |
| `v0.39.2` | Fix: match a subpath `FORGEJO_BASE_URL`'s https checkout remote (#8337) | `CHANGELOG.md` §0.39.2 |
| `v0.40.0` | (not Forgejo) new dispatch exit **8** `BoxAbsent`, for a `--no-build` start whose Box or Connector sandbox is absent | `CHANGELOG.md` §0.40.0; `reference.md` "Dispatch exit codes" |

gale's floor and tested release are both `v0.39.1`
(`crates/gale/src/spindrift.rs:33`, `:36`). Every Forgejo feature above except
the `v0.39.2` subpath fix is therefore already inside gale's supported range.
The subpath fix only matters for a self-hosted instance served under a path,
such as `https://host/forgejo`.

## 2. Flags and knobs

From the generated flag table
(`cmd/launcher/internal/inputdoc/flagtable_gen.go`) and `docs/flake-options.md`:

| Knob (env name) | Flag | Flake option (baked) | Default | Notes |
| --- | --- | --- | --- | --- |
| `ISSUE_TRACKER` | `--tracker` (alias `--issue-tracker`) | `perSystem.spindrift.issues.tracker` | `github` | choices `github`, `local`, `jira`, `forgejo` |
| `CODE_FORGE` | `--forge-backend` (alias `--code-forge`) | `perSystem.spindrift.forge.backend` | `github` | choices `github`, `git`, `local`, `forgejo` |
| `FORGEJO_BASE_URL` | `--forgejo-base-url` | `perSystem.spindrift.issues.forgejo.baseURL` | `https://codeberg.org` | must be https, and must be the origin of the server's `ROOT_URL` |
| `REPO_SLUG` | `--repo-slug` | `perSystem.spindrift.forge.repoSlug` | none | `owner/repo`, the same as on GitHub |
| `FORGEJO_TOKEN` | `--forgejo-token-file`, `--forgejo-token-cmd` | none (a secret is never baked) | none | env only; required when either axis is `forgejo` |

**Baked or per launch.** Every knob above except the token can be baked into
the flake or passed as a flag. ADR 0020 sets the precedence as
`schema default < flake settings < explicit CLI flag`. Environment variables
are kept "for exactly two things: secrets … and internal plumbing". Setting a
non-secret knob in the launcher's environment "exits 6 (`config-invalid`)"
(`reference.md` "Runtime configuration", ~line 5455). spindrift's own Forgejo
Actions templates pass `--tracker forgejo --forge-backend forgejo
--forgejo-base-url …` as flags "since a knob env var exits 6", and set only
`FORGEJO_TOKEN` in `env:` (`reference.md` ~line 8399).

**Where gale can read them.** Baked values reach the run input document's
`settings` map, which is keyed by env name (ADR 0020). gale already reads that
map in Prepare (`RunInput::parse`, `crates/gale/src/spindrift.rs:553`) and
unsets every key in it (`knobs`, `:610`). So `ISSUE_TRACKER`, `CODE_FORGE`,
`FORGEJO_BASE_URL` and `REPO_SLUG` are in `settings` when the flake bakes them.
This research did not check whether `settings` also holds the schema defaults.

**Validity rules that apply at launch** (`reference.md`, "The forgejo Connector"):

- `FORGEJO_BASE_URL` must be https. "a plain row whose base is unset or not
  https is dropped, so the forge build fails with `ErrNoConnectorRow`". The
  deleted native forge used to accept http.
- `FORGEJO_BASE_URL` must be the origin of the Forgejo server's `ROOT_URL`.
  A filed-issue or PR URL on another host is refused. `https://h` and
  `https://h:443` match, and any other port must match exactly.
- `MERGE_METHOD` must be `rebase` or unset. Otherwise the launcher refuses to
  build the forge.
- The ISSUE_ROUTE kinds `local`, `github` and `forgejo` declare `label` only
  (`reference.md` knob table, `ISSUE_ROUTE` row).

## 3. The token

- **Name:** `FORGEJO_TOKEN`. ADR 0038 makes backend-prefixed names the
  convention and explicitly rejects aliasing it to `GH_TOKEN` or to a generic
  `FORGE_TOKEN` (`docs/adr/0038-the-forgejo-backend-decision-set.md`,
  "Backend-prefixed token names").
- **What it authorizes:** "the one credential of a forgejo run. It authorizes
  the Connector's requests (tracker and forge) and core git (push, bundle
  relay, mirror seed, Ledger) … and never reaches the Box" (`reference.md`
  ~line 3645). "With no token set, core's git fails naming `FORGEJO_TOKEN`
  rather than cloning anonymously."
- **`GH_TOKEN` is not needed:** the knob table says `GH_TOKEN` is "required
  unless `CODE_FORGE` is `local` or `forgejo`, and `ISSUE_TRACKER` is not
  `github`" (`reference.md` ~line 5569).
- **Resolution order** (`reference.md` ~line 5480): `--<secret>-cmd` flag >
  `<SECRET>_CMD` env > `--<secret>-file` flag > `<SECRET>` direct env >
  `--secret-cmd`/`SECRET_CMD` template. So an ambient `FORGEJO_TOKEN_CMD` would
  beat a `FORGEJO_TOKEN` value gale puts in the environment. The `SECRET_CMD`
  template is tried for `FORGEJO_TOKEN` only when one of the two axes is
  `forgejo`.
- **Auth scheme:** the token is sent with the "Bearer/`token` auth scheme"
  (`flagtable_gen.go`, the `FORGEJO_TOKEN` row). For git, core presents
  username `x-access-token` with the token as the password. The comment in
  `cmd/launcher/internal/connectorruntime/connectorruntime.go:166-169` says
  "GitHub and Forgejo/Gitea both authenticate on the token as password and
  ignore it". gale's askpass helper uses the same username
  (`crates/gale/src/host/local.rs:45-48`).
- **Scopes:** the token needs read access to the repo, PRs, commit statuses
  and branches. It needs write access to open, edit, merge and comment on PRs
  and to delete branches (`flagtable_gen.go`). It also needs issue writes,
  because every claim, transition, label edit and comment goes through it
  (`reference.md` ~line 3665). Org-level labels need the `read:organization`
  scope. Without it, org-only labels go unseen and the launcher warns
  (`reference.md` ~line 8012).

### Refresh file

- `--gh-token-refresh-file` / `GH_TOKEN_REFRESH_FILE` belongs to the github row
  only. Its flag-table doc says it is the "path to a file the **github row's**
  credential source re-reads at each use". There is no `FORGEJO_TOKEN_REFRESH_FILE`
  and no `--forgejo-token-refresh-file` anywhere in `origin/main` (a
  `git grep` finds no match).
- ADR 0038, "No token-refresh analog": "Forgejo has no GitHub-App model, and
  Forgejo PATs do not expire. … `GH_TOKEN_REFRESH_FILE` … has no forgejo analog
  and is simply absent, not ported. The refresh-file knob stays github-only."
  The ADR records the decision as a rejection, so a later change would have to
  reverse it rather than just add the feature.
- The forgejo token is read "at each use from the row's credential source in
  the Connector runtime, so a `_CMD` the daemon re-runs every 30 minutes
  reaches the next request and push; the launcher runs a `_CMD` once at
  launch" (`reference.md` ~line 3648). For a one-shot launcher Run, as gale
  starts them, the token is therefore fixed for the whole Run.

## 4. Labels, claim, settle and exit codes compared with GitHub

**The same as GitHub:**

- **Label lifecycle and knobs:** `ready-for-agent` / `agent-in-progress` /
  `agent-complete` / `agent-failed`, with the same `LABEL`,
  `IN_PROGRESS_LABEL`, `COMPLETE_LABEL` and `FAILED_LABEL` knobs. "Forgejo has
  no native workflow-status concept to prefer over labels" (`reference.md`
  ~line 8025). The research, recover-trigger and priority label families are
  unchanged too (`reference.md` ~line 8392; priority labels since `v0.10.0`).
- **Claim:** both trackers are Connectors driven by core's `connectortracker`.
  A claim reads the issue first and returns `forge.ErrAlreadyClaimed` if the
  in-progress label is already on it. The read and the write are not atomic
  (`cmd/launcher/internal/connectortracker/writes.go:41-68`). On Forgejo,
  `tracker.transition` "always answers unmapped and core swaps labels itself".
  `tracker.editLabels` "reads the issue and puts its whole label set by name"
  (`reference.md` ~line 3581). A lost claim race is "an expected outcome, not a
  failure" on github and forgejo alike (`reference.md` ~line 3829).
- **Exit codes:** `cmd/launcher/internal/exitcode/exitcode.go` has no forge
  branch (no `forgejo` or `github` match). The dispatch codes 0–8 are
  forge-neutral.
- **Kinds:** dispatch, research, `recover` ("`github`/`forgejo` only") and
  butler all run on Forgejo (`reference.md` lines 24, 30).
- **`MERGE_MODE`:** all three modes keep their meaning. `auto` uses Forgejo's
  `merge_when_checks_succeed` (ADR 0038; `reference.md` knob table).
- **Branch naming and Box name:** these are core policy and the same on every
  backend (ADR 0013 amendment; `BRANCH_PREFIX`).

**Different on Forgejo** (all from `reference.md`, "The forgejo Connector",
unless noted otherwise):

- **Drafts:** "Forgejo has no draft flag, so a draft is a `WIP:` title."
- **Merge:** "a merge uses the rebase style and deletes the branch". Auto-merge
  needs the repository to allow rebase merges, and `MERGE_METHOD` must be
  `rebase`.
- **CI:** CI is read from the combined commit-status endpoint (ADR 0038). A
  failing job's log needs Forgejo 16's Actions API. "an older instance answers
  404 and the failure detail carries no log". The Connector does not offer
  `forge.ciRun`, `forge.ciRerun` or `forge.tokenGrant`.
- **PR review feedback** needs Forgejo v15 or later and is refused below that
  (`CHANGELOG.md` §0.38.2; ADR 0081). Outdated threads are always reported as
  unknown.
- **Comments are untrusted:** "Forgejo comments carry no author association,
  so … they count as untrusted and never reach the agent. … answer an
  `agent-ambiguous-spec` or `agent-research-unclear` question by editing the
  issue body, not in a comment" (`reference.md` ~line 8041).
- **Blockers:** a dependency into another repo "holds the dependent as
  unresolvable, because `forgejo` cannot read another repo's issues yet"
  (`reference.md` ~line 8034). Native issue dependencies come first, then the
  body-text convention, the same order as on GitHub.
- **Security alerts:** `forge.securityAlerts` answers not-enabled
  (`CHANGELOG.md` §0.39.0).
- **Renames:** the adapter refuses a PR URL whose owner/repo differs from the
  configured repo, so a stale `html_url` errors instead of resolving
  (`reference.md` ~line 8045).
- **`repo_url` and issue links** are built as
  `<FORGEJO_BASE_URL>/<REPO_SLUG>` with the trailing slash trimmed, and are
  derived from `ISSUE_TRACKER` (`reference.md` ~line 14183).
- **Merge guard:** `.forgejo/**` is a guarded path by default on every
  backend (ADR 0038; `MERGE_GUARD_PATHS` default).

## 5. Where gale's launch path assumes GitHub

All lines are at gale `origin/main` `edc6352`.

### `crates/gale/src/spindrift.rs`

- `:93-120` `locked_input` finds spindrift by `locked.owner == jordansmall`
  and `locked.repo == spindrift`, and its error names
  `github:jordansmall/spindrift`. This is about where *spindrift* is hosted,
  not the Consumer's forge. A Consumer that locked spindrift through a
  non-GitHub flake ref would have no `owner`/`repo` in its lock.
- `:377-398` `route_labels`: the doc and the error say "On GitHub only `label`
  is a kind" and "on GitHub a route can only select by label". The rule also
  holds on Forgejo, which declares `label` only, but the wording is GitHub's.
- `:427-436` `refresh_file_args` emits `--gh-token-refresh-file`, which is
  github-row only (see §3).
- `:485-487` `FORGE_SECRET = "GH_TOKEN"` is the only forge-token name gale
  knows.
- `:489-493` `needed_secrets` always starts with `GH_TOKEN`. A Forgejo Run
  needs `FORGEJO_TOKEN` and not `GH_TOKEN`.
- Forge-neutral parts: `launch_args` (`:409-425`), the labels, `Tier`,
  `box_name` and the failure classes. None of them reads which forge is in
  use.

### `crates/gale/src/runs.rs` and `crates/gale/src/runs/secrets.rs`

- `runs.rs:675-683` `with_credential`: "Gives Runs of an owner the App
  installation covers its installation token … unless the Consumer has its
  own `GH_TOKEN`".
- `runs.rs:909-914` `spawn_process` appends `refresh_file_args` whenever an
  App refresh file is resolved.
- `runs/secrets.rs:9-43` `app_forge` checks the Consumer's own `GH_TOKEN`,
  then looks up the GitHub App installation by repo owner
  (`Repo::owner_of`, `credential.app_forge(owner)`).
- `runs/secrets.rs:50-67` `check_secrets` and `:77-113` `resolve` put the App
  token in as `GH_TOKEN` and unset `GH_TOKEN_CMD`. They only unset `_CMD` for
  `needed_secrets`, so a `FORGEJO_TOKEN_CMD` in gale's environment would not
  be unset today.

### `crates/gale/src/runs/startup.rs`

- `:103-125` `label_later` builds the `agent-startup-failed` swap from the
  Consumer's labels. That part is forge-neutral. `:127-135` says "The label
  swaps GitHub has not taken yet", and the swap itself is done by
  `crates/gale/src/github.rs:508-530` `swap_startup_failed` (GitHub REST
  `POST /repos/{repo}/labels`), driven from `crates/gale/src/app.rs:302-305`
  and `:515-530` (`follow_label_swaps`).

### `crates/gale/src/credential.rs`

- `:1-31` (module doc) The gale credential is "the one GitHub credential", a
  Token or a GitHub App, and it is served per **owner**.
- `:46` uses `crate::github::{GitHub, Installation, …}`.
- `:220-228` `AppForge` carries the installation token and its
  `refresh_file`. `:359-361` `refresh_file` is `<data-dir>/tokens/<installation-id>`.
- `:725-760` `serve`, `token_for` and `app_forge` are keyed by GitHub owner
  only, with no forge or base URL in the key.

### `crates/gale/src/host/`

- `host/mod.rs:6-7`: a Host "never talks to GitHub's API". This is a
  boundary statement, not a dependency.
- `host/mod.rs:29-37` `CloneSpec.url` is any git URL, so it is forge-neutral.
- `host/local.rs:40-48`: the askpass answers `x-access-token` as the username
  ("GitHub's token user"). spindrift states that Forgejo/Gitea accept the
  token as the password and ignore the username, and spindrift itself uses the
  same username (§3).
- `host/local/run.rs:91-113` launch passes the env and args it is handed, and
  holds no forge knowledge.

### Callers that build launch inputs

- `crates/gale/src/consumers.rs:40` `GITHUB = "https://github.com"`, `:42`
  re-exports `FORGE_SECRET`, `:231` `git_url` ("`https://github.com`"), `:887`
  clone URL `format!("{}/{}.git", git_url, repo.full())`, and `:893-950`
  `forge_credential` (own `GH_TOKEN`, else App by owner, else gale-wide
  `GH_TOKEN`).
- `crates/gale/src/app.rs:82` `github_api`, `:86-88` `git_url`, and `:392-427`
  prefill of the gale-wide `GH_TOKEN` as `gh auth token`.
- `crates/gale/src/github.rs:20` `API = "https://api.github.com"`.
- These are outside the launch path but on the same seam:
  `crates/gale/src/blockers.rs:124` parses blocker refs as `https://github.com/`
  URLs, and `crates/gale/src/notices.rs:595` names `GH_TOKEN`.

## 6. What a launcher must hand spindrift for a Forgejo Run

These facts are assembled from §2 and §3. They are not a design.

1. The Consumer flake either bakes `issues.tracker = "forgejo"`,
   `forge.backend = "forgejo"`, `issues.forgejo.baseURL = "https://<instance>"`
   and `forge.repoSlug`, or the launcher passes `--tracker forgejo
   --forge-backend forgejo --forgejo-base-url https://<instance>` (and
   `--repo-slug`) as flags. A flag beats a baked value. None of these may be
   set as an env var.
2. `FORGEJO_TOKEN` goes in the environment (or as `--forgejo-token-file`).
   `GH_TOKEN` is not required.
3. There is no `--gh-token-refresh-file` and no Forgejo equivalent of it. The
   token cannot change during a launcher Run.
4. The arguments gale passes today (`<kind> <N> --max-jobs 1 --max-parallel 1
   --no-build --yes --memory-limit …`) are not tied to any forge.
