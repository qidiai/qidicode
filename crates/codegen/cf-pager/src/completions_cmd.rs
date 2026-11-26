//! `qidi completions <shell>` — generate shell completion scripts.
//!
//! Used by the installers and npm postinstall; must stay side-effect free
//! (no network, auth, tracing, or tokio).
//!
//! The script registers the public `qidi` command name only; the legacy
//! `grok` binary alias gets no completion registration.

use clap::CommandFactory as _;
use clap_complete::{Shell, generate};

use crate::app::PagerArgs;

/// Generate and print the completion script for the given shell.
pub fn run(shell: Shell) {
    // `PagerArgs` already declares `#[command(name = "qidi")]`; generate under
    // that name so every shell registers `qidi` (never `grok`).
    let mut cmd = PagerArgs::command();
    if shell != Shell::Zsh {
        generate(shell, &mut cmd, "qidi", &mut std::io::stdout());
        return;
    }
    // zsh needs post-processing (see fix_zsh_root_prompt_positional).
    let mut buf = Vec::new();
    generate(shell, &mut cmd, "qidi", &mut buf);
    match String::from_utf8(buf) {
        Ok(script) => print!("{}", fix_zsh_root_prompt_positional(&script)),
        // clap_complete output is generated from Rust strings, so this arm is
        // unreachable in practice — but the installers run this command, so
        // emit the unmodified script rather than panic.
        Err(e) => {
            use std::io::Write as _;
            let _ = std::io::stdout().write_all(e.as_bytes());
        }
    }
}

/// Work around clap_complete's broken zsh output for an optional free-form
/// positional (`[PROMPT]`) preceding the subcommand slot
/// (<https://github.com/clap-rs/clap/issues/6282>).
///
/// The generated root `_arguments` spec emits a `'::prompt …'` slot before
/// the subcommand slot but dispatches subcommands with `case $line[2]`. zsh
/// assigns the typed subcommand to the *prompt* slot (`$line[1]`), leaves
/// `$line[2]` empty, and the dispatch falls through — so `qidi worktree <TAB>`
/// re-offers every top-level command. (`hide = true` on the positional does
/// not change the generated script.)
///
/// Completing an arbitrary prompt string is useless, so drop the prompt slot
/// and shift the root dispatch to `$line[1]`. Nested subcommand dispatch
/// blocks already use `$line[1]` and are untouched; the three rewritten
/// patterns are unique to the root block (pinned by the test below — delete
/// this whole workaround once upstream fixes the generator).
fn fix_zsh_root_prompt_positional(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    script
        .lines()
        // "prompt" is the clap arg id of the root positional.
        .filter(|line| !line.starts_with("'::prompt -- "))
        .for_each(|line| {
            out.push_str(line);
            out.push('\n');
        });
    for (from, to) in [
        (
            r#"words=($line[2] "${words[@]}")"#,
            r#"words=($line[1] "${words[@]}")"#,
        ),
        (
            r#"curcontext="${curcontext%:*:*}:qidi-command-$line[2]:""#,
            r#"curcontext="${curcontext%:*:*}:qidi-command-$line[1]:""#,
        ),
        (r#"case $line[2] in"#, r#"case $line[1] in"#),
    ] {
        out = out.replacen(from, to, 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generate a completion script exactly like `run` does.
    fn script(shell: Shell) -> String {
        let mut cmd = PagerArgs::command();
        let mut buf = Vec::new();
        generate(shell, &mut cmd, "qidi", &mut buf);
        String::from_utf8(buf).expect("completion script is UTF-8")
    }

    /// Generate (and for zsh, post-process) exactly what `run` emits.
    fn emitted(shell: Shell) -> String {
        let raw = script(shell);
        if shell == Shell::Zsh {
            fix_zsh_root_prompt_positional(&raw)
        } else {
            raw
        }
    }

    /// Bash must register `qidi` and must not register `grok`.
    #[test]
    fn bash_completions_register_qidi_only() {
        let script = emitted(Shell::Bash);
        // clap_complete indents the registration lines inside an `if` block.
        let registers = |cmd: &str| {
            script.lines().any(|line| {
                line.trim_start().starts_with("complete ")
                    && line.trim_end().ends_with(&format!(" {cmd}"))
            })
        };
        assert!(
            registers("qidi"),
            "bash script must register qidi via `complete … qidi`"
        );
        assert!(!registers("grok"), "bash script must not register grok");
    }

    // The optional `[PROMPT]` positional (app/cli.rs) makes clap_complete emit
    // a `::prompt` slot before the subcommand slot and dispatch on `$line[2]`,
    // so `qidi worktree <TAB>` re-offered every top-level command (upstream
    // clap-rs/clap#6282).
    #[test]
    fn zsh_completions_drop_prompt_slot_and_dispatch_on_line_1() {
        let raw = script(Shell::Zsh);
        // Preconditions: the workaround is still needed. If these start
        // failing, clap_complete fixed the positional handling — delete
        // `fix_zsh_root_prompt_positional` instead of updating the test.
        assert!(raw.contains("'::prompt -- "), "raw script has prompt slot");
        assert!(
            raw.contains("case $line[2] in"),
            "raw root dispatch on $line[2]"
        );

        let fixed = fix_zsh_root_prompt_positional(&raw);
        assert!(
            !fixed.contains("::prompt"),
            "prompt positional must not appear in the emitted zsh script"
        );
        assert!(
            !fixed.contains("$line[2]"),
            "root dispatch must be shifted to $line[1]"
        );
        assert!(
            fixed.contains(r#"curcontext="${curcontext%:*:*}:qidi-command-$line[1]:""#),
            "root dispatch context must use $line[1]"
        );
        // Subcommand dispatch blocks (already on $line[1]) must survive.
        assert!(
            fixed.contains("qidi-worktree-command-$line[1]"),
            "nested subcommand dispatch must be untouched"
        );
        // The subcommand list itself must still be offered at the root.
        assert!(fixed.contains("_qidi_commands"), "root command list intact");
    }

    /// zsh product carries qidi naming only — no grok registration anywhere.
    #[test]
    fn zsh_completions_use_qidi_names_only() {
        let fixed = emitted(Shell::Zsh);
        assert!(
            fixed.contains("_qidi_commands"),
            "root command list uses qidi"
        );
        assert!(
            fixed.contains("qidi-worktree-command"),
            "nested dispatch uses qidi"
        );
        assert!(!fixed.contains("_grok_commands"), "no grok command list");
        assert!(
            !fixed.contains("grok-worktree-command"),
            "no grok nested dispatch"
        );
        assert!(
            !fixed.contains("compdef _grok grok"),
            "zsh must not register grok"
        );
    }

    /// No emitted shell script registers `grok` (the legacy binary alias).
    #[test]
    fn no_shell_script_registers_grok() {
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            let script = emitted(shell);
            for needle in [
                "complete -F _grok",
                "compdef _grok grok",
                "complete -c grok",
                "CommandName 'grok'",
                "CommandName \"grok\"",
            ] {
                assert!(
                    !script.contains(needle),
                    "{shell:?} script must not contain {needle:?}"
                );
            }
        }
    }
}
