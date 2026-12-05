//! Project-relative paths (TRD §3): `/`-separated, normalized, portable. The
//! lexical rules here are the first layer; filesystem access then goes through
//! capability handles (infrastructure `ProjectFs`).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    Empty,
    Absolute,
    ParentDir,
    Invalid(&'static str),
    /// `.git` and other protected locations.
    Denied,
}

const DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates a Project-relative path and returns its components.
pub fn validate(rel: &str) -> Result<Vec<&str>, PathError> {
    if rel.is_empty() {
        return Err(PathError::Empty);
    }
    if rel.len() > 4096 {
        return Err(PathError::Invalid("too long"));
    }
    if rel.starts_with('/') || rel.starts_with("\\\\") {
        return Err(PathError::Absolute);
    }
    if rel.contains('\\') {
        return Err(PathError::Invalid("backslash"));
    }
    if rel.contains(':') {
        return Err(PathError::Invalid(
            "colon (drive letter or alternate data stream)",
        ));
    }
    if rel.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(PathError::Invalid("control character"));
    }
    let comps: Vec<&str> = rel.split('/').collect();
    for c in &comps {
        match *c {
            "" => return Err(PathError::Invalid("empty component")),
            "." => return Err(PathError::Invalid("dot component")),
            ".." => return Err(PathError::ParentDir),
            _ => {}
        }
        if c.eq_ignore_ascii_case(".git") {
            return Err(PathError::Denied);
        }
        if c.ends_with('.') || c.ends_with(' ') {
            return Err(PathError::Invalid("trailing dot or space"));
        }
        let stem = c.split('.').next().unwrap_or("");
        if DEVICE_NAMES.iter().any(|d| d.eq_ignore_ascii_case(stem)) {
            return Err(PathError::Invalid("device name"));
        }
    }
    Ok(comps)
}

/// Joins `reference` (as written in a document, e.g. `../main.tex`) to the
/// directory of `from` and normalizes it; fails if it leaves the Project Folder.
pub fn resolve_relative(from: &str, reference: &str) -> Result<String, PathError> {
    let reference = reference.trim().replace('\\', "/");
    if reference.starts_with('/') || reference.contains(':') {
        return Err(PathError::Absolute);
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop(); // the file name
    for c in reference.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(PathError::ParentDir);
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    validate(&joined)?;
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_policy() {
        assert!(validate("chapters/intro.tex").is_ok());
        assert!(validate("capítulos/sección con espacios.tex").is_ok());
        for (p, e) in [
            ("", PathError::Empty),
            ("/etc/hosts", PathError::Absolute),
            ("\\\\srv\\x", PathError::Absolute),
            ("../x.tex", PathError::ParentDir),
            ("a/../../x", PathError::ParentDir),
            (".git/config", PathError::Denied),
            ("a/.GIT/HEAD", PathError::Denied),
        ] {
            assert_eq!(validate(p).unwrap_err(), e, "{p}");
        }
        for p in [
            "C:/x",
            "main.tex:s",
            "a\\b",
            "a//b",
            "./a",
            "nul",
            "con.tex",
            "x\ny",
            "dot.",
            "sp ",
        ] {
            assert!(matches!(validate(p), Err(PathError::Invalid(_))), "{p:?}");
        }
    }

    #[test]
    fn resolves_references_from_the_active_file() {
        assert_eq!(
            resolve_relative("chapters/intro.tex", "../main.tex").unwrap(),
            "main.tex"
        );
        assert_eq!(
            resolve_relative("chapters/intro.tex", "./sub/x.tex").unwrap(),
            "chapters/sub/x.tex"
        );
        assert_eq!(
            resolve_relative("main.tex", "thesis.tex").unwrap(),
            "thesis.tex"
        );
        assert_eq!(
            resolve_relative("main.tex", "../outside.tex"),
            Err(PathError::ParentDir)
        );
        assert_eq!(
            resolve_relative("a/b.tex", "/etc/passwd"),
            Err(PathError::Absolute)
        );
        assert_eq!(
            resolve_relative("a/b.tex", "../.git/config"),
            Err(PathError::Denied)
        );
    }
}
