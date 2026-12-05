//! Trust model (ADR-0011, ADR-0015) as a pure state machine.
//! Trust gates only execution: Build (latexmk/TeX) and Git. TexLab always
//! runs restricted; without Trust it also gets an empty PATH.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Trust {
    Untrusted,
    Trusted { restricted_shell_escape: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// "Open folder": a new Project, never trusted by default.
    OpenedFolder,
    /// Created by the app from its template: the user authored it here.
    CreatedFromTemplate,
    /// Explicit user grant.
    Grant,
    /// Explicit revoke.
    Revoke,
    /// "Locate" a moved Project Folder: same Project, Trust reset (the folder may be different content).
    Located,
    /// Restricted shell-escape: needs Trust and a second confirmation.
    EnableRestrictedShellEscape { confirmed: bool },
    DisableRestrictedShellEscape,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    NeedsTrust,
    NeedsConfirmation,
}

pub fn apply(t: Trust, e: Event) -> Result<Trust, Denied> {
    use Event::*;
    Ok(match (t, e) {
        (_, OpenedFolder | Located | Revoke) => Trust::Untrusted,
        (_, CreatedFromTemplate) => Trust::Trusted { restricted_shell_escape: false },
        (Trust::Untrusted, Grant) => Trust::Trusted { restricted_shell_escape: false },
        (t @ Trust::Trusted { .. }, Grant) => t,
        (Trust::Untrusted, EnableRestrictedShellEscape { .. }) => return Err(Denied::NeedsTrust),
        (Trust::Trusted { .. }, EnableRestrictedShellEscape { confirmed: false }) => return Err(Denied::NeedsConfirmation),
        (Trust::Trusted { .. }, EnableRestrictedShellEscape { confirmed: true }) => Trust::Trusted { restricted_shell_escape: true },
        (Trust::Trusted { .. }, DisableRestrictedShellEscape) => Trust::Trusted { restricted_shell_escape: false },
        (Trust::Untrusted, DisableRestrictedShellEscape) => Trust::Untrusted,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShellEscape {
    Off,
    Restricted,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub build: bool,
    pub git: bool,
    pub shell_escape: Option<ShellEscape>,
    /// TexLab always starts; this is only whether it gets the distribution on PATH.
    pub texlab_path: bool,
}

pub fn capabilities(t: Trust) -> Capabilities {
    match t {
        Trust::Untrusted => Capabilities { build: false, git: false, shell_escape: None, texlab_path: false },
        Trust::Trusted { restricted_shell_escape } => Capabilities {
            build: true,
            git: true,
            shell_escape: Some(if restricted_shell_escape { ShellEscape::Restricted } else { ShellEscape::Off }),
            texlab_path: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Event::*;

    #[test]
    fn transitions() {
        let u = Trust::Untrusted;
        assert_eq!(capabilities(u), Capabilities { build: false, git: false, shell_escape: None, texlab_path: false });
        assert_eq!(apply(u, EnableRestrictedShellEscape { confirmed: true }), Err(Denied::NeedsTrust));
        let t = apply(u, Grant).unwrap();
        assert_eq!(capabilities(t).shell_escape, Some(ShellEscape::Off));
        assert_eq!(apply(t, EnableRestrictedShellEscape { confirmed: false }), Err(Denied::NeedsConfirmation));
        let r = apply(t, EnableRestrictedShellEscape { confirmed: true }).unwrap();
        assert_eq!(capabilities(r).shell_escape, Some(ShellEscape::Restricted));
        assert_eq!(apply(r, Located).unwrap(), Trust::Untrusted, "Locate resets Trust, including shell-escape");
        assert_eq!(apply(r, Revoke).unwrap(), Trust::Untrusted);
        assert_eq!(apply(u, CreatedFromTemplate).unwrap(), Trust::Trusted { restricted_shell_escape: false }, "template Projects start trusted, never with shell-escape");
        assert_eq!(apply(r, OpenedFolder).unwrap(), Trust::Untrusted);
    }
}
