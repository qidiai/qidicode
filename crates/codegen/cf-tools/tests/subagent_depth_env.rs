//! Stage 3: subagent depth is configurable via QIDI_MAX_SUBAGENT_DEPTH while
//! the default stays 1. Isolated integration-test process avoids env races.

use cf_tools::implementations::qidi_build::task::{max_subagent_depth, MAX_SUBAGENT_DEPTH_ENV};

#[test]
fn depth_default_one_and_configurable_via_env() {
    unsafe { std::env::remove_var(MAX_SUBAGENT_DEPTH_ENV); }
    assert_eq!(max_subagent_depth(), 1, "default depth must remain 1");
    unsafe { std::env::set_var(MAX_SUBAGENT_DEPTH_ENV, "2"); }
    assert_eq!(max_subagent_depth(), 2, "env override must raise depth");
    unsafe { std::env::set_var(MAX_SUBAGENT_DEPTH_ENV, "9"); }
    assert_eq!(max_subagent_depth(), 1, "out-of-range values fall back to 1");
    unsafe { std::env::remove_var(MAX_SUBAGENT_DEPTH_ENV); }
    assert_eq!(max_subagent_depth(), 1);
}
