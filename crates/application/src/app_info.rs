//! First use case: describe the running application to the UI.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub identifier: String,
    pub version: String,
}

/// Port: where the running version comes from (the shell knows it).
pub trait VersionSource {
    fn version(&self) -> String;
}

pub fn app_info(source: &impl VersionSource) -> AppInfo {
    AppInfo {
        name: domain::product::DISPLAY_NAME.to_owned(),
        identifier: domain::product::IDENTIFIER.to_owned(),
        version: source.version(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl VersionSource for Fixed {
        fn version(&self) -> String {
            "9.9.9".into()
        }
    }

    #[test]
    fn describes_the_product() {
        let info = app_info(&Fixed);
        assert_eq!(info.name, "LaTeX Editor");
        assert_eq!(info.version, "9.9.9");
    }
}
