//! Backlot binary version line shared by the CLI, hub and machine
//! handshakes (B4 slice 8).

/// Format `<prog> <version>` or `<prog> <version> (<build>)`.
pub fn version_line(version: &str, build: Option<&str>) -> String {
    match build.map(str::trim).filter(|build| !build.is_empty()) {
        Some(build) => format!("backlot {version} ({build})"),
        None => format!("backlot {version}"),
    }
}

/// Exact `--version` line for this build.
pub fn version_text() -> String {
    version_line(env!("CARGO_PKG_VERSION"), option_env!("BACKLOT_BUILD_ID"))
}

/// Return the clean semver when `line` identifies a clean git build
/// (`backlot <X.Y.Z> (<12-hex>)` with no `-dirty` suffix); `None` means a
/// development build (dirty or without a commit hash).
pub fn clean_release_version(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("backlot ")?;
    let (version, paren) = rest.split_once(" (")?;
    let build = paren.strip_suffix(')')?;
    let valid_ver =
        !version.is_empty() && version.contains('.') && !version.chars().any(char::is_whitespace);
    let valid_build = build.len() == 12 && build.chars().all(|c| c.is_ascii_hexdigit());
    (valid_ver && valid_build).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line_formats_clean_dirty_and_bare() {
        assert_eq!(version_line("0.5.3", None), "backlot 0.5.3");
        assert_eq!(version_line("0.5.3", Some("")), "backlot 0.5.3");
        assert_eq!(
            version_line("0.5.3", Some("99a0421abc12")),
            "backlot 0.5.3 (99a0421abc12)"
        );
        assert_eq!(
            version_line("0.5.3", Some("99a0421abc12-dirty")),
            "backlot 0.5.3 (99a0421abc12-dirty)"
        );
    }

    #[test]
    fn clean_release_version_accepts_only_clean_hex_builds() {
        assert_eq!(
            clean_release_version("backlot 0.5.3 (99a0421abc12)"),
            Some("0.5.3")
        );
        assert_eq!(
            clean_release_version("backlot 0.5.3 (99a0421abc12-dirty)"),
            None
        );
        assert_eq!(clean_release_version("backlot 0.5.3"), None);
        assert_eq!(clean_release_version("backlot 0.5.3 (short)"), None);
    }
}
