//! A fake `nix` standing in for the Consumer flake's eval, its spindrift
//! package build and `spindrift build`, so Prepare runs without Nix or a
//! container runtime.
//!
//! It answers from files committed in the revision it is asked about
//! (`rev=<sha>` in the flakeref), under `.fake/` (see [`Spindrift`]), read
//! with `git show` from its working directory, the Clone root. It logs
//! every call to `<bin>/nix.log`:
//!
//! ```text
//! args <all its arguments>
//! <what>-start <sha> <cwd>      what = release | input | build
//! <what>-end <sha>
//! ```
//!
//! ```text
//! builder <all its arguments>   the Linux builder check (R-PRE-7)
//! ```
//!
//! The Linux builder check fails while `<bin>/no-linux-builder` exists.
//!
//! The package build's wrapper script names the run input document it
//! wrote; `.fake/wrapper` replaces the script, and an empty one omits it.
//!
//! `spindrift build` leaves `<bin>/image-<sha>` behind, standing in for the
//! Box image it loads; a launched Run's script sees the sha as `$FAKE_REV`.
//! When the revision has `.fake/snapshot` (a bwrap generation), it also
//! writes the nix-in-box snapshot spindrift v0.39.1 keeps in the Clone,
//! `.spindrift/nix-var-snapshot/<generation>/db.sqlite`.
//!
//! A step can be held: `.fake/hold-<what>` names a file in `<bin>`, and the
//! fake waits while that file exists.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::forge::CONSUMER_FLAKE;

const SCRIPT: &str = r#"#!/bin/sh
bin=$(dirname "$0")
rev=$(printf '%s\n' "$*" | sed -n 's/.*rev=\([0-9a-f]*\).*/\1/p' | head -n 1)
show() { git show "$rev:.fake/$1" 2>/dev/null; }
case "$*" in
  *" build "*gale-linux-builder-check*)
    printf 'builder %s\n' "$(printf '%s' "$*" | tr '\n' ' ')" >> "$bin/nix.log"
    if [ -e "$bin/no-linux-builder" ]; then
      echo "error: a 'x86_64-linux' with features {} is required to build '/nix/store/x-gale-linux-builder-check.drv', but I am a 'aarch64-darwin'" >&2
      exit 1
    fi
    exit 0 ;;
esac
case "$*" in
  *" run "*"-- dispatch "*|*" run "*"-- research "*|*" run "*"-- recover "*)
    issue=$(printf '%s\n' "$*" | sed -n 's/.*-- [a-z]* \([0-9]*\).*/\1/p')
    printf 'launch %s\n' "$(printf '%s' "$*" | tr '\n' ' ')" >> "$bin/nix.log"
    fd3=not-pipe; [ -p /dev/fd/3 ] && fd3=pipe
    printf 'launch-env %s cwd=%s fd3=%s report_fd=%s gh_token=%s max_parallel=%s gh_token_cmd=%s\n' \
      "$issue" "$PWD" "$fd3" "${SPINDRIFT_REPORT_FD:-}" "${GH_TOKEN:+set}" "${MAX_PARALLEL:-unset}" \
      "${GH_TOKEN_CMD:-unset}" >> "$bin/nix.log"
    export FAKE_BIN="$bin" FAKE_ISSUE="$issue" FAKE_REV="$rev"
    if [ -f "$bin/dispatch" ]; then exec /bin/sh "$bin/dispatch" "$@"; fi
    printf '{"event":"box","issue":"%s","phase":"initial","record_id":"r-%s"}\n' "$issue" "$issue" >&3
    printf '{"event":"settled","issue":"%s","state":"complete","record_id":"r-%s"}\n' "$issue" "$issue" >&3
    exit 0 ;;
esac
case "$*" in
  *" eval "*release-please-manifest*) what=release ;;
  *" build "*'#packages.'*'.spindrift'*) what=input ;;
  *" run "*"-- build"*) what=build ;;
  *) echo "fake nix: unexpected: $*" >&2; exit 2 ;;
esac
printf 'args %s\n' "$(printf '%s' "$*" | tr '\n' ' ')" >> "$bin/nix.log"
printf '%s-start %s %s\n' "$what" "$rev" "$PWD" >> "$bin/nix.log"
gate=$(show "hold-$what")
if [ -n "$gate" ]; then
  while [ -e "$bin/$gate" ]; do sleep 0.02; done
fi
code=0
case $what in
  release)
    if out=$(show release); then printf '"%s"\n' "$out"; else echo "error: no release manifest" >&2; code=1; fi ;;
  input)
    if doc=$(show run-input.json); then
      hash=$(printf '%.32s' "$rev")
      out="$bin/store/$hash-spindrift"
      json="$bin/store/$hash-launcher-run-input.json"
      mkdir -p "$out/bin"
      printf '%s\n' "$doc" > "$json"
      if wrapper=$(show wrapper); then
        if [ -n "$wrapper" ]; then printf '%s\n' "$wrapper" > "$out/bin/spindrift"; fi
      else
        printf 'exec launcher --input %s "$@"\n' "$json" > "$out/bin/spindrift"
      fi
      printf '%s\n' "$out"
    else
      echo "error: attribute 'spindrift' missing" >&2; code=1
    fi ;;
  build)
    show build.out
    if [ -n "$(show hang)" ]; then while :; do sleep 0.02; done; fi
    code=$(show build.exit); code=${code:-0}
    if [ "$code" = 0 ]; then
      : > "$bin/image-$rev"
      snap=$(show snapshot)
      if [ -n "$snap" ]; then
        mkdir -p ".spindrift/nix-var-snapshot/$snap"
        : > ".spindrift/nix-var-snapshot/$snap/db.sqlite"
      fi
    fi ;;
esac
printf '%s-end %s\n' "$what" "$rev" >> "$bin/nix.log"
exit "$code"
"#;

/// Installs the fake `nix` in `bin`.
pub fn fake_nix(bin: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    let nix = bin.join("nix");
    std::fs::write(&nix, SCRIPT).unwrap();
    std::fs::set_permissions(&nix, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Installs a `podman` in `bin` that logs each call (`podman <args>`) to
/// `<bin>/containers.log` and answers it with exit 0: the Host's runtime
/// has every image, whatever the machine running the test has. Tests that
/// need another answer write their own over it, which a restart keeps.
pub fn fake_podman(bin: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join("podman");
    if path.exists() {
        return;
    }
    std::fs::write(
        &path,
        "#!/bin/sh\nprintf 'podman %s\\n' \"$*\" >> \"$(dirname \"$0\")/containers.log\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Makes every launched Run run `script` (with `/bin/sh`) in place of the
/// default, which reports a Box and a `complete` settle and exits 0. The
/// script has fd 3 (the report pipe), `$FAKE_BIN` (the bin dir),
/// `$FAKE_ISSUE` and `$FAKE_REV` (the pinned revision), and `gate NAME`
/// waits while `$FAKE_BIN/gate-$FAKE_ISSUE-NAME`
/// exists.
pub fn set_dispatch(bin: &Path, script: &str) {
    let prelude = "gate() { while [ -e \"$FAKE_BIN/gate-$FAKE_ISSUE-$1\" ]; do sleep 0.02; done; }\n\
                   report() { printf '%s\\n' \"$1\" >&3; }\n";
    std::fs::write(bin.join("dispatch"), format!("{prelude}{script}")).unwrap();
}

/// What `<bin>/nix.log` holds so far.
pub fn log(bin: &Path) -> String {
    std::fs::read_to_string(bin.join("nix.log")).unwrap_or_default()
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spindrift")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

/// A Consumer revision as the fake `nix` sees it.
#[derive(Clone)]
pub struct Spindrift {
    /// The locked spindrift's release.
    pub release: String,
    /// The run input document `{settings, artifacts}`; `None` fails the package build.
    pub run_input: Option<String>,
    /// What `spindrift build` prints.
    pub build_out: String,
    pub build_exit: i32,
    /// Gates (file names in the bin dir) holding a step.
    pub hold_input: Option<String>,
    pub hold_build: Option<String>,
    /// `spindrift build` never exits after printing.
    pub hang: bool,
    /// Extra files in the revision.
    pub extra: Vec<(String, String)>,
}

impl Default for Spindrift {
    /// A valid OCI Consumer on spindrift v0.39.1 with a 6g limit.
    fn default() -> Spindrift {
        Spindrift {
            release: "0.39.1".into(),
            run_input: Some(fixture("run-input-oci.json")),
            build_out: fixture("build-oci-fresh.txt"),
            build_exit: 0,
            hold_input: None,
            hold_build: None,
            hang: false,
            extra: Vec::new(),
        }
    }
}

/// Stands in for a fetch: commits `files` (on top of the default branch's
/// tip, replacing `.fake/`) into the Clone at `clone` as the new
/// `origin/main`, without touching its working tree. Returns the commit.
pub fn push_to_clone(clone: &Path, files: &[(String, String)]) -> String {
    push_to_clone_removing(clone, files, &[])
}

/// [`push_to_clone`], also deleting `removed` paths.
pub fn push_to_clone_removing(
    clone: &Path,
    files: &[(String, String)],
    removed: &[&str],
) -> String {
    let index = clone.join(".git").join("gale-test-index");
    let git = |args: &[&str], stdin: Option<&str>| -> String {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args)
            .current_dir(clone)
            .env("GIT_INDEX_FILE", &index)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if let Some(text) = stdin {
            use std::io::Write;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["read-tree", "refs/remotes/origin/main"], None);
    let fake: Vec<String> = git(&["ls-files", ".fake"], None)
        .lines()
        .map(str::to_owned)
        .collect();
    for path in fake
        .iter()
        .map(String::as_str)
        .chain(removed.iter().copied())
    {
        git(&["update-index", "--force-remove", path], None);
    }
    for (path, text) in files {
        let blob = git(&["hash-object", "-w", "--stdin"], Some(text));
        git(
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},{path}"),
            ],
            None,
        );
    }
    let tree = git(&["write-tree"], None);
    let commit = git(
        &[
            "commit-tree",
            &tree,
            "-p",
            "refs/remotes/origin/main",
            "-m",
            "next",
        ],
        None,
    );
    git(&["update-ref", "refs/remotes/origin/main", &commit], None);
    let _ = std::fs::remove_file(&index);
    commit
}

impl Spindrift {
    pub fn release(release: &str) -> Spindrift {
        Spindrift {
            release: release.into(),
            ..Spindrift::default()
        }
    }

    /// A bwrap Consumer without in-Box Nix.
    pub fn bwrap() -> Spindrift {
        Spindrift {
            run_input: Some(fixture("run-input-bwrap.json")),
            build_out: fixture("build-bwrap.txt"),
            ..Spindrift::default()
        }
    }

    /// The revision's files: a root flake and lock, and `.fake/`.
    pub fn files(&self) -> Vec<(String, String)> {
        let mut files = vec![
            ("flake.nix".to_owned(), CONSUMER_FLAKE.to_owned()),
            ("flake.lock".to_owned(), fixture("flake.lock")),
            (".fake/release".to_owned(), self.release.clone()),
            (".fake/build.out".to_owned(), self.build_out.clone()),
            (".fake/build.exit".to_owned(), self.build_exit.to_string()),
        ];
        if let Some(input) = &self.run_input {
            files.push((".fake/run-input.json".into(), input.clone()));
        }
        if let Some(gate) = &self.hold_input {
            files.push((".fake/hold-input".into(), gate.clone()));
        }
        if let Some(gate) = &self.hold_build {
            files.push((".fake/hold-build".into(), gate.clone()));
        }
        if self.hang {
            files.push((".fake/hang".into(), "yes".into()));
        }
        files.extend(self.extra.iter().cloned());
        files
    }
}
