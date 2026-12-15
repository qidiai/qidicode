//! HTTP-mock integration tests for GitHub Releases metadata and the retired
//! npm installer. No `gh`/`npm` executable is required.

mod common;

use serial_test::serial;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use cf_update::UpdateConfig;
use cf_update::auto_update::run_install_script;
use cf_update::version::{fetch_gh_release_version_from_base, fetch_latest_version};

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

const LATEST: &str = "/repos/qidiai/qidicode/releases/latest";
const RELEASES: &str = "/repos/qidiai/qidicode/releases";

async fn stable_server(json: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(LATEST))
        .respond_with(ResponseTemplate::new(200).set_body_string(json))
        .mount(&server)
        .await;
    server
}

async fn alpha_server(json: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(RELEASES))
        .respond_with(ResponseTemplate::new(200).set_body_string(json))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn gh_stable_returns_tag_stripped() {
    let s = stable_server(r#"{"tag_name":"v0.1.181"}"#).await;
    assert_eq!(
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap(),
        "0.1.181"
    );
}

#[tokio::test]
async fn gh_stable_handles_tag_without_v_prefix() {
    let s = stable_server(r#"{"tag_name":"0.1.181"}"#).await;
    assert_eq!(
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap(),
        "0.1.181"
    );
}

#[tokio::test]
async fn gh_stable_404_is_clear_error() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(LATEST))
        .respond_with(ResponseTemplate::new(404))
        .mount(&s)
        .await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(
        msg.contains("GitHub releases") && msg.contains("HTTP 404"),
        "msg: {msg}"
    );
}

#[tokio::test]
async fn gh_stable_500_is_clear_error() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(LATEST))
        .respond_with(ResponseTemplate::new(500))
        .mount(&s)
        .await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(
        msg.contains("GitHub releases") && msg.contains("HTTP 500"),
        "msg: {msg}"
    );
}

#[tokio::test]
async fn gh_stable_missing_or_invalid_tag_returns_err() {
    let s = stable_server(r#"{"body":"no tag"}"#).await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(msg.contains("tag_name"), "msg: {msg}");
    let s = stable_server(r#"{"tag_name":"not-semver"}"#).await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("stable", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(msg.contains("invalid semver"), "msg: {msg}");
}

#[tokio::test]
async fn gh_alpha_returns_max_of_prerelease_and_stable() {
    let s = alpha_server(
        r#"[
        {"tag_name":"v0.1.182-alpha.1","prerelease":true},
        {"tag_name":"v0.1.181","prerelease":false}
    ]"#,
    )
    .await;
    assert_eq!(
        fetch_gh_release_version_from_base("alpha", &s.uri())
            .await
            .unwrap(),
        "0.1.182-alpha.1"
    );
}

#[tokio::test]
async fn gh_alpha_returns_stable_when_higher() {
    let s = alpha_server(
        r#"[
        {"tag_name":"v0.1.180-alpha.5","prerelease":true},
        {"tag_name":"v0.1.181","prerelease":false}
    ]"#,
    )
    .await;
    assert_eq!(
        fetch_gh_release_version_from_base("alpha", &s.uri())
            .await
            .unwrap(),
        "0.1.181"
    );
}

#[tokio::test]
async fn gh_alpha_ignores_drafts_and_handles_prerelease_only() {
    let s = alpha_server(
        r#"[
        {"tag_name":"v0.2.0","draft":true},
        {"tag_name":"v0.1.190-alpha.2","prerelease":true}
    ]"#,
    )
    .await;
    assert_eq!(
        fetch_gh_release_version_from_base("alpha", &s.uri())
            .await
            .unwrap(),
        "0.1.190-alpha.2"
    );
}

#[tokio::test]
async fn gh_alpha_empty_list_returns_err() {
    let s = alpha_server("[]").await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("alpha", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(msg.contains("No releases found"), "msg: {msg}");
}

#[tokio::test]
async fn gh_alpha_500_is_clear_error() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(RELEASES))
        .respond_with(ResponseTemplate::new(500))
        .mount(&s)
        .await;
    let msg = format!(
        "{:#}",
        fetch_gh_release_version_from_base("alpha", &s.uri())
            .await
            .unwrap_err()
    );
    assert!(msg.contains("HTTP 500"), "msg: {msg}");
}

#[tokio::test]
#[serial]
async fn npm_version_fetch_returns_github_hint() {
    let err = fetch_latest_version("npm", &make_config("stable"))
        .await
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("no longer supported") && msg.contains("GitHub"),
        "msg: {msg}"
    );
    assert!(!msg.contains("@xai-official/grok"), "msg: {msg}");
}

#[tokio::test]
#[serial]
async fn npm_install_returns_github_hint() {
    let err = run_install_script("npm", Some("0.1.181"), &make_config("stable"))
        .await
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("GitHub Releases") && msg.contains("github.com/qidiai/qidicode"),
        "msg: {msg}"
    );
    assert!(!msg.contains("@xai-official/grok"), "msg: {msg}");
}
