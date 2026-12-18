use std::process::Command;

use bazel_kotlin_lsp::sync::{SyncOptions, run_sync};

fn options(dir: &std::path::Path) -> SyncOptions {
    SyncOptions {
        start_dir: dir.to_path_buf(),
        cache_root: Some(dir.join("cache")),
        ..Default::default()
    }
}

#[test]
fn not_a_bazel_repo_errors() {
    let t = tempfile::tempdir().unwrap();
    let err = run_sync(&options(t.path())).unwrap_err();
    assert!(
        err.to_string().contains("not inside a Bazel workspace"),
        "{err}"
    );
}

#[test]
fn workspace_only_repo_errors() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("WORKSPACE"), "").unwrap();
    let err = run_sync(&options(t.path())).unwrap_err();
    assert!(
        err.to_string()
            .contains("WORKSPACE-only repositories are not supported"),
        "{err}"
    );
}

#[test]
fn cli_exit_code_and_stdout_on_error() {
    let t = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_bazel-kotlin-lsp"))
        .args(["sync", "--workspace"])
        .arg(t.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not inside a Bazel workspace"));
}

#[test]
fn dot_dot_in_start_dir_is_normalised() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("sub")).unwrap();
    let mut options = options(t.path());
    options.start_dir = t.path().join("sub/..");
    let err = run_sync(&options).unwrap_err().to_string();
    assert!(!err.contains(".."), "{err}");
    assert!(err.contains(&t.path().display().to_string()), "{err}");
}

const GOOD_INFO: &str =
    r#"echo "output_base: $ROOT/ob"; echo "execution_root: $ROOT/ob/execroot/_main""#;
const GOOD_GRAPH: &str = r#"echo '{"key":"<root>","name":"demo","dependencies":[{"key":"rules_kotlin@2.4.21","name":"rules_kotlin","dependencies":[]}]}'"#;
const GOOD_MAPPING: &str = r#"echo '{"":"","rules_kotlin":"rules_kotlin+"}'"#;

/// A Bazel stand-in: each command runs the given shell snippet; `--build_event_json_file` is in `$BEP`.
struct FakeBazel {
    info: &'static str,
    graph: &'static str,
    build: &'static str,
    query: &'static str,
}

impl Default for FakeBazel {
    fn default() -> Self {
        FakeBazel {
            info: GOOD_INFO,
            graph: GOOD_GRAPH,
            build: "exit 0",
            query: "exit 0",
        }
    }
}

impl FakeBazel {
    fn install(&self, dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = format!(
            r#"#!/bin/sh
ROOT='{root}'
[ "$1" = --version ] && {{ echo "bazel 9.3.2"; exit 0; }}
cmd=; BEP=
for a in "$@"; do
  case "$a" in
    --build_event_json_file=*) BEP="${{a#--build_event_json_file=}}" ;;
    --*) ;;
    *) [ -z "$cmd" ] && cmd="$a" ;;
  esac
done
case "$cmd" in
  info) {info} ;;
  mod) case " $* " in *" graph "*) {graph} ;; *) {mapping} ;; esac ;;
  build) {build} ;;
  query) {query} ;;
esac
"#,
            root = dir.display(),
            info = self.info,
            graph = self.graph,
            mapping = GOOD_MAPPING,
            build = self.build,
            query = self.query,
        );
        let path = dir.join("fake-bazel");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

struct Failure {
    err: String,
    log: std::path::PathBuf,
    bazel: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// Runs a sync of an empty Bzlmod repo with the fake Bazel, which must fail.
fn failing_sync(fake: FakeBazel) -> Failure {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let bazel = fake.install(&dir);
    let out = dir.join("out");
    let mut opts = options(&dir);
    opts.bazel = Some(bazel.clone());
    opts.out_dir = Some(out.clone());
    let err = run_sync(&opts).unwrap_err().to_string();
    Failure {
        err,
        log: out.join("sync-problem.log"),
        bazel,
        _dir: t,
    }
}

/// The error names the command to reproduce and the log, and the log holds that command line.
fn assert_reports(f: &Failure, command: &str) {
    let reproduce = f
        .err
        .lines()
        .find_map(|l| l.strip_prefix("Reproduce: "))
        .unwrap_or_else(|| panic!("no Reproduce line: {}", f.err));
    assert!(
        reproduce.starts_with(&f.bazel.display().to_string()),
        "{reproduce}"
    );
    assert!(reproduce.contains("--output_base="), "{reproduce}");
    assert!(reproduce.contains(&format!(" {command} ")), "{reproduce}");
    assert!(
        f.err.contains(&format!("Log: {}", f.log.display())),
        "{}",
        f.err
    );
    let log_text = std::fs::read_to_string(&f.log).unwrap();
    assert!(log_text.contains(&format!("$ {reproduce}")), "{log_text}");
}

#[test]
fn failed_bazel_command_shows_stderr_command_and_log() {
    let f = failing_sync(FakeBazel {
        info: "echo 'ERROR: fake info failure' >&2; exit 2",
        ..Default::default()
    });
    assert!(f.err.contains("`bazel info` failed (exit 2)"), "{}", f.err);
    assert!(f.err.contains("ERROR: fake info failure"), "{}", f.err);
    assert_reports(&f, "info");
    assert!(
        std::fs::read_to_string(&f.log)
            .unwrap()
            .contains("ERROR: fake info failure")
    );
}

#[test]
fn failed_build_shows_stderr_command_and_log() {
    let f = failing_sync(FakeBazel {
        build: "echo 'ERROR: fake build failure' >&2; exit 2",
        ..Default::default()
    });
    assert!(f.err.contains("Bazel build failed (exit 2)"), "{}", f.err);
    assert!(f.err.contains("ERROR: fake build failure"), "{}", f.err);
    assert_reports(&f, "build");
}

#[test]
fn the_first_errors_of_a_long_build_are_reported() {
    let f = failing_sync(FakeBazel {
        build: r#"echo 'ERROR: /ws/a/BUILD:1:1: first cause' >&2
i=0; while [ $i -lt 30 ]; do echo "INFO: line $i" >&2; i=$((i+1)); done
echo 'ERROR: command succeeded, but there were loading phase errors' >&2; exit 2"#,
        ..Default::default()
    });
    assert!(
        f.err.contains("ERROR: /ws/a/BUILD:1:1: first cause"),
        "{}",
        f.err
    );
    assert_reports(&f, "build");
}

#[test]
fn truncated_build_event_file_still_shows_bazel_error() {
    let f = failing_sync(FakeBazel {
        build: r#"printf '{"id":{"progress":{}},"progre' > "$BEP"; echo 'FATAL: fake crash' >&2; exit 37"#,
        ..Default::default()
    });
    assert!(f.err.contains("Bazel build failed (exit 37)"), "{}", f.err);
    assert!(f.err.contains("FATAL: fake crash"), "{}", f.err);
    assert_reports(&f, "build");
}

#[test]
fn unreadable_build_event_file_after_a_build_names_the_build() {
    let f = failing_sync(FakeBazel {
        build: r#"printf 'not json\n' > "$BEP"; exit 0"#,
        ..Default::default()
    });
    assert!(f.err.contains("build event file"), "{}", f.err);
    assert_reports(&f, "build");
}

#[test]
fn unexpected_info_output_names_the_command() {
    let f = failing_sync(FakeBazel {
        info: "echo nothing useful",
        ..Default::default()
    });
    assert!(f.err.contains("output_base"), "{}", f.err);
    assert_reports(&f, "info");
}

#[test]
fn unexpected_mod_graph_output_names_the_command() {
    let f = failing_sync(FakeBazel {
        graph: "echo 'not json'",
        ..Default::default()
    });
    assert!(f.err.contains("bazel mod graph"), "{}", f.err);
    assert_reports(&f, "mod");
}

#[test]
fn unknown_scope_dir_is_reported_before_building() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(
        FakeBazel {
            build: "echo 'build must not run' >&2; exit 2",
            ..Default::default()
        }
        .install(&dir),
    );
    opts.scope_dirs = vec!["nope".into()];
    let err = run_sync(&opts).unwrap_err().to_string();
    assert!(
        err.contains("--scope-dir") && err.contains("\"nope\""),
        "{err}"
    );
    assert!(!err.contains("build must not run"), "{err}");
}

#[test]
fn unknown_config_directory_names_the_config_file() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    std::fs::write(dir.join(".bazel-kotlin.toml"), "directories = [\"nope\"]\n").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(FakeBazel::default().install(&dir));
    let err = run_sync(&opts).unwrap_err().to_string();
    assert!(
        err.contains(".bazel-kotlin.toml") && err.contains("\"nope\""),
        "{err}"
    );
}

/// A build that reports one aspect output: the Kotlin stdlib import.
const STDLIB_BUILD: &str = r#"mkdir -p "$ROOT/ob/out"
printf '%s\n' '{"label":"@@rules_kotlin+//kotlin/compiler:kotlin-stdlib","repo":"rules_kotlin+","package":"kotlin/compiler","name":"kotlin-stdlib","kind":"kt_jvm_import","import_jars":["external/rules_kotlin+/stdlib.jar"]}' > "$ROOT/ob/out/kotlin-stdlib.bkl.json"
printf '{"namedSetOfFiles":{"files":[{"name":"kotlin-stdlib.bkl.json","uri":"file://%s/ob/out/kotlin-stdlib.bkl.json"}]}}\n' "$ROOT" > "$BEP"
exit 0"#;

/// [`STDLIB_BUILD`]'s output from a `--keep_going` build where another target failed.
const PARTIAL_STDLIB_BUILD: &str = r#"mkdir -p "$ROOT/ob/out"
printf '%s\n' '{"label":"@@rules_kotlin+//kotlin/compiler:kotlin-stdlib","repo":"rules_kotlin+","package":"kotlin/compiler","name":"kotlin-stdlib","kind":"kt_jvm_import","import_jars":["external/rules_kotlin+/stdlib.jar"]}' > "$ROOT/ob/out/kotlin-stdlib.bkl.json"
printf '{"namedSetOfFiles":{"files":[{"name":"kotlin-stdlib.bkl.json","uri":"file://%s/ob/out/kotlin-stdlib.bkl.json"}]}}\n' "$ROOT" > "$BEP"
echo 'ERROR: /ws/broken/BUILD.bazel:3:1: fake compile failure' >&2
exit 1"#;

fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn model_folder_holds_only_workspace_json() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(
        FakeBazel {
            build: STDLIB_BUILD,
            ..Default::default()
        }
        .install(&dir),
    );
    let outcome = run_sync(&opts).unwrap();
    assert_eq!(outcome.model_dir, outcome.out_dir.join("model"));
    assert_eq!(names_in(&outcome.model_dir), ["workspace.json"]);
    for name in ["sync.log", "bep.json", "sync-summary.json"] {
        assert!(outcome.out_dir.join(name).is_file(), "{name}");
    }

    let mut opts = options(&dir);
    opts.bazel = Some(dir.join("fake-bazel"));
    let out = dir.join("explicit-out");
    opts.out_dir = Some(out.clone());
    let outcome = run_sync(&opts).unwrap();
    assert_eq!(outcome.model_dir, out.join("model"));
    assert_eq!(names_in(&outcome.model_dir), ["workspace.json"]);
}

#[test]
fn cli_prints_the_model_folder() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let bazel = FakeBazel {
        build: STDLIB_BUILD,
        ..Default::default()
    }
    .install(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_bazel-kotlin-lsp"))
        .args(["sync", "--workspace"])
        .arg(&dir)
        .arg("--bazel")
        .arg(&bazel)
        .arg("--out")
        .arg(dir.join("out"))
        .arg("--cache-root")
        .arg(dir.join("cache"))
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = String::from_utf8(out.stdout).unwrap();
    assert_eq!(printed.lines().count(), 1, "{printed}");
    assert_eq!(
        std::path::PathBuf::from(printed.trim()),
        dir.join("out/model")
    );
}

/// Counts its runs in `$ROOT/queries` and reports 501 JVM targets, above the narrowing threshold.
const BIG_QUERY: &str = r#"echo run >> "$ROOT/queries"
i=0; while [ $i -lt 501 ]; do echo "//sub:t$i"; i=$((i+1)); done"#;

fn query_runs(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join("queries"))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

#[test]
fn narrowing_decision_is_reused_until_module_bazel_changes() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let bazel = FakeBazel {
        build: STDLIB_BUILD,
        query: BIG_QUERY,
        ..Default::default()
    }
    .install(&dir);
    let sync = || {
        let mut opts = options(&dir);
        opts.start_dir = dir.join("sub");
        opts.bazel = Some(bazel.clone());
        run_sync(&opts).unwrap()
    };

    let first = sync();
    assert_eq!(first.summary.scope, "folder sub");
    assert_eq!(query_runs(&dir), 1);
    let second = sync();
    assert_eq!(second.summary.scope, "folder sub");
    assert_eq!(query_runs(&dir), 1, "the decision should be reused");

    std::fs::write(dir.join("MODULE.bazel"), "# edited\n").unwrap();
    sync();
    assert_eq!(
        query_runs(&dir),
        2,
        "an edited MODULE.bazel should re-count"
    );

    let mut opts = options(&dir);
    opts.bazel = Some(bazel.clone());
    assert_eq!(run_sync(&opts).unwrap().summary.scope, "whole repository");
    opts.scope_dirs = vec!["sub".into()];
    assert_eq!(run_sync(&opts).unwrap().summary.scope, "flags");
    assert_eq!(query_runs(&dir), 2);
}

#[test]
fn partial_sync_records_the_failed_build() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let fake = FakeBazel {
        build: PARTIAL_STDLIB_BUILD,
        ..Default::default()
    };
    let mut opts = options(&dir);
    opts.bazel = Some(fake.install(&dir));
    let outcome = run_sync(&opts).unwrap();
    assert_eq!(outcome.summary.status, "partial");
    let reason = outcome
        .summary
        .partial_reason
        .expect("a partial sync says why");
    assert!(
        reason
            .command
            .as_deref()
            .unwrap_or_default()
            .contains(" build "),
        "{reason:?}"
    );
    assert!(
        reason
            .stderr_tail
            .iter()
            .any(|l| l.contains("fake compile failure")),
        "{reason:?}"
    );
    assert_eq!(
        reason.errors,
        ["ERROR: /ws/broken/BUILD.bazel:3:1: fake compile failure"]
    );
    assert_eq!(reason.log, Some(outcome.out_dir.join("sync-problem.log")));
    assert_eq!(
        outcome.summary.log,
        outcome.out_dir.join("sync-problem.log")
    );
    let saved = std::fs::read_to_string(outcome.out_dir.join("sync-summary.json")).unwrap();
    assert!(saved.contains("fake compile failure"), "{saved}");
}

#[test]
fn cancelling_stops_a_running_bazel() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(
        FakeBazel {
            build: r#"touch "$ROOT/building"; sleep 60"#,
            ..Default::default()
        }
        .install(&dir),
    );
    let cancel = bazel_kotlin_lsp::bazel::Cancel::default();
    opts.cancel = Some(cancel.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(run_sync(&opts)).unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !dir.join("building").exists() {
        assert!(std::time::Instant::now() < deadline, "build never started");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    cancel.cancel();
    let result = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("sync still running 10 s after cancel");
    let err = result.unwrap_err();
    assert_eq!(err.message, "sync cancelled", "{err}");
}

#[test]
fn sync_records_which_workspace_owns_the_cache() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(
        FakeBazel {
            build: STDLIB_BUILD,
            ..Default::default()
        }
        .install(&dir),
    );
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    run_sync(&opts).unwrap();
    let (dirs, _) = bkl_core::cache::cache_dirs(&dir.join("cache"));
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let owner = bkl_core::cache::read_owner(&dirs[0]).expect("owner.json");
    assert_eq!(owner.workspace, dir);
    assert!(owner.last_used >= before, "{owner:?}");
}

#[test]
fn a_later_sync_keeps_the_log_a_problem_points_at() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    std::fs::write(dir.join("MODULE.bazel"), "").unwrap();
    let mut opts = options(&dir);
    opts.bazel = Some(
        FakeBazel {
            build: PARTIAL_STDLIB_BUILD,
            ..Default::default()
        }
        .install(&dir),
    );
    let partial = run_sync(&opts).unwrap();
    let kept = partial.summary.partial_reason.unwrap().log.unwrap();

    FakeBazel {
        build: STDLIB_BUILD,
        ..Default::default()
    }
    .install(&dir);
    let ok = run_sync(&opts).unwrap();
    assert_eq!(ok.summary.status, "ok");
    assert_eq!(ok.summary.log, ok.out_dir.join("sync.log"));
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
    assert!(read(&kept).contains("fake compile failure"));
    assert!(!read(&ok.summary.log).contains("fake compile failure"));
}
