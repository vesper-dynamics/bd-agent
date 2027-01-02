//! Bind sensitive patch paths to the reviewed directory and regular file identities.
use super::MAX_PATCH_FILE;
use crate::{Error, Result, error::require};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub(super) struct Target {
    root: PathBuf,
    parent: PathBuf,
    parent_identity: (u64, u64),
    pub(super) name: OsString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileIdentity {
    dev: u64,
    ino: u64,
    pub(super) mode: u32,
    pub(super) uid: u32,
    pub(super) gid: u32,
    links: u64,
}
impl FileIdentity {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
            links: meta.nlink(),
        }
    }
    fn can_replace(&self) -> Result<()> {
        require!(
            Patch,
            self.links == 1
                && self.mode & 0o7000 == 0
                && self.uid == rustix::process::geteuid().as_raw()
                && self.gid == rustix::process::getegid().as_raw(),
            "refusing to replace a linked or specially owned file"
        );
        Ok(())
    }
}
impl Target {
    pub(super) fn path(&self) -> PathBuf {
        self.parent.join(&self.name)
    }
    pub(super) fn open_parent(&self) -> Result<File> {
        require!(
            Patch,
            self.root.canonicalize()? == self.root
                && self.parent.canonicalize()? == self.parent
                && self.parent.starts_with(&self.root),
            "patch directory changed since review"
        );
        let dir = open_parent(&self.parent)?;
        let m = dir.metadata()?;
        require!(
            Patch,
            (m.dev(), m.ino()) == self.parent_identity,
            "patch directory changed since review"
        );
        Ok(dir)
    }
    // NamedTempFile needs a pathname. On Linux this binds it to our held directory
    // descriptor rather than resolving the mutable workspace pathname a second time.
    pub(super) fn anchored_parent(dir: &File) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
    }
}

fn open_parent(parent: &Path) -> Result<File> {
    Ok(File::from(openat(
        rustix::fs::CWD,
        parent,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}

pub(super) fn validate_target(cwd: &Path, raw: &str) -> Result<(Target, String)> {
    let trimmed = raw.trim();
    require!(Patch, !trimmed.is_empty(), "path is required");
    require!(
        Patch,
        !trimmed.chars().any(char::is_control),
        "invalid characters in path"
    );
    let rel = Path::new(trimmed);
    require!(Patch, !rel.is_absolute(), "path must be relative to cwd");
    for comp in rel.components() {
        require!(
            Patch,
            !matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ),
            "path escapes working directory"
        );
    }
    let root = cwd
        .canonicalize()
        .map_err(|e| Error::from(e).during("working directory unavailable"))?;
    let candidate = root.join(rel);
    let parent = candidate
        .parent()
        .ok_or_else(|| Error::Patch("missing parent directory".into()))?
        .canonicalize()
        .map_err(|e| Error::from(e).during("parent directory does not exist"))?;
    require!(
        Patch,
        parent.starts_with(&root),
        "path escapes working directory"
    );
    let name = candidate
        .file_name()
        .ok_or_else(|| Error::Patch("missing file name".into()))?
        .to_owned();
    let target_path = parent.join(&name);
    let display = target_path
        .strip_prefix(&root)
        .unwrap_or(rel)
        .to_string_lossy()
        .into_owned();
    let m = open_parent(&parent)?.metadata()?;
    let target = Target {
        root,
        parent,
        name,
        parent_identity: (m.dev(), m.ino()),
    };
    Ok((target, display))
}

pub(super) fn no_extended_attributes(result: rustix::io::Result<usize>) -> Result<()> {
    match result {
        Ok(0) | Err(rustix::io::Errno::OPNOTSUPP) => Ok(()),
        Ok(_) => Err(Error::Patch(
            "extended attributes or ACLs require manual editing".into(),
        )),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn read_snapshot(
    dir: &File,
    name: &std::ffi::OsStr,
) -> Result<Option<(Vec<u8>, FileIdentity)>> {
    let fd = match openat(
        dir,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(Error::Patch("cannot open regular target file".into())),
    };
    // Opening an O_PATH descriptor cannot trigger reads of a special device.
    // Reopen only a verified regular file through its held descriptor.
    let object = File::from(fd);
    let observed = object.metadata()?;
    require!(Patch, observed.is_file(), "target is not a regular file");
    let identity = FileIdentity::of(&observed);
    identity.can_replace()?;
    let file = File::from(openat(
        rustix::fs::CWD,
        Target::anchored_parent(&object),
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let before = file.metadata()?;
    require!(
        Patch,
        FileIdentity::of(&before) == identity,
        "target changed while opening"
    );
    no_extended_attributes(rustix::fs::flistxattr_query(&file))?;
    let mut buf = Vec::new();
    (&file)
        .take(MAX_PATCH_FILE as u64 + 1)
        .read_to_end(&mut buf)?;
    require!(
        Patch,
        buf.len() <= MAX_PATCH_FILE,
        "file exceeds 128 KiB patch cap"
    );
    let after = file.metadata()?;
    require!(
        Patch,
        FileIdentity::of(&after) == identity
            && before.len() == after.len()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec(),
        "file changed while reading snapshot"
    );
    require!(Patch, !buf.contains(&0), "binary file cannot be patched");
    Ok(Some((buf, identity)))
}
