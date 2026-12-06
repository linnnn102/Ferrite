//! An in-memory file system: directories and text files that live on the heap
//! and disappear on reboot.
//!
//! Every file and directory is stored in one map, keyed by its absolute path
//! ("/docs/notes.txt"). The root "/" is always a directory and is not stored.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// One entry in the file system.
pub enum Node {
    Dir,
    File(String),
}

/// Why a file system operation failed.
#[derive(Debug)]
pub enum FsError {
    NotFound,
    AlreadyExists,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    InvalidPath,
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let msg = match self {
            FsError::NotFound => "no such file or directory",
            FsError::AlreadyExists => "already exists",
            FsError::NotADirectory => "not a directory",
            FsError::IsADirectory => "is a directory",
            FsError::DirectoryNotEmpty => "directory not empty",
            FsError::InvalidPath => "invalid path",
        };
        f.write_str(msg)
    }
}

pub struct FileSystem {
    nodes: BTreeMap<String, Node>,
    cwd: String,
}

impl FileSystem {
    /// An empty file system with only the root directory.
    pub fn new() -> Self {
        FileSystem {
            nodes: BTreeMap::new(),
            cwd: String::from("/"),
        }
    }

    /// The current directory, e.g. "/docs".
    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    /// Turns `path` (absolute, or relative to the current directory, with
    /// "." and "..") into a clean absolute path like "/a/b".
    fn resolve(&self, path: &str) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !path.starts_with('/') {
            parts.extend(self.cwd.split('/').filter(|p| !p.is_empty()));
        }
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        if parts.is_empty() {
            return String::from("/");
        }
        let mut abs = String::new();
        for part in parts {
            abs.push('/');
            abs.push_str(part);
        }
        abs
    }

    fn is_dir(&self, abs: &str) -> bool {
        abs == "/" || matches!(self.nodes.get(abs), Some(Node::Dir))
    }

    /// Fails unless the directory that would contain `abs` exists.
    fn check_parent(&self, abs: &str) -> Result<(), FsError> {
        let parent = parent_of(abs);
        if self.is_dir(parent) {
            Ok(())
        } else if self.nodes.contains_key(parent) {
            Err(FsError::NotADirectory)
        } else {
            Err(FsError::NotFound)
        }
    }

    /// Creates a new file or directory at `abs`.
    fn create(&mut self, abs: String, node: Node) -> Result<(), FsError> {
        if abs == "/" || self.nodes.contains_key(&abs) {
            return Err(FsError::AlreadyExists);
        }
        self.check_parent(&abs)?;
        self.nodes.insert(abs, node);
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        self.create(abs, Node::Dir)
    }

    /// Creates an empty file. Does nothing if it already exists.
    pub fn touch(&mut self, path: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        if self.nodes.contains_key(&abs) {
            return Ok(());
        }
        self.create(abs, Node::File(String::new()))
    }

    /// Replaces a file's contents, creating the file if needed.
    pub fn write(&mut self, path: &str, text: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        match self.nodes.get_mut(&abs) {
            Some(Node::File(contents)) => {
                contents.clear();
                contents.push_str(text);
                Ok(())
            }
            Some(Node::Dir) => Err(FsError::IsADirectory),
            None => self.create(abs, Node::File(String::from(text))),
        }
    }

    /// A file's contents.
    pub fn read(&self, path: &str) -> Result<&str, FsError> {
        let abs = self.resolve(path);
        match self.nodes.get(&abs) {
            Some(Node::File(contents)) => Ok(contents),
            Some(Node::Dir) => Err(FsError::IsADirectory),
            None if abs == "/" => Err(FsError::IsADirectory),
            None => Err(FsError::NotFound),
        }
    }

    /// The entries directly inside a directory, sorted by name.
    pub fn list(&self, path: &str) -> Result<Vec<(&str, &Node)>, FsError> {
        let abs = self.resolve(path);
        if !self.is_dir(&abs) {
            return Err(if self.nodes.contains_key(&abs) {
                FsError::NotADirectory
            } else {
                FsError::NotFound
            });
        }
        let entries = self
            .nodes
            .iter()
            .filter(|(key, _)| parent_of(key) == abs)
            .map(|(key, node)| (name_of(key), node))
            .collect();
        Ok(entries)
    }

    pub fn cd(&mut self, path: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        if self.is_dir(&abs) {
            self.cwd = abs;
            Ok(())
        } else if self.nodes.contains_key(&abs) {
            Err(FsError::NotADirectory)
        } else {
            Err(FsError::NotFound)
        }
    }

    /// Deletes a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        if abs == "/" || self.cwd == abs {
            return Err(FsError::InvalidPath);
        }
        match self.nodes.get(&abs) {
            None => return Err(FsError::NotFound),
            Some(Node::Dir) if self.nodes.keys().any(|k| parent_of(k) == abs) => {
                return Err(FsError::DirectoryNotEmpty);
            }
            _ => {}
        }
        self.nodes.remove(&abs);
        Ok(())
    }

    /// Renames or moves a file or directory. If `to` is an existing
    /// directory, the entry moves into it and keeps its name.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let from = self.resolve(from);
        let mut to = self.resolve(to);
        if from == "/" {
            return Err(FsError::InvalidPath);
        }
        if !self.nodes.contains_key(&from) {
            return Err(FsError::NotFound);
        }
        if self.is_dir(&to) {
            to = format!("{}/{}", to.trim_end_matches('/'), name_of(&from));
        }
        if self.nodes.contains_key(&to) {
            return Err(FsError::AlreadyExists);
        }
        // A directory can't move into itself.
        if to.starts_with(&format!("{}/", from)) {
            return Err(FsError::InvalidPath);
        }
        self.check_parent(&to)?;

        // Move the entry and, for a directory, everything under it.
        let prefix = format!("{}/", from);
        let moving: Vec<String> = self
            .nodes
            .keys()
            .filter(|k| **k == from || k.starts_with(&prefix))
            .cloned()
            .collect();
        for old in moving {
            if let Some(node) = self.nodes.remove(&old) {
                let new = format!("{}{}", to, &old[from.len()..]);
                self.nodes.insert(new, node);
            }
        }
        if self.cwd == from || self.cwd.starts_with(&prefix) {
            self.cwd = format!("{}{}", to, &self.cwd[from.len()..]);
        }
        Ok(())
    }
}

/// "/a/b" -> "/a", "/a" -> "/".
fn parent_of(abs: &str) -> &str {
    match abs.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &abs[..i],
    }
}

/// "/a/b" -> "b".
fn name_of(abs: &str) -> &str {
    abs.rsplit('/').next().unwrap_or(abs)
}
