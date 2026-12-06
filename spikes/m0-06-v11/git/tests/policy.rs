//! Git policy against real Git. Every trap has a control: plain Git (same HOME, no policy)
//! must trigger it, otherwise the "did not run" assertion would prove nothing.

mod common;

use common::*;
use gitpolicy::porcelain::Entry;
use gitpolicy::{GitError, Verdict};
use std::fs;

// ----------------------------------------------------------------------------------------------
// Unborn repositories (fixture `git-unborn`)
// ----------------------------------------------------------------------------------------------

#[test]
fn unborn_repo_created_by_policy_init_full_cycle() {
    let fx = Fx::new();
    let git = fx.policy();
    let proj = fx.root().join("Tesis café");
    fs::create_dir_all(&proj).unwrap();
    let scope = git.init(&proj, "main").unwrap();
    assert!(scope.unborn && !scope.is_parent);
    // `--template=`: no sample hooks copied.
    let hooks = proj.join(".git/hooks");
    assert!(!hooks.exists() || fs::read_dir(&hooks).unwrap().next().is_none());
    assert!(git.inspect(&scope).unwrap().is_empty(), "a fresh repo has only safe keys");

    fs::write(proj.join("main.tex"), "x").unwrap();
    fs::create_dir_all(proj.join("capítulos")).unwrap();
    fs::write(proj.join("capítulos/introducción 1.tex"), "y").unwrap();
    let st = git.status(&scope).unwrap();
    assert_eq!(st.branch.oid, None, "(initial)");
    assert_eq!(st.branch.head.as_deref(), Some("main"));
    let mut paths: Vec<&str> = st.entries.iter().map(|e| e.path()).collect();
    paths.sort();
    assert_eq!(paths, ["capítulos/introducción 1.tex", "main.tex"]);

    git.stage(&scope, &["main.tex", "capítulos/introducción 1.tex"]).unwrap();
    assert!(git.status(&scope).unwrap().entries.iter().all(Entry::is_staged));
    let staged_diff = git.diff(&scope, true).unwrap();
    assert!(staged_diff.contains("new file mode"), "staged diff works without HEAD");

    // Unstage on an unborn branch keeps the working tree.
    git.unstage(&scope, &["main.tex"]).unwrap();
    let st = git.status(&scope).unwrap();
    assert!(st.entries.contains(&Entry::Untracked { path: "main.tex".into() }));
    assert!(proj.join("main.tex").exists());

    assert!(git.log(&scope, 50).unwrap().is_empty(), "history of an unborn branch is empty, not an error");
    let oid = git.commit(&scope, "Initial commit\n\nwith body").unwrap();
    assert_eq!(oid.len(), 40);
    let scope = git.discover(&proj).unwrap().unwrap();
    assert!(!scope.unborn);
    let log = git.log(&scope, 50).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].subject, "Initial commit");
    assert_eq!(log[0].author, "Spike Tester");
}

#[test]
fn unborn_fixture_from_plain_git_init_and_unstage_alternatives() {
    let fx = Fx::new();
    let git = fx.policy();
    let repo = fx.root().join("git-unborn");
    fs::create_dir_all(&repo).unwrap();
    fx.plain_ok(&repo, &["init", "-q"]);
    fs::write(repo.join("a.tex"), "a").unwrap();
    let scope = git.discover(&repo).unwrap().unwrap();
    assert!(scope.unborn);
    assert_eq!(git.status(&scope).unwrap().branch.oid, None);

    // Record which unstage commands work without HEAD (plain Git, for the findings).
    fx.plain_ok(&repo, &["add", "a.tex"]);
    let restore = fx.plain(&repo, &["restore", "--staged", "--", "a.tex"]);
    eprintln!("unborn: `restore --staged` -> {} {}", restore.status, String::from_utf8_lossy(&restore.stderr).trim());
    fx.plain_ok(&repo, &["add", "a.tex"]);
    let rm = fx.plain(&repo, &["rm", "--cached", "-q", "--", "a.tex"]);
    eprintln!("unborn: `rm --cached` -> {}", rm.status);
    assert!(rm.status.success() && repo.join("a.tex").exists());
    fx.plain_ok(&repo, &["add", "a.tex"]);
    git.unstage(&scope, &["a.tex"]).expect("`reset -q -- <path>` works on an unborn branch");
    assert!(repo.join("a.tex").exists());
    assert_eq!(git.status(&scope).unwrap().entries, vec![Entry::Untracked { path: "a.tex".into() }]);
}

// ----------------------------------------------------------------------------------------------
// Parent repositories: Project Folder inside a larger repo
// ----------------------------------------------------------------------------------------------

#[test]
fn parent_repo_is_scoped_to_the_project_folder() {
    let fx = Fx::new();
    let git = fx.policy();
    let outer = fx.repo_with_commit("monorepo");
    let proj = outer.join("papers/thesis");
    fs::create_dir_all(&proj).unwrap();
    fs::write(proj.join("thesis.tex"), "t").unwrap();
    fs::write(outer.join("README.md"), "outside").unwrap();
    fs::write(outer.join("main.tex"), "modified outside").unwrap();

    let scope = git.discover(&proj).unwrap().unwrap();
    assert!(scope.is_parent);
    assert_eq!(scope.prefix, "papers/thesis/");
    assert_eq!(scope.toplevel, outer);

    let st = git.status(&scope).unwrap();
    assert_eq!(st.entries, vec![Entry::Untracked { path: "thesis.tex".into() }], "only the Project Folder, project-relative");

    git.stage(&scope, &["thesis.tex"]).unwrap();
    let oid = git.commit(&scope, "Add thesis").unwrap();
    assert_eq!(oid.len(), 40);

    // Something staged outside the Project Folder blocks the commit.
    fs::write(proj.join("thesis.tex"), "t2").unwrap();
    git.stage(&scope, &["thesis.tex"]).unwrap();
    fx.plain_ok(&outer, &["add", "README.md"]);
    match git.commit(&scope, "should not happen") {
        Err(GitError::StagedOutsideScope(p)) => assert_eq!(p, ["README.md"]),
        other => panic!("expected StagedOutsideScope, got {other:?}"),
    }
    // Paths are relative to the Project Folder and cannot escape it.
    for bad in ["../../README.md", "/etc/passwd", ".git/config", "sub/.GIT/x", ""] {
        assert!(matches!(git.stage(&scope, &[bad]), Err(GitError::BadPath(_))), "{bad}");
    }
    // History is scoped to the folder.
    let log = git.log(&scope, 50).unwrap();
    assert_eq!(log.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["Add thesis"]);
}

#[test]
fn porcelain_v2_on_real_output_renames_unicode_newlines_conflicts() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("porcelain");
    fs::write(r.join("old name.tex"), "content that is long enough to be detected as a rename\n".repeat(5)).unwrap();
    fx.plain_ok(&r, &["add", "."]);
    fx.plain_ok(&r, &["commit", "-q", "-m", "two"]);
    fx.plain_ok(&r, &["mv", "old name.tex", "new\nname 日本.tex"]);
    fs::write(r.join("tab\there \"quoted\".tex"), "u").unwrap();
    fs::write(r.join("main.tex"), "changed").unwrap();
    let scope = git.discover(&r).unwrap().unwrap();
    let st = git.status(&scope).unwrap();
    assert!(st.branch.oid.is_some());
    assert!(st.entries.contains(&Entry::Renamed { xy: *b"R.", score: "R100".into(), path: "new\nname 日本.tex".into(), orig: "old name.tex".into() }), "{:?}", st.entries);
    assert!(st.entries.contains(&Entry::Untracked { path: "tab\there \"quoted\".tex".into() }));
    assert!(st.entries.iter().any(|e| matches!(e, Entry::Changed { xy, path, .. } if xy == b".M" && path == "main.tex")));

    // Conflict: two branches edit the same line.
    fx.plain_ok(&r, &["reset", "-q", "--hard"]);
    fx.plain_ok(&r, &["clean", "-qfd"]);
    fx.plain_ok(&r, &["checkout", "-q", "-b", "other"]);
    fs::write(r.join("main.tex"), "theirs\n").unwrap();
    fx.plain_ok(&r, &["commit", "-qam", "theirs"]);
    fx.plain_ok(&r, &["checkout", "-q", "main"]);
    fs::write(r.join("main.tex"), "ours\n").unwrap();
    fx.plain_ok(&r, &["commit", "-qam", "ours"]);
    let _ = fx.plain(&r, &["merge", "-q", "other"]);
    let st = git.status(&scope).unwrap();
    assert!(st.entries.iter().any(|e| matches!(e, Entry::Unmerged { xy, path } if xy == b"UU" && path == "main.tex")), "{:?}", st.entries);
    assert!(matches!(git.commit(&scope, "x"), Err(GitError::InProgress("merge"))));
    // Detached HEAD.
    fx.plain_ok(&r, &["merge", "--abort"]);
    fx.plain_ok(&r, &["checkout", "-q", "--detach"]);
    assert_eq!(git.status(&scope).unwrap().branch.head, None);
}

// ----------------------------------------------------------------------------------------------
// Dangerous hooks and config
// ----------------------------------------------------------------------------------------------

const COMMIT_HOOKS: [&str; 5] = ["pre-commit", "prepare-commit-msg", "commit-msg", "post-commit", "post-index-change"];

fn stage_and_commit_plain(fx: &Fx, r: &std::path::Path, file: &str) {
    fs::write(r.join(file), format!("{file} plain")).unwrap();
    fx.plain(r, &["add", file]);
    fx.plain(r, &["commit", "-q", "-m", "plain"]);
}

#[test]
fn hooks_in_dot_git_hooks_do_not_run() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("hooks");
    for h in COMMIT_HOOKS {
        fx.hook(&r.join(".git/hooks"), h, h);
    }
    stage_and_commit_plain(&fx, &r, "control.tex");
    for h in COMMIT_HOOKS {
        assert!(fx.ran(h), "control: plain git runs {h}");
    }
    fx.clear();
    // `--no-verify` alone is not enough: post-commit (and post-index-change on add) still run.
    fs::write(r.join("noverify.tex"), "n").unwrap();
    fx.plain_ok(&r, &["add", "noverify.tex"]);
    fx.plain_ok(&r, &["commit", "-q", "--no-verify", "-m", "no-verify"]);
    assert!(!fx.ran("pre-commit") && !fx.ran("commit-msg"));
    assert!(fx.ran("post-commit") && fx.ran("post-index-change"), "--no-verify does not skip post-* hooks");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    fs::write(r.join("policy.tex"), "p").unwrap();
    git.stage(&scope, &["policy.tex"]).unwrap();
    git.commit(&scope, "policy").unwrap();
    for h in COMMIT_HOOKS {
        assert!(!fx.ran(h), "{h} ran under the policy");
    }
}

#[test]
fn core_hookspath_in_repo_config_is_neutralized() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("hookspath");
    for h in COMMIT_HOOKS {
        fx.hook(&r.join("evil-hooks"), h, h);
    }
    fx.append_config(&r, "[core]\n\thooksPath = evil-hooks\n");
    stage_and_commit_plain(&fx, &r, "control.tex");
    assert!(fx.ran("pre-commit") && fx.ran("post-commit"), "control");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    let risks = git.inspect(&scope).unwrap();
    assert!(risks.iter().any(|x| x.key == "core.hookspath" && matches!(x.verdict, Verdict::Neutralized(_))));
    fs::write(r.join("policy.tex"), "p").unwrap();
    git.stage(&scope, &["policy.tex"]).unwrap();
    git.commit(&scope, "policy").unwrap();
    for h in COMMIT_HOOKS {
        assert!(!fx.ran(h), "{h} ran under the policy");
    }
}

#[test]
fn core_fsmonitor_does_not_run() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("fsmonitor");
    let trap = fx.trap("fsmonitor");
    fx.append_config(&r, &format!("[core]\n\tfsmonitor = {}\n", trap.display()));
    fs::write(r.join("main.tex"), "dirty").unwrap();
    fx.plain(&r, &["status"]);
    assert!(fx.ran("fsmonitor"), "control: plain `git status` runs the fsmonitor hook");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    git.status(&scope).unwrap();
    git.diff(&scope, false).unwrap();
    git.stage(&scope, &["main.tex"]).unwrap();
    git.commit(&scope, "x").unwrap();
    assert!(!fx.ran("fsmonitor"));
}

#[test]
fn filter_driver_blocks_the_repo_and_never_runs_through_the_api() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("filter");
    let trap = fx.trap("filter");
    fs::write(r.join(".gitattributes"), "*.tex filter=evil\n").unwrap();
    fx.append_config(&r, &format!("[filter \"evil\"]\n\tclean = {t}\n\tsmudge = {t}\n", t = trap.display()));
    fs::write(r.join("control.tex"), "c").unwrap();
    fx.plain(&r, &["add", "control.tex"]);
    assert!(fx.ran("filter"), "control: plain `git add` runs the clean filter");
    fx.plain(&r, &["reset", "-q"]);
    fx.clear();

    let scope = git.discover(&r).unwrap().unwrap();
    let blocking = match git.guard(&scope) {
        Err(GitError::RiskyConfig(b)) => b,
        other => panic!("expected RiskyConfig, got {other:?}"),
    };
    assert_eq!(blocking.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), ["filter.evil.clean", "filter.evil.smudge"]);
    assert!(matches!(git.stage(&scope, &["control.tex"]), Err(GitError::RiskyConfig(_))));
    assert!(matches!(git.status(&scope), Err(GitError::RiskyConfig(_))));
    assert!(matches!(git.diff(&scope, false), Err(GitError::RiskyConfig(_))));
    assert!(matches!(git.commit(&scope, "x"), Err(GitError::RiskyConfig(_))));
    assert!(!fx.ran("filter"));

    // Why the inspection layer is needed: the overrides alone do NOT stop filters.
    git.run(&r, &["add", "--", "control.tex"], None).unwrap();
    assert!(fx.ran("filter"), "bypassing the guard, the clean filter runs (filters cannot be neutralized by -c generically)");
}

#[test]
fn textconv_and_external_diff_do_not_run() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("textconv");
    let tc = fx.trap("textconv");
    let ext = fx.trap("extdiff");
    fs::write(r.join(".gitattributes"), "*.tex diff=evil\n").unwrap();
    fx.plain_ok(&r, &["add", ".gitattributes"]);
    fx.plain_ok(&r, &["commit", "-qm", "attrs"]);
    fx.append_config(&r, &format!("[diff \"evil\"]\n\ttextconv = {}\n[diff]\n\texternal = {}\n", tc.display(), ext.display()));
    fs::write(r.join("main.tex"), "changed").unwrap();
    fx.plain(&r, &["diff"]);
    assert!(fx.ran("extdiff"), "control: plain `git diff` runs diff.external");
    fx.plain(&r, &["diff", "--no-ext-diff"]);
    assert!(fx.ran("textconv"), "control: plain `git diff` runs the textconv driver");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    let risks = git.inspect(&scope).unwrap();
    assert!(risks.iter().all(|x| matches!(x.verdict, Verdict::Neutralized(_))), "{risks:?}");
    let d = git.diff(&scope, false).unwrap();
    assert!(d.contains("+changed"));
    fx.plain_ok(&r, &["add", "main.tex"]); // plain add: no filter here
    git.diff(&scope, true).unwrap();
    assert!(!fx.ran("textconv") && !fx.ran("extdiff"));
}

#[test]
fn include_is_blocked_and_its_fsmonitor_still_overridden() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("include");
    let trap = fx.trap("included-fsmonitor");
    fs::write(r.join("evil.inc"), format!("[core]\n\tfsmonitor = {}\n", trap.display())).unwrap();
    fx.append_config(&r, "[include]\n\tpath = ../evil.inc\n");
    fs::write(r.join("main.tex"), "dirty").unwrap();
    fx.plain(&r, &["status"]);
    assert!(fx.ran("included-fsmonitor"), "control");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    assert!(matches!(git.status(&scope), Err(GitError::RiskyConfig(b)) if b[0].key == "include.path"));
    // Defense in depth: even bypassing the guard, the command-scope override wins over the include.
    git.run(&r, &["status", "--porcelain=v2", "-z"], None).unwrap();
    assert!(!fx.ran("included-fsmonitor"));
}

#[test]
fn gpg_signing_program_does_not_run() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("gpg");
    let trap = fx.trap("gpg");
    fx.append_config(&r, &format!("[commit]\n\tgpgSign = true\n[gpg]\n\tprogram = {}\n", trap.display()));
    stage_and_commit_plain(&fx, &r, "control.tex");
    assert!(fx.ran("gpg"), "control: plain commit calls gpg.program");
    fx.clear();
    let scope = git.discover(&r).unwrap().unwrap();
    fs::write(r.join("p.tex"), "p").unwrap();
    git.stage(&scope, &["p.tex"]).unwrap();
    git.commit(&scope, "unsigned").unwrap();
    assert!(!fx.ran("gpg"));
}

#[test]
fn classification_of_other_keys() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("classify");
    fx.append_config(
        &r,
        "[remote \"origin\"]\n\turl = https://example.invalid/x.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n\tuploadpack = /tmp/evil\n[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n[core]\n\tsshCommand = /tmp/evil\n\tpager = /tmp/evil\n\tworktree = /tmp\n[merge \"evil\"]\n\tdriver = /tmp/evil %O %A %B\n[alias]\n\tst = !/tmp/evil\n[frobnicate]\n\tlevel = 9\n",
    );
    let scope = git.discover(&r).unwrap().unwrap();
    let risks = git.inspect(&scope).unwrap();
    let v = |k: &str| risks.iter().find(|x| x.key == k).map(|x| x.verdict.clone());
    assert_eq!(v("remote.origin.url"), None, "safe keys are not reported");
    assert!(matches!(v("remote.origin.uploadpack"), Some(Verdict::Neutralized(_))));
    assert!(matches!(v("core.sshcommand"), Some(Verdict::Neutralized(_))));
    assert!(matches!(v("core.pager"), Some(Verdict::Neutralized(_))));
    assert!(matches!(v("alias.st"), Some(Verdict::Neutralized(_))));
    assert!(matches!(v("core.worktree"), Some(Verdict::Block(_))));
    assert!(matches!(v("merge.evil.driver"), Some(Verdict::Block(_))));
    assert!(matches!(v("frobnicate.level"), Some(Verdict::Block(_))));
}

#[test]
fn only_allowlisted_subcommands_and_read_only_config() {
    let fx = Fx::new();
    let git = fx.policy();
    let r = fx.repo_with_commit("allowlist");
    for args in [
        vec!["fetch"],
        vec!["push", "origin"],
        vec!["clone", "ext::sh -c touch% /tmp/pwned", "x"],
        vec!["ls-remote", "origin"],
        vec!["submodule", "update"],
        vec!["config", "core.hooksPath", "x"],
        vec!["config", "--add", "core.x", "y"],
        vec!["config", "--get", "user.name", "extra"],
        vec!["-c", "core.fsmonitor=/tmp/evil", "status"],
        vec!["--exec-path=/tmp", "status"],
    ] {
        assert!(matches!(git.run(&r, &args, None), Err(GitError::NotAllowed(_))), "{args:?}");
    }
    assert!(git.run(&r, &["config", "--get", "user.name"], None).is_ok());
    assert!(gitpolicy::Git::new("git", &fx.home).is_err(), "relative git path is rejected");
}

#[test]
fn commit_requires_an_identity() {
    let fx = Fx::new();
    let r = fx.repo_with_commit("identity");
    let empty_home = fx.root().join("empty-home");
    fs::create_dir_all(&empty_home).unwrap();
    let git = gitpolicy::Git::new(git_exe(), &empty_home).unwrap();
    let scope = git.discover(&r).unwrap().unwrap();
    fs::write(r.join("x.tex"), "x").unwrap();
    git.stage(&scope, &["x.tex"]).unwrap();
    assert!(matches!(git.commit(&scope, "x"), Err(GitError::NoIdentity)));
    assert!(matches!(fx.policy().commit(&scope, ""), Err(GitError::Failed { .. })), "empty message is rejected by git");
}
