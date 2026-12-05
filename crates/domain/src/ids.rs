//! Identifiers crossing the IPC boundary are UUIDs in canonical text form (BACKEND_SCHEMA §1).

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProjectId(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidId;

impl ProjectId {
    /// Accepts only lowercase canonical UUIDs (8-4-4-4-12 hex), no braces or URNs.
    pub fn parse(s: &str) -> Result<Self, InvalidId> {
        let groups: Vec<&str> = s.split('-').collect();
        let lens = [8, 4, 4, 4, 12];
        let ok = groups.len() == 5
            && groups.iter().zip(lens).all(|(g, n)| {
                g.len() == n
                    && g.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(InvalidId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_canonical_uuids_only() {
        assert!(ProjectId::parse("4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d").is_ok());
        for bad in [
            "",
            "4B0C4C1E-8F4E-4D38-9D43-1F7A1A2B3C4D",
            "{4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4d}",
            "4b0c4c1e8f4e4d389d431f7a1a2b3c4d",
            "../../etc/passwd",
            "4b0c4c1e-8f4e-4d38-9d43-1f7a1a2b3c4z",
        ] {
            assert_eq!(ProjectId::parse(bad), Err(InvalidId), "{bad:?}");
        }
    }
}
