//! Git text for the model. bd-git owns the process, its limits and its errors.
use super::resolve_inside;
use bd_git::{
    Comparison,
    report::{self, Limits, Report, ReportError},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const GIT_LIMITS: Limits = Limits {
    max_bytes: 12288,
    timeout: Duration::from_secs(3),
};

/// Read from Git without blocking the session. Dropping this future stops Git.
async fn run_git(
    read: impl FnOnce(&dyn Fn() -> bool) -> Result<Report, ReportError> + Send + 'static,
) -> Result<Report, ReportError> {
    struct Cancel(Arc<AtomicBool>);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(cancelled.clone());
    tokio::task::spawn_blocking(move || read(&|| cancelled.load(Ordering::Relaxed)))
        .await
        .unwrap_or(Err(ReportError::Unavailable))
}

pub(crate) async fn run_git_status(cwd: &Path, notify: impl FnOnce(&str)) -> Value {
    notify("Checking git status");
    let cwd = cwd.to_owned();
    match run_git(move |cancelled| report::status(&cwd, GIT_LIMITS, cancelled)).await {
        Ok(Report { text, truncated }) => json!({"output": text, "truncated": truncated}),
        Err(err) => json!({"error": err.to_string()}),
    }
}

pub(crate) async fn run_git_diff(cwd: &Path, raw_args: &str, notify: impl FnOnce(&str)) -> Value {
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
    let comparison = if args.staged {
        Comparison::Staged
    } else {
        Comparison::Worktree
    };
    let (cwd, path) = (cwd.to_owned(), target.clone());
    let read = move |cancelled: &dyn Fn() -> bool| {
        report::diff(&cwd, comparison, path.as_deref(), GIT_LIMITS, cancelled)
    };
    match run_git(read).await {
        Ok(Report { text, truncated }) => json!({
            "staged": args.staged,
            "path": target,
            "output": text,
            "truncated": truncated
        }),
        Err(err) => json!({"error": err.to_string()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let done = std::process::Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap();
        assert!(done.success());
    }

    #[tokio::test]
    async fn git_tools_report_git_text_or_its_first_error_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let failed = run_git_status(root, |_| {}).await;
        assert!(
            failed["error"]
                .as_str()
                .unwrap()
                .starts_with("fatal: not a git repository")
        );
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("note"), "one\n").unwrap();
        git(root, &["add", "note"]);
        std::fs::write(root.join("note"), "two\n").unwrap();
        assert_eq!(
            run_git_status(root, |_| {}).await,
            json!({"output": "## No commits yet on main\nAM note\n", "truncated": false})
        );
        let diff = run_git_diff(root, r#"{"path":"note"}"#, |_| {}).await;
        assert_eq!(
            (&diff["staged"], &diff["path"]),
            (&json!(false), &json!("note"))
        );
        assert!(diff["output"].as_str().unwrap().ends_with("-one\n+two\n"));
        let staged = run_git_diff(root, r#"{"staged":true}"#, |_| {}).await;
        assert!(staged["path"].is_null());
        assert!(staged["output"].as_str().unwrap().ends_with("+one\n"));
    }

    /// A repository can make `git status` wait on its own monitor program.
    #[tokio::test]
    async fn dropping_a_git_tool_stops_its_process() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("note"), "one\n").unwrap();
        git(root, &["add", "note"]);
        let (monitor, file) = (root.join("monitor"), root.join("parent"));
        let script = format!(
            "#!/bin/sh\necho $PPID > '{}'\nexec sleep 2\n",
            file.display()
        );
        std::fs::write(&monitor, script).unwrap();
        std::fs::set_permissions(&monitor, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(
            root,
            &["config", "core.fsmonitor", monitor.to_str().unwrap()],
        );
        let started = async {
            loop {
                if let Ok(id) = std::fs::read_to_string(&file)
                    && id.ends_with('\n')
                {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let id = tokio::select! {
            result = run_git_status(root, |_| {}) => panic!("finished early: {result}"),
            id = started => id,
        };
        let process = Path::new("/proc").join(id.trim());
        let stopped = async {
            while process.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(1), stopped)
            .await
            .expect("Git still runs after its tool was cancelled");
    }
}
