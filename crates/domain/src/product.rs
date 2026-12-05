//! Product identity. The display name is provisional; the identifier is fixed
//! because it determines the appData/appCache paths (IMPLEMENTATION_PLAN M0 gate).

pub const DISPLAY_NAME: &str = "LaTeX Editor";
pub const IDENTIFIER: &str = "io.github.yaelanaya.latex-editor";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_is_reverse_dns() {
        assert!(IDENTIFIER.split('.').count() >= 3);
        assert!(
            IDENTIFIER
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
        );
    }
}
