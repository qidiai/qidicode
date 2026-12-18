//! Blitz harness for the bash installer (`install.sh`), the second client that
//! can brick a machine. Runs the REAL shipped `install.sh` against a fake
//! `curl` that can serve the good artifact, truncate it, or serve a right-length
//! garbage body, and asserts the same invariant as the Rust blitz:
//!
//! > After any install attempt, `$BIN_DIR/grok` resolves to a binary that runs,
//! > OR is still the previous-good binary — never a partial/garbage binary.
//!
//! Also covers shell-rc rewrite: stowed/symlinked `~/.bashrc` etc. must survive
//! reinstall without being replaced by a plain file.
//!
//! The installer lives in the sibling `cf-pager` crate; it is
//! resolved by relative path. The script MUST resolve on unix:
//! a missing script is a hard failure, not a skip — the silent
//! `return`-skip is what let this suite rot unseen for months
//! (the path still pointed at the pre-rebrand `qidi-code`
//! crate, so every run "skipped" while passing).
//!
//! Platform gating: the blitz shells out to `/bin/bash`.
//! Windows has no bash, so the two tests below are
//! `#[ignore]`d there — libtest prints `test ... ignored`
//! per test in the default `cargo test` output, making the
//! skip explicit with its reason instead of the previous
//! file-level `#![cfg(unix)]` compile-out (which showed only
//! a bare `running 0 tests`). Run the blitz on ubuntu or
//! WSL; CI runs it in the `test-install-sh` job.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(unix)]
fn script_path(name: &str) -> Option<PathBuf> {
    dunce::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../cf-pager/scripts/{name}")),
    )
    .ok()
    .filter(|p| p.exists())
}

#[cfg(unix)]
fn install_sh_path() -> Option<PathBuf> {
    script_path("install.sh")
}

#[cfg(unix)]
fn host_platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "aarch64"
    };
    format!("{os}-{arch}")
}

const GOOD_SCRIPT: &str = "#!/bin/sh\nexit 0\n";
const QIDI_INSTALLER_BLOCK_START: &str = "# >>> qidi installer >>>";
/// SHA-256 of `GOOD_SCRIPT` (the happy-path fake artifact served by fake curl).
const GOOD_SHA256: &str = "306c6ca7407560340797866e077e053627ad409277d1b9da58106fce4cf717cb";

/// Write a fake `curl` that intercepts every download `install.sh` performs.
/// `$FAKE_MODE` (full|truncate|garbage) selects the corruption. GitHub API
/// calls return `tag_name` JSON and `SHA256SUMS` lists `asset` with the
/// happy-path hash (so a corrupted binary fails checksum verification).
#[cfg(unix)]
fn write_fake_curl(dir: &Path, asset: &str) {
    let body = format!(
        r#"#!/bin/bash
mode="${{FAKE_MODE:-full}}"
fullsize={fullsize}
head=0; out=""; want_code=0; url=""
while [ $# -gt 0 ]; do
  case "$1" in
    --head) head=1 ;;
    -o) shift; out="$1" ;;
    -w) shift; [ "$1" = '%{{http_code}}' ] && want_code=1 ;;
    -r) shift ;;
    -*) : ;;
    *) url="$1" ;;
  esac
  shift
done
case "$url" in
  *deployment/config*)
    printf '%s' '{{"managed_config":"[managed]\nmarker = \"e2e\"\n","requirements":"[requirements]\nmin_version = \"0.2.0\"\n"}}'
    exit 0 ;;
  *api.github.com/repos/qidiai/qidicode/releases\?*)
    printf '%s' '[{{"tag_name":"v0.1.182-alpha.1"}},{{"tag_name":"v0.1.181"}}]'
    exit 0 ;;
  *api.github.com/repos/qidiai/qidicode/releases/latest)
    printf '%s' '{{"tag_name":"v0.1.181"}}'
    exit 0 ;;
esac
if [ "$head" = 1 ]; then
  if [ "$want_code" = 1 ]; then printf '200'; else printf 'HTTP/1.1 200 OK\r\nContent-Length: %s\r\n\r\n' "$fullsize"; fi
  exit 0
fi
if [ -n "$out" ]; then
  case "$url" in
    *SHA256SUMS)
      printf '%s  %s\n' '{sha}' '{asset}' > "$out" ;;
    *)
      case "$mode" in
        full)     printf '%s' '{good}' > "$out" ;;
        truncate) printf '\0\0\0\0' > "$out" ;;
        garbage)  head -c "$fullsize" /dev/zero | tr '\0' 'X' > "$out" ;;
      esac ;;
  esac
  exit 0
fi
printf '0.1.181'
exit 0
"#,
        fullsize = GOOD_SCRIPT.len(),
        good = GOOD_SCRIPT,
        sha = GOOD_SHA256,
        asset = asset,
    );
    let path = dir.join("curl");
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Seed the previous-good QIDI install in the isolated home: a versioned
/// binary in `~/.qidi/downloads` and the `~/.qidi/bin/qidi` symlink the CLI
/// updater also expects.
#[cfg(unix)]
fn seed_previous_good_qidi(home: &Path, platform: &str) -> PathBuf {
    let downloads = home.join(".qidi").join("downloads");
    let bin = home.join(".qidi").join("bin");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let asset = format!("qidi-0.1.181-{platform}");
    let prev = downloads.join(&asset);
    std::fs::write(&prev, GOOD_SCRIPT).unwrap();
    std::fs::set_permissions(&prev, std::fs::Permissions::from_mode(0o755)).unwrap();
    let link = bin.join("qidi");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(format!("../downloads/{asset}"), &link).unwrap();
    dunce::canonicalize(&prev).unwrap()
}

/// Re-resolve `$BIN_DIR/qidi` from disk and re-run it: the active qidi must
/// always execute, and never be a `.tmp`/partial file.
#[cfg(unix)]
fn assert_active_qidi_runs(home: &Path) {
    let link = home.join(".qidi").join("bin").join("qidi");
    assert!(link.is_symlink(), "qidi must remain a symlink");
    let resolved =
        dunce::canonicalize(&link).unwrap_or_else(|e| panic!("qidi symlink dangles: {e}"));
    let name = resolved.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        !name.contains(".tmp"),
        "active qidi must not be a temp file: {name}"
    );
    let ok = Command::new(&resolved)
        .arg("--version")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "active qidi must run: {}", resolved.display());
}

/// Run the real installer in an isolated home. `QIDI_BIN_DIR` points
/// the installer at `$HOME/.qidi/bin` (exercising the env override and
/// the absolute-symlink branch, since the hardcoded `DOWNLOAD_DIR`
/// `$HOME/.grok/downloads` then has a different dirname); `QIDI_CHANNEL`
/// pins the channel. These are the two knobs the blitz pins —
/// `install.sh` also reads `QIDI_PROXY_URL` (:300), which the
/// blitz leaves unset. The knobs were renamed `GROK_*` → `QIDI_*` in
/// the cf rebrand; the pre-rebrand `QIDI_*` names were once silently
/// ignored (install.sh then read only `GROK_*`, :157/:161), another
/// defect the silent skip hid.
#[cfg(unix)]
fn run_installer(install_sh: &Path, home: &Path, fakebin: &Path, mode: &str, shell: &str) -> bool {
    let path_env = format!("{}:/usr/bin:/bin", fakebin.display());
    let status = Command::new("/bin/bash")
        .arg(install_sh)
        .arg("0.1.181")
        .env_clear()
        .env("HOME", home)
        .env("PATH", path_env)
        .env("SHELL", shell)
        .env("QIDI_BIN_DIR", home.join(".qidi").join("bin"))
        .env("QIDI_CHANNEL", "stable")
        .env("FAKE_MODE", mode)
        .status()
        .expect("spawn bash install.sh");
    status.success()
}

#[cfg(unix)]
fn installer_block_count(body: &str, marker: &str) -> usize {
    body.matches(marker).count()
}

#[cfg(unix)]
fn assert_single_installer_block(path: &Path, marker: &str, preserved: Option<&str>) {
    let body = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!("read {}: {e}", path.display());
    });
    let n = installer_block_count(&body, marker);
    assert_eq!(
        n,
        1,
        "{} must contain exactly one qidi installer block, got {n}:\n{body}",
        path.display()
    );
    if let Some(marker) = preserved {
        assert!(
            body.contains(marker),
            "{} must keep pre-existing content ({marker:?}):\n{body}",
            path.display()
        );
    }
}

#[derive(Clone, Copy)]
#[cfg(unix)]
enum RcLayout {
    Missing,
    Plain,
    StowAbsolute,
    StowRelative,
    /// `$root/user/.bashrc` → `../packages/bash/bashrc` (physical relative arm).
    StowRelativeDotDot,
}

#[cfg(unix)]
struct ShellRcCase {
    name: &'static str,
    script: &'static str,
    shell: &'static str,
    rc_name: &'static str,
    stow_name: &'static str,
    layout: RcLayout,
    reinstall: bool,
}

/// Returns `(installer_home, rc_path, stow_target, expected_link_value)`.
#[cfg(unix)]
fn setup_rc(
    root: &Path,
    case: &ShellRcCase,
) -> (PathBuf, PathBuf, Option<PathBuf>, Option<PathBuf>) {
    let marker = "# user shell rc\n";
    match case.layout {
        RcLayout::Missing => {
            let home = root.to_path_buf();
            (home.clone(), home.join(case.rc_name), None, None)
        }
        RcLayout::Plain => {
            let home = root.to_path_buf();
            let rc_link = home.join(case.rc_name);
            std::fs::write(&rc_link, marker).unwrap();
            (home, rc_link, None, None)
        }
        RcLayout::StowAbsolute | RcLayout::StowRelative => {
            let home = root.to_path_buf();
            let stow_dir = home.join("dotfiles");
            std::fs::create_dir_all(&stow_dir).unwrap();
            let target = stow_dir.join(case.stow_name);
            std::fs::write(&target, marker).unwrap();
            let link_value = if matches!(case.layout, RcLayout::StowAbsolute) {
                target.clone()
            } else {
                PathBuf::from(format!("dotfiles/{}", case.stow_name))
            };
            let rc_link = home.join(case.rc_name);
            std::os::unix::fs::symlink(&link_value, &rc_link).unwrap();
            (home, rc_link, Some(target), Some(link_value))
        }
        RcLayout::StowRelativeDotDot => {
            // $HOME = root/user; package is a sibling of user (relative needs `..`).
            let home = root.join("user");
            std::fs::create_dir_all(&home).unwrap();
            let target = root.join("packages/bash/bashrc");
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(&target, marker).unwrap();
            let link_value = PathBuf::from("../packages/bash/bashrc");
            let rc_link = home.join(case.rc_name);
            std::os::unix::fs::symlink(&link_value, &rc_link).unwrap();
            (home, rc_link, Some(target), Some(link_value))
        }
    }
}

#[cfg(unix)]
fn run_shell_rc_case(case: &ShellRcCase) {
    // Loud failure, not a skip: on unix the installer script
    // must resolve (see the module doc).
    let script = script_path(case.script).unwrap_or_else(|| {
        panic!(
            "{} not found relative to crate; the sibling-crate layout changed -- update script_path()",
            case.script
        )
    });
    let platform = host_platform();
    let asset = format!("qidi-0.1.181-{platform}");
    let fakedir = tempfile::tempdir().unwrap();
    write_fake_curl(fakedir.path(), &asset);

    let root = tempfile::tempdir().unwrap();
    let (home_path, rc_path, stow_target, expected_link) = setup_rc(root.path(), case);
    seed_previous_good_qidi(&home_path, &platform);

    assert!(
        run_installer(&script, &home_path, fakedir.path(), "full", case.shell),
        "{}: first install should succeed",
        case.name
    );

    if case.reinstall {
        assert!(
            run_installer(&script, &home_path, fakedir.path(), "full", case.shell),
            "{}: reinstall should succeed",
            case.name
        );
    }

    match case.layout {
        RcLayout::Missing | RcLayout::Plain => {
            assert!(
                rc_path.is_file() && !rc_path.is_symlink(),
                "{}: {} must be a regular file",
                case.name,
                case.rc_name
            );
            let preserved = match case.layout {
                RcLayout::Plain => Some("# user shell rc"),
                _ => None,
            };
            assert_single_installer_block(&rc_path, QIDI_INSTALLER_BLOCK_START, preserved);
        }
        RcLayout::StowAbsolute | RcLayout::StowRelative | RcLayout::StowRelativeDotDot => {
            assert!(
                rc_path.is_symlink(),
                "{}: {} must remain a symlink after install",
                case.name,
                case.rc_name
            );
            let link = std::fs::read_link(&rc_path).unwrap();
            assert_eq!(
                link,
                *expected_link.as_ref().unwrap(),
                "{}: symlink target must be unchanged",
                case.name
            );
            let target = stow_target.as_ref().unwrap();
            assert_single_installer_block(
                target,
                QIDI_INSTALLER_BLOCK_START,
                Some("# user shell rc"),
            );
        }
    }

    assert_active_qidi_runs(&home_path);
}

/// Windows has no bash: the blitz is skipped there, explicitly
/// (libtest prints `test ... ignored` with this reason in the
/// default output). On unix the body below runs for real.
#[test]
#[cfg_attr(
    windows,
    ignore = "no bash on windows: run the install.sh blitz on ubuntu or WSL (CI: test-install-sh job)"
)]
fn install_sh_blitz_keeps_qidi_runnable_under_corruption() {
    #[cfg(unix)]
    install_sh_blitz_body();
}

#[cfg(unix)]
fn install_sh_blitz_body() {
    let install_sh = install_sh_path().unwrap_or_else(|| {
        panic!("install.sh not found relative to crate; the sibling-crate layout changed -- update script_path()")
    });
    let platform = host_platform();
    let asset = format!("qidi-0.1.181-{platform}");
    let fakedir = tempfile::tempdir().unwrap();
    write_fake_curl(fakedir.path(), &asset);

    // Each entry: (mode, should the installer succeed?). Loop a few rounds so a
    // re-install over an existing good install is also exercised.
    let cases = [
        ("full", true),
        ("truncate", false),
        ("garbage", false),
        ("full", true),
        ("truncate", false),
        ("garbage", false),
        ("full", true),
    ];

    for (mode, expect_ok) in cases {
        let home = tempfile::tempdir().unwrap();
        seed_previous_good_qidi(home.path(), &platform);

        let ok = run_installer(&install_sh, home.path(), fakedir.path(), mode, "/bin/bash");
        assert_eq!(
            ok, expect_ok,
            "install.sh mode={mode} exit success mismatch"
        );

        // The invariant holds regardless of which path was taken: the active
        // grok always runs (new good binary on success, previous-good on
        // rejection).
        assert_active_qidi_runs(home.path());
        for legacy in ["grok", "agent"] {
            assert!(
                !home.path().join(".qidi").join("bin").join(legacy).exists(),
                "public installer must not create {legacy} entry"
            );
        }
    }
}

/// Shell-rc rewrite matrix: stow absolute/relative/`..`, plain, first-create, enterprise.
///
/// Windows has no bash: explicitly ignored there (see
/// `install_sh_blitz_keeps_qidi_runnable_under_corruption`).
#[test]
#[cfg_attr(
    windows,
    ignore = "no bash on windows: run the install.sh blitz on ubuntu or WSL (CI: test-install-sh job)"
)]
fn install_sh_shell_rc_rewrite_matrix() {
    #[cfg(unix)]
    install_sh_shell_rc_rewrite_matrix_body();
}

#[cfg(unix)]
fn install_sh_shell_rc_rewrite_matrix_body() {
    let cases = [
        ShellRcCase {
            name: "stow absolute bashrc reinstall",
            script: "install.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::StowAbsolute,
            reinstall: true,
        },
        ShellRcCase {
            name: "stow relative bashrc reinstall",
            script: "install.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::StowRelative,
            reinstall: true,
        },
        ShellRcCase {
            name: "stow relative ../ bashrc reinstall",
            script: "install.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::StowRelativeDotDot,
            reinstall: true,
        },
        ShellRcCase {
            name: "plain bashrc reinstall",
            script: "install.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::Plain,
            reinstall: true,
        },
        ShellRcCase {
            name: "missing bashrc first install",
            script: "install.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::Missing,
            reinstall: false,
        },
        ShellRcCase {
            name: "enterprise stow absolute bashrc reinstall",
            script: "install-enterprise.sh",
            shell: "/bin/bash",
            rc_name: ".bashrc",
            stow_name: "bashrc",
            layout: RcLayout::StowAbsolute,
            reinstall: true,
        },
    ];

    for case in &cases {
        run_shell_rc_case(case);
    }
}

/// Enterprise channel: an explicitly passed bad TARGET version
/// is rejected before any network access (exit 1 + message on
/// stderr), mirroring the stable installer's format gate.
#[test]
#[cfg_attr(
    windows,
    ignore = "no bash on windows: enterprise version-format gate runs on ubuntu or WSL"
)]
fn install_enterprise_sh_rejects_bad_version_format() {
    #[cfg(unix)]
    install_enterprise_sh_rejects_bad_version_format_body();
}

#[cfg(unix)]
fn install_enterprise_sh_rejects_bad_version_format_body() {
    let script = script_path("install-enterprise.sh").unwrap_or_else(|| {
        panic!(
            "install-enterprise.sh not found relative to crate; the sibling-crate layout changed -- update script_path()"
        )
    });
    let home = tempfile::tempdir().unwrap();
    let out = Command::new("/bin/bash")
        .arg(script)
        .arg("999bad")
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("spawn bash install-enterprise.sh");
    assert!(
        !out.status.success(),
        "bad TARGET version must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Invalid version format"),
        "stderr must carry the format error, got: {stderr}"
    );
}

/// Enterprise channel keeps the active grok runnable under
/// download corruption: the installer downloads to a `.tmp.$$`
/// file, executes it (`--version`) before promoting, and only
/// then links it — so a corrupt artifact never becomes the
/// active binary and the previous-good install survives with no
/// `.tmp` partial left behind.
#[test]
#[cfg_attr(
    windows,
    ignore = "no bash on windows: run the enterprise blitz on ubuntu or WSL (CI: test-install-sh job)"
)]
fn install_enterprise_sh_blitz_keeps_grok_runnable_under_corruption() {
    #[cfg(unix)]
    install_enterprise_sh_blitz_body();
}

#[cfg(unix)]
fn install_enterprise_sh_blitz_body() {
    let script = script_path("install-enterprise.sh").unwrap_or_else(|| {
        panic!(
            "install-enterprise.sh not found relative to crate; the sibling-crate layout changed -- update script_path()"
        )
    });
    let platform = host_platform();
    let asset = format!("qidi-0.1.181-{platform}");
    let fakedir = tempfile::tempdir().unwrap();
    write_fake_curl(fakedir.path(), &asset);

    // Same corruption matrix as the stable blitz: full downloads
    // promote, truncate/garbage downloads fail the pre-promote
    // --version gate and keep the previous-good install.
    let cases = [
        ("full", true),
        ("truncate", false),
        ("garbage", false),
        ("full", true),
        ("truncate", false),
        ("garbage", false),
        ("full", true),
    ];

    for (mode, expect_ok) in cases {
        let home = tempfile::tempdir().unwrap();
        seed_previous_good_qidi(home.path(), &platform);

        let path_env = format!("{}:/usr/bin:/bin", fakedir.path().display());
        let status = Command::new("/bin/bash")
            .arg(&script)
            .arg("0.1.181")
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", path_env)
            .env("SHELL", "/bin/bash")
            .env("QIDI_BIN_DIR", home.path().join(".qidi").join("bin"))
            .env("FAKE_MODE", mode)
            .status()
            .expect("spawn bash install-enterprise.sh");
        assert_eq!(
            status.success(),
            expect_ok,
            "install-enterprise.sh mode={mode} exit success mismatch"
        );

        // The invariant holds regardless of which path was taken:
        // the active qidi always runs (new good binary on
        // success, previous-good on rejection).
        assert_active_qidi_runs(home.path());

        // No .tmp partial may survive in the download dir —
        // every failure path must clean up its own temp file.
        let downloads = home.path().join(".qidi").join("downloads");
        let leftovers: Vec<_> = std::fs::read_dir(&downloads)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "install-enterprise.sh must clean .tmp partials: {:?}",
            leftovers
        );
    }
}

/// Enterprise deployment config: a successful install with a deployment key
/// must fetch `/deployment/config`, unescape the JSON string fields and
/// write both `managed_config.toml` and `requirements.toml`.
#[test]
#[cfg_attr(
    windows,
    ignore = "no bash on windows: run the enterprise deployment-config test on ubuntu or WSL (CI: test-install-sh job)"
)]
fn install_enterprise_sh_applies_deployment_config() {
    #[cfg(unix)]
    install_enterprise_sh_deployment_config_body();
}

#[cfg(unix)]
fn install_enterprise_sh_deployment_config_body() {
    let script = script_path("install-enterprise.sh").unwrap_or_else(|| {
        panic!(
            "install-enterprise.sh not found relative to crate; the sibling-crate layout changed -- update script_path()"
        )
    });
    let platform = host_platform();
    let asset = format!("qidi-0.1.181-{platform}");
    let fakedir = tempfile::tempdir().unwrap();
    write_fake_curl(fakedir.path(), &asset);
    let home = tempfile::tempdir().unwrap();
    let path_env = format!("{}:/usr/bin:/bin", fakedir.path().display());
    let status = Command::new("/bin/bash")
        .arg(&script)
        .arg("0.1.181")
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", path_env)
        .env("SHELL", "/bin/bash")
        .env("QIDI_BIN_DIR", home.path().join(".qidi").join("bin"))
        .env("FAKE_MODE", "full")
        .env("QIDI_DEPLOYMENT_KEY", "e2e-key")
        .env("QIDI_PROXY_URL", "http://example.invalid/v1")
        .status()
        .expect("spawn bash install-enterprise.sh");
    assert!(
        status.success(),
        "enterprise install with deployment config must succeed"
    );
    let qidi_dir = home.path().join(".qidi");
    let managed = std::fs::read_to_string(qidi_dir.join("managed_config.toml"))
        .expect("managed_config.toml must be written");
    assert!(
        managed.contains(
            "[managed]
marker = \"e2e\"
"
        ),
        "managed_config.toml must contain unescaped JSON string content, got {managed:?}"
    );
    let req = std::fs::read_to_string(qidi_dir.join("requirements.toml"))
        .expect("requirements.toml must be written");
    assert!(
        req.contains(
            "[requirements]
min_version = \"0.2.0\"
"
        ),
        "requirements.toml must contain unescaped JSON string content, got {req:?}"
    );
    let cfg = std::fs::read_to_string(qidi_dir.join("config.toml")).unwrap_or_default();
    assert!(
        cfg.contains("channel = \"enterprise\""),
        "config.toml must record enterprise channel, got {cfg:?}"
    );
}
