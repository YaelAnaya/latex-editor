use super::*;
use crate::ports::FolderError;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

struct Ids(AtomicU32);
impl IdGenerator for Ids {
    fn new_id(&self) -> String {
        format!("b{}", self.0.fetch_add(1, Ordering::SeqCst) + 1)
    }
}
fn ids() -> Ids {
    Ids(AtomicU32::new(0))
}

fn pid() -> ProjectId {
    ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").unwrap()
}

/// A replan that keeps the queued plan.
const KEEP: Replan = &|_, p| Some(p.clone());

fn plan(main: &str) -> BuildPlan {
    BuildPlan {
        project_id: pid(),
        project_root: "/p".into(),
        main_document: main.into(),
        active_path: None,
        engine: Engine::Pdflatex,
        shell_escape: ShellEscape::Off,
        timeout: Duration::from_secs(120),
        clean: false,
        toolchain: BuildToolchain::default(),
    }
}

fn started(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Start(j) => Some(j.plan.main_document.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn rapid_requests_keep_one_running_and_one_pending_the_latest() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    let (d, fx) = s.request(Trigger::Manual, plan("v1.tex"), 0, &ids).unwrap();
    assert_eq!(
        (d, started(&fx)),
        (Disposition::Accepted, vec!["v1.tex".into()])
    );
    for (i, t) in [
        Trigger::Manual,
        Trigger::Auto,
        Trigger::Manual,
        Trigger::Auto,
    ]
    .into_iter()
    .enumerate()
    {
        let (d, fx) = s
            .request(t, plan(&format!("v{}.tex", i + 2)), i as u64, &ids)
            .unwrap();
        assert_eq!(d, Disposition::Queued, "a request during a Build queues");
        assert!(started(&fx).is_empty(), "never a second active Build");
    }
    let v = s.view();
    assert_eq!(v.state, ViewState::Preparing);
    assert_eq!(
        v.pending,
        Some(Trigger::Manual),
        "a waiting manual request keeps priority"
    );
    // The first Build ends: the pending one (latest plan) starts at once; manual skips the debounce.
    let fx = s.finished("b1", Outcome::Succeeded, 10, &ids, KEEP);
    assert_eq!(started(&fx), vec!["v5.tex".to_owned()]);
    assert!(fx.contains(&Effect::Completed {
        build_id: "b1".into(),
        outcome: Outcome::Succeeded
    }));
    assert_eq!(s.view().pending, None);
    assert_eq!(s.view().last.unwrap().status, Status::Succeeded);
}

#[test]
fn manual_during_a_run_queues_and_cancel_discards_the_pending_request() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    let (d, _) = s.request(Trigger::Manual, plan("a.tex"), 5, &ids).unwrap();
    assert_eq!(d, Disposition::Queued);
    assert_eq!(s.view().pending, Some(Trigger::Manual));
    let fx = s.cancel(None);
    assert!(fx.contains(&Effect::Cancel {
        build_id: "b1".into()
    }));
    assert_eq!(
        (s.view().state, s.view().pending),
        (ViewState::Canceling, None)
    );
    // Even if the executor reports success, a canceled Build is never promoted.
    let fx = s.finished("b1", Outcome::Succeeded, 50, &ids, KEEP);
    assert!(fx.contains(&Effect::Record {
        build_id: "b1".into(),
        status: Status::Canceled,
        error_code: None
    }));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Completed { .. })));
    assert!(started(&fx).is_empty(), "nothing was pending");
    assert_eq!(s.view().state, ViewState::Idle);
    assert!(s.cancel(None).is_empty(), "nothing left to cancel");
}

#[test]
fn cancel_with_a_stale_build_id_keeps_the_active_build() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.request(Trigger::Auto, plan("a.tex"), 1, &ids).unwrap();
    let fx = s.cancel(Some("old"));
    assert!(fx.is_empty(), "a stale cancel changes nothing");
    assert_eq!(
        (s.view().state, s.view().pending),
        (ViewState::Preparing, Some(Trigger::Auto)),
        "the active Build and the pending request survive"
    );
    // Cancel of the current Build clears the queue.
    s.cancel(Some("b1"));
    assert_eq!(s.view().pending, None);
}

#[test]
fn turning_auto_build_off_drops_a_pending_automatic_request() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Auto, plan("a.tex"), 0, &ids).unwrap();
    assert_eq!(s.drop_pending_auto(), vec![Effect::Changed]);
    assert_eq!((s.view().state, s.next_wake()), (ViewState::Idle, None));
    assert!(started(&s.wake(800, &ids, KEEP)).is_empty(), "never runs");
    // A pending manual request is not affected.
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.request(Trigger::Manual, plan("b.tex"), 1, &ids).unwrap();
    assert!(s.drop_pending_auto().is_empty());
    assert_eq!(s.view().pending, Some(Trigger::Manual));
}

#[test]
fn a_queued_request_is_replanned_when_it_starts_and_dropped_if_refused() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.request(Trigger::Manual, plan("a.tex"), 1, &ids).unwrap();
    // The engine changed while it waited: the fresh plan runs, not the queued one.
    let xelatex: Replan = &|_, p| {
        Some(BuildPlan {
            engine: Engine::Xelatex,
            ..p.clone()
        })
    };
    let fx = s.finished("b1", Outcome::Succeeded, 5, &ids, xelatex);
    let job = fx
        .iter()
        .find_map(|e| match e {
            Effect::Start(j) => Some(j.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(job.plan.engine, Engine::Xelatex);
    // The gate now refuses (e.g. Trust revoked): dropped, the state is published.
    s.request(Trigger::Auto, plan("a.tex"), 10, &ids).unwrap();
    let refuse: Replan = &|_, _| None;
    let fx = s.finished("b2", Outcome::Succeeded, 900, &ids, refuse);
    assert!(started(&fx).is_empty());
    assert!(fx.contains(&Effect::Changed));
    assert_eq!((s.view().state, s.view().pending), (ViewState::Idle, None));
    s.request(Trigger::Auto, plan("a.tex"), 1000, &ids).unwrap();
    assert_eq!(s.wake(1800, &ids, refuse), vec![Effect::Changed]);
    assert_eq!(s.view().state, ViewState::Idle);
}

#[test]
fn a_requested_clean_survives_coalescing_until_a_build_runs_it() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    let clean = BuildPlan {
        clean: true,
        ..plan("a.tex")
    };
    s.request(Trigger::Manual, clean, 1, &ids).unwrap();
    // Later requests replace the pending plan but keep the clean.
    s.request(Trigger::Auto, plan("a.tex"), 2, &ids).unwrap();
    s.request(Trigger::Manual, plan("b.tex"), 3, &ids).unwrap();
    let fx = s.finished("b1", Outcome::Succeeded, 5, &ids, KEEP);
    let job = fx
        .iter()
        .find_map(|e| match e {
            Effect::Start(j) => Some(j.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (job.plan.main_document.as_str(), job.plan.clean),
        ("b.tex", true)
    );
    // Once run, the next request is not a clean one.
    s.request(Trigger::Manual, plan("b.tex"), 6, &ids).unwrap();
    let fx = s.finished(&job.build_id, Outcome::Succeeded, 7, &ids, KEEP);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Start(j) if !j.plan.clean))
    );
    // Cancel discards a pending clean with the rest of the queue.
    s.request(
        Trigger::Manual,
        BuildPlan {
            clean: true,
            ..plan("b.tex")
        },
        8,
        &ids,
    )
    .unwrap();
    s.cancel(None);
    assert_eq!(s.view().pending, None);
}

#[test]
fn automatic_requests_are_debounced_and_coalesced() {
    for debounce in [300u32, 800, 3000] {
        let ids = ids();
        let mut s = Scheduler::new(debounce);
        let d = u64::from(debounce);
        let (disp, fx) = s.request(Trigger::Auto, plan("a.tex"), 1000, &ids).unwrap();
        assert_eq!(disp, Disposition::Queued);
        assert!(fx.contains(&Effect::Wake { at: 1000 + d }));
        assert_eq!(s.view().state, ViewState::Queued);
        assert!(
            started(&s.wake(1000 + d - 1, &ids, KEEP)).is_empty(),
            "{debounce}: too early"
        );
        // Another save restarts the debounce (trailing) and replaces the plan.
        s.request(Trigger::Auto, plan("b.tex"), 1100, &ids).unwrap();
        assert_eq!(s.next_wake(), Some(1100 + d));
        assert!(started(&s.wake(1100 + d - 1, &ids, KEEP)).is_empty());
        assert_eq!(
            started(&s.wake(1100 + d, &ids, KEEP)),
            vec!["b.tex".to_owned()]
        );
        assert_eq!(s.next_wake(), None);
    }
}

#[test]
fn a_manual_request_skips_a_debounce_in_progress() {
    let ids = ids();
    let mut s = Scheduler::new(3000);
    s.request(Trigger::Auto, plan("a.tex"), 0, &ids).unwrap();
    let (d, fx) = s.request(Trigger::Manual, plan("a.tex"), 10, &ids).unwrap();
    assert_eq!((d, started(&fx).len()), (Disposition::Accepted, 1));
    assert_eq!(s.view().pending, None);
}

#[test]
fn an_automatic_request_queued_behind_a_build_waits_for_its_debounce() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.request(Trigger::Auto, plan("a.tex"), 100, &ids).unwrap();
    let fx = s.finished("b1", Outcome::failed("TOOL_FAILED"), 500, &ids, KEEP);
    assert!(started(&fx).is_empty());
    assert!(fx.contains(&Effect::Wake { at: 900 }));
    assert_eq!(
        s.view().last.unwrap().error_code.as_deref(),
        Some("TOOL_FAILED")
    );
    assert_eq!(started(&s.wake(900, &ids, KEEP)).len(), 1);
}

#[test]
fn phases_advance_forward_only_and_are_recorded() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    let fx = s.progress("b1", Phase::Running);
    assert_eq!(
        fx,
        vec![
            Effect::Record {
                build_id: "b1".into(),
                status: Status::Running,
                error_code: None
            },
            Effect::Changed
        ]
    );
    assert_eq!(s.view().state, ViewState::Running);
    assert!(
        s.progress("b1", Phase::Preparing).is_empty(),
        "never backwards"
    );
    assert!(
        s.progress("other", Phase::Validating).is_empty(),
        "not the active Build"
    );
    s.progress("b1", Phase::Validating);
    assert_eq!(s.view().state, ViewState::Validating);
    assert!(
        s.finished("other", Outcome::Succeeded, 1, &ids, KEEP)
            .is_empty()
    );
}

#[test]
fn after_close_nothing_is_accepted_and_a_late_result_is_dropped() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.request(Trigger::Auto, plan("a.tex"), 1, &ids).unwrap();
    let fx = s.close();
    assert_eq!(
        fx,
        vec![Effect::Cancel {
            build_id: "b1".into()
        }]
    );
    assert_eq!(s.next_wake(), None);
    assert_eq!(
        s.request(Trigger::Manual, plan("a.tex"), 2, &ids),
        Err(Closed)
    );
    let fx = s.finished("b1", Outcome::Succeeded, 3, &ids, KEEP);
    assert_eq!(
        fx,
        vec![Effect::Record {
            build_id: "b1".into(),
            status: Status::Canceled,
            error_code: None
        }],
        "recorded as canceled; not promoted, not published"
    );
}

// ---- Request gate ----------------------------------------------------------

struct Fakes {
    trust: Mutex<Option<Trust>>,
    main: Mutex<Option<String>>,
    settings: Mutex<BuildSettings>,
    files: HashMap<&'static str, &'static str>,
    tools: Mutex<HashMap<&'static str, ToolState>>,
    texbin: Mutex<Option<std::path::PathBuf>>,
}

impl Fakes {
    fn new(files: &[(&'static str, &'static str)]) -> Self {
        let ready = || ToolState::Ready {
            version: "x".into(),
        };
        Self {
            trust: Mutex::new(Some(Trust::Trusted {
                restricted_shell_escape: false,
            })),
            main: Mutex::new(Some("main.tex".into())),
            settings: Mutex::new(BuildSettings::default()),
            files: files.iter().copied().collect(),
            tools: Mutex::new(
                [
                    ("latexmk", ready()),
                    ("pdflatex", ready()),
                    ("xelatex", ready()),
                    ("lualatex", ToolState::Missing),
                ]
                .into_iter()
                .collect(),
            ),
            texbin: Mutex::new(Some("/tex/bin".into())),
        }
    }
    fn deps(&self, executor_available: bool) -> RequestDeps<'_> {
        RequestDeps {
            trust: self,
            main_doc: self,
            settings: self,
            folders: self,
            sources: self,
            tools: self,
            executor_available,
        }
    }
}

impl TrustRepository for Fakes {
    fn get(&self, _: &ProjectId) -> Result<Option<Trust>, AppErrorKind> {
        Ok(*self.trust.lock().unwrap())
    }
    fn set(&self, _: &ProjectId, t: Trust) -> Result<(), AppErrorKind> {
        *self.trust.lock().unwrap() = Some(t);
        Ok(())
    }
}
impl MainDocumentRepository for Fakes {
    fn get(&self, _: &ProjectId) -> Result<Option<String>, AppErrorKind> {
        Ok(self.main.lock().unwrap().clone())
    }
    fn set(&self, _: &ProjectId, rel: Option<&str>) -> Result<(), AppErrorKind> {
        *self.main.lock().unwrap() = rel.map(str::to_owned);
        Ok(())
    }
}
impl ProjectSettingsRepository for Fakes {
    fn get(&self, _: &ProjectId) -> Result<BuildSettings, AppErrorKind> {
        Ok(*self.settings.lock().unwrap())
    }
    fn set(&self, _: &ProjectId, s: &BuildSettings) -> Result<(), AppErrorKind> {
        *self.settings.lock().unwrap() = *s;
        Ok(())
    }
}
impl SourceReader for Fakes {
    fn head(&self, _: &Path, rel: &str) -> Option<String> {
        self.files.get(rel).map(|s| (*s).to_owned())
    }
}
impl ToolReadiness for Fakes {
    fn texbin(&self) -> Option<std::path::PathBuf> {
        self.texbin.lock().unwrap().clone()
    }
    fn state(&self, tool: &str) -> ToolState {
        self.tools
            .lock()
            .unwrap()
            .get(tool)
            .cloned()
            .unwrap_or(ToolState::Missing)
    }
}
impl ProjectFolders for Fakes {
    fn key(&self, _: &Path) -> Result<String, FolderError> {
        Ok("k".into())
    }
    fn exists(&self, _: &Path) -> bool {
        true
    }
    fn is_empty(&self, _: &Path) -> Result<bool, FolderError> {
        Ok(false)
    }
    fn write_new(&self, _: &Path, _: &[(&str, String)]) -> Result<(), FolderError> {
        Ok(())
    }
    fn main_candidates(&self, _: &Path) -> Result<Vec<String>, FolderError> {
        Ok(vec![])
    }
    fn is_file(&self, _: &Path, rel: &str) -> bool {
        self.files.contains_key(rel)
    }
}

const ROOT: &str = "/p";

fn ready(g: Gate) -> (BuildPlan, bool, Option<String>) {
    match g {
        Gate::Ready {
            plan,
            main_changed,
            rejected_program,
            ..
        } => (plan, main_changed, rejected_program),
        Gate::Ignored => panic!("ignored"),
    }
}

#[test]
fn without_trust_nothing_starts() {
    let f = Fakes::new(&[("main.tex", "\\documentclass{article}")]);
    *f.trust.lock().unwrap() = Some(Trust::Untrusted);
    for t in [Trigger::Manual, Trigger::Auto] {
        assert_eq!(
            prepare(&f.deps(true), &pid(), Path::new(ROOT), t, Some("main.tex")),
            Err(RequestError::NotTrusted)
        );
    }
    *f.trust.lock().unwrap() = None;
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::ProjectNotFound)
    );
}

#[test]
fn missing_latexmk_or_engine_is_tool_missing() {
    let f = Fakes::new(&[
        ("main.tex", "\\documentclass{article}"),
        (
            "lua.tex",
            "% !TEX program = lualatex\n\\documentclass{article}",
        ),
    ]);
    f.tools
        .lock()
        .unwrap()
        .insert("latexmk", ToolState::Missing);
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::ToolMissing { tool: "latexmk" })
    );
    f.tools.lock().unwrap().insert(
        "latexmk",
        ToolState::Invalid {
            reason: "broken".into(),
        },
    );
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::ToolMissing { tool: "latexmk" }),
        "present but broken is not ready"
    );
    f.tools.lock().unwrap().insert(
        "latexmk",
        ToolState::Ready {
            version: "4.88".into(),
        },
    );
    *f.main.lock().unwrap() = Some("lua.tex".into());
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::ToolMissing { tool: "lualatex" }),
        "the engine chosen by % !TEX program must be ready"
    );
}

#[test]
fn without_a_runner_requests_are_refused_before_anything_starts() {
    let f = Fakes::new(&[("main.tex", "\\documentclass{article}")]);
    assert_eq!(
        prepare(
            &f.deps(false),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::Unavailable)
    );
}

#[test]
fn magic_root_in_a_subdirectory_becomes_the_active_main_document() {
    let f = Fakes::new(&[
        ("main.tex", "\\documentclass{article}"),
        (
            "thesis/thesis.tex",
            "% !TEX program = xelatex\n\\documentclass{book}",
        ),
        (
            "thesis/chapters/one.tex",
            "% !TEX root = ../thesis.tex\n\\chapter{One}",
        ),
    ]);
    let (plan, changed, rejected) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("thesis/chapters/one.tex"),
        )
        .unwrap(),
    );
    assert_eq!(
        (plan.main_document.as_str(), plan.engine, changed, rejected),
        ("thesis/thesis.tex", Engine::Xelatex, true, None)
    );
    assert_eq!(
        f.main.lock().unwrap().as_deref(),
        Some("thesis/thesis.tex"),
        "persisted"
    );
    // Asking again: same Main Document, nothing changes.
    let (_, changed, _) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("thesis/chapters/one.tex"),
        )
        .unwrap(),
    );
    assert!(!changed);
}

#[test]
fn without_magic_root_the_configured_main_document_is_built() {
    let f = Fakes::new(&[
        ("main.tex", "\\documentclass{article}"),
        ("chapters/intro.tex", "\\section{Intro}"),
    ]);
    let (plan, changed, _) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("chapters/intro.tex"),
        )
        .unwrap(),
    );
    assert_eq!((plan.main_document.as_str(), changed), ("main.tex", false));
    assert_eq!(plan.timeout, Duration::from_secs(120));
}

#[test]
fn a_rejected_engine_is_reported_and_the_project_engine_used() {
    let f = Fakes::new(&[(
        "main.tex",
        "% !TEX program = /bin/sh -c evil\n\\documentclass{article}",
    )]);
    let (plan, _, rejected) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None,
        )
        .unwrap(),
    );
    assert_eq!(
        (plan.engine, rejected.as_deref()),
        (Engine::Pdflatex, Some("/bin/sh -c evil"))
    );
}

#[test]
fn no_main_document_and_invalid_roots_are_typed_errors() {
    let f = Fakes::new(&[
        ("a.tex", "\\section{A}"),
        ("escape.tex", "% !TEX root = ../../outside.tex\n"),
        ("dangling.tex", "% !TEX root = missing.tex\n"),
    ]);
    *f.main.lock().unwrap() = None;
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("a.tex")
        ),
        Err(RequestError::NoMainDocument)
    );
    // A configured Main Document that no longer exists counts as none.
    *f.main.lock().unwrap() = Some("gone.tex".into());
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::NoMainDocument)
    );
    assert!(matches!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("escape.tex")
        ),
        Err(RequestError::InvalidRoot { root: None, .. })
    ));
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("dangling.tex")
        ),
        Err(RequestError::InvalidRoot {
            root: Some("missing.tex".into()),
            reason: "not an existing .tex file".into()
        })
    );
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("../x.tex")
        ),
        Err(RequestError::InvalidActivePath)
    );
    assert_eq!(
        f.main.lock().unwrap().as_deref(),
        Some("gone.tex"),
        "errors persist nothing"
    );
}

#[test]
fn auto_requests_follow_the_auto_build_setting_and_trust() {
    let f = Fakes::new(&[("main.tex", "\\documentclass{article}")]);
    assert!(matches!(
        prepare(&f.deps(true), &pid(), Path::new(ROOT), Trigger::Auto, None),
        Ok(Gate::Ready { .. })
    ));
    update_settings(
        &f,
        &pid(),
        BuildSettingsChange {
            auto_build: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        prepare(&f.deps(true), &pid(), Path::new(ROOT), Trigger::Auto, None),
        Ok(Gate::Ignored)
    );
    assert!(matches!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Ok(Gate::Ready { .. })
    ));
    // autoBuild on but no Trust: no effect (NOT_TRUSTED, nothing starts).
    update_settings(
        &f,
        &pid(),
        BuildSettingsChange {
            auto_build: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    *f.trust.lock().unwrap() = Some(Trust::Untrusted);
    assert_eq!(
        prepare(&f.deps(true), &pid(), Path::new(ROOT), Trigger::Auto, None),
        Err(RequestError::NotTrusted)
    );
}

#[test]
fn settings_updates_persist_and_clamp() {
    let f = Fakes::new(&[]);
    let s = update_settings(
        &f,
        &pid(),
        BuildSettingsChange {
            engine: Some(Engine::Xelatex),
            auto_save: Some(true),
            debounce_ms: Some(10),
            timeout_seconds: Some(9999),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (
            s.engine,
            s.auto_save,
            s.debounce_ms,
            s.timeout_seconds,
            s.auto_build
        ),
        (Engine::Xelatex, true, 300, 600, true)
    );
    assert_eq!(settings(&f, &pid()).unwrap(), s, "persisted");
}

#[test]
fn replan_runs_the_gate_again_with_the_same_active_file() {
    let f = Fakes::new(&[
        ("main.tex", "\\documentclass{article}"),
        ("ch.tex", "% !TEX root = main.tex\n"),
    ]);
    let (plan, _, _) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Auto,
            Some("ch.tex"),
        )
        .unwrap(),
    );
    assert_eq!(plan.active_path.as_deref(), Some("ch.tex"));
    update_settings(
        &f,
        &pid(),
        BuildSettingsChange {
            engine: Some(Engine::Xelatex),
            timeout_seconds: Some(300),
            ..Default::default()
        },
    )
    .unwrap();
    let fresh = replan(&f.deps(true), Trigger::Auto, &plan).unwrap();
    assert_eq!(
        (fresh.engine, fresh.timeout, fresh.main_document.as_str()),
        (Engine::Xelatex, Duration::from_secs(300), "main.tex")
    );
    *f.trust.lock().unwrap() = Some(Trust::Trusted {
        restricted_shell_escape: true,
    });
    assert_eq!(
        replan(&f.deps(true), Trigger::Auto, &plan)
            .unwrap()
            .shell_escape,
        ShellEscape::Restricted
    );
    update_settings(
        &f,
        &pid(),
        BuildSettingsChange {
            auto_build: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        replan(&f.deps(true), Trigger::Auto, &plan),
        None,
        "Auto build off"
    );
    assert!(replan(&f.deps(true), Trigger::Manual, &plan).is_some());
    assert!(!plan.clean, "the gate never asks for a clean itself");
    let clean = BuildPlan {
        clean: true,
        ..plan.clone()
    };
    assert!(
        replan(&f.deps(true), Trigger::Manual, &clean)
            .unwrap()
            .clean,
        "a requested Clean and rebuild survives the replan"
    );
    *f.trust.lock().unwrap() = Some(Trust::Untrusted);
    assert_eq!(
        replan(&f.deps(true), Trigger::Manual, &plan),
        None,
        "Trust revoked"
    );
}

#[test]
fn restricted_shell_escape_comes_from_trust() {
    let f = Fakes::new(&[("main.tex", "\\documentclass{article}")]);
    *f.trust.lock().unwrap() = Some(Trust::Trusted {
        restricted_shell_escape: true,
    });
    let (plan, _, _) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None,
        )
        .unwrap(),
    );
    assert_eq!(plan.shell_escape, ShellEscape::Restricted);
}

#[test]
fn the_plan_carries_the_checked_texbin_and_the_detected_versions() {
    let f = Fakes::new(&[("main.tex", "\\documentclass{article}")]);
    f.tools.lock().unwrap().insert(
        "latexmk",
        ToolState::Ready {
            version: "Latexmk 4.88".into(),
        },
    );
    // Judged by presence only (no detection yet): no version.
    f.tools.lock().unwrap().insert(
        "pdflatex",
        ToolState::Ready {
            version: String::new(),
        },
    );
    let (plan, _, _) = ready(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None,
        )
        .unwrap(),
    );
    assert_eq!(
        plan.toolchain,
        BuildToolchain {
            texbin: "/tex/bin".into(),
            versions: ToolVersions {
                latexmk: Some("Latexmk 4.88".into()),
                engine: None,
            },
        }
    );
    // No TeX bin directory at all: latexmk is missing, before anything runs.
    *f.texbin.lock().unwrap() = None;
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::ToolMissing { tool: "latexmk" })
    );
}

#[test]
fn a_failed_tool_is_kept_with_the_last_result() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    let fx = s.finished(
        "b1",
        Outcome::tool_failed("TOOL_FAILED", "biber"),
        10,
        &ids,
        KEEP,
    );
    assert!(fx.contains(&Effect::Record {
        build_id: "b1".into(),
        status: Status::Failed,
        error_code: Some("TOOL_FAILED".into()),
    }));
    let last = s.view().last.unwrap();
    assert_eq!(
        (last.error_code.as_deref(), last.failed_tool.as_deref()),
        (Some("TOOL_FAILED"), Some("biber"))
    );
    // Errors in the document name no tool.
    s.request(Trigger::Manual, plan("a.tex"), 20, &ids).unwrap();
    s.finished("b2", Outcome::failed("TOOL_FAILED"), 30, &ids, KEEP);
    assert_eq!(s.view().last.unwrap().failed_tool, None);
}

#[test]
fn a_main_document_latexmk_would_pass_to_the_shell_is_refused_before_anything_starts() {
    let name = "b`touch PWNED`.tex";
    let f = Fakes::new(&[
        (name, "\\documentclass{article}"),
        ("ch.tex", "% !TEX root = -pdf.tex\n"),
        ("-pdf.tex", "\\documentclass{article}"),
    ]);
    *f.main.lock().unwrap() = Some(name.into());
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            None
        ),
        Err(RequestError::UnsafeMainDocument {
            path: name.into(),
            reason: crate::latexmk::UnsafeName::Character('`'),
        })
    );
    // Also through `% !TEX root`, and nothing is persisted.
    assert_eq!(
        prepare(
            &f.deps(true),
            &pid(),
            Path::new(ROOT),
            Trigger::Manual,
            Some("ch.tex")
        ),
        Err(RequestError::UnsafeMainDocument {
            path: "-pdf.tex".into(),
            reason: crate::latexmk::UnsafeName::LeadingDash,
        })
    );
    assert_eq!(f.main.lock().unwrap().as_deref(), Some(name));
}

#[test]
fn a_succeeded_run_stays_validating_until_the_viewer_acks_it() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    let fx = s.finished("b1", Outcome::Succeeded, 5, &ids, KEEP);
    assert!(
        !fx.iter().any(|e| matches!(e, Effect::Record { .. })),
        "only the ack writes `succeeded` (M4-05): {fx:?}"
    );
    assert!(fx.contains(&Effect::Completed {
        build_id: "b1".into(),
        outcome: Outcome::Succeeded
    }));
    // A failed run is recorded at once, as before.
    s.request(Trigger::Manual, plan("a.tex"), 6, &ids).unwrap();
    let fx = s.finished("b2", Outcome::failed("TOOL_FAILED"), 9, &ids, KEEP);
    assert!(fx.contains(&Effect::Record {
        build_id: "b2".into(),
        status: Status::Failed,
        error_code: Some("TOOL_FAILED".into())
    }));
}

#[test]
fn a_rejected_candidate_reads_as_failed_only_for_the_last_build() {
    let ids = ids();
    let mut s = Scheduler::new(800);
    s.request(Trigger::Manual, plan("a.tex"), 0, &ids).unwrap();
    s.finished("b1", Outcome::Succeeded, 5, &ids, KEEP);
    assert!(s.artifact_rejected("other").is_empty());
    assert_eq!(s.artifact_rejected("b1"), vec![Effect::Changed]);
    let last = s.view().last.unwrap();
    assert_eq!(
        (last.status, last.error_code.as_deref()),
        (Status::Failed, Some("ARTIFACT_INVALID"))
    );
    s.close();
    assert!(s.artifact_rejected("b1").is_empty(), "nothing after close");
}
