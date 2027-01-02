//! Reviewed file patch proposals scoped strictly inside the current working
//! directory. Proposing never mutates disk; `/apply` verifies byte-for-byte
//! freshness against the snapshot before writing.
use crate::{Error, Result, error::require};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

mod target;
use target::{FileIdentity, Target, no_extended_attributes, read_snapshot, validate_target};

const MAX_PATCH_FILE: usize = 128 * 1024;

/// One validated, unapplied file edit awaiting explicit human `/apply`.
#[derive(Clone, Debug)]
pub struct PendingPatch {
    /// Relative path for display.
    label: String,
    summary: String,
    /// `None` means creating a brand-new file (must still not exist on `/apply`).
    expected: Option<Vec<u8>>,
    updated: Vec<u8>,
    target: Box<Target>,
    identity: Option<Box<FileIdentity>>,
    removed_lines: Vec<String>,
    added_lines: Vec<String>,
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
                "path": patch.label,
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
    require!(
        Patch,
        new_text.len() <= MAX_PATCH_FILE,
        "new_text exceeds 128 KiB patch cap"
    );
    require!(
        Patch,
        !summary.trim().is_empty() && summary.len() <= 200,
        "summary must be 1..200 non-empty bytes"
    );
    require!(
        Patch,
        !new_text.contains('\0'),
        "binary file cannot be patched"
    );
    let (target, label) = validate_target(cwd, path)?;
    let dir = target.open_parent()?;
    let snapshot = read_snapshot(&dir, &target.name)?;
    let (expected, updated, identity) = if let Some((bytes, identity)) = snapshot {
        let current = String::from_utf8(bytes.clone())
            .map_err(|_| Error::Patch("target is not valid UTF-8".into()))?;
        require!(
            Patch,
            !old_text.is_empty(),
            "file already exists; provide unique old_text to replace"
        );
        let matches = current.matches(old_text).count();
        require!(Patch, matches != 0, "old_text not found in file");
        require!(
            Patch,
            matches == 1,
            "old_text matched {matches} times; include more surrounding lines"
        );
        let next = current.replacen(old_text, new_text, 1);
        require!(
            Patch,
            next.len() <= MAX_PATCH_FILE,
            "patched file exceeds 128 KiB"
        );
        require!(Patch, next != current, "patch produces no change");
        (Some(bytes), next.into_bytes(), Some(identity))
    } else {
        require!(
            Patch,
            old_text.is_empty(),
            "file does not exist; use empty old_text to create a new file"
        );
        (None, new_text.as_bytes().to_vec(), None)
    };
    let removed_lines: Vec<String> = old_text.lines().map(ToOwned::to_owned).collect();
    let added_lines: Vec<String> = new_text.lines().map(ToOwned::to_owned).collect();
    Ok(PendingPatch {
        label,
        summary: summary.trim().to_owned(),
        expected,
        updated,
        target: Box::new(target),
        identity: identity.map(Box::new),
        removed_lines,
        added_lines,
    })
}

impl PendingPatch {
    /// Canonical target path inside the reviewed working directory.
    pub fn path(&self) -> PathBuf {
        self.target.path()
    }

    /// Target path relative to the working directory, for display.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The model's short description of the change.
    pub fn summary(&self) -> &str {
        &self.summary
    }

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
        require!(
            Patch,
            !name.is_empty()
                && !name.contains('/')
                && self.label == name
                && self.path() == cwd.canonicalize()?.join(name)
                && self.expected.as_deref() == before.map(str::as_bytes)
                && self.updated == after.as_bytes(),
            "pending patch differs from the approved path or bytes"
        );
        self.apply()
    }

    /// Re-verify freshness and symlink safety, then write the file atomically.
    pub fn apply(self) -> Result<String> {
        let dir = self.target.open_parent()?;
        self.verify(&dir)?;
        let anchored_parent = Target::anchored_parent(&dir);
        let mut builder = tempfile::Builder::new();
        if self.expected.is_none() {
            builder.permissions(fs::Permissions::from_mode(0o644));
        }
        let mut tmp = builder.tempfile_in(&anchored_parent)?;
        if let Some(identity) = &self.identity {
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(identity.mode & 0o777))?;
            let m = tmp.as_file().metadata()?;
            require!(
                Patch,
                m.uid() == identity.uid && m.gid() == identity.gid,
                "replacement would change file ownership"
            );
            no_extended_attributes(rustix::fs::flistxattr_query(tmp.as_file()))?;
        }
        tmp.write_all(&self.updated)?;
        tmp.as_file().sync_all()?;
        // Recheck directory pathname and exact bytes after the temporary write.
        // Holding the descriptor avoids re-resolving a replaced ancestor.
        let _ = self.target.open_parent()?;
        self.verify(&dir)?;
        let anchored_path = anchored_parent.join(&self.target.name);
        if self.expected.is_none() {
            tmp.persist_noclobber(anchored_path).map_err(|e| {
                Error::Patch(format!(
                    "file already exists or cannot be created safely: {}",
                    e.error
                ))
            })?;
        } else {
            tmp.persist(anchored_path)
                .map_err(|e| Error::Patch(format!("atomic replace failed: {}", e.error)))?;
        }
        Ok(format!(
            "Applied patch to {} (+{} / -{} lines)",
            self.label,
            self.added_lines.len(),
            self.removed_lines.len()
        ))
    }
    fn verify(&self, dir: &File) -> Result<()> {
        let current = read_snapshot(dir, &self.target.name)
            .map_err(|e| e.during("target file changed or disappeared before /apply"))?;
        match (&self.expected, &self.identity, current) {
            (None, None, None) => Ok(()),
            (Some(expected), Some(identity), Some((bytes, actual)))
                if *expected == bytes && **identity == actual =>
            {
                Ok(())
            }
            _ => Err(Error::Patch(
                "file changed on disk since patch was proposed · regenerate patch".into(),
            )),
        }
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
    fn patch_refuses_parent_swaps_and_preserves_mode() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("run"), "one").unwrap();
        fs::set_permissions(nested.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(other.path().join("run"), "one").unwrap();
        let (_, edit) = prepare(
            root,
            r#"{"path":"nested/run","old_text":"one","new_text":"two","summary":"edit"}"#,
        );
        let (_, create) = prepare(
            root,
            r#"{"path":"nested/new","old_text":"","new_text":"new","summary":"create"}"#,
        );
        fs::rename(&nested, root.join("moved")).unwrap();
        symlink(other.path(), &nested).unwrap();
        assert!(edit.unwrap().apply().is_err());
        assert!(create.unwrap().apply().is_err());
        assert_eq!(fs::read(other.path().join("run")).unwrap(), b"one");
        assert!(!other.path().join("new").exists());
        fs::remove_file(&nested).unwrap();
        fs::rename(root.join("moved"), &nested).unwrap();
        let (_, patch) = prepare(
            root,
            r#"{"path":"nested/run","old_text":"one","new_text":"two","summary":"edit"}"#,
        );
        patch.unwrap().apply().unwrap();
        assert_eq!(fs::read(nested.join("run")).unwrap(), b"two");
        assert_eq!(
            fs::metadata(nested.join("run")).unwrap().mode() & 0o777,
            0o755
        );

        let (_, patch) = prepare(
            root,
            r#"{"path":"nested/run","old_text":"two","new_text":"three","summary":"edit"}"#,
        );
        // Identical bytes in a different inode do not satisfy this review.
        fs::rename(nested.join("run"), nested.join("saved")).unwrap();
        fs::write(nested.join("run"), "two").unwrap();
        assert!(patch.unwrap().apply().is_err());
        assert_eq!(fs::read(nested.join("run")).unwrap(), b"two");
        fs::hard_link(nested.join("run"), nested.join("alias")).unwrap();
        assert!(
            prepare(
                root,
                r#"{"path":"nested/run","old_text":"two","new_text":"three","summary":"edit"}"#
            )
            .1
            .is_none()
        );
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
