//! Small, review-only procedures. Match the whole user request before
//! delegating a single text choice. Names and shell structure stay local.
use crate::{Error, Reply, Result, error::require, reply};
use bd_context::selection::payload;
use bd_praxis::{Check, Step};
use serde::Deserialize;

pub(super) struct Recipe<'a> {
    script: &'a str,
    readme: Option<&'a str>,
}

pub(super) fn filename(name: &str, extension: &str) -> bool {
    name.len() <= 64
        && name.to_ascii_lowercase().ends_with(extension)
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

impl<'a> Recipe<'a> {
    pub fn select(goal: &'a str) -> Option<Self> {
        let goal = goal.trim().trim_end_matches('.');
        let lower = goal.to_ascii_lowercase();
        // ASCII folding preserves byte offsets, including the original case
        // of both filenames. Unknown modifiers require the general planner.
        for prefix in ["create a greeting script ", "write a hello world script "] {
            if lower.starts_with(prefix) {
                let script = &goal[prefix.len()..];
                return filename(script, ".sh").then_some(Self {
                    script,
                    readme: None,
                });
            }
        }
        let prefix = [
            "create a minimal demo in this directory. use exactly two steps, one for ",
            "create a minimal two-file demo in this directory: ",
            "create a minimal demo with ",
            "create a two-file demo with ",
            "create a hello world demo with ",
        ]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))?;
        let (separator, end) = if prefix.ends_with("one for ") {
            let rest = lower
                .strip_suffix(". include the filename in each step title")
                .unwrap_or(&lower);
            (" and one for ", rest.len())
        } else {
            (" and ", goal.len())
        };
        let tail = goal.get(prefix.len()..end)?;
        let split = tail.to_ascii_lowercase().find(separator)?;
        let script = &tail[..split];
        let readme = &tail[split + separator.len()..];
        (filename(script, ".sh") && filename(readme, ".md")).then_some(Self {
            script,
            readme: Some(readme),
        })
    }

    pub fn parse(&self, answer: &str) -> Result<Reply> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Choice {
            greeting: String,
        }
        let Choice { greeting } = serde_json::from_str(payload(answer))?;
        require!(
            Answer,
            !greeting.trim().is_empty()
                && greeting.len() <= 96
                && !greeting.chars().any(char::is_control),
            "expected a short single-line greeting"
        );
        let body = format!("printf '%s\\n' {}", quote(&greeting));
        let mut steps = vec![new_file(self.script, &["#!/bin/sh", &body], true)?];
        if let Some(readme) = self.readme {
            let run = format!("Run \x60./{}\x60 to print a greeting.", self.script);
            steps.push(new_file(readme, &["# Greeting demo", "", &run], false)?);
        }
        Ok(Reply::Plan(steps))
    }
}

/// Quote for exactly one shell evaluation, including embedded apostrophes.
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn new_file(name: &str, lines: &[&str], executable: bool) -> Result<Step> {
    // Both procedure types enter here. The generated command interpolates
    // only validated names. Model-supplied content is always literal data.
    require!(
        Answer,
        name.split('/').all(|part| filename(part, "")),
        "invalid project path"
    );
    require!(
        Answer,
        (1..=32).contains(&lines.len()) && lines.iter().all(|s| !s.contains(['\r', '\n'])),
        "expected one to thirty-two literal lines"
    );
    let args = lines
        .iter()
        .map(|line| quote(line))
        .collect::<Vec<_>>()
        .join(" ");
    // Reject existing entries (including dangling links). Scope noclobber
    // to the subshell so a staged step cannot change the user's shell options.
    let mut command =
        format!("[[ ! -e {name} && ! -L {name} ]] && (set -C && printf '%s\\n' {args} > {name})");
    if let Some((parent, _)) = name.split_once('/') {
        command = format!("[[ -d {parent} && ! -L {parent} ]] && {command}");
    }
    if executable {
        command.push_str(&format!(" && chmod u+x -- {name}"));
    }
    let mut step = Step {
        title: format!("Create {name}"),
        command,
        verify: String::new(),
        check: Check::FileExact {
            path: name.into(),
            text: lines.join("\n") + "\n",
            executable,
        },
    };
    reply::describe_check(&mut step)?;
    step.normalize()
        .map_err(|error| Error::Answer(error.to_string()))?;
    Ok(step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_case_and_rejects_extra_instructions_and_unsafe_paths() {
        let recipe = Recipe::select("Create a minimal demo with Run.sh and Guide.md").unwrap();
        assert_eq!(recipe.readme, Some("Guide.md"));
        assert_eq!(recipe.script, "Run.sh");
        for name in [
            "../run.sh",
            "-x.sh",
            "x;id.sh",
            "x.sh and run it",
            "a$x.sh",
            "a.sh\n",
        ] {
            let request = format!("Create a minimal demo with {name} and notes.md");
            assert!(Recipe::select(&request).is_none());
        }
        assert!(Recipe::select("Create a greeting script hi.sh in Python").is_none());
        assert!(Recipe::select("Create a greeting script hi.sh").is_some());
    }

    #[test]
    fn only_a_bounded_choice_can_supply_literal_content() {
        let recipe = Recipe::select("Create a greeting script run.sh").unwrap();
        for bad in [
            r#"{"greeting":"Hi","command":"pwd"}"#,
            r#"{"greeting":"a\nb"}"#,
            r#"{"greeting":"a","greeting":"b"}"#,
            r#"{"greeting":"\u202e"}"#,
        ] {
            assert!(recipe.parse(bad).is_err());
        }
        let Reply::Plan(steps) = recipe.parse(r#"{"greeting":"It's $HOME"}"#).unwrap() else {
            panic!()
        };
        assert_eq!(steps.len(), 1);
        assert!(
            matches!(&steps[0].check, Check::FileExact { executable:true, text, .. }
            if text == "#!/bin/sh\nprintf '%s\\n' 'It'\\''s $HOME'\n")
        );
    }
}
