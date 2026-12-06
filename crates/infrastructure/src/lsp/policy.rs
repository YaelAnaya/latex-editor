//! Restricted-mode policy (ADR-0011): method allowlist and Project Folder confinement.

use std::path::{Component, Path, PathBuf};
use url::Url;

/// Client → server methods the UI may use. Everything else is rejected.
/// Lifecycle (`initialize`, `initialized`, `shutdown`, `exit`) is owned by the bridge.
pub const CLIENT_METHODS: &[&str] = &[
    "textDocument/didOpen",
    "textDocument/didChange",
    "textDocument/didSave",
    "textDocument/didClose",
    "textDocument/completion",
    "completionItem/resolve",
    "textDocument/hover",
    "textDocument/definition",
    "textDocument/references",
    "textDocument/documentSymbol",
    "$/cancelRequest",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    Method(String),
    NotFileUri(String),
    OutsideRoot(String),
    BadUri(String),
}

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Denied::Method(m) => write!(f, "method not allowed: {m}"),
            Denied::NotFileUri(u) => write!(f, "only file: URIs are allowed: {u}"),
            Denied::OutsideRoot(u) => write!(f, "URI outside the Project Folder: {u}"),
            Denied::BadUri(u) => write!(f, "invalid URI: {u}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Policy {
    root: PathBuf,
}

impl Policy {
    pub fn new(root: &Path) -> std::io::Result<Self> {
        Ok(Self {
            root: root.canonicalize()?,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn root_uri(&self) -> Url {
        Url::from_directory_path(&self.root).expect("canonical root is absolute")
    }

    pub fn check_method(&self, method: &str) -> Result<(), Denied> {
        if CLIENT_METHODS.contains(&method) {
            Ok(())
        } else {
            Err(Denied::Method(method.to_owned()))
        }
    }

    /// Accepts `file:` URIs whose resolved path stays inside the Project Folder,
    /// following symlinks of every existing ancestor.
    pub fn check_uri(&self, uri: &str) -> Result<PathBuf, Denied> {
        let url = Url::parse(uri).map_err(|_| Denied::BadUri(uri.to_owned()))?;
        if url.scheme() != "file" {
            return Err(Denied::NotFileUri(uri.to_owned()));
        }
        let path = url
            .to_file_path()
            .map_err(|_| Denied::BadUri(uri.to_owned()))?;
        let resolved = resolve(&lexical_normalize(&path));
        if resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(Denied::OutsideRoot(uri.to_owned()))
        }
    }

    pub fn is_inside(&self, uri: &str) -> bool {
        self.check_uri(uri).is_ok()
    }
}

fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Canonicalizes the longest existing ancestor (resolving symlinks) and
/// re-appends the not-yet-existing remainder.
fn resolve(p: &Path) -> PathBuf {
    let mut existing = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = existing.canonicalize() {
            let mut out = c;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (
            existing.file_name().map(|s| s.to_owned()),
            existing.parent().map(Path::to_path_buf),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confinement() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        std::fs::create_dir_all(root.join("chapters")).unwrap();
        std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
        let p = Policy::new(&root).unwrap();
        let uri = |path: &Path| Url::from_file_path(path).unwrap().to_string();

        assert!(p.check_uri(&uri(&root.join("main.tex"))).is_ok());
        assert!(
            p.check_uri(&uri(&root.join("chapters/new.tex"))).is_ok(),
            "not-yet-existing file inside"
        );
        assert!(matches!(
            p.check_uri(&uri(&tmp.path().join("outside/x.tex"))),
            Err(Denied::OutsideRoot(_))
        ));
        assert!(matches!(
            p.check_uri(&format!("{}chapters/../../outside/x.tex", p.root_uri())),
            Err(Denied::OutsideRoot(_))
        ));
        assert!(matches!(
            p.check_uri("untitled:Untitled-1"),
            Err(Denied::NotFileUri(_))
        ));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tmp.path().join("outside"), root.join("link")).unwrap();
            assert!(
                matches!(
                    p.check_uri(&uri(&root.join("link/x.tex"))),
                    Err(Denied::OutsideRoot(_))
                ),
                "symlink escape"
            );
        }
        assert!(p.check_method("textDocument/completion").is_ok());
        for m in [
            "workspace/executeCommand",
            "textDocument/build",
            "textDocument/forwardSearch",
            "textDocument/formatting",
        ] {
            assert_eq!(p.check_method(m), Err(Denied::Method(m.into())));
        }
    }
}
