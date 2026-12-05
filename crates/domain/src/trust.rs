//! Trust model (ADR-0011, ADR-0015). Trust gates only execution: Build
//! (latexmk/TeX) and Git. TexLab always runs restricted; without Trust it also
//! gets an empty PATH. Validated as a state machine in M0-05.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Untrusted,
    Trusted { restricted_shell_escape: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustEvent {
    /// "Open folder": a new Project, never trusted by default.
    OpenedFolder,
    /// Created by the app from its template.
    CreatedFromTemplate,
    Grant,
    Revoke,
    /// "Locate" a moved Project Folder: same Project, Trust reset.
    Located,
    /// Restricted shell-escape needs Trust and a second confirmation.
    EnableRestrictedShellEscape {
        confirmed: bool,
    },
    DisableRestrictedShellEscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustDenied {
    NeedsTrust,
    NeedsConfirmation,
}

impl Trust {
    pub fn apply(self, e: TrustEvent) -> Result<Trust, TrustDenied> {
        use TrustEvent::*;
        Ok(match (self, e) {
            (_, OpenedFolder | Located | Revoke) => Trust::Untrusted,
            (_, CreatedFromTemplate) => Trust::Trusted {
                restricted_shell_escape: false,
            },
            (Trust::Untrusted, Grant) => Trust::Trusted {
                restricted_shell_escape: false,
            },
            (t @ Trust::Trusted { .. }, Grant) => t,
            (Trust::Untrusted, EnableRestrictedShellEscape { .. }) => {
                return Err(TrustDenied::NeedsTrust);
            }
            (Trust::Trusted { .. }, EnableRestrictedShellEscape { confirmed: false }) => {
                return Err(TrustDenied::NeedsConfirmation);
            }
            (Trust::Trusted { .. }, EnableRestrictedShellEscape { confirmed: true }) => {
                Trust::Trusted {
                    restricted_shell_escape: true,
                }
            }
            (Trust::Trusted { .. }, DisableRestrictedShellEscape) => Trust::Trusted {
                restricted_shell_escape: false,
            },
            (Trust::Untrusted, DisableRestrictedShellEscape) => Trust::Untrusted,
        })
    }

    pub fn capabilities(self) -> Capabilities {
        match self {
            Trust::Untrusted => Capabilities {
                build: false,
                git: false,
                shell_escape: None,
                texlab_path: false,
            },
            Trust::Trusted {
                restricted_shell_escape,
            } => Capabilities {
                build: true,
                git: true,
                shell_escape: Some(if restricted_shell_escape {
                    ShellEscape::Restricted
                } else {
                    ShellEscape::Off
                }),
                texlab_path: true,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellEscape {
    Off,
    Restricted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub build: bool,
    pub git: bool,
    pub shell_escape: Option<ShellEscape>,
    /// TexLab always starts; this is whether it gets the TeX distribution on PATH.
    pub texlab_path: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use TrustEvent::*;

    #[test]
    fn transitions() {
        let u = Trust::Untrusted;
        assert_eq!(
            u.capabilities(),
            Capabilities {
                build: false,
                git: false,
                shell_escape: None,
                texlab_path: false
            }
        );
        assert_eq!(
            u.apply(EnableRestrictedShellEscape { confirmed: true }),
            Err(TrustDenied::NeedsTrust)
        );
        let t = u.apply(Grant).unwrap();
        assert_eq!(t.capabilities().shell_escape, Some(ShellEscape::Off));
        assert_eq!(
            t.apply(EnableRestrictedShellEscape { confirmed: false }),
            Err(TrustDenied::NeedsConfirmation)
        );
        let r = t
            .apply(EnableRestrictedShellEscape { confirmed: true })
            .unwrap();
        assert_eq!(r.capabilities().shell_escape, Some(ShellEscape::Restricted));
        assert_eq!(
            r.apply(Located).unwrap(),
            Trust::Untrusted,
            "Locate resets Trust, including shell-escape"
        );
        assert_eq!(r.apply(Revoke).unwrap(), Trust::Untrusted);
        assert_eq!(r.apply(OpenedFolder).unwrap(), Trust::Untrusted);
        assert_eq!(
            u.apply(CreatedFromTemplate).unwrap(),
            Trust::Trusted {
                restricted_shell_escape: false
            }
        );
    }
}
