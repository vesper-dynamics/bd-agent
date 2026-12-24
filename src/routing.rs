//! Narrow the already permitted tool set for one question. No rule here can
//! run an observer, expand the host registry or authorize an effect.
use crate::tools;
use bd_context::skills;
use serde_json::Value;

/// Only the last component is requested. Keep parent directories private.
pub(crate) fn asks_basename(question: &str) -> bool {
    let words = skills::normalize(question);
    let request = words.strip_suffix(" one short line").unwrap_or(&words);
    matches!(
        request,
        "what is the basename of the current working directory"
            | "what is the basename of my current directory"
            | "what is the basename of the current directory"
            | "what is the name of the current directory"
    )
}

pub(crate) fn offered(question: &str, ids: &[&str], grounded: bool, task: bool) -> Vec<Value> {
    if grounded {
        return Vec::new();
    }

    let normalized = skills::normalize(question);
    let words = |terms: &[&str]| normalized.split_whitespace().any(|w| terms.contains(&w));
    let workspace = words(&[
        "file",
        "files",
        "read",
        "write",
        "edit",
        "create",
        "change",
        "find",
        "search",
        "directory",
        "path",
        "git",
        "repository",
        "workspace",
    ]);
    let local = words(&[
        "i",
        "my",
        "our",
        "this",
        "here",
        "machine",
        "system",
        "host",
        "installed",
        "local",
        "current",
        "running",
        "using",
        "available",
        "weft",
    ]);

    let names: &[&str] = if task && !workspace {
        // A question about the ledger has no implicit access to a new observer.
        &[]
    } else if question.starts_with("My last shell command was:\n") {
        &[
            "shell_context",
            "read_file",
            "search_files",
            "inspect_host",
            "propose_command",
        ]
    } else if (words(&["basename", "cwd"]) || normalized.contains("current working directory"))
        && !words(&[
            "create", "write", "change", "edit", "find", "search", "list", "read",
        ])
    {
        &["shell_context"]
    } else if normalized.contains("propose patch") && !normalized.contains("propose command") {
        &["read_file", "propose_patch"]
    } else if words(&["git"]) {
        &[
            "git_status",
            "git_diff",
            "read_file",
            "search_files",
            "propose_patch",
            "propose_command",
        ]
    } else if workspace {
        &[
            "read_file",
            "search_files",
            "shell_context",
            "propose_patch",
            "propose_command",
        ]
    } else if !local
        && (normalized.contains("what does ")
            || normalized.starts_with("what is ")
            || normalized.starts_with("explain ")
            || normalized.starts_with("how does ")
            || normalized.starts_with("define ")
            || normalized.starts_with("say "))
    {
        &[]
    } else if skills::select(question).is_some_and(|g| ids.contains(&g.id)) {
        &["inspect_host", "read_guide", "propose_command"]
    } else {
        // Ambiguous requests keep the existing general capability set.
        return tools::definitions(ids);
    };

    if names.is_empty() {
        return Vec::new();
    }
    tools::definitions(ids)
        .into_iter()
        .filter(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| names.contains(&name))
        })
        .collect()
}

/// The fallback must remain a subset of this round's choices.
pub(crate) fn compact(defs: &[Value], question: &str) -> Vec<Value> {
    let lower = question.to_ascii_lowercase();
    let other = if lower.contains("propose_patch") {
        "propose_patch"
    } else if lower.contains("git") {
        if lower.contains("diff") {
            "git_diff"
        } else {
            "git_status"
        }
    } else if lower.contains("search") || lower.contains("find ") {
        "search_files"
    } else if lower.contains("file") || lower.contains("read ") {
        "read_file"
    } else {
        "propose_command"
    };
    defs.iter()
        .filter(|d| d["function"]["name"] == "inspect_host" || d["function"]["name"] == other)
        .cloned()
        .collect()
}

#[test]
fn narrow_tools_never_reappear_under_budget_pressure() {
    let ids = &["memory", "cpu"];
    for q in [
        "What does a pipe do?",
        "Explain POSIX pipes",
        "How does stdout work?",
    ] {
        assert!(offered(q, ids, false, false).is_empty());
    }
    assert!(offered("what next", ids, false, true).is_empty());
    let defs = offered("Read file mem.txt", ids, false, false);
    let small = compact(&defs, "Read file mem.txt");
    assert_eq!(small.len(), 1);
    assert_eq!(small[0]["function"]["name"], "read_file");
    assert!(offered("What is my CPU?", ids, true, false).is_empty());
}
