//! Reviewed file patch proposals scoped strictly inside the current working
//! directory. Proposing never mutates disk; `/apply` verifies byte-for-byte
//! freshness against the snapshot before writing.
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{Mode, OFlags, openat};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_PATCH_FILE: usize = 128 * 1024;

/// One validated, unapplied file edit awaiting explicit human `/apply`.
#[derive(Clone, Debug)]
pub struct PendingPatch {
    /// Canonicalized target path inside the working directory.
    pub path: PathBuf,
    /// Relative path label for display.
    pub display: String,
    /// Short human-readable summary of the proposed change.
    pub summary: String,
    /// `None` means creating a brand-new file (must still not exist on `/apply`).
    expected: Option<Vec<u8>>,
    updated: Vec<u8>,
    removed_lines: Vec<String>,
    added_lines: Vec<String>,
}

fn validate_target(cwd: &Path, raw: &str) -> Result<(PathBuf, String)> {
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
    let parent = candidate
        .parent()
        .context("missing parent directory")?
        .canonicalize()
        .context("parent directory does not exist")?;
    ensure!(parent.starts_with(&root), "path escapes working directory");
    let file_name = candidate.file_name().context("missing file name")?;
    let resolved = parent.join(file_name);
    if let Ok(meta) = std::fs::symlink_metadata(&resolved) {
        ensure!(!meta.file_type().is_symlink(), "symlinks are not allowed");
        ensure!(meta.file_type().is_file(), "target is not a regular file");
    }
    let display = resolved
        .strip_prefix(&root)
        .unwrap_or(rel)
        .to_string_lossy()
        .into_owned();
    Ok((resolved, display))
}

fn read_snapshot(path: &Path) -> Result<Vec<u8>> {
    let fd = openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| anyhow::anyhow!("cannot open target file"))?;
    let file = File::from(fd);
    ensure!(file.metadata()?.is_file(), "target is not a regular file");
    let mut buf = Vec::new();
    file.take(MAX_PATCH_FILE as u64 + 1).read_to_end(&mut buf)?;
    ensure!(
        buf.len() <= MAX_PATCH_FILE,
        "file exceeds 128 KiB patch cap"
    );
    ensure!(!buf.contains(&0), "binary file cannot be patched");
    Ok(buf)
}

pub(super) fn prepare(cwd: &Path, raw_args: &str) -> (Value, Option<PendingPatch>) {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        path: String,
        #[serde(default)]
        old_text: String,
        new_text: String,
        summary: String,
    }
    let Ok(args) = serde_json::from_str::<Args>(raw_args) else {
        return (
            json!({"error": "expected {\"path\": \"relative/file\", \"old_text\": \"...\", \"new_text\": \"...\", \"summary\": \"...\"}"}),
            None,
        );
    };
    match build(
        cwd,
        &args.path,
        &args.old_text,
        &args.new_text,
        &args.summary,
    ) {
        Ok(patch) => {
            let payload = json!({
                "status": "queued_for_review",
                "path": patch.display,
                "summary": patch.summary,
                "added_lines": patch.added_lines.len(),
                "removed_lines": patch.removed_lines.len(),
                "note": "Diff validated and shown to the user. It has NOT been written yet; the user must run /apply."
            });
            (payload, Some(patch))
        }
        Err(err) => (json!({"error": err.to_string()}), None),
    }
}

fn build(
    cwd: &Path,
    path: &str,
    old_text: &str,
    new_text: &str,
    summary: &str,
) -> Result<PendingPatch> {
    ensure!(
        new_text.len() <= MAX_PATCH_FILE,
        "new_text exceeds 128 KiB patch cap"
    );
    ensure!(
        !summary.trim().is_empty() && summary.len() <= 200,
        "summary must be 1..200 non-empty bytes"
    );
    let (resolved, display) = validate_target(cwd, path)?;
    let exists = std::fs::symlink_metadata(&resolved).is_ok();
    let (expected, updated) = if !exists {
        ensure!(
            old_text.is_empty(),
            "file does not exist; use empty old_text to create a new file"
        );
        (None, new_text.as_bytes().to_vec())
    } else {
        let bytes = read_snapshot(&resolved)?;
        let current = String::from_utf8(bytes.clone()).context("target is not valid UTF-8")?;
        ensure!(
            !old_text.is_empty(),
            "file already exists; provide unique old_text to replace"
        );
        let matches = current.matches(old_text).count();
        ensure!(matches != 0, "old_text not found in file");
        ensure!(
            matches == 1,
            "old_text matched {matches} times; include more surrounding lines"
        );
        let next = current.replacen(old_text, new_text, 1);
        ensure!(next.len() <= MAX_PATCH_FILE, "patched file exceeds 128 KiB");
        ensure!(next != current, "patch produces no change");
        (Some(bytes), next.into_bytes())
    };
    let removed_lines: Vec<String> = old_text.lines().map(ToOwned::to_owned).collect();
    let added_lines: Vec<String> = new_text.lines().map(ToOwned::to_owned).collect();
    Ok(PendingPatch {
        path: resolved,
        display,
        summary: summary.trim().to_owned(),
        expected,
        updated,
        removed_lines,
        added_lines,
    })
}

impl PendingPatch {
    /// True when this patch creates a brand-new file rather than editing an existing one.
    pub fn is_new_file(&self) -> bool {
        self.expected.is_none()
    }

    /// Lines removed by the proposed replacement.
    pub fn removed_lines(&self) -> &[String] {
        &self.removed_lines
    }

    /// Lines added by the proposed replacement or new file.
    pub fn added_lines(&self) -> &[String] {
        &self.added_lines
    }

    /// Apply only a caller-approved, exact transition of one cwd file.
    /// Compare complete bytes, including newlines, before the usual disk checks.
    /// The approval must come from the caller, never a model or rendered diff.
    pub fn apply_exact(
        self,
        cwd: &Path,
        name: &str,
        before: Option<&str>,
        after: &str,
    ) -> Result<String> {
        ensure!(
            !name.is_empty()
                && !name.contains('/')
                && self.display == name
                && self.path == cwd.canonicalize()?.join(name)
                && self.expected.as_deref() == before.map(str::as_bytes)
                && self.updated == after.as_bytes(),
            "pending patch differs from the approved path or bytes"
        );
        self.apply()
    }

    /// Re-verify freshness and symlink safety, then write the file atomically.
    pub fn apply(self) -> Result<String> {
        match &self.expected {
            None => {
                let fd = openat(
                    rustix::fs::CWD,
                    &self.path,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::from_raw_mode(0o644),
                )
                .map_err(|_| anyhow::anyhow!("file already exists or cannot be created safely"))?;
                let mut file = File::from(fd);
                file.write_all(&self.updated)?;
                file.sync_all()?;
            }
            Some(snapshot) => {
                let current = read_snapshot(&self.path)
                    .context("target file changed or disappeared before /apply")?;
                if &current != snapshot {
                    bail!("file changed on disk since patch was proposed · regenerate patch");
                }
                let parent = self.path.parent().context("missing parent directory")?;
                let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
                tmp.write_all(&self.updated)?;
                tmp.as_file().sync_all()?;
                tmp.persist(&self.path)
                    .map_err(|e| anyhow::anyhow!("atomic replace failed: {}", e.error))?;
            }
        }
        Ok(format!(
            "Applied patch to {} (+{} / -{} lines)",
            self.display,
            self.added_lines.len(),
            self.removed_lines.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_approval_binds_root_name_and_both_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (_, patch) = prepare(
            root,
            r#"{"path":"demo","old_text":"","new_text":"one","summary":"create"}"#,
        );
        let create = patch.unwrap();
        assert!(
            create
                .clone()
                .apply_exact(other.path(), "demo", None, "one")
                .is_err()
        );
        assert!(
            create
                .clone()
                .apply_exact(root, "elsewhere", None, "one")
                .is_err()
        );
        assert!(
            create
                .clone()
                .apply_exact(root, "demo", None, "one\n")
                .is_err()
        );
        assert!(!root.join("demo").exists());
        create.apply_exact(root, "demo", None, "one").unwrap();

        let (_, patch) = prepare(
            root,
            r#"{"path":"demo","old_text":"one","new_text":"two","summary":"edit"}"#,
        );
        let edit = patch.unwrap();
        assert!(edit.clone().apply_exact(root, "demo", None, "two").is_err());
        assert!(
            edit.clone()
                .apply_exact(root, "demo", Some("other"), "two")
                .is_err()
        );
        assert_eq!(std::fs::read(root.join("demo")).unwrap(), b"one");
        edit.apply_exact(root, "demo", Some("one"), "two").unwrap();
        assert_eq!(std::fs::read(root.join("demo")).unwrap(), b"two");
    }

    #[test]
    fn patch_validates_uniqueness_freshness_and_atomic_apply() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Create new file
        let (res, pending) = prepare(
            root,
            r#"{"path":"main.go","old_text":"","new_text":"package main\n\nimport \"fmt\"\n","summary":"Create main.go"}"#,
        );
        assert_eq!(res["status"], "queued_for_review");
        assert!(!root.join("main.go").exists());
        let msg = pending.unwrap().apply().unwrap();
        assert!(msg.contains("main.go"));
        assert_eq!(
            std::fs::read_to_string(root.join("main.go")).unwrap(),
            "package main\n\nimport \"fmt\"\n"
        );

        // Edit existing file
        let (_, pending) = prepare(
            root,
            r#"{"path":"main.go","old_text":"import \"fmt\"","new_text":"import (\n\t\"fmt\"\n)","summary":"Block import"}"#,
        );
        let patch = pending.unwrap();
        // Concurrent disk edit must abort /apply cleanly
        let stale = patch.clone();
        std::fs::write(root.join("main.go"), "changed externally\n").unwrap();
        assert!(
            stale
                .apply()
                .unwrap_err()
                .to_string()
                .contains("changed on disk")
        );

        // Fresh edit succeeds
        std::fs::write(root.join("main.go"), "package main\n\nimport \"fmt\"\n").unwrap();
        patch.apply().unwrap();
        assert!(
            std::fs::read_to_string(root.join("main.go"))
                .unwrap()
                .contains("\t\"fmt\"")
        );

        // Path escape rejected
        let (bad, none) = prepare(
            root,
            r#"{"path":"../escape.txt","old_text":"","new_text":"x","summary":"Bad"}"#,
        );
        assert!(none.is_none() && bad["error"].is_string());
    }
}
