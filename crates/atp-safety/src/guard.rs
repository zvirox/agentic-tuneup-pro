//! Descriptor-relative Linux filesystem boundary. Never resolve a checked name
//! again with `std::fs`. Every directory used for mutation is kept open.
use atp_core::CoreError;
use rustix::fs::{self, AtFlags, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

use crate::ProtectedValidator;

pub(crate) fn denied(reason: &str) -> CoreError {
    CoreError::safety(
        format!("safety.{reason}"),
        format!("Unsafe or unverifiable cleanup target ({reason})"),
    )
}

pub(crate) fn io(err: impl std::fmt::Display) -> CoreError {
    CoreError::safety(
        "safety.filesystem",
        format!("Guarded file operation failed: {err}"),
    )
}

pub fn home() -> Result<PathBuf, CoreError> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.parent().is_some() && clean(p))
        .ok_or_else(|| denied("invalid_home"))
}

pub(crate) fn clean(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    !bytes.is_empty()
        && bytes
            .strip_prefix(b"/")
            .unwrap_or(bytes)
            .split(|b| *b == b'/')
            .all(|x| !matches!(x, b".." | b"." | b"") && !x.contains(&0))
}

pub(crate) fn leaf(path: &Path) -> bool {
    clean(path) && path.file_name() == Some(path.as_os_str())
}

const MARKERS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".bzr",
    ".jj",
    ".gitignore",
    ".gitmodules",
    "pnpm-workspace.yaml",
    "pnpm-lock.yaml",
    "package.json",
    "package-lock.json",
    "yarn.lock",
    ".yarnrc.yml",
    "lerna.json",
    "bun.lock",
    "deno.json",
    "Cargo.toml",
    "Cargo.lock",
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    "poetry.lock",
    "go.mod",
    "go.work",
    "Gemfile",
    "composer.json",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Makefile",
    "meson.build",
    "mix.exs",
    "Package.swift",
    "pubspec.yaml",
    "build.zig",
];

pub(crate) fn absent(dir: &File, name: &OsStr) -> Result<bool, CoreError> {
    match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(false),
        Err(Errno::NOENT) => Ok(true),
        Err(e) => Err(io(e)),
    }
}

pub(crate) fn markers(dir: &File) -> Result<(), CoreError> {
    for name in MARKERS {
        if !absent(dir, OsStr::new(name))? {
            return Err(denied("project"));
        }
    }
    Ok(())
}

pub(crate) fn check_path(path: &Path) -> Result<(), CoreError> {
    if !path.is_absolute() || !clean(path) {
        return Err(denied("invalid_path"));
    }
    ProtectedValidator::lexical(path)?;
    // Deliberate blanket block, kept: `~/Projects` is where marker-less
    // project trees (backups, vendored checkouts) live, and no legitimate
    // cleanup rule targets it. The usability fix for projects is in
    // `directory` below, which no longer treats `$HOME` itself as a project.
    if path.starts_with(home()?.join("Projects")) {
        return Err(denied("projects_root"));
    }
    if let Some(extra) = std::env::var_os("ATP_PROTECTED_DIRS") {
        for protected in std::env::split_paths(&extra) {
            if !protected.is_absolute() || !clean(&protected) || path.starts_with(protected) {
                return Err(denied("protected_root"));
            }
        }
    }
    Ok(())
}

fn resolve() -> ResolveFlags {
    ResolveFlags::BENEATH
        | ResolveFlags::NO_SYMLINKS
        | ResolveFlags::NO_MAGICLINKS
        | ResolveFlags::NO_XDEV
}

pub(crate) fn child(dir: &File, name: &OsStr) -> Result<File, CoreError> {
    let fd = fs::openat2(
        dir,
        name,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
        resolve(),
    )
    .map_err(io)?;
    let f = File::from(fd);
    markers(&f)?;
    Ok(f)
}

/// Only the trusted home and conventional top-level filesystem anchors
/// may themselves be separate mounts. No mount crossing below them.
pub(crate) fn directory(path: &Path, create: bool) -> Result<File, CoreError> {
    check_path(path)?;
    let home = home()?;
    let mut current = File::open("/").map_err(io)?;
    // The filesystem root is never a "project": a stray marker there (or in
    // `$HOME` itself, which most developer homes contain) must not block
    // every guarded path. Marker checks below apply to the target directory
    // and its project ancestors *under* `$HOME`, never to `$HOME` or above.
    let mut prefix = PathBuf::from("/");
    for part in path.iter().skip(1) {
        prefix.push(part);
        let mut flags = resolve();
        if prefix == home
            || matches!(
                prefix.to_str(),
                Some("/home" | "/tmp" | "/var" | "/var/tmp")
            )
        {
            flags.remove(ResolveFlags::NO_XDEV);
        }
        let open = || {
            fs::openat2(
                &current,
                part,
                OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
                Mode::empty(),
                flags,
            )
        };
        let next = match open() {
            Ok(fd) => fd,
            Err(Errno::NOENT) if create => {
                match fs::mkdirat(&current, part, Mode::RWXU) {
                    Ok(()) => current.sync_all().map_err(io)?,
                    Err(Errno::EXIST) => (),
                    Err(e) => return Err(io(e)),
                }
                open().map_err(io)?
            }
            Err(Errno::NOENT) => return Err(denied("missing_directory")),
            Err(e) => return Err(io(e)),
        };
        current = next.into();
        // Skip `$HOME` itself and every ancestor above it (`/`, `/home`, …):
        // a marker there describes the user's home, not a project boundary.
        if !home.starts_with(&prefix) {
            markers(&current)?;
        }
    }
    Ok(current)
}

pub(crate) fn entries(dir: &File) -> Result<Vec<OsString>, CoreError> {
    let mut names = Vec::new();
    for e in fs::Dir::read_from(dir).map_err(io)? {
        let entry = e.map_err(io)?;
        let name = entry.file_name().to_bytes();
        if name != b"." && name != b".." {
            names.push(OsStr::from_bytes(name).to_owned());
        }
    }
    names.sort();
    Ok(names)
}

pub(crate) fn regular(dir: &File, name: &OsStr) -> Result<File, CoreError> {
    let stat = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
    if fs::FileType::from_raw_mode(stat.st_mode) != fs::FileType::RegularFile || stat.st_nlink != 1
    {
        return Err(denied("link_or_special"));
    }
    let file = File::from(
        fs::openat2(
            dir,
            name,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
            Mode::empty(),
            resolve(),
        )
        .map_err(io)?,
    );
    let meta = file.metadata().map_err(io)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.ino() != stat.st_ino
        || meta.dev() != stat.st_dev
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7000 != 0
    {
        return Err(denied("unsafe_file"));
    }
    Ok(file)
}

pub(crate) fn create_file(dir: &File, name: &OsStr) -> Result<File, CoreError> {
    fs::openat2(
        dir,
        name,
        OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
        resolve(),
    )
    .map(File::from)
    .map_err(io)
}

pub fn read_guarded(path: &Path) -> Result<File, CoreError> {
    check_path(path)?;
    let parent = directory(path.parent().ok_or_else(|| denied("bad_parent"))?, false)?;
    regular(&parent, path.file_name().ok_or_else(|| denied("bad_name"))?)
}

/// Shared with read-only disk analysis. Inspect types without following any
/// link, including the initial root. Never visit ambiguous subtrees.
pub fn walk(root: &Path, visit: &mut impl FnMut(&Path, &File), skip: &mut impl FnMut(CoreError)) {
    walk_matching(
        root,
        &|_, _| true,
        &mut |p, f| {
            visit(p, f);
            Ok(())
        },
        skip,
    );
}

pub(crate) fn walk_matching(
    root: &Path,
    accept: &impl Fn(&Path, bool) -> bool,
    visit: &mut impl FnMut(&Path, &File) -> Result<(), CoreError>,
    skip: &mut impl FnMut(CoreError),
) {
    match directory(root, false) {
        Ok(dir) => descend(root, &dir, 0, accept, visit, skip),
        Err(e) => skip(e),
    }
}

fn descend(
    path: &Path,
    dir: &File,
    depth: u8,
    accept: &impl Fn(&Path, bool) -> bool,
    visit: &mut impl FnMut(&Path, &File) -> Result<(), CoreError>,
    skip: &mut impl FnMut(CoreError),
) {
    if depth >= 96 {
        skip(denied("depth_limit"));
        return;
    }
    let names = match entries(dir) {
        Ok(v) => v,
        Err(e) => {
            skip(e);
            return;
        }
    };
    for name in names {
        let p = path.join(&name);
        let result = (|| {
            check_path(&p)?;
            exclude_internal(&p)?;
            if p.to_str().is_none() {
                return Err(denied("non_utf8"));
            }
            let stat = fs::statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
            match fs::FileType::from_raw_mode(stat.st_mode) {
                fs::FileType::Directory => {
                    if accept(&p, true) {
                        descend(&p, &child(dir, &name)?, depth + 1, accept, visit, skip);
                    }
                }
                fs::FileType::RegularFile => {
                    if accept(&p, false) {
                        visit(&p, &regular(dir, &name)?)?;
                    }
                }
                _ => return Err(denied("link_or_special")),
            }
            Ok(())
        })();
        if let Err(e) = result {
            skip(e);
        }
    }
}

pub(crate) fn exclude_internal(path: &Path) -> Result<(), CoreError> {
    // XDG_DATA_HOME can itself be configured inside a cache.
    if path
        .iter()
        .any(|part| part == "agentic-tuneup-pro" || part.as_bytes().starts_with(b".atp-claim-"))
    {
        return Err(denied("internal_storage"));
    }
    Ok(())
}
