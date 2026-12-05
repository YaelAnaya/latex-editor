use application::app_info::VersionSource;

/// The version compiled into the binary.
pub struct CrateVersion(pub &'static str);

impl VersionSource for CrateVersion {
    fn version(&self) -> String {
        self.0.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_given_version() {
        assert_eq!(CrateVersion("1.2.3").version(), "1.2.3");
    }
}
