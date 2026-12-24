//! A directory and its text files can be expressed as data. Build each
//! operation locally, validating the entire description before returning it.
use crate::{Reply, recipe, reply};
use anyhow::{Result, ensure};
use bd_context::{
    praxis::{Check, Step},
    selection::payload,
};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    folder: String,
    files: Vec<File>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    lines: Vec<String>,
    #[serde(default)]
    executable: bool,
}

/// Offer the normal step contract too, so a request for an existing tree,
/// a different parent or additional actions keeps all of its constraints.
pub(super) fn instructions(general: &str) -> String {
    format!(
        r#"For a new folder here with zero to eleven short text files, prefer data only: {{"folder":"demo","files":[{{"name":"note.txt","lines":["Hello"],"executable":false}}]}}. Each line ends in a newline. Use simple names without paths. Weft builds mkdir, literal writes and checks. For any other goal use this alternative instead:
{general}"#
    )
}

pub(super) fn parse(answer: &str) -> Result<Reply> {
    // Both top-level forms reject unknown fields, including a mixture of
    // steps and files. Never round-trip through a map that loses duplicates.
    let Ok(project) = serde_json::from_str::<Project>(payload(answer)) else {
        return reply::parse("/plan", answer);
    };
    ensure!(
        recipe::filename(&project.folder, ""),
        "invalid project directory name"
    );
    ensure!(project.files.len() <= 11, "project exceeds twelve steps");
    let folder = project.folder;
    let mut directory = Step {
        title: format!("Create {folder}"),
        command: format!("mkdir -- {folder}"),
        verify: String::new(),
        check: Check::Dir {
            path: folder.clone(),
        },
    };
    reply::describe_check(&mut directory)?;
    directory.normalize().map_err(anyhow::Error::msg)?;
    let mut steps = vec![directory];
    let mut names = BTreeSet::new();
    for file in project.files {
        ensure!(
            recipe::filename(&file.name, "") && names.insert(file.name.clone()),
            "invalid or repeated project filename"
        );
        let path = format!("{folder}/{}", file.name);
        let lines: Vec<_> = file.lines.iter().map(String::as_str).collect();
        steps.push(recipe::new_file(&path, &lines, file.executable)?);
    }
    Ok(Reply::Plan(steps))
}

#[test]
fn a_bad_entry_rejects_the_entire_project() {
    for invalid in [
        r#"{"folder":"../demo","files":[]}"#,
        r#"{"folder":"x","files":[],"steps":[]}"#,
        r#"{"folder":"x","files":[{"name":"a","lines":["ok"]},{"name":"a","lines":["again"]}]}"#,
        r#"{"folder":"x","files":[{"name":"a/b","lines":["x"]}]}"#,
        r#"{"folder":"x","files":[{"name":"a","lines":["one\ntwo"]}]}"#,
    ] {
        assert!(parse(invalid).is_err());
    }
}
