//! Fixtures for the Git policy tests. Every repository is created at test time in a temp dir
//! (a nested `.git` cannot be committed, so the `git-unborn` fixture is built with `git init`).
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn git_exe() -> PathBuf {
    ["/opt/homebrew/bin/git", "/usr/local/bin/git", "/usr/bin/git"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .expect("git not found")
}

pub struct Fx {
    pub tmp: tempfile::TempDir,
    pub home: PathBuf,
    pub markers: PathBuf,
}

impl Fx {
    /// A HOME with an identity in its global config (the user's trusted file).
    pub fn new() -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        let markers = root.join("markers");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&markers).unwrap();
        fs::write(home.join(".gitconfig"), "[user]\n\tname = Spike Tester\n\temail = spike@example.invalid\n[init]\n\tdefaultBranch = main\n").unwrap();
        Fx { tmp, home, markers }
    }

    pub fn root(&self) -> PathBuf {
        self.tmp.path().canonicalize().unwrap()
    }

    pub fn policy(&self) -> gitpolicy::Git {
        gitpolicy::Git::new(git_exe(), &self.home).unwrap()
    }

    /// Plain Git as a user would run it (same HOME, no policy): the control for every trap.
    pub fn plain(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(git_exe())
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    }

    pub fn plain_ok(&self, cwd: &Path, args: &[&str]) -> Output {
        let o = self.plain(cwd, args);
        assert!(o.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&o.stderr));
        o
    }

    /// An executable script that records that it ran. For filters it passes stdin through.
    pub fn trap(&self, name: &str) -> PathBuf {
        let p = self.markers.join(format!("{name}.sh"));
        let marker = self.markers.join(format!("{name}.ran"));
        fs::write(&p, format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\nexit 0\n", marker.display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// A hook script in `dir` named `hook` that records its run as `<tag>.ran`.
    pub fn hook(&self, dir: &Path, hook: &str, tag: &str) {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(hook);
        let marker = self.markers.join(format!("{tag}.ran"));
        fs::write(&p, format!("#!/bin/sh\necho \"{hook}\" >> '{}'\nexit 0\n", marker.display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn ran(&self, name: &str) -> bool {
        self.markers.join(format!("{name}.ran")).exists()
    }

    pub fn clear(&self) {
        for e in fs::read_dir(&self.markers).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "ran") {
                fs::remove_file(p).unwrap();
            }
        }
    }

    /// A repository with one commit at `<root>/<name>`.
    pub fn repo_with_commit(&self, name: &str) -> PathBuf {
        let r = self.root().join(name);
        fs::create_dir_all(&r).unwrap();
        self.plain_ok(&r, &["init", "-q", "-b", "main"]);
        fs::write(r.join("main.tex"), "\\documentclass{article}\n").unwrap();
        self.plain_ok(&r, &["add", "main.tex"]);
        self.plain_ok(&r, &["commit", "-q", "-m", "initial"]);
        r
    }

    pub fn append_config(&self, repo: &Path, text: &str) {
        let p = repo.join(".git/config");
        let mut s = fs::read_to_string(&p).unwrap();
        s.push_str(text);
        fs::write(p, s).unwrap();
    }
}
