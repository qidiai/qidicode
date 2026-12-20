//! Installed QIDI Code CLI version, lockstepped with shipping binaries.

use semver::Version;

pub const TEST_VERSION_ENV: &str = "QIDI_TEST_VERSION";

pub const VERSION: &str = match option_env!("QIDI_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// [`TEST_VERSION_ENV`] override first, then [`VERSION`]. Trimmed so
/// non-semver-aware callers can pass the result straight into parsing.
pub fn installed() -> String {
    std::env::var(TEST_VERSION_ENV)
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|_| VERSION.to_string())
}

pub fn installed_semver() -> Result<Version, semver::Error> {
    Version::parse(&installed())
}

/// Format the compiled version with a channel label for user-facing display.
///
/// `channel_label` is a pre-formatted suffix such as `" [alpha]"`, `" [stable]"`,
/// or `""` (empty when no cached pointer is available). Obtain it from
/// `cf_update::channel_label()`.
///
/// Example: `"0.2.5 [stable]"` or `"0.2.5 [alpha]"`.
pub fn display_version(channel_label: &str) -> String {
    format!("{}{}", VERSION, channel_label)
}

/// Format a version-with-commit string with a channel label.
///
/// Same semantics as [`display_version`] but for the full
/// `"0.2.5 (abc1234)"` string.
pub fn display_version_with_commit(version_with_commit: &str, channel_label: &str) -> String {
    format!("{}{}", version_with_commit, channel_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_version(manifest: &str) -> String {
        manifest
            .lines()
            .find_map(|line| {
                let rest = line.strip_prefix("version = \"")?;
                rest.strip_suffix('"').map(str::to_owned)
            })
            .expect("manifest should have a package version")
    }

    /// The updater compares `VERSION` against the release tag/asset version,
    /// while `--version` and the release workflow use cf-pager/cf-pager-bin's
    /// package version. If cf-version drifts (it was left at 0.2.0-dev after
    /// the 0.2.1 bump), every launch treats the installed release as older
    /// than itself and prompts for the same update forever.
    #[test]
    fn crate_version_matches_release_manifests() {
        let pager = manifest_version(include_str!("../../cf-pager/Cargo.toml"));
        let pager_bin = manifest_version(include_str!("../../cf-pager-bin/Cargo.toml"));
        assert_eq!(VERSION, pager, "cf-version must match cf-pager version");
        assert_eq!(
            VERSION, pager_bin,
            "cf-version must match cf-pager-bin version"
        );
    }

    /// Display formatting invariant matrix — verifies label appending
    /// works correctly across all label states (alpha, stable, empty).
    #[test]
    fn test_display_version_formatting_matrix() {
        let cases: &[(&str, &str, &str)] = &[
            // (version_with_commit,    label,        expected_suffix)
            ("0.2.5 (abc1234)", " [alpha]", "0.2.5 (abc1234) [alpha]"),
            ("0.2.5 (abc1234)", " [stable]", "0.2.5 (abc1234) [stable]"),
            ("0.2.5 (abc1234)", "", "0.2.5 (abc1234)"),
            (
                "0.1.220-alpha.2 (def0)",
                " [alpha]",
                "0.1.220-alpha.2 (def0) [alpha]",
            ),
        ];
        for (vwc, label, expected) in cases {
            assert_eq!(
                display_version_with_commit(vwc, label),
                *expected,
                "display_version_with_commit({:?}, {:?})",
                vwc,
                label,
            );
        }
        // display_version uses compiled VERSION — just verify the label appends
        assert_eq!(display_version(""), VERSION);
        assert!(display_version(" [stable]").ends_with("[stable]"));
    }
}
