//! End-to-end tests for the legacy `internal` lane (now GitHub Releases HTTP)
//! when `installer = "internal"` is configured.
//!
//! Wires together wiremock GitHub API/download routes + an isolated `QIDI_HOME`
//! tempdir so we can verify the full install pipeline:
//!   fetch version → download grok binary → chmod → atomic symlink →
//!   cleanup_old_downloads → persist installer config.
//!
//! The function reads `grok_home()` (a process-wide `OnceLock`), so all
//! tests in this binary share a single `QIDI_HOME` and run serially via
//! `#[serial]`.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

mod common;

use serial_test::serial;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use cf_update::UpdateConfig;
use cf_update::auto_update::{install_internal_from_base, install_internal_from_bases};
use common::{reset_home, test_home};

fn host_platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        panic!("unsupported test platform");
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        panic!("unsupported test arch");
    };
    format!("{os}-{arch}")
}

fn make_config(channel: &str) -> UpdateConfig {
    UpdateConfig {
        proxy_base_url: "http://test.invalid/v1".to_string(),
        auth_scope: "test".to_string(),
        deployment_key: None,
        alpha_test_key: None,
        channel: channel.to_string(),
        npm_registry: None,
    }
}

/// Mount GCS endpoints for a given version. Returns the `MockServer`.
fn asset_name(version: &str, platform: &str) -> String {
    if cfg!(windows) {
        format!("qidi-{version}-{platform}.exe")
    } else {
        format!("qidi-{version}-{platform}")
    }
}

fn download_path(version: &str, platform: &str) -> String {
    format!(
        "/qidiai/qidicode/releases/download/v{version}/{}",
        asset_name(version, platform)
    )
}

async fn mount_gcs(version: &str, platform: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases/latest"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!(r#"{{"tag_name":"v{version}"}}"#)),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(download_path(version, platform)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::MOCK_ARTIFACT.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{}.sig", download_path(version, platform))))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::mock_artifact_sig()))
        .mount(&server)
        .await;
    server
}

// ─────────────────────────────────────────────────────────────────────────────
// Happy-path
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_pinned_version_writes_binary_and_symlink() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    let home = test_home();
    let downloaded = home
        .join("downloads")
        .join(asset_name("0.1.181", &platform));
    assert!(downloaded.exists(), "binary downloaded: {downloaded:?}");
    assert_eq!(std::fs::read(&downloaded).unwrap(), b"#!/bin/sh\nexit 0\n");

    let symlink = home.join("bin").join("qidi");
    assert!(symlink.is_symlink(), "qidi symlink created");
    let target = std::fs::read_link(&symlink).unwrap();
    assert_eq!(
        target.file_name().unwrap(),
        asset_name("0.1.181", &platform).as_str()
    );

    // `qidi` is the single managed entry point: no `agent`/`grok` link is
    // created any more (see `swap_managed_bin_links`).
    for legacy in ["agent", "grok"] {
        let p = home.join("bin").join(legacy);
        assert!(
            !p.exists() && !p.is_symlink(),
            "{legacy} must not be created on a fresh install"
        );
    }
}

/// Regression: a pre-existing `qidi` symlink from a prior install must be
/// swapped to the new version, not left stale (the original bug).
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_updates_stale_qidi_symlink_to_new_version() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    // Prior install: the managed `qidi` link points at an older binary.
    let home = test_home();
    let bin_dir = home.join("bin");
    let download_dir = home.join("downloads");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let old_binary = download_dir.join(asset_name("0.1.180", &platform));
    std::fs::write(&old_binary, b"#!/bin/sh\nexit 0\n").unwrap();
    let rel_old = std::path::Path::new("..")
        .join("downloads")
        .join(asset_name("0.1.180", &platform));
    std::os::unix::fs::symlink(&rel_old, bin_dir.join("qidi")).unwrap();

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    let qidi_link = bin_dir.join("qidi");
    let qidi_target = std::fs::read_link(&qidi_link).unwrap();
    assert_eq!(
        qidi_target.file_name().unwrap(),
        asset_name("0.1.181", &platform).as_str(),
        "qidi symlink must swap to the new version, not stay on old"
    );
}

/// Rollback regression: when the `qidi` swap fails (sabotaged target), a
/// pre-existing `qidi` link must be restored to its prior target — the
/// failed install must never leave the old link pointing at the new binary.
/// Failed-swap regression: when the `qidi` swap fails, a pre-existing
/// `qidi` link must still point at the old version (a failed update never
/// leaves the managed entry point dangling or on a half-installed binary).
///
/// Sabotage: make `~/.qidi/bin` read-only so the swap's symlink creation
/// fails with EACCES after the rollback state was captured.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_keeps_prior_qidi_link_when_swap_fails() {
    use std::os::unix::fs::PermissionsExt;
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    let home = test_home();
    let bin_dir = home.join("bin");
    let download_dir = home.join("downloads");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let old_binary = download_dir.join(asset_name("0.1.180", &platform));
    std::fs::write(
        &old_binary,
        b"#!/bin/sh
exit 0
",
    )
    .unwrap();
    let rel_old = std::path::Path::new("..")
        .join("downloads")
        .join(asset_name("0.1.180", &platform));
    std::os::unix::fs::symlink(&rel_old, bin_dir.join("qidi")).unwrap();

    // Read-only bin dir: creating the temp symlink fails with EACCES.
    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri()).await;
    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    result.expect_err("swap must fail when bin/ is not writable");

    let qidi_target = std::fs::read_link(bin_dir.join("qidi")).unwrap();
    assert_eq!(
        qidi_target.file_name().unwrap(),
        asset_name("0.1.180", &platform).as_str(),
        "prior qidi link must be preserved when the swap fails"
    );
}

/// Absent-prior regression: a fresh install whose swap fails must not leave a
/// `qidi` link behind (no dangling/half-written managed entry point).
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_leaves_no_qidi_link_when_swap_fails() {
    use std::os::unix::fs::PermissionsExt;
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    let home = test_home();
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    assert!(
        !bin_dir.join("qidi").exists() && !bin_dir.join("qidi").is_symlink(),
        "precondition: qidi must not exist before install",
    );

    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri()).await;
    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    result.expect_err("swap must fail when bin/ is not writable");

    let qidi_path = bin_dir.join("qidi");
    assert!(
        !qidi_path.is_symlink() && !qidi_path.exists(),
        "no qidi link may survive a failed swap when there was no prior link",
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_chmods_binary_executable() {
    use std::os::unix::fs::PermissionsExt;
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    let home = test_home();
    let binary = home
        .join("downloads")
        .join(asset_name("0.1.181", &platform));
    let mode = std::fs::metadata(&binary).unwrap().permissions().mode();
    assert!(mode & 0o111 != 0, "binary must be executable, got {mode:o}");
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_cleans_up_stale_pager_symlink() {
    // Old installations shipped a separate grok-pager binary. Verify the
    // update removes the stale symlink from ~/.qidi/bin/.
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    let home = test_home();
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let pager_link = bin_dir.join("grok-pager");
    std::os::unix::fs::symlink("/tmp/fake-old-pager", &pager_link).unwrap();
    assert!(
        pager_link.is_symlink(),
        "precondition: stale symlink exists"
    );

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    assert!(
        !pager_link.exists() && !pager_link.is_symlink(),
        "stale grok-pager symlink should be removed"
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_persists_installer_config() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    let home = test_home();
    let cfg_body = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(
        cfg_body.contains("installer = \"gh-release\""),
        "config should set installer = internal: {cfg_body}"
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_resolves_version_via_channel_pointer_when_no_target() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    // No pinned version → must fetch GitHub releases/latest to resolve.
    install_internal_from_base(None, &cfg, &server.uri())
        .await
        .unwrap();

    let home = test_home();
    assert!(
        home.join("downloads")
            .join(asset_name("0.1.181", &platform))
            .exists(),
        "binary at version from GitHub releases/latest"
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_alpha_channel_resolves_max_of_alpha_and_stable() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = MockServer::start().await;

    // Stable points to 0.1.181, alpha points to 0.1.180-alpha.5 — stable wins.
    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"[{"tag_name":"v0.1.181","prerelease":false},{"tag_name":"v0.1.180-alpha.5","prerelease":true}]"#,
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(download_path("0.1.181", &platform)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::MOCK_ARTIFACT.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{}.sig", download_path("0.1.181", &platform))))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::mock_artifact_sig()))
        .mount(&server)
        .await;

    let cfg = make_config("alpha");
    install_internal_from_base(None, &cfg, &server.uri())
        .await
        .unwrap();

    let home = test_home();
    assert!(
        home.join("downloads")
            .join(asset_name("0.1.181", &platform))
            .exists()
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Failure paths
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_fails_on_grok_binary_404() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"tag_name":"v0.1.181"}"#))
        .mount(&server)
        .await;
    // Main binary returns 404 — must propagate as error. The matching `.sig`
    // sidecar exists so the only failure under test is the missing binary.
    Mock::given(method("GET"))
        .and(path(download_path("0.1.181", &platform)))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{}.sig", download_path("0.1.181", &platform))))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::mock_artifact_sig()))
        .mount(&server)
        .await;

    let cfg = make_config("stable");
    let err = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("Download failed"), "msg: {msg}");
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_rejects_invalid_pinned_version() {
    let _ = test_home();
    reset_home();
    let server = MockServer::start().await;
    let cfg = make_config("stable");

    let err = install_internal_from_base(Some("not-a-version"), &cfg, &server.uri())
        .await
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("invalid version format"), "msg: {msg}");
}

// ─────────────────────────────────────────────────────────────────────────────
// Cleanup integration: install v1, then v2, verify N-1 retention.
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_cleans_up_old_versions_keeping_n_minus_one() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();

    // Install v1, v2, v3 sequentially. After v3, only v3 (current) and v2
    // (N-1) should remain on disk; v1 should be deleted.
    for v in ["0.1.179", "0.1.180", "0.1.181"] {
        // Age earlier installs: cleanup never deletes freshly-written
        // binaries (concurrent-racer protection), so retention assertions
        // need the previous installs to look like old leftovers.
        common::backdate_downloads();
        let server = mount_gcs(v, &platform).await;
        let cfg = make_config("stable");
        install_internal_from_base(Some(v), &cfg, &server.uri())
            .await
            .unwrap();
    }

    let home = test_home();
    let downloads = home.join("downloads");
    assert!(
        downloads.join(asset_name("0.1.181", &platform)).exists(),
        "current"
    );
    assert!(
        downloads.join(asset_name("0.1.180", &platform)).exists(),
        "N-1 retained"
    );
    assert!(
        !downloads.join(asset_name("0.1.179", &platform)).exists(),
        "oldest deleted"
    );

    // Symlink updated to latest.
    let target = std::fs::read_link(home.join("bin").join("qidi")).unwrap();
    assert!(
        target
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("0.1.181"),
        "symlink points to latest: {target:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_idempotent_for_same_version() {
    // Re-installing the same version should not error and should leave the
    // binary at the same path with the same content.
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();
    let first = std::fs::read(
        test_home()
            .join("downloads")
            .join(asset_name("0.1.181", &platform)),
    )
    .unwrap();

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();
    let second = std::fs::read(
        test_home()
            .join("downloads")
            .join(asset_name("0.1.181", &platform)),
    )
    .unwrap();

    assert_eq!(first, second);
    let target = std::fs::read_link(test_home().join("bin").join("qidi")).unwrap();
    assert!(target.to_string_lossy().contains("0.1.181"));
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_creates_grok_home_subdirs_if_missing() {
    let _ = test_home();
    reset_home();
    // Explicitly delete bin/ and downloads/ so install must create them.
    let _ = std::fs::remove_dir_all(test_home().join("bin"));
    let _ = std::fs::remove_dir_all(test_home().join("downloads"));

    let platform = host_platform();
    let server = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .unwrap();

    assert!(test_home().join("bin").is_dir());
    assert!(test_home().join("downloads").is_dir());
}

// ─────────────────────────────────────────────────────────────────────────────
// Multi-base URL fallback: install_internal_from_bases tries each base in
// preference order, falling through to the next on failure.
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_from_bases_falls_back_to_secondary_when_primary_fails() {
    // Primary server returns 500 on every endpoint (CDN outage simulation);
    // fallback server serves the install successfully. Result: install
    // succeeds via fallback.
    let _ = test_home();
    reset_home();
    let platform = host_platform();

    let primary = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&primary)
        .await;

    let fallback = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_bases(
        Some("0.1.181"),
        &cfg,
        &[primary.uri().as_str(), fallback.uri().as_str()],
    )
    .await
    .unwrap();

    assert!(
        test_home()
            .join("downloads")
            .join(asset_name("0.1.181", &platform))
            .exists(),
        "fallback should produce a downloaded binary"
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_from_bases_uses_primary_when_it_works() {
    // Both bases work; the install must use the primary (first one) and
    // never touch the fallback. Verified by tearing down the fallback
    // server immediately after configuration — if the install reached for
    // it, the request would fail.
    let _ = test_home();
    reset_home();
    let platform = host_platform();

    let primary = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    install_internal_from_bases(
        Some("0.1.181"),
        &cfg,
        &[primary.uri().as_str(), "http://127.0.0.1:1"],
    )
    .await
    .unwrap();

    assert!(
        test_home()
            .join("downloads")
            .join(asset_name("0.1.181", &platform))
            .exists()
    );
}

#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_from_bases_propagates_last_error_when_all_fail() {
    // Every base returns 500 — the install must fail, surfacing the final
    // base's error rather than silently succeeding.
    let _ = test_home();
    reset_home();

    let bad1 = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&bad1)
        .await;

    let bad2 = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&bad2)
        .await;

    let cfg = make_config("stable");
    let err = install_internal_from_bases(
        Some("0.1.181"),
        &cfg,
        &[bad1.uri().as_str(), bad2.uri().as_str()],
    )
    .await
    .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("Download failed"), "msg: {msg}");
}

/// Regression: a local failure after a successful download (sabotaged
/// `qidi` swap) must fail the install immediately — the fallback base must
/// never be contacted for a pointless re-download.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_from_bases_does_not_redownload_on_local_swap_failure() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();

    let primary = mount_gcs("0.1.181", &platform).await;
    let fallback = mount_gcs("0.1.181", &platform).await;
    let cfg = make_config("stable");

    let home = test_home();
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    // Sabotage activation: read-only bin dir fails the qidi swap with EACCES
    // before any link is renamed.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let result = install_internal_from_bases(
        Some("0.1.181"),
        &cfg,
        &[primary.uri().as_str(), fallback.uri().as_str()],
    )
    .await;
    std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    result.expect_err("swap failure must fail the install");

    let fallback_requests = fallback
        .received_requests()
        .await
        .expect("request recording is enabled on MockServer::start()");
    assert!(
        fallback_requests.is_empty(),
        "local swap failure must not fall through to the next base: {} request(s)",
        fallback_requests.len()
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// B2 Ed25519 gate: the real trusted key is now compiled in, so every install
// must present a matching `.sig` sidecar. These tests exercise the gate through
// the debug-only test-pubkey seam (fixed test seed; never the release secret).
// ─────────────────────────────────────────────────────────────────────────────

/// Untrusted (well-formed) signature must be rejected, and the previously
/// installed version must stay active — never swapped to an unverified binary.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_rejects_untrusted_signature_and_keeps_old_version() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();

    // Prior good install: v0.1.180 active as the managed `qidi` entry point.
    let home = test_home();
    let bin_dir = home.join("bin");
    let download_dir = home.join("downloads");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let old_name = asset_name("0.1.180", &platform);
    let old_binary = download_dir.join(&old_name);
    std::fs::write(&old_binary, common::MOCK_ARTIFACT).unwrap();
    let rel_old = std::path::Path::new("..").join("downloads").join(&old_name);
    std::os::unix::fs::symlink(&rel_old, bin_dir.join("qidi")).unwrap();

    // Serve v0.1.181 with a `.sig` signed by a key the seam does not trust.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"tag_name":"v0.1.181"}"#))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(download_path("0.1.181", &platform)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::MOCK_ARTIFACT.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{}.sig", download_path("0.1.181", &platform))))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(common::sign_with_test_key(b"a different payload")),
        )
        .mount(&server)
        .await;

    let cfg = make_config("stable");
    let err = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .expect_err("signature from an untrusted key must be rejected");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("signature verification failed"),
        "expected the Ed25519 gate to reject, got: {msg}"
    );

    // Old version still active; the rejected download was deleted.
    let target = std::fs::read_link(bin_dir.join("qidi")).unwrap();
    assert_eq!(target.file_name().unwrap(), old_name.as_str());
    assert!(
        !download_dir.join(asset_name("0.1.181", &platform)).exists(),
        "rejected binary must be deleted, not left in downloads/"
    );
}

/// A missing `.sig` sidecar must fail the install (fail-closed), not silently
/// skip verification.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn install_internal_fails_when_signature_sidecar_missing() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"tag_name":"v0.1.181"}"#))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(download_path("0.1.181", &platform)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::MOCK_ARTIFACT.to_vec()))
        .mount(&server)
        .await;
    // No `.sig` mock at all → wiremock answers 404.

    let cfg = make_config("stable");
    let err = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .expect_err("missing signature sidecar must fail the install");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("signature sidecar"),
        "expected a sidecar download error, got: {msg}"
    );
    assert!(
        !test_home().join("bin").join("qidi").exists(),
        "no activation may happen without a verified signature"
    );
}

/// Sanity: the seam itself is wired up in this test binary (otherwise the
/// happy-path tests above would be silently verifying against the release key).
#[test]
fn test_pubkey_seam_is_active_in_this_binary() {
    let _ = test_home();
    assert_eq!(
        std::env::var("QIDI_UPDATE_TEST_PUBKEY_HEX").unwrap(),
        common::test_pubkey_hex()
    );
    // The seam key must differ from the compiled-in release key.
    assert_ne!(
        common::test_signing_key().verifying_key().to_bytes(),
        *cf_update::signing::TRUSTED_PUBKEY
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Windows variant of the untrusted-signature regression.
//
// Windows has no symlinked prior install to preserve (the managed names are
// `qidi.exe` and activation is an exe swap), so this only pins the security
// invariant: an untrusted signature is rejected and the managed entry point
// is not activated.
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(windows)]
#[tokio::test]
#[serial]
async fn install_internal_rejects_untrusted_signature_and_keeps_old_version() {
    let _ = test_home();
    reset_home();
    let platform = host_platform();
    let home = test_home();
    let bin_dir = home.join("bin");
    let download_dir = home.join("downloads");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();

    // Serve v0.1.181 with a `.sig` signed by a key the seam does not trust.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/qidiai/qidicode/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"tag_name":"v0.1.181"}"#))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(download_path("0.1.181", &platform)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(common::MOCK_ARTIFACT.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{}.sig", download_path("0.1.181", &platform))))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(common::sign_with_test_key(b"a different payload")),
        )
        .mount(&server)
        .await;

    let cfg = make_config("stable");
    let err = install_internal_from_base(Some("0.1.181"), &cfg, &server.uri())
        .await
        .expect_err("signature from an untrusted key must be rejected");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("signature verification failed"),
        "expected the Ed25519 gate to reject, got: {msg}"
    );

    // The managed entry point (and any legacy name) must stay inactive.
    for name in ["qidi.exe", "grok.exe", "agent.exe"] {
        let p = bin_dir.join(name);
        assert!(
            !p.exists() && !p.is_symlink(),
            "{name} must not be activated without a verified signature"
        );
    }
    assert!(
        !download_dir.join(asset_name("0.1.181", &platform)).exists(),
        "rejected binary must be deleted, not left in downloads/"
    );
}
