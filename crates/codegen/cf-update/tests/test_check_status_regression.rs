//! End-to-end regression tests for `check_update_status` that lock in the
//! exact JSON shape produced by `qidi update --check --json` for the failure
//! modes that real users have hit in the wild.
//!
//! Covers the retired npm installer (clear GitHub migration error) and the
//! GitHub Releases HTTP path (newer/older/same/HTTP failure). No fake `gh`
//! executable is required.

#![cfg(unix)]

mod common;

use serial_test::serial;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use cf_update::UpdateConfig;
use cf_update::auto_update::check_update_status;
use common::{reset_home, set_test_version, test_home};

const LATEST_PATH: &str = "/repos/qidiai/qidicode/releases/latest";

fn make_update_config() -> UpdateConfig {
    UpdateConfig {
        proxy_base_url: "http://test.invalid/v1".to_string(),
        auth_scope: "test".to_string(),
        deployment_key: None,
        alpha_test_key: None,
        channel: "stable".to_string(),
        npm_registry: None,
    }
}

fn setup_npm(current_version: &str) {
    let _ = test_home();
    reset_home();
    set_test_version(current_version);
    // SAFETY: serial_test ensures no race; reset_home clears this between tests.
    unsafe { std::env::set_var("QIDI_INSTALLER", "npm") };
}

async fn setup_gh(current_version: &str, latest_tag: &str) -> MockServer {
    let _ = test_home();
    reset_home();
    set_test_version(current_version);
    // SAFETY: serial_test ensures no race; reset_home clears this between tests.
    unsafe { std::env::set_var("QIDI_INSTALLER", "gh-release") };
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(LATEST_PATH))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!(r#"{{"tag_name":"v{latest_tag}"}}"#)),
        )
        .mount(&server)
        .await;
    unsafe {
        std::env::set_var("QIDI_UPDATE_TEST_GH_API_BASE", server.uri());
        std::env::set_var("QIDI_UPDATE_TEST_GH_DOWNLOAD_BASE", server.uri());
    }
    server
}

#[tokio::test]
#[serial]
async fn check_status_npm_retired_surfaces_github_error() {
    setup_npm("0.1.181");
    let status = check_update_status(&make_update_config()).await;
    assert_eq!(status.current_version, "0.1.181");
    assert_eq!(
        status.latest_version, None,
        "no version when npm lane is retired"
    );
    assert!(!status.update_available, "no update when fetch fails");
    assert_eq!(status.installer.as_deref(), Some("npm"));
    assert_eq!(status.channel, "stable");
    let err = status.error.as_deref().expect("error must be populated");
    assert!(
        err.contains("no longer supported"),
        "error must explain retirement: {err}"
    );
    assert!(
        err.contains("github.com/qidiai/qidicode/releases/latest"),
        "error must point to GitHub: {err}"
    );
    assert!(
        !err.contains("npm view"),
        "must not shell out to npm view: {err}"
    );
}

#[tokio::test]
#[serial]
async fn check_status_npm_retired_serializes_to_user_visible_json() {
    setup_npm("0.1.181");
    let status = check_update_status(&make_update_config()).await;
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["currentVersion"], "0.1.181");
    assert!(json["latestVersion"].is_null());
    assert_eq!(json["updateAvailable"], false);
    assert_eq!(json["installer"], "npm");
    assert_eq!(json["channel"], "stable");
    let err = json["error"].as_str().expect("error key must be a string");
    assert!(err.contains("GitHub"), "error must mention GitHub: {err}");
}

#[tokio::test]
#[serial]
async fn check_status_returns_no_update_when_latest_is_older() {
    let _server = setup_gh("0.1.181", "0.1.179").await;
    let status = check_update_status(&make_update_config()).await;
    assert_eq!(status.current_version, "0.1.181");
    assert_eq!(status.latest_version.as_deref(), Some("0.1.179"));
    assert!(
        !status.update_available,
        "older latest must NOT be reported as update available"
    );
    assert_eq!(status.installer.as_deref(), Some("gh-release"));
    assert!(
        status.error.is_none(),
        "no error on successful fetch: {:?}",
        status.error
    );
}

#[tokio::test]
#[serial]
async fn check_status_stale_version_serializes_to_user_visible_json() {
    let _server = setup_gh("0.1.181", "0.1.4").await;
    let status = check_update_status(&make_update_config()).await;
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["currentVersion"], "0.1.181");
    assert_eq!(json["latestVersion"], "0.1.4");
    assert_eq!(json["updateAvailable"], false);
    assert_eq!(json["installer"], "gh-release");
    assert_eq!(json["channel"], "stable");
    assert!(json["error"].is_null());
}

#[tokio::test]
#[serial]
async fn check_status_reports_update_when_newer_version() {
    let _server = setup_gh("0.1.181", "0.1.182").await;
    let status = check_update_status(&make_update_config()).await;
    assert_eq!(status.current_version, "0.1.181");
    assert_eq!(status.latest_version.as_deref(), Some("0.1.182"));
    assert!(status.update_available, "newer version must be reported");
    assert!(status.error.is_none());
}

#[tokio::test]
#[serial]
async fn check_status_same_version_no_update() {
    let _server = setup_gh("0.1.181", "0.1.181").await;
    let status = check_update_status(&make_update_config()).await;
    assert!(!status.update_available);
    assert_eq!(status.latest_version.as_deref(), Some("0.1.181"));
    assert!(status.error.is_none());
}

#[tokio::test]
#[serial]
async fn check_status_http_failure_surfaces_error() {
    let _ = test_home();
    reset_home();
    set_test_version("0.1.181");
    unsafe { std::env::set_var("QIDI_INSTALLER", "gh-release") };
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(LATEST_PATH))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    unsafe {
        std::env::set_var("QIDI_UPDATE_TEST_GH_API_BASE", server.uri());
        std::env::set_var("QIDI_UPDATE_TEST_GH_DOWNLOAD_BASE", server.uri());
    }
    let status = check_update_status(&make_update_config()).await;
    assert_eq!(status.latest_version, None);
    assert!(!status.update_available);
    let err = status.error.as_deref().expect("error must be populated");
    assert!(
        err.contains("HTTP 500"),
        "error must include HTTP status: {err}"
    );
}

#[tokio::test]
#[serial]
async fn check_status_gh_never_reports_downgrade_as_update() {
    let _server = setup_gh("0.2.7", "0.1.179").await;
    let status = check_update_status(&make_update_config()).await;
    assert_eq!(status.latest_version.as_deref(), Some("0.1.179"));
    assert!(
        !status.update_available,
        "rolled-back pointer must not be advertised as update"
    );
    assert!(status.error.is_none());
}
