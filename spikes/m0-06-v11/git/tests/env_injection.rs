//! The parent process environment must not reach Git. Its own test binary (own process),
//! because it mutates the process environment.

mod common;

use common::*;
use std::fs;
use std::process::Command;

#[test]
fn inherited_git_env_vars_are_cleared() {
    let fx = Fx::new();
    let r = fx.repo_with_commit("env");
    let fsm = fx.trap("env-fsmonitor");
    let ext = fx.trap("env-extdiff");
    let cfg = fx.trap("env-count-fsmonitor");
    fs::write(r.join("main.tex"), "dirty").unwrap();

    // Single test in this binary: no other thread reads the environment concurrently.
    {
        std::env::set_var("GIT_CONFIG_PARAMETERS", format!("'core.fsmonitor'='{}'", fsm.display()));
        std::env::set_var("GIT_CONFIG_COUNT", "1");
        std::env::set_var("GIT_CONFIG_KEY_0", "core.fsmonitor");
        std::env::set_var("GIT_CONFIG_VALUE_0", cfg.display().to_string());
        std::env::set_var("GIT_EXTERNAL_DIFF", ext.display().to_string());
        std::env::set_var("GIT_DIR", "/nonexistent");
    }

    // Control: a Git that inherits the environment is hijacked (GIT_DIR breaks it outright).
    let inherited = Command::new(git_exe()).args(["status"]).current_dir(&r).output().unwrap();
    assert!(!inherited.status.success(), "GIT_DIR=/nonexistent is honoured by an inheriting git");
    let mut c = Command::new(git_exe());
    c.args(["status"]).current_dir(&r).env_remove("GIT_DIR");
    c.output().unwrap();
    assert!(fx.ran("env-count-fsmonitor") || fx.ran("env-fsmonitor"), "control: injected fsmonitor runs");
    let mut c = Command::new(git_exe());
    c.args(["diff"]).current_dir(&r).env_remove("GIT_DIR");
    c.output().unwrap();
    assert!(fx.ran("env-extdiff"), "control: GIT_EXTERNAL_DIFF runs");
    fx.clear();

    let git = fx.policy();
    let scope = git.discover(&r).unwrap().unwrap();
    assert_eq!(scope.toplevel, r, "GIT_DIR ignored");
    git.status(&scope).unwrap();
    git.diff(&scope, false).unwrap();
    assert!(!fx.ran("env-fsmonitor") && !fx.ran("env-count-fsmonitor") && !fx.ran("env-extdiff"));
}
