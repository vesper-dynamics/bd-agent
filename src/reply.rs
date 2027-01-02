//! Strict structured responses. Decode into a complete candidate before any
//! step is validated by Brush or installed as the active plan.
use crate::{Error, Purpose, Result, error::require};
use bd_praxis::{Check, Step};
use serde::Deserialize;

/// Typed outcome of an agent operation. None of these execute commands or write files.
pub enum Reply {
    /// Streamed prose answer already emitted to the host.
    Answer,
    /// Validated shell command offered for explicit `Ctrl+X` staging.
    Proposal(String),
    /// Validated cwd-scoped file patch awaiting explicit `/apply`.
    Patch(crate::PendingPatch),
    /// Validated list of plan steps ready to install or revise a Praxis task.
    Plan(Vec<Step>),
}

use bd_context::selection::payload;

pub(super) fn parse(purpose: Purpose, text: &str) -> Result<Reply> {
    if purpose == Purpose::Selection {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fragment {
            replacement: String,
        }
        let Fragment { replacement } = serde_json::from_str(payload(text))?;
        require!(
            Answer,
            replacement.len() <= 4096 && !replacement.chars().any(char::is_control),
            "invalid replacement text"
        );
        Ok(Reply::Proposal(replacement))
    } else if purpose == Purpose::Edit {
        // Decode directly. A generic JSON map silently overwrites duplicate
        // command fields before the proposal validator ever sees them.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Edit {
            command: String,
        }
        let Edit { command: cmd } = serde_json::from_str(payload(text))?;
        require!(
            Answer,
            !cmd.trim().is_empty() && cmd.len() <= 4096 && !cmd.chars().any(char::is_control),
            "invalid command text"
        );
        Ok(Reply::Proposal(cmd))
    } else if matches!(purpose, Purpose::Plan | Purpose::Adapt) {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Plan {
            steps: Vec<Step>,
        }
        let Plan { mut steps } = serde_json::from_str(payload(text))?;
        require!(
            Answer,
            (1..=12).contains(&steps.len()),
            "{purpose} requires one to twelve steps"
        );
        for (i, step) in steps.iter_mut().enumerate() {
            step.normalize()
                .map_err(|e| Error::Answer(format!("{purpose} step {} invalid: {e}", i + 1)))?;
            describe_check(step)
                .map_err(|e| e.during(format!("{purpose} step {} inconsistent check", i + 1)))?;
        }
        Ok(Reply::Plan(steps))
    } else {
        Ok(Reply::Answer)
    }
}

#[test]
fn reject_invalid_structured_output() {
    assert!(parse(Purpose::Plan, r#"{"steps":[]}"#).is_err());
    assert!(parse(Purpose::Edit, r#"{"command":"a\nb"}"#).is_err());
    assert!(matches!(
        parse(Purpose::Edit, "```json\n{\"command\":\"pwd\"}\n```").unwrap(),
        Reply::Proposal(_)
    ));
}

#[test]
fn reject_ambiguous_commands_and_out_of_contract_plans() {
    for text in [
        r#"{"command":"echo first","command":"echo second"}"#,
        r#"{"command":"pwd","execute":true}"#,
    ] {
        assert!(parse(Purpose::Edit, text).is_err());
    }
    let step = r#"{"title":"demo","command":"pwd","verify":"check directory"}"#;
    for steps in [
        format!(r#"{{"steps":[{step}],"extra":true}}"#),
        format!(r#"{{"steps":[],"steps":[{step}]}}"#),
        format!(r#"{{"steps":[{}]}}"#, [step; 13].join(",")),
        r#"{"steps":[{"title":"a","command":"ls","command":"pwd","verify":"b"}]}"#.into(),
    ] {
        assert!(parse(Purpose::Adapt, &steps).is_err());
    }
}

#[test]
fn plans_preserve_formatting_and_name_rejected_step() {
    let answer = r#"{"steps":[{"title":"Write","command":"printf 'a\n\tb'","verify":"read"},{"title":"Show","command":"cat <<'END'\nexample\nEND","verify":"read"}]}"#;
    let Reply::Plan(steps) = parse(Purpose::Plan, answer).unwrap() else {
        panic!("expected plan")
    };
    assert_eq!(steps[0].command, "printf 'a\n\tb'");
    assert_eq!(steps[1].command, "cat <<'END'\nexample\nEND");
    let error = parse(Purpose::Adapt, &answer.replace("Show", "Show\\u202e"))
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("/adapt step 2 invalid: step title")
    );
}

/// Only show guarantees that the host will test. Keep exit-only criteria as
/// human review notes. A promised permission check cannot silently disappear.
pub(super) fn describe_check(step: &mut Step) -> Result<()> {
    let note = step.verify.to_ascii_lowercase();
    if [
        "executable",
        "execute bit",
        "execute permission",
        "chmod",
        "+x",
    ]
    .iter()
    .any(|s| note.contains(s))
    {
        require!(
            Answer,
            matches!(
                step.check,
                Check::Executable { .. }
                    | Check::FileExact {
                        executable: true,
                        ..
                    }
            ),
            "executable verification requires an owner execute check"
        );
    }
    let (path, label) = match &step.check {
        Check::ExitZero => return Ok(()),
        Check::File { path } => (path, "nonempty regular file"),
        Check::Dir { path } => (path, "directory"),
        Check::Cwd { path } => (path, "working directory"),
        Check::FileContains { path, .. } => (path, "contains expected text"),
        Check::Executable { path } => (path, "nonempty file and owner execute bit"),
        Check::FileExact {
            path, executable, ..
        } => (
            path,
            if *executable {
                "exact bytes and owner execute bit"
            } else {
                "exact bytes"
            },
        ),
        Check::EnvSet { name } => (name, "nonempty variable"),
    };
    step.verify = format!("{label} · {path}");
    require!(
        Answer,
        step.verify.len() <= 512,
        "verification label too long"
    );
    Ok(())
}

#[test]
fn a_nonempty_file_cannot_prove_executable_permission() {
    let weak = r#"{"steps":[{"title":"Save","command":"true","verify":"file is executable","check":{"kind":"file","path":"demo"}}]}"#;
    assert!(parse(Purpose::Plan, weak).is_err());
    let Reply::Plan(steps) =
        parse(Purpose::Adapt, &weak.replace("\"file\"", "\"executable\"")).unwrap()
    else {
        panic!()
    };
    assert!(steps[0].verify.contains("owner execute bit"));
}
