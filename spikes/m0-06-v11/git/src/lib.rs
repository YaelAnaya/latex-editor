//! Git CLI runner with a validated policy (M0-06 spike, throwaway). TRD §8, ADR-08.
//!
//! Layers, all applied on every invocation:
//! 1. **Process**: absolute Git path, cleared environment (only a fixed allowlist is set:
//!    `GIT_CONFIG_NOSYSTEM`, no `GIT_DIR`/`GIT_CONFIG_PARAMETERS`/`GIT_SSH_COMMAND`/`DYLD_*`
//!    inheritance), stdin closed, no pager.
//! 2. **Overrides**: `-c` settings at command scope, which beats every config file
//!    (`core.hooksPath=/dev/null`, `core.fsmonitor=false`, `protocol.allow=never`, …).
//!    Git forwards them to child Git processes through `GIT_CONFIG_PARAMETERS`.
//! 3. **Flags**: `--no-ext-diff --no-textconv` on diff, `--no-verify --no-gpg-sign` on commit,
//!    `--ignore-submodules=all` on status, `--template=` on init, literal pathspecs.
//! 4. **Inspection**: repository-scoped config (local/worktree) is classified before any
//!    operation. Keys that could run code and cannot be neutralized by layers 2–3 (filters,
//!    includes, merge drivers, `core.worktree`, unknown keys) block the operation.
//! 5. **Allowlist**: only `status diff add reset rm commit log init rev-parse config(read)`.
//!    No remote operations exist in this API.

pub mod porcelain;

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Command-scope overrides, applied to every invocation (highest precedence in Git).
pub const OVERRIDES: &[(&str, &str)] = &[
    // Hooks: a path that cannot contain files. `--no-verify` alone does not skip post-commit.
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("core.pager", "cat"),
    ("core.editor", "false"),
    ("sequence.editor", "false"),
    ("core.askPass", ""),
    ("credential.helper", ""),
    ("diff.external", ""),
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("protocol.allow", "never"),
    ("submodule.recurse", "false"),
    ("gc.auto", "0"),
    ("maintenance.auto", "false"),
];

const ALLOWED_SUBCOMMANDS: &[&str] = &["status", "diff", "add", "reset", "rm", "commit", "log", "init", "rev-parse", "config"];
const CONFIG_READ_FLAGS: &[&str] = &["--list", "--get", "--show-scope", "--show-origin", "--no-includes", "-z", "--null", "--local", "--worktree", "--global"];

#[derive(Debug)]
pub enum GitError {
    NotAbsolute(PathBuf),
    Spawn(std::io::Error),
    Failed { args: Vec<String>, code: Option<i32>, stderr: String },
    NotARepo,
    NotAllowed(String),
    BadPath(String),
    RiskyConfig(Vec<Risk>),
    StagedOutsideScope(Vec<String>),
    NoIdentity,
    NothingStaged,
    Conflicts,
    InProgress(&'static str),
    Parse(String),
}

impl From<porcelain::ParseError> for GitError {
    fn from(e: porcelain::ParseError) -> Self {
        GitError::Parse(e.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Plain data.
    Safe,
    /// Could run code, but every operation we run overrides or bypasses it.
    Neutralized(&'static str),
    /// Could run code (or escape the scope) in an operation we run: block.
    Block(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Risk {
    pub scope: String,
    pub key: String,
    pub value: String,
    pub verdict: Verdict,
}

/// Classifies one repository-scoped config key (lower-cased by the caller, subsection kept).
pub fn classify(key: &str, value: &str) -> Verdict {
    let parts: Vec<&str> = key.split('.').collect();
    let (section, last) = (parts[0], *parts.last().unwrap_or(&""));
    let three = parts.len() >= 3;
    const SAFE: &[&str] = &[
        "core.repositoryformatversion",
        "core.filemode",
        "core.logallrefupdates",
        "core.ignorecase",
        "core.precomposeunicode",
        "core.symlinks",
        "core.autocrlf",
        "core.eol",
        "core.safecrlf",
        "core.quotepath",
        "core.checkstat",
        "core.trustctime",
        "core.longpaths",
        "core.abbrev",
        "core.compression",
        "core.excludesfile",
        "core.attributesfile",
        "core.commentchar",
        "user.name",
        "user.email",
        "user.signingkey",
        "init.defaultbranch",
        "pull.rebase",
        "push.default",
        "merge.conflictstyle",
        "diff.algorithm",
        "diff.renames",
        "status.showuntrackedfiles",
        "extensions.objectformat",
        "extensions.refstorage",
        "extensions.worktreeconfig",
    ];
    if SAFE.contains(&key) {
        return Verdict::Safe;
    }
    match (section, three, last) {
        ("core", false, "bare") => {
            if value == "false" {
                Verdict::Safe
            } else {
                Verdict::Block("bare repository")
            }
        }
        ("remote", true, "url" | "fetch" | "pushurl" | "push" | "tagopt" | "prune" | "mirror") => Verdict::Safe,
        ("branch", true, "remote" | "merge" | "rebase" | "pushremote" | "description") => Verdict::Safe,
        ("submodule", true, "url" | "path" | "active" | "branch") => Verdict::Safe,
        ("color" | "i18n" | "lfs", _, _) => Verdict::Safe,
        ("core", false, "hookspath") => Verdict::Neutralized("core.hooksPath=/dev/null override"),
        ("core", false, "fsmonitor") => Verdict::Neutralized("core.fsmonitor=false override"),
        ("core", false, "pager") | ("pager", _, _) => Verdict::Neutralized("--no-pager"),
        ("core", false, "editor") | ("sequence", false, "editor") => Verdict::Neutralized("editor overridden; commit uses -F -"),
        ("core", false, "askpass") | ("credential", _, _) => Verdict::Neutralized("credential/askpass cleared; no remote operations"),
        ("core", false, "sshcommand") | ("protocol", _, _) | ("url", _, _) | ("http", _, _) => Verdict::Neutralized("protocol.allow=never; no remote operations"),
        ("remote", true, "uploadpack" | "receivepack" | "proxy" | "vcs") => Verdict::Neutralized("no remote operations"),
        ("commit" | "tag", false, "gpgsign") | ("gpg", _, _) => Verdict::Neutralized("signing disabled (gpgSign=false, --no-gpg-sign)"),
        ("diff", false, "external") => Verdict::Neutralized("--no-ext-diff"),
        ("diff", true, "textconv" | "command" | "cachetextconv" | "binary" | "xfuncname" | "funcname" | "wordregex") => {
            Verdict::Neutralized("--no-textconv --no-ext-diff on every diff")
        }
        ("gc" | "maintenance", _, _) => Verdict::Neutralized("gc.auto=0, maintenance.auto=false"),
        ("alias", _, _) => Verdict::Neutralized("aliases cannot shadow the built-in commands we run"),
        ("filter", _, _) => Verdict::Block("filter driver (clean/smudge/process) runs on add/status/checkout"),
        ("merge", true, _) => Verdict::Block("custom merge driver"),
        ("include" | "includeif", _, _) => Verdict::Block("include pulls in config we cannot see"),
        ("core", false, "worktree") => Verdict::Block("core.worktree moves the working tree outside the Project"),
        ("core", false, "gitproxy" | "alternaterefscommand" | "sshcommandfallback") => Verdict::Block("external command"),
        _ => Verdict::Block("unknown key (not on the allowlist)"),
    }
}

/// Where Git operates for a Project Folder.
#[derive(Debug, Clone)]
pub struct Scope {
    pub project: PathBuf,
    pub toplevel: PathBuf,
    /// Project Folder relative to the toplevel, with a trailing `/` (empty when equal).
    pub prefix: String,
    pub git_dir: PathBuf,
    /// The repository root is an ancestor of the Project Folder.
    pub is_parent: bool,
    /// No commits yet.
    pub unborn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub oid: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
}

pub struct Git {
    exe: PathBuf,
    home: PathBuf,
}

/// Rejects absolute paths, `..`, empty paths and anything inside `.git` (any case).
pub fn validate_rel_path(p: &str) -> Result<(), GitError> {
    let bad = || GitError::BadPath(p.to_string());
    if p.is_empty() || p.contains('\0') {
        return Err(bad());
    }
    let path = Path::new(p);
    for c in path.components() {
        match c {
            Component::Normal(s) => {
                if s.to_string_lossy().eq_ignore_ascii_case(".git") {
                    return Err(bad());
                }
            }
            _ => return Err(bad()), // RootDir, Prefix, ParentDir, CurDir
        }
    }
    Ok(())
}

impl Git {
    /// `exe` must be an absolute path (TRD §8: Git CLI detected by absolute path).
    /// `home` is where the user's global config lives (trusted, but still overridden).
    pub fn new(exe: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Result<Self, GitError> {
        let exe = exe.into();
        if !exe.is_absolute() || !exe.is_file() {
            return Err(GitError::NotAbsolute(exe));
        }
        Ok(Git { exe, home: home.into() })
    }

    /// A Git command with the policy's environment, overrides and global flags.
    pub fn command(&self, cwd: &Path) -> Command {
        let mut c = Command::new(&self.exe);
        c.current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_PROTOCOL_FROM_USER", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .stdin(Stdio::null())
            .arg("--no-pager");
        for (k, v) in OVERRIDES {
            c.arg("-c").arg(format!("{k}={v}"));
        }
        c
    }

    /// Runs an allowlisted subcommand. Public so tests can bypass the higher-level guards and
    /// show that layers 1–3 alone already stop the traps.
    pub fn run<S: AsRef<OsStr>>(&self, cwd: &Path, args: &[S], stdin: Option<&[u8]>) -> Result<Output, GitError> {
        let strs: Vec<String> = args.iter().map(|a| a.as_ref().to_string_lossy().into_owned()).collect();
        let sub = strs.first().map(String::as_str).unwrap_or("");
        if !ALLOWED_SUBCOMMANDS.contains(&sub) {
            return Err(GitError::NotAllowed(sub.to_string()));
        }
        if sub == "config" {
            // Read-only: known flags, plus one key name when `--get` is present.
            let rest = &strs[1..];
            let get = rest.iter().any(|a| a == "--get");
            let names = rest.iter().filter(|a| !a.starts_with('-')).count();
            let flags_ok = rest.iter().all(|a| !a.starts_with('-') || CONFIG_READ_FLAGS.contains(&a.as_str()));
            if !flags_ok || names > usize::from(get) {
                return Err(GitError::NotAllowed(format!("config {}", rest.join(" "))));
            }
        }
        let mut cmd = self.command(cwd);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(GitError::Spawn)?;
        if let Some(data) = stdin {
            child.stdin.take().unwrap().write_all(data).map_err(GitError::Spawn)?;
        }
        let out = child.wait_with_output().map_err(GitError::Spawn)?;
        if out.status.success() {
            Ok(out)
        } else {
            Err(GitError::Failed { args: strs, code: out.status.code(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
        }
    }

    fn stdout(&self, cwd: &Path, args: &[&str]) -> Result<String, GitError> {
        Ok(String::from_utf8_lossy(&self.run(cwd, args, None)?.stdout).into_owned())
    }

    /// Finds the repository for a Project Folder (in it or in an ancestor). `None` if none.
    pub fn discover(&self, project: &Path) -> Result<Option<Scope>, GitError> {
        let project = project.canonicalize().map_err(GitError::Spawn)?;
        let out = match self.run(&project, &["rev-parse", "--show-toplevel", "--show-prefix", "--absolute-git-dir"], None) {
            Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
            Err(GitError::Failed { stderr, .. }) if stderr.contains("not a git repository") => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut lines = out.split('\n');
        let toplevel = PathBuf::from(lines.next().unwrap_or_default());
        let prefix = lines.next().unwrap_or_default().to_string();
        let git_dir = PathBuf::from(lines.next().unwrap_or_default());
        let unborn = self.run(&project, &["rev-parse", "-q", "--verify", "HEAD"], None).is_err();
        Ok(Some(Scope { is_parent: !prefix.is_empty(), project, toplevel, prefix, git_dir, unborn }))
    }

    /// `git init` in the Project Folder, only after the user confirmed. No template (no sample hooks).
    pub fn init(&self, project: &Path, branch: &str) -> Result<Scope, GitError> {
        if branch.is_empty() || !branch.chars().all(|c| c.is_ascii_alphanumeric() || "-_/.".contains(c)) || branch.starts_with(['-', '/', '.']) || branch.contains("..") {
            return Err(GitError::BadPath(branch.to_string()));
        }
        self.run(project, &["init", "-q", "--template=", &format!("--initial-branch={branch}")], None)?;
        self.discover(project)?.ok_or(GitError::NotARepo)
    }

    /// Repository-scoped config entries that are not plain data.
    pub fn inspect(&self, scope: &Scope) -> Result<Vec<Risk>, GitError> {
        let out = self.run(&scope.project, &["config", "--list", "--show-scope", "--no-includes", "-z"], None)?;
        let mut risks = Vec::new();
        // With `-z --show-scope` the stream is `scope\0key\nvalue\0` (a boolean key has no `\n`).
        let toks: Vec<String> = out.stdout.split(|&b| b == 0).map(|t| String::from_utf8_lossy(t).into_owned()).collect();
        for pair in toks.chunks(2) {
            let [scope_name, rest] = pair else { continue };
            if scope_name != "local" && scope_name != "worktree" {
                continue; // command = our overrides; global = the user's own file (trusted)
            }
            let (key, value) = rest.split_once('\n').unwrap_or((rest.as_str(), "true"));
            let key = key.to_lowercase();
            let verdict = classify(&key, value);
            if verdict != Verdict::Safe {
                risks.push(Risk { scope: scope_name.clone(), key, value: value.into(), verdict });
            }
        }
        Ok(risks)
    }

    /// Blocks when the repo config has a key we cannot neutralize.
    pub fn guard(&self, scope: &Scope) -> Result<Vec<Risk>, GitError> {
        let risks = self.inspect(scope)?;
        let blocking: Vec<Risk> = risks.iter().filter(|r| matches!(r.verdict, Verdict::Block(_))).cloned().collect();
        if blocking.is_empty() {
            Ok(risks)
        } else {
            Err(GitError::RiskyConfig(blocking))
        }
    }

    fn to_project_relative(scope: &Scope, p: &str) -> Option<String> {
        p.strip_prefix(scope.prefix.as_str()).map(str::to_string)
    }

    /// Status scoped to the Project Folder, paths relative to it.
    pub fn status(&self, scope: &Scope) -> Result<porcelain::Status, GitError> {
        self.guard(scope)?;
        let out = self.run(
            &scope.project,
            &["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--ignore-submodules=all", "--", "."],
            None,
        )?;
        let mut st = porcelain::parse(&out.stdout)?;
        // Porcelain paths are relative to the repository root: re-base them on the Project Folder.
        st.entries = st
            .entries
            .into_iter()
            .filter_map(|e| {
                use porcelain::Entry::*;
                Some(match e {
                    Changed { xy, sub, path } => Changed { xy, sub, path: Self::to_project_relative(scope, &path)? },
                    Renamed { xy, score, path, orig } => Renamed { xy, score, path: Self::to_project_relative(scope, &path)?, orig: Self::to_project_relative(scope, &orig).unwrap_or(orig) },
                    Unmerged { xy, path } => Unmerged { xy, path: Self::to_project_relative(scope, &path)? },
                    Untracked { path } => Untracked { path: Self::to_project_relative(scope, &path)? },
                    Ignored { path } => Ignored { path: Self::to_project_relative(scope, &path)? },
                })
            })
            .collect();
        Ok(st)
    }

    /// Unstaged (`staged=false`) or staged diff of the Project Folder; never external diff/textconv.
    pub fn diff(&self, scope: &Scope, staged: bool) -> Result<String, GitError> {
        self.guard(scope)?;
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", "."]);
        self.stdout(&scope.project, &args)
    }

    pub fn stage(&self, scope: &Scope, paths: &[&str]) -> Result<(), GitError> {
        self.guard(scope)?;
        for p in paths {
            validate_rel_path(p)?;
        }
        let mut args = vec!["add", "--"];
        args.extend(paths);
        self.run(&scope.project, &args, None).map(|_| ())
    }

    /// Unstage without touching the working tree. `git reset -- <paths>` works on an unborn
    /// branch too (see tests); `restore --staged` does not.
    pub fn unstage(&self, scope: &Scope, paths: &[&str]) -> Result<(), GitError> {
        self.guard(scope)?;
        for p in paths {
            validate_rel_path(p)?;
        }
        let mut args = vec!["reset", "-q", "--"];
        args.extend(paths);
        self.run(&scope.project, &args, None).map(|_| ())
    }

    /// Commits the index. Preconditions per TRD §8: identity, nothing staged outside the
    /// Project Folder, no conflicts or merge/rebase/cherry-pick/revert in progress.
    pub fn commit(&self, scope: &Scope, message: &str) -> Result<String, GitError> {
        self.guard(scope)?;
        for (f, what) in [
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
        ] {
            if scope.git_dir.join(f).exists() {
                return Err(GitError::InProgress(what));
            }
        }
        let name = self.run(&scope.project, &["config", "--get", "user.name"], None).ok();
        let email = self.run(&scope.project, &["config", "--get", "user.email"], None).ok();
        if name.is_none_or(|o| o.stdout.trim_ascii().is_empty()) || email.is_none_or(|o| o.stdout.trim_ascii().is_empty()) {
            return Err(GitError::NoIdentity);
        }
        // Whole-repository index, not just the Project Folder.
        let all = porcelain::parse(&self.run(&scope.toplevel, &["status", "--porcelain=v2", "-z", "--untracked-files=no", "--ignore-submodules=all"], None)?.stdout)?;
        if all.entries.iter().any(|e| matches!(e, porcelain::Entry::Unmerged { .. })) {
            return Err(GitError::Conflicts);
        }
        let staged: Vec<&porcelain::Entry> = all.entries.iter().filter(|e| e.is_staged()).collect();
        let outside: Vec<String> = staged.iter().filter(|e| !e.path().starts_with(scope.prefix.as_str())).map(|e| e.path().to_string()).collect();
        if !outside.is_empty() {
            return Err(GitError::StagedOutsideScope(outside));
        }
        if staged.is_empty() {
            return Err(GitError::NothingStaged);
        }
        self.run(&scope.project, &["commit", "-q", "--no-verify", "--no-gpg-sign", "--cleanup=strip", "-F", "-"], Some(message.as_bytes()))?;
        Ok(self.stdout(&scope.project, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Last commits touching the Project Folder (max 50). Empty on an unborn branch.
    pub fn log(&self, scope: &Scope, max: usize) -> Result<Vec<Commit>, GitError> {
        self.guard(scope)?;
        if self.run(&scope.project, &["rev-parse", "-q", "--verify", "HEAD"], None).is_err() {
            return Ok(Vec::new());
        }
        let n = format!("-n{}", max.min(50));
        let out = self.run(&scope.project, &["log", &n, "-z", "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%s", "--", "."], None)?;
        out.stdout
            .split(|&b| b == 0)
            .filter(|r| !r.is_empty())
            .map(|r| {
                let s = String::from_utf8_lossy(r);
                let f: Vec<&str> = s.split('\x1f').collect();
                if f.len() != 5 {
                    return Err(GitError::Parse(format!("bad log record {s:?}")));
                }
                Ok(Commit { oid: f[0].into(), author: f[1].into(), email: f[2].into(), time: f[3].parse().unwrap_or(0), subject: f[4].into() })
            })
            .collect()
    }
}
