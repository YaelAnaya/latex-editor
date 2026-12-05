//! Trust persisted as `project.trusted` + `project_settings.shell_escape`.

use super::{Database, db_err};
use application::error::AppErrorKind;
use application::ports::TrustRepository;
use domain::ids::ProjectId;
use domain::trust::Trust;
use rusqlite::OptionalExtension;
use std::sync::Arc;

pub struct SqliteTrust {
    db: Arc<Database>,
}

impl SqliteTrust {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

impl TrustRepository for SqliteTrust {
    fn get(&self, id: &ProjectId) -> Result<Option<Trust>, AppErrorKind> {
        let row: Option<(bool, String)> = self.db.read(|c| {
            c.query_row(
                "SELECT p.trusted, COALESCE(s.shell_escape, 'off') FROM project p LEFT JOIN project_settings s ON s.project_id = p.id WHERE p.id = ?1",
                [id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err("read trust"))
        })?;
        // shell_escape without Trust is never effective (ADR-0015).
        Ok(row.map(|(trusted, shell)| {
            if trusted {
                Trust::Trusted {
                    restricted_shell_escape: shell == "restricted",
                }
            } else {
                Trust::Untrusted
            }
        }))
    }

    fn set(&self, id: &ProjectId, trust: Trust) -> Result<(), AppErrorKind> {
        let (trusted, shell) = match trust {
            Trust::Untrusted => (false, "off"),
            Trust::Trusted {
                restricted_shell_escape,
            } => (
                true,
                if restricted_shell_escape {
                    "restricted"
                } else {
                    "off"
                },
            ),
        };
        self.db.write(|c| {
            let tx = c.transaction().map_err(db_err("begin trust"))?;
            let n = tx
                .execute(
                    "UPDATE project SET trusted = ?1 WHERE id = ?2",
                    rusqlite::params![trusted, id.as_str()],
                )
                .map_err(db_err("write trust"))?;
            if n == 0 {
                return Err(AppErrorKind::NotFound { what: "project" });
            }
            tx.execute(
                "INSERT INTO project_settings (project_id, shell_escape) VALUES (?1, ?2)
                 ON CONFLICT(project_id) DO UPDATE SET shell_escape = excluded.shell_escape",
                [id.as_str(), shell],
            )
            .map_err(db_err("write shell-escape"))?;
            tx.commit().map_err(db_err("commit trust"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::projects::{SqliteProjects, tests_support};
    use application::ports::ProjectRepository;
    use application::trust::{TrustError, apply, capabilities};
    use domain::trust::{ShellEscape, TrustDenied, TrustEvent};

    #[test]
    fn trust_round_trips_and_gates_shell_escape() {
        let (_tmp, db) = crate::db::test_util::db();
        let db = Arc::new(db);
        let p = tests_support::project();
        SqliteProjects::new(db.clone()).upsert(&p).unwrap();
        let repo = SqliteTrust::new(db.clone());
        assert!(
            !capabilities(&repo, &p.id).unwrap().build,
            "opened folders start untrusted"
        );
        assert_eq!(
            apply(
                &repo,
                &p.id,
                TrustEvent::EnableRestrictedShellEscape { confirmed: true }
            ),
            Err(TrustError::Denied(TrustDenied::NeedsTrust))
        );
        apply(&repo, &p.id, TrustEvent::Grant).unwrap();
        assert_eq!(
            apply(
                &repo,
                &p.id,
                TrustEvent::EnableRestrictedShellEscape { confirmed: false }
            ),
            Err(TrustError::Denied(TrustDenied::NeedsConfirmation))
        );
        let caps = apply(
            &repo,
            &p.id,
            TrustEvent::EnableRestrictedShellEscape { confirmed: true },
        )
        .unwrap();
        assert_eq!(caps.shell_escape, Some(ShellEscape::Restricted));
        assert_eq!(
            repo.get(&p.id).unwrap(),
            Some(Trust::Trusted {
                restricted_shell_escape: true
            }),
            "persisted"
        );
        let caps = apply(&repo, &p.id, TrustEvent::Located).unwrap();
        assert_eq!(
            (caps.build, caps.git, caps.shell_escape),
            (false, false, None),
            "Locate resets Trust"
        );
        let shell: String = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT shell_escape FROM project_settings", [], |r| {
                        r.get(0)
                    })
                    .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(shell, "off", "shell-escape cleared with Trust");
        let other = ProjectId::parse("00000000-0000-4000-8000-0000000000ff").unwrap();
        assert_eq!(
            apply(&repo, &other, TrustEvent::Grant),
            Err(TrustError::NotFound)
        );
    }
}
