//! Post-compaction skill re-announcement projection.
//!
//! `SessionActor::compaction_skill_listing` is the single seam feeding the
//! `## Available Skills` section of the compaction `<system-reminder>`. It must
//! use the same projection (`[skills].mode`) and char budget as startup and
//! `/context` — otherwise every request after a compaction re-carries the full
//! skill catalog (≈41.6K tokens/request on the real 432-skill library).
//!
//! These tests drive the real seam through a seeded `ToolBridge`.
//! Collection semantics only: no ratio assertions on the small fixture.

use super::SessionActor;
use super::support::create_test_actor;
use cf_tools::implementations::skills::types::SkillInfo;
use cf_tools::types::compat::CompatConfig;
use cf_tools::types::skill_discovery_tracker::{SkillManager, SkillsMode};
use std::collections::HashSet;

/// Size of the essential allowlist used by the synthetic fixtures.
const ALLOWLISTED: usize = 30;

/// One synthetic, identically-shaped skill. Names are `core-NN` for the
/// allowlisted half and `extra-NN` for the projected-out half; descriptions and
/// paths are the same length so the fixture isolates the *set* projection.
fn fixture_skill(name: &str, index: usize) -> SkillInfo {
    SkillInfo {
        name: name.to_owned(),
        description: format!(
            "Fixture skill {index:03} performing one narrowly described repeatable job."
        ),
        path: format!("/tmp/skills/{name}/SKILL.md"),
        ..SkillInfo::default()
    }
}

/// `count` skills: the first `ALLOWLISTED` allowlisted, the rest not. Full
/// names are stable (`core-01`, `extra-01`, …) so assertions never depend on
/// ordering.
fn fixture_skills(count: usize) -> Vec<SkillInfo> {
    (0..count)
        .map(|i| {
            if i < ALLOWLISTED {
                fixture_skill(&format!("core-{:02}", i + 1), i)
            } else {
                fixture_skill(&format!("extra-{:02}", i + 1 - ALLOWLISTED), i)
            }
        })
        .collect()
}

/// Essential-mode allowlist: the `core-NN` half of the fixture.
fn core_allowlist() -> Vec<String> {
    (1..=ALLOWLISTED).map(|i| format!("core-{i:02}")).collect()
}

fn extra_names(count: usize) -> Vec<String> {
    (1..=(count - ALLOWLISTED))
        .map(|i| format!("extra-{i:02}"))
        .collect()
}

/// Build a test actor whose live `ToolBridge` is seeded with `skills` under the
/// requested projection, mirroring the startup seed path.
async fn actor_with_fixture(
    skills: Vec<SkillInfo>,
    mode: SkillsMode,
    allow: Option<Vec<String>>,
    context_window: Option<u64>,
    skill_budget_percent: Option<f64>,
) -> SessionActor {
    let (gw_tx, _gw_rx) = tokio::sync::mpsc::unbounded_channel();
    let (persist_tx, _persist_rx) = tokio::sync::mpsc::unbounded_channel();
    let actor = create_test_actor(0, 256_000, 85, gw_tx, persist_tx).await;
    let bridge = actor.agent.borrow().tool_bridge().clone();
    bridge
        .seed_skill_discovery(
            Some(std::path::PathBuf::from("/tmp")),
            None,
            skills,
            None,
            context_window,
            skill_budget_percent,
            CompatConfig::default(),
            mode,
            allow,
        )
        .await;
    actor
}

/// Extract the listed skill names from a rendered markdown listing
/// (`- name: description` rows).
fn listed_names(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("- "))
        .filter_map(|rest| rest.split(':').next())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Essential mode: the compaction listing contains the allowlist and nothing
/// else. This is the failing-evidence test for the old seam (which listed all
/// 40) and the pass condition for the shared `listing_snapshot` seam.
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_essential_lists_only_allowlist() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let actor = actor_with_fixture(
                fixture_skills(40),
                SkillsMode::Essential,
                Some(core_allowlist()),
                Some(256_000),
                None,
            )
            .await;

            let text = actor
                .compaction_skill_listing()
                .await
                .expect("essential mode must still produce a listing");

            for name in core_allowlist() {
                assert!(
                    text.contains(&format!("- {name}:")),
                    "allowlisted skill {name} must be listed:\n{text}"
                );
            }
            for name in extra_names(40) {
                assert!(
                    !text.contains(&name),
                    "non-allowlisted skill {name} must not be listed in essential mode:\n{text}"
                );
            }
        })
        .await;
}

/// Full mode keeps the same skill-name set as the slash-command source: the
/// new seam must not drop or add skills relative to `slash_skills()`.
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_full_name_set_matches_slash_skills() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let actor = actor_with_fixture(
                fixture_skills(40),
                SkillsMode::Full,
                None,
                Some(256_000),
                None,
            )
            .await;

            let text = actor
                .compaction_skill_listing()
                .await
                .expect("full mode must produce a listing");
            let bridge = actor.agent.borrow().tool_bridge().clone();
            let slash: HashSet<String> = bridge
                .slash_skills()
                .await
                .into_iter()
                .map(|s| s.name)
                .collect();

            assert_eq!(
                listed_names(&text),
                slash,
                "full-mode compaction listing must carry exactly the slash-command skill set"
            );
        })
        .await;
}

/// Real-scale fixture (432 skills, 30 allowlisted): the essential projection is
/// at most a tenth of the full listing, matching the measured ~5.8% on the real
/// skill library. Threshold is intentionally loose and only applies here.
#[tokio::test(flavor = "current_thread")]
async fn essential_listing_is_at_most_a_tenth_of_full_at_real_scale() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            // One manager, one harness: only the projection differs.
            let mut mgr = SkillManager::new();
            mgr.seed(
                Some(std::path::PathBuf::from("/tmp")),
                None,
                fixture_skills(432),
                None,
                Some(256_000),
                None,
            );

            let full = mgr.listing_snapshot().expect("full listing");
            mgr.set_skills_mode(SkillsMode::Essential, Some(core_allowlist()));
            let essential = mgr.listing_snapshot().expect("essential listing");

            println!(
                "fixture432 full_chars={} essential_chars={} essential_skills={}",
                full.text.len(),
                essential.text.len(),
                essential.skill_count
            );
            assert_eq!(
                essential.skill_count, ALLOWLISTED,
                "essential projection must count exactly the allowlist"
            );
            assert!(
                essential.text.len() * 10 <= full.text.len(),
                "essential listing must be <= 10% of full (essential={} full={})",
                essential.text.len(),
                full.text.len()
            );
        })
        .await;
}

/// Empty skill set: no `## Available Skills` section is produced at all.
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_is_none_when_no_skills_qualify() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let actor =
                actor_with_fixture(vec![], SkillsMode::Full, None, Some(256_000), None).await;
            assert!(
                actor.compaction_skill_listing().await.is_none(),
                "no qualifying skills must yield no listing section"
            );
        })
        .await;
}

/// Essential allowlist that matches none of the seeded skills: the projection
/// filters everything out, so the seam yields no listing (and the renderer's
/// `None` propagates — a "fall back to full on empty projection" regression
/// would fail here).
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_is_none_when_allowlist_matches_nothing() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let actor = actor_with_fixture(
                fixture_skills(40),
                SkillsMode::Essential,
                Some(vec!["no-such-skill".to_owned()]),
                Some(256_000),
                None,
            )
            .await;
            assert!(
                actor.compaction_skill_listing().await.is_none(),
                "an allowlist matching zero skills must yield no listing section"
            );
        })
        .await;
}

/// The seam keeps obeying the `SkillManager` char budget: a tiny budget falls
/// through to the names-only tier and reports the overflow.
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_honors_manager_budget() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            // 200k tokens * 4 bytes * 0.01% ≈ 80 chars — far below 40 entries.
            let actor = actor_with_fixture(
                fixture_skills(40),
                SkillsMode::Full,
                None,
                Some(200_000),
                Some(0.0001),
            )
            .await;

            let text = actor
                .compaction_skill_listing()
                .await
                .expect("budget pressure must not drop the listing entirely");
            assert!(
                text.contains("more skills in"),
                "tiny budget must surface the names-only overflow marker:\n{text}"
            );
            assert!(
                text.len() < 500,
                "budgeted listing must stay small, got {} chars",
                text.len()
            );
        })
        .await;
}

/// Phase 1 projection is markdown-only: the XML harness still lists every
/// skill in essential mode (documented phase-2 gap, not fixed here).
#[tokio::test(flavor = "current_thread")]
async fn compaction_listing_xml_harness_stays_unprojected_phase1() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let actor = actor_with_fixture(
                fixture_skills(40),
                SkillsMode::Essential,
                Some(core_allowlist()),
                Some(256_000),
                None,
            )
            .await;
            actor
                .agent
                .borrow()
                .tool_bridge()
                .set_skill_listing_xml_format(true)
                .await;

            let text = actor
                .compaction_skill_listing()
                .await
                .expect("xml listing must be produced");
            assert!(
                text.contains("extra-01"),
                "phase 1 leaves the XML harness unprojected:\n{text}"
            );
        })
        .await;
}
