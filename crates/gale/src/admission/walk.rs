//! One admission pass's decisions, as a pure function (R-ADM-3 to
//! R-ADM-5, ADR 0003): sort the candidates, walk them once, and give each a
//! position and a verdict. [`super::Admission`] gathers the inputs and
//! carries out the launches.

use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;

use crate::capacity::RESERVE;
use crate::poll::QueueKind;
use crate::settings::gib;
use crate::spindrift::Tier;
use crate::touches;

/// A candidate's identity: (Consumer, issue).
pub type Key = (String, u64);

/// A Queue item that could launch this pass.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Candidate {
    pub consumer: String,
    pub issue: u64,
    pub title: String,
    pub kind: QueueKind,
    pub tier: Tier,
    pub footprint_bytes: u64,
    /// The Operator asked for it to go next (R-RUN-6).
    pub run_next: bool,
    /// Its touch-set: declared `## Touches` and open-PR changed files
    /// (R-RUN-2).
    #[serde(skip)]
    pub touches: Vec<String>,
    /// A recover of an `agent-failed` issue (R-REC-1).
    #[serde(skip)]
    pub failed_recover: bool,
}

impl Candidate {
    pub fn key(&self) -> Key {
        (self.consumer.clone(), self.issue)
    }
}

/// What the walk knows of a candidate's Consumer.
#[derive(Debug, Clone, Default)]
pub struct ConsumerState {
    /// When it last launched a Run (RFC 3339); `None` if never.
    pub last_launched: Option<String>,
    pub paused: bool,
    /// The most Runs at once; `None` for no limit.
    pub cap: Option<u32>,
    /// Its live Runs.
    pub live: u32,
    /// A Secret its Runs need does not resolve (R-SEC-3).
    pub secrets_unavailable: bool,
    /// An error kept gale from checking them this pass.
    pub secrets_unchecked: bool,
    /// The touch-sets of the issues it is working: live Runs (and
    /// Stranded issues), by issue number (R-RUN-2).
    pub touching: Vec<(u64, Vec<String>)>,
    /// Two Startup failures in a row stopped its launches until Resume
    /// (R-RUN-5).
    pub unhealthy: bool,
    /// Its Forge's gale credential fails (R-FRG-3); Run next does not
    /// override it.
    pub credential_failing: bool,
}

/// What the walk knows of the Host.
#[derive(Debug, Clone, Default)]
pub struct HostState {
    /// The Capacity in force; `None` when there is none.
    pub capacity_bytes: Option<u64>,
    /// Live Run Footprints and the Prepare reservation.
    pub used_bytes: u64,
    /// gale as a whole is Paused (G-2).
    pub paused: bool,
    pub no_linux_builder: bool,
    /// Observed available memory, when gale can see it.
    pub available_bytes: Option<u64>,
    /// A Run exited 5 (host-tainted): why launches are paused host-wide
    /// (R-RUN-5).
    pub tainted: Option<String>,
}

/// Why a candidate did or did not launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Launch,
    GalePaused,
    ConsumerPaused,
    ConsumerCap,
    NoLinuxBuilder,
    NoCapacity,
    LowMemory,
    Overcommitted,
    /// Waits for Capacity, and holds what is free for itself.
    Held,
    /// Waits behind the candidate holding Capacity.
    BehindHold,
    Capacity,
    /// Its Consumer's Secrets did not resolve, or could not be checked.
    SecretsUnavailable,
    /// Its touch-set overlaps a live Run's, or a pick's earlier in the
    /// walk (R-RUN-2).
    TouchGated,
    /// Its Forge's gale credential fails (R-FRG-3).
    CredentialFailing,
    /// Its Consumer is Unhealthy (R-RUN-5); Run next does not override it.
    Unhealthy,
    /// A Run exited 5: launches are paused host-wide (R-RUN-5).
    HostTainted,
    /// gale stopped recovering the issue on its own after
    /// [`crate::runs::AUTO_RECOVERS`] attempts (R-REC-1). Not a candidate.
    RecoverStopped,
}

/// A candidate's verdict, as a code and a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verdict {
    pub code: Code,
    pub sentence: String,
}

impl Verdict {
    fn new(code: Code, sentence: impl Into<String>) -> Verdict {
        Verdict {
            code,
            sentence: sentence.into(),
        }
    }
}

/// A candidate at its place in the walk.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placed {
    /// 1-based.
    pub position: u32,
    #[serde(flatten)]
    pub candidate: Candidate,
    pub verdict: Verdict,
}

/// Capacity held for the front candidate (R-ADM-5).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Held {
    pub consumer: String,
    pub issue: u64,
    /// What is held: the Capacity that was free when it took the hold.
    pub bytes: u64,
}

/// A pass's decisions.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Walk {
    /// Every candidate in walk order.
    pub candidates: Vec<Placed>,
    pub held: Option<Held>,
}

impl Walk {
    /// The candidates waiting for Capacity, the hold's included: their
    /// wait counts towards the hold.
    pub fn waiting_for_capacity(&self) -> impl Iterator<Item = Key> + '_ {
        self.candidates
            .iter()
            .filter(|p| matches!(p.verdict.code, Code::Capacity | Code::Held))
            .map(|p| p.candidate.key())
    }
}

/// How long each candidate has waited for Capacity, and the hold wait.
#[derive(Debug, Clone, Default)]
pub struct Waits {
    pub waited: HashMap<Key, Duration>,
    pub hold_wait: Duration,
}

fn kind_rank(kind: QueueKind) -> u8 {
    match kind {
        QueueKind::Recover => 0,
        QueueKind::Research => 1,
        QueueKind::Dispatch => 2,
    }
}

/// Sorts `candidates` into the order (R-ADM-3): Run next, then Kind
/// (recover > research > dispatch), then the Dispatch priority tier, then
/// the Consumer launched least recently, then the oldest issue.
pub fn order(candidates: &mut [Candidate], consumers: &HashMap<String, ConsumerState>) {
    let last = |c: &Candidate| {
        consumers
            .get(&c.consumer)
            .and_then(|s| s.last_launched.clone())
    };
    candidates.sort_by(|a, b| {
        (
            !a.run_next,
            kind_rank(a.kind),
            a.tier,
            last(a),
            a.issue,
            &a.consumer,
        )
            .cmp(&(
                !b.run_next,
                kind_rank(b.kind),
                b.tier,
                last(b),
                b.issue,
                &b.consumer,
            ))
    });
}

/// Orders `candidates` and walks them once (R-ADM-4, R-ADM-5).
pub fn walk(
    mut candidates: Vec<Candidate>,
    consumers: &HashMap<String, ConsumerState>,
    host: &HostState,
    waits: &Waits,
) -> Walk {
    order(&mut candidates, consumers);
    let mut live: HashMap<String, u32> = consumers
        .iter()
        .map(|(name, s)| (name.clone(), s.live))
        .collect();
    let host_block = host_block(host);
    let mut free = host
        .capacity_bytes
        .map_or(0, |c| c.saturating_sub(host.used_bytes));
    let mut held: Option<Held> = None;
    let mut front_seen = false;
    // The touch-sets of this walk's picks so far.
    let mut picked: HashMap<String, Vec<(u64, Vec<String>)>> = HashMap::new();
    let mut out = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.into_iter().enumerate() {
        let state = consumers.get(&c.consumer).cloned().unwrap_or_default();
        let running = live.get(&c.consumer).copied().unwrap_or(0);
        let verdict = if host.paused && !c.run_next {
            Verdict::new(Code::GalePaused, "gale is Paused.")
        } else if state.paused && !c.run_next {
            Verdict::new(Code::ConsumerPaused, "Consumer Paused.")
        } else if state.credential_failing {
            Verdict::new(
                Code::CredentialFailing,
                "Its Forge's gale credential fails: nothing launches until it works.",
            )
        } else if state.unhealthy {
            Verdict::new(
                Code::Unhealthy,
                "Consumer Unhealthy: two Startup failures in a row. Resume it once fixed.",
            )
        } else if state.secrets_unchecked {
            Verdict::new(
                Code::SecretsUnavailable,
                "gale could not check the Secrets its Runs need (its log says why), so its \
                 Consumer launches nothing this pass.",
            )
        } else if state.secrets_unavailable {
            secrets_unavailable()
        } else if let Some(cap) = state.cap.filter(|cap| running >= *cap && !c.run_next) {
            Verdict::new(Code::ConsumerCap, format!("Consumer cap {running}/{cap}."))
        } else if let Some(block) = &host_block {
            block.clone()
        } else if let Some(gate) = touch_gate(&c, &state, picked.get(&c.consumer)) {
            gate
        } else if let Some(h) = &held {
            Verdict::new(
                Code::BehindHold,
                format!(
                    "Waits behind {}#{}, which holds Capacity.",
                    h.consumer, h.issue
                ),
            )
        } else if c.footprint_bytes > free {
            let needs = format!("needs {}, {} free", gib(c.footprint_bytes), gib(free));
            let front = !front_seen;
            front_seen = true;
            let waited = waits.waited.get(&c.key()).copied().unwrap_or_default();
            if front && (c.run_next || waited >= waits.hold_wait) {
                held = Some(Held {
                    consumer: c.consumer.clone(),
                    issue: c.issue,
                    bytes: free,
                });
                let sentence =
                    format!("Holds Capacity: {needs}. Nothing launches past it until it fits.");
                free = 0;
                Verdict::new(Code::Held, sentence)
            } else {
                Verdict::new(Code::Capacity, format!("Waits for Capacity: {needs}."))
            }
        } else {
            free -= c.footprint_bytes;
            *live.entry(c.consumer.clone()).or_default() += 1;
            if gated(c.kind) && !c.touches.is_empty() {
                picked
                    .entry(c.consumer.clone())
                    .or_default()
                    .push((c.issue, c.touches.clone()));
            }
            Verdict::new(Code::Launch, "Launches now.")
        };
        out.push(Placed {
            position: i as u32 + 1,
            candidate: c,
            verdict,
        });
    }
    Walk {
        candidates: out,
        held,
    }
}

/// The verdict of a candidate whose Consumer is Secrets unavailable.
fn secrets_unavailable() -> Verdict {
    Verdict::new(
        Code::SecretsUnavailable,
        "Secrets unavailable: a Secret its Runs need did not resolve, so its Consumer launches \
         nothing until it does.",
    )
}

/// Whether a Kind is touch-gated and its touch-set gates others. Research
/// lands no code, so it is neither (as spindrift skips its own gate for
/// it).
pub fn gated(kind: QueueKind) -> bool {
    kind != QueueKind::Research
}

/// The touch gate (R-RUN-2): a candidate whose touch-set overlaps that of
/// an issue its Consumer is working, or of a pick earlier in the walk,
/// waits. One with no touch-set never collides.
fn touch_gate(
    c: &Candidate,
    state: &ConsumerState,
    picked: Option<&Vec<(u64, Vec<String>)>>,
) -> Option<Verdict> {
    if !gated(c.kind) || c.touches.is_empty() {
        return None;
    }
    state
        .touching
        .iter()
        .chain(picked.into_iter().flatten())
        .filter(|(issue, _)| *issue != c.issue)
        .find_map(|(issue, theirs)| {
            touches::first_overlap(&c.touches, theirs).map(|glob| {
                Verdict::new(
                    Code::TouchGated,
                    format!("Touch-gated: touches {glob} overlap #{issue}."),
                )
            })
        })
}

/// What stops every launch on the Host, if anything.
fn host_block(host: &HostState) -> Option<Verdict> {
    if let Some(why) = &host.tainted {
        return Some(Verdict::new(
            Code::HostTainted,
            format!("Host tainted: {why} Nothing launches here until Resume all."),
        ));
    }
    if host.no_linux_builder {
        return Some(Verdict::new(
            Code::NoLinuxBuilder,
            "No Linux builder: nothing launches on this Host until it can build Linux software.",
        ));
    }
    let Some(capacity) = host.capacity_bytes else {
        return Some(Verdict::new(
            Code::NoCapacity,
            "gale has no Capacity figure for this Host: set one in Settings → Capacity.",
        ));
    };
    if let Some(available) = host.available_bytes.filter(|a| *a < RESERVE) {
        return Some(Verdict::new(
            Code::LowMemory,
            format!(
                "Free memory is below the {} reserve ({} available), so nothing new launches.",
                gib(RESERVE),
                gib(available)
            ),
        ));
    }
    if host.used_bytes > capacity {
        return Some(Verdict::new(
            Code::Overcommitted,
            format!(
                "Capacity is over-committed: {} in use of {}, so nothing new launches.",
                gib(host.used_bytes),
                gib(capacity)
            ),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capacity::{GIB, MIB};

    fn cand(consumer: &str, issue: u64, kind: QueueKind, gib_: u64) -> Candidate {
        Candidate {
            consumer: consumer.into(),
            issue,
            title: format!("Issue {issue}"),
            kind,
            tier: Tier::Normal,
            footprint_bytes: gib_ * GIB,
            run_next: false,
            failed_recover: false,
            touches: Vec::new(),
        }
    }

    fn host(capacity: u64) -> HostState {
        HostState {
            capacity_bytes: Some(capacity * GIB),
            ..HostState::default()
        }
    }

    fn name(c: &Candidate) -> String {
        format!("{}#{}", c.consumer, c.issue)
    }

    fn verdicts(w: &Walk) -> Vec<(String, Code)> {
        w.candidates
            .iter()
            .map(|p| (name(&p.candidate), p.verdict.code))
            .collect()
    }

    fn names(w: &Walk) -> Vec<String> {
        w.candidates.iter().map(|p| name(&p.candidate)).collect()
    }

    #[test]
    fn kind_outranks_tier_and_tier_outranks_age() {
        let mut low_research = cand("a", 9, QueueKind::Research, 1);
        low_research.tier = Tier::Low;
        let mut critical = cand("a", 5, QueueKind::Dispatch, 1);
        critical.tier = Tier::Critical;
        let old = cand("a", 1, QueueKind::Dispatch, 1);
        let recover = cand("a", 7, QueueKind::Recover, 1);
        let w = walk(
            vec![old, critical, low_research, recover],
            &HashMap::new(),
            &host(100),
            &Waits::default(),
        );
        assert_eq!(names(&w), ["a#7", "a#9", "a#5", "a#1"]);
        let positions: Vec<u32> = w.candidates.iter().map(|p| p.position).collect();
        assert_eq!(positions, [1, 2, 3, 4]);
    }

    #[test]
    fn run_next_goes_first_and_the_least_recently_launched_consumer_breaks_ties() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "busy".to_owned(),
            ConsumerState {
                last_launched: Some("2026-12-20T10:00:00Z".into()),
                ..Default::default()
            },
        );
        consumers.insert(
            "quiet".to_owned(),
            ConsumerState {
                last_launched: Some("2026-12-19T10:00:00Z".into()),
                ..Default::default()
            },
        );
        let mut next = cand("busy", 30, QueueKind::Dispatch, 1);
        next.run_next = true;
        let w = walk(
            vec![
                cand("busy", 1, QueueKind::Dispatch, 1),
                cand("quiet", 2, QueueKind::Dispatch, 1),
                cand("never", 3, QueueKind::Dispatch, 1),
                next,
            ],
            &consumers,
            &host(100),
            &Waits::default(),
        );
        assert_eq!(names(&w), ["busy#30", "never#3", "quiet#2", "busy#1"]);
    }

    #[test]
    fn launches_greedily_and_says_why_the_rest_wait() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "capped".to_owned(),
            ConsumerState {
                cap: Some(1),
                live: 1,
                ..Default::default()
            },
        );
        consumers.insert(
            "paused".to_owned(),
            ConsumerState {
                paused: true,
                ..Default::default()
            },
        );
        let w = walk(
            vec![
                cand("a", 1, QueueKind::Dispatch, 6),
                cand("a", 2, QueueKind::Dispatch, 9),
                cand("a", 3, QueueKind::Dispatch, 4),
                cand("capped", 4, QueueKind::Dispatch, 1),
                cand("paused", 5, QueueKind::Dispatch, 1),
            ],
            &consumers,
            &host(10),
            &Waits {
                hold_wait: Duration::from_secs(600),
                ..Waits::default()
            },
        );
        assert_eq!(
            verdicts(&w),
            [
                ("a#1".into(), Code::Launch),
                ("a#2".into(), Code::Capacity),
                ("a#3".into(), Code::Launch),
                ("capped#4".into(), Code::ConsumerCap),
                ("paused#5".into(), Code::ConsumerPaused),
            ]
        );
        assert_eq!(
            w.candidates[1].verdict.sentence,
            "Waits for Capacity: needs 9 GiB, 4 GiB free."
        );
        assert_eq!(w.candidates[3].verdict.sentence, "Consumer cap 1/1.");
        assert_eq!(w.candidates[4].verdict.sentence, "Consumer Paused.");
        assert_eq!(w.held, None);
    }

    #[test]
    fn the_cap_counts_runs_launched_earlier_in_the_walk() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "a".to_owned(),
            ConsumerState {
                cap: Some(2),
                live: 1,
                ..Default::default()
            },
        );
        let w = walk(
            vec![
                cand("a", 1, QueueKind::Dispatch, 1),
                cand("a", 2, QueueKind::Dispatch, 1),
            ],
            &consumers,
            &host(10),
            &Waits::default(),
        );
        assert_eq!(
            verdicts(&w),
            [
                ("a#1".into(), Code::Launch),
                ("a#2".into(), Code::ConsumerCap)
            ]
        );
        assert_eq!(w.candidates[1].verdict.sentence, "Consumer cap 2/2.");
    }

    #[test]
    fn the_front_candidate_past_the_hold_wait_holds_capacity() {
        let big = cand("a", 1, QueueKind::Dispatch, 9);
        let small = cand("a", 2, QueueKind::Dispatch, 2);
        let mut waits = Waits {
            hold_wait: Duration::from_secs(600),
            ..Waits::default()
        };
        let mut h = host(10);
        h.used_bytes = 6 * GIB;
        // Not yet past the wait: the small one backfills.
        waits.waited.insert(big.key(), Duration::from_secs(599));
        let w = walk(
            vec![big.clone(), small.clone()],
            &HashMap::new(),
            &h,
            &waits,
        );
        assert_eq!(
            verdicts(&w),
            [("a#1".into(), Code::Capacity), ("a#2".into(), Code::Launch)]
        );
        assert_eq!(w.waiting_for_capacity().collect::<Vec<_>>(), [big.key()]);

        waits.waited.insert(big.key(), Duration::from_secs(600));
        let w = walk(
            vec![big.clone(), small.clone()],
            &HashMap::new(),
            &h,
            &waits,
        );
        assert_eq!(
            verdicts(&w),
            [("a#1".into(), Code::Held), ("a#2".into(), Code::BehindHold)]
        );
        assert_eq!(
            w.held,
            Some(Held {
                consumer: "a".into(),
                issue: 1,
                bytes: 4 * GIB
            })
        );
        assert_eq!(
            w.candidates[1].verdict.sentence,
            "Waits behind a#1, which holds Capacity."
        );
    }

    #[test]
    fn run_next_takes_the_hold_at_once_and_overrides_pause_and_cap() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "a".to_owned(),
            ConsumerState {
                paused: true,
                cap: Some(1),
                live: 1,
                ..Default::default()
            },
        );
        let mut next = cand("a", 1, QueueKind::Dispatch, 9);
        next.run_next = true;
        let mut h = host(10);
        h.used_bytes = 6 * GIB;
        let w = walk(
            vec![next, cand("b", 2, QueueKind::Dispatch, 1)],
            &consumers,
            &h,
            &Waits {
                hold_wait: Duration::from_secs(600),
                ..Waits::default()
            },
        );
        assert_eq!(
            verdicts(&w),
            [("a#1".into(), Code::Held), ("b#2".into(), Code::BehindHold)]
        );
    }

    fn touching(c: Candidate, globs: &[&str]) -> Candidate {
        Candidate {
            touches: globs.iter().map(|g| g.to_string()).collect(),
            ..c
        }
    }

    #[test]
    fn a_pick_overlapping_a_live_run_is_touch_gated() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "a".to_owned(),
            ConsumerState {
                touching: vec![(403, vec!["src/api/handlers.rs".into()])],
                ..Default::default()
            },
        );
        // Another Consumer's Run never gates: it is another repo.
        consumers.insert(
            "b".to_owned(),
            ConsumerState {
                touching: vec![(9, vec!["**".into()])],
                ..Default::default()
            },
        );
        let w = walk(
            vec![
                touching(
                    cand("a", 1, QueueKind::Dispatch, 1),
                    &["docs/**", "src/api/**"],
                ),
                touching(cand("a", 2, QueueKind::Dispatch, 1), &["docs/**"]),
                cand("a", 3, QueueKind::Dispatch, 1),
            ],
            &consumers,
            &host(10),
            &Waits::default(),
        );
        assert_eq!(
            verdicts(&w),
            [
                ("a#1".into(), Code::TouchGated),
                ("a#2".into(), Code::Launch),
                ("a#3".into(), Code::Launch),
            ]
        );
        assert_eq!(
            w.candidates[0].verdict.sentence,
            "Touch-gated: touches src/api/** overlap #403."
        );
    }

    #[test]
    fn two_overlapping_picks_never_launch_together() {
        let mut first = touching(cand("a", 1, QueueKind::Dispatch, 1), &["lib/*.nix"]);
        first.tier = Tier::High;
        let w = walk(
            vec![
                touching(cand("a", 2, QueueKind::Dispatch, 1), &["lib/env.nix"]),
                first,
                // Waits for Capacity, so it is not a pick: it gates nothing.
                touching(cand("a", 3, QueueKind::Dispatch, 20), &["src/**"]),
                touching(cand("a", 4, QueueKind::Dispatch, 1), &["src/main.rs"]),
            ],
            &HashMap::new(),
            &host(10),
            &Waits {
                hold_wait: Duration::from_secs(600),
                ..Waits::default()
            },
        );
        assert_eq!(
            verdicts(&w),
            [
                ("a#1".into(), Code::Launch),
                ("a#2".into(), Code::TouchGated),
                ("a#3".into(), Code::Capacity),
                ("a#4".into(), Code::Launch),
            ]
        );
        assert_eq!(
            w.candidates[1].verdict.sentence,
            "Touch-gated: touches lib/env.nix overlap #1."
        );
    }

    #[test]
    fn run_next_does_not_override_the_touch_gate_and_research_is_not_gated() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "a".to_owned(),
            ConsumerState {
                touching: vec![(7, vec!["src/**".into()])],
                ..Default::default()
            },
        );
        let mut next = touching(cand("a", 1, QueueKind::Dispatch, 9), &["src/x.rs"]);
        next.run_next = true;
        let w = walk(
            vec![
                next,
                touching(cand("a", 2, QueueKind::Research, 1), &["src/x.rs"]),
                touching(cand("a", 3, QueueKind::Recover, 1), &["src/y.rs"]),
            ],
            &consumers,
            &host(10),
            &Waits::default(),
        );
        assert_eq!(
            verdicts(&w),
            [
                ("a#1".into(), Code::TouchGated),
                ("a#3".into(), Code::TouchGated),
                ("a#2".into(), Code::Launch),
            ]
        );
        assert_eq!(w.held, None);
    }

    #[test]
    fn host_wide_stops_explain_themselves() {
        let one = || vec![cand("a", 1, QueueKind::Dispatch, 1)];
        let none = HashMap::new();
        let w = |h: &HostState| {
            walk(one(), &none, h, &Waits::default()).candidates[0]
                .verdict
                .clone()
        };

        let mut h = host(10);
        h.paused = true;
        assert_eq!(w(&h), Verdict::new(Code::GalePaused, "gale is Paused."));

        let mut h = host(10);
        h.available_bytes = Some(300 * MIB);
        assert_eq!(w(&h).code, Code::LowMemory);
        assert!(
            w(&h).sentence.contains("0.29 GiB available"),
            "{}",
            w(&h).sentence
        );

        let mut h = host(10);
        h.used_bytes = 12 * GIB;
        assert_eq!(
            w(&h).sentence,
            "Capacity is over-committed: 12 GiB in use of 10 GiB, so nothing new launches."
        );

        let mut h = host(10);
        h.no_linux_builder = true;
        assert_eq!(w(&h).code, Code::NoLinuxBuilder);

        assert_eq!(w(&HostState::default()).code, Code::NoCapacity);
    }

    #[test]
    fn an_unhealthy_consumer_launches_nothing_even_for_run_next() {
        let mut consumers = HashMap::new();
        consumers.insert(
            "sick".to_owned(),
            ConsumerState {
                unhealthy: true,
                ..Default::default()
            },
        );
        let mut next = cand("sick", 2, QueueKind::Dispatch, 1);
        next.run_next = true;
        let w = walk(
            vec![
                cand("sick", 1, QueueKind::Dispatch, 1),
                next,
                cand("ok", 3, QueueKind::Dispatch, 1),
            ],
            &consumers,
            &host(100),
            &Waits::default(),
        );
        assert_eq!(
            verdicts(&w),
            [
                ("sick#2".to_owned(), Code::Unhealthy),
                ("sick#1".to_owned(), Code::Unhealthy),
                ("ok#3".to_owned(), Code::Launch),
            ]
        );
    }

    #[test]
    fn a_tainted_host_launches_nothing_even_for_run_next() {
        let mut next = cand("a", 2, QueueKind::Dispatch, 1);
        next.run_next = true;
        let h = HostState {
            tainted: Some("spindrift exited 5.".into()),
            ..host(100)
        };
        let w = walk(vec![next], &HashMap::new(), &h, &Waits::default());
        assert_eq!(w.candidates[0].verdict.code, Code::HostTainted);
        assert!(w.candidates[0].verdict.sentence.contains("exited 5"));
    }
}
