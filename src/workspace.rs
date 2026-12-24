//! Read-only workspace tools scoped to the current working directory.
//! Every path is canonicalized inside `cwd`, refuses symlinks and binary files,
//! and enforces strict byte, line and timeout limits.
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{Mode, OFlags, openat};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time::timeout};

const MAX_READ_BYTES: usize = 65536;
const MAX_RETURN_BYTES: usize = 12288;
const MAX_LINES: usize = 160;
const MAX_WALK_FILES: usize = 300;
const MAX_WALK_BYTES: usize = 4 << 20;
const MAX_FILE_SEARCH: u64 = 512 * 1024;
const MAX_MATCHES: usize = 25;
const MAX_GIT_BYTES: usize = 12288;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".venv", "__pycache__"];

fn resolve_inside(cwd: &Path, raw: &str) -> Result<(PathBuf, String)> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "path is required");
    ensure!(
        !trimmed.chars().any(char::is_control),
        "invalid characters in path"
    );
    let rel = Path::new(trimmed);
    ensure!(!rel.is_absolute(), "path must be relative to cwd");
    for comp in rel.components() {
        ensure!(
            !matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ),
            "path escapes working directory"
        );
    }
    let root = cwd
        .canonicalize()
        .context("working directory unavailable")?;
    let candidate = root.join(rel);
    let meta = std::fs::symlink_metadata(&candidate).context("path not found")?;
    ensure!(!meta.file_type().is_symlink(), "symlinks are not allowed");
    let canonical = candidate
        .canonicalize()
        .context("path cannot be resolved")?;
    ensure!(
        canonical.starts_with(&root),
        "path escapes working directory"
    );
    let display = canonical
        .strip_prefix(&root)
        .unwrap_or(rel)
        .to_string_lossy()
        .into_owned();
    Ok((canonical, display))
}

fn read_regular_utf8(path: &Path) -> Result<(String, bool)> {
    let fd = openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| anyhow::anyhow!("cannot open file"))?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "not a regular file");
    let mut buf = Vec::new();
    file.take(MAX_READ_BYTES as u64 + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() > MAX_READ_BYTES;
    if truncated {
        buf.truncate(MAX_READ_BYTES);
    }
    ensure!(!buf.contains(&0), "binary file is not supported");
    let text = String::from_utf8(buf).context("file is not valid UTF-8")?;
    Ok((text, truncated))
}

pub(super) fn run_read_file(cwd: &Path, raw_args: &str, notify: impl FnOnce(&str)) -> Value {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        path: String,
        #[serde(default)]
        start_line: Option<usize>,
        #[serde(default)]
        max_lines: Option<usize>,
    }
    let Ok(args) = serde_json::from_str::<Args>(raw_args) else {
        return json!({"error": "expected {\"path\": \"relative/file\", \"start_line\"?: 1, \"max_lines\"?: 80}"});
    };
    let (resolved, display) = match resolve_inside(cwd, &args.path) {
        Ok(ok) => ok,
        Err(err) => return json!({"error": err.to_string()}),
    };
    notify(&format!("Reading file {display}"));
    let (text, file_truncated) = match read_regular_utf8(&resolved) {
        Ok(ok) => ok,
        Err(err) => return json!({"error": err.to_string()}),
    };
    let start = args.start_line.unwrap_or(1).max(1);
    let limit = args.max_lines.unwrap_or(80).clamp(1, MAX_LINES);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let mut out = String::new();
    let mut end_line = start.saturating_sub(1);
    let mut truncated = file_truncated;
    for (idx, line) in lines.iter().enumerate().skip(start - 1) {
        if end_line - (start - 1) >= limit {
            truncated = true;
            break;
        }
        let numbered = format!("{}: {line}\n", idx + 1);
        if out.len() + numbered.len() > MAX_RETURN_BYTES {
            truncated = true;
            break;
        }
        out.push_str(&numbered);
        end_line = idx + 1;
    }
    json!({
        "path": display,
        "start_line": start,
        "end_line": end_line,
        "total_lines": total,
        "truncated": truncated,
        "content": out
    })
}

pub(super) fn run_search_files(cwd: &Path, raw_args: &str, notify: impl FnOnce(&str)) -> Value {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        query: String,
        #[serde(default)]
        path: Option<String>,
    }
    let Ok(args) = serde_json::from_str::<Args>(raw_args) else {
        return json!({"error": "expected {\"query\": \"text\", \"path\"?: \"relative/dir\"}"});
    };
    let needle = args.query.trim();
    if needle.is_empty() || needle.len() > 200 {
        return json!({"error": "query must be 1..200 non-empty bytes"});
    }
    let root = match cwd.canonicalize() {
        Ok(root) => root,
        Err(err) => return json!({"error": err.to_string()}),
    };
    let start_dir = if let Some(sub) = args.path.as_deref().filter(|s| !s.trim().is_empty()) {
        match resolve_inside(cwd, sub) {
            Ok((p, _)) => p,
            Err(err) => return json!({"error": err.to_string()}),
        }
    } else {
        root.clone()
    };
    notify(&format!("Searching files for {needle}"));
    let lower_needle = needle.to_ascii_lowercase();
    let mut matches = Vec::new();
    let mut scanned = 0usize;
    let mut scanned_bytes = 0usize;
    let mut truncated = false;
    let mut stack = vec![start_dir];
    while let Some(dir) = stack.pop() {
        if scanned >= MAX_WALK_FILES
            || scanned_bytes >= MAX_WALK_BYTES
            || matches.len() >= MAX_MATCHES
        {
            truncated = true;
            break;
        }
        if dir.is_file() {
            search_one(
                &root,
                &dir,
                &lower_needle,
                &mut matches,
                &mut scanned,
                &mut scanned_bytes,
            );
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children.into_iter().rev() {
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if meta.is_dir() {
                if name.starts_with('.') || SKIP_DIRS.contains(&name) {
                    continue;
                }
                stack.push(child);
            } else if meta.is_file() && meta.len() <= MAX_FILE_SEARCH {
                search_one(
                    &root,
                    &child,
                    &lower_needle,
                    &mut matches,
                    &mut scanned,
                    &mut scanned_bytes,
                );
                if matches.len() >= MAX_MATCHES
                    || scanned >= MAX_WALK_FILES
                    || scanned_bytes >= MAX_WALK_BYTES
                {
                    truncated = true;
                    break;
                }
            }
        }
    }
    json!({
        "query": needle,
        "scanned_files": scanned,
        "truncated": truncated,
        "matches": matches
    })
}

fn search_one(
    root: &Path,
    path: &Path,
    lower_needle: &str,
    matches: &mut Vec<Value>,
    scanned: &mut usize,
    scanned_bytes: &mut usize,
) {
    let Ok((text, _)) = read_regular_utf8(path) else {
        return;
    };
    *scanned += 1;
    *scanned_bytes += text.len();
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    for (idx, line) in text.lines().enumerate() {
        if line.to_ascii_lowercase().contains(lower_needle) {
            let snippet: String = line.trim().chars().take(200).collect();
            matches.push(json!({"path": rel, "line": idx + 1, "text": snippet}));
            if matches.len() >= MAX_MATCHES {
                return;
            }
        }
    }
}

async fn run_git(cwd: &Path, args: &[&str]) -> Result<(String, bool)> {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = timeout(Duration::from_secs(3), cmd.output())
        .await
        .context("git command timed out")?
        .context("git unavailable")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let first = err.lines().next().unwrap_or("git command failed").trim();
        bail!("{first}");
    }
    let truncated = output.stdout.len() > MAX_GIT_BYTES;
    let slice = &output.stdout[..output.stdout.len().min(MAX_GIT_BYTES)];
    let text = String::from_utf8_lossy(slice).into_owned();
    Ok((text, truncated))
}

pub(super) async fn run_git_status(cwd: &Path, notify: impl FnOnce(&str)) -> Value {
    notify("Checking git status");
    match run_git(cwd, &["status", "--short", "--branch"]).await {
        Ok((output, truncated)) => json!({"output": output, "truncated": truncated}),
        Err(err) => json!({"error": err.to_string()}),
    }
}

pub(super) async fn run_git_diff(cwd: &Path, raw_args: &str, notify: impl FnOnce(&str)) -> Value {
    #[derive(Deserialize, Default)]
    #[serde(deny_unknown_fields)]
    struct Args {
        #[serde(default)]
        staged: bool,
        #[serde(default)]
        path: Option<String>,
    }
    let args = if raw_args.trim().is_empty() || raw_args.trim() == "{}" {
        Args::default()
    } else {
        match serde_json::from_str::<Args>(raw_args) {
            Ok(a) => a,
            Err(_) => {
                return json!({"error": "expected {\"staged\"?: bool, \"path\"?: \"relative/file\"}"});
            }
        }
    };
    let target = if let Some(raw) = args.path.as_deref().filter(|s| !s.trim().is_empty()) {
        match resolve_inside(cwd, raw) {
            Ok((_, display)) => Some(display),
            Err(err) => return json!({"error": err.to_string()}),
        }
    } else {
        None
    };
    notify(if args.staged {
        "Checking git diff (staged)"
    } else {
        "Checking git diff"
    });
    let mut git_args = vec!["diff", "--no-ext-diff", "--no-textconv"];
    if args.staged {
        git_args.push("--staged");
    }
    if let Some(ref rel) = target {
        git_args.push("--");
        git_args.push(rel.as_str());
    }
    match run_git(cwd, &git_args).await {
        Ok((output, truncated)) => json!({
            "staged": args.staged,
            "path": target,
            "output": output,
            "truncated": truncated
        }),
        Err(err) => json!({"error": err.to_string()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn read_and_search_enforce_cwd_boundary_and_reject_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.rs"),
            "fn main() {\n    println!(\"hello\");\n}\n",
        )
        .unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::write(root.join("target/ignored.rs"), "println!(\"hello\")").unwrap();
        symlink("/etc/hostname", root.join("link")).unwrap();

        let ok = run_read_file(
            root,
            r#"{"path":"main.rs","start_line":2,"max_lines":1}"#,
            |_| {},
        );
        assert_eq!(ok["content"], "2:     println!(\"hello\");\n");
        assert_eq!(ok["truncated"], true);

        assert!(run_read_file(root, r#"{"path":"../etc/passwd"}"#, |_| {})["error"].is_string());
        assert!(run_read_file(root, r#"{"path":"/etc/passwd"}"#, |_| {})["error"].is_string());
        assert!(run_read_file(root, r#"{"path":"link"}"#, |_| {})["error"].is_string());

        let found = run_search_files(root, r#"{"query":"HELLO"}"#, |_| {});
        let hits = found["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["path"], "main.rs");
        assert_eq!(hits[0]["line"], 2);
    }
}
