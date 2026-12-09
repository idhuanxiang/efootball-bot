//! Single version source for the UI, updater and logs.

/// CI supplies the release version independently of the Cargo package metadata.
pub(crate) fn current() -> &'static str {
    resolve(
        option_env!("EFOOTBALL_APP_VERSION"),
        env!("CARGO_PKG_VERSION"),
    )
}

/// Runtime build metadata, available offline to every frontend page.
#[tauri::command]
pub(crate) fn get_app_version() -> &'static str {
    current()
}

fn resolve<'a>(release: Option<&'a str>, cargo: &'a str) -> &'a str {
    release
        .map(|value| value.trim().trim_start_matches(['v', 'V']).trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(cargo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_version_overrides_cargo_metadata() {
        assert_eq!(resolve(Some(" v2.0.5 "), "2.0.2"), "2.0.5");
        assert_eq!(resolve(Some("V2.0.6-alpha.1"), "2.0.2"), "2.0.6-alpha.1");
        assert_eq!(
            current(),
            resolve(
                option_env!("EFOOTBALL_APP_VERSION"),
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn frontend_command_reports_the_runtime_version() {
        assert_eq!(get_app_version(), current());
    }

    #[test]
    fn local_build_falls_back_to_cargo_metadata() {
        assert_eq!(resolve(None, "2.0.2"), "2.0.2");
        assert_eq!(resolve(Some("  "), "2.0.2"), "2.0.2");
        assert_eq!(resolve(Some(" v "), "2.0.2"), "2.0.2");
    }
}
