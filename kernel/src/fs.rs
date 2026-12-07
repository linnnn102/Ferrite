//! The file system: directories and files, kept on the heap while the OS runs
//! and saved to the data disk after every change.
//!
//! Every file and directory is stored in one map, keyed by its absolute path
//! ("/docs/notes.txt"). The root "/" is always a directory and is not stored.
//! A file holds bytes: text, or a program (the executables in /bin).

use crate::ata::{self, SECTOR_SIZE};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// One entry in the file system.
pub enum Node {
    Dir,
    File(Vec<u8>),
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
        self.create(abs, Node::File(Vec::new()))
    }

    /// Replaces a file's contents, creating the file if needed.
    pub fn write(&mut self, path: &str, text: &str) -> Result<(), FsError> {
        let abs = self.resolve(path);
        match self.nodes.get_mut(&abs) {
            Some(Node::File(contents)) => {
                contents.clear();
                contents.extend_from_slice(text.as_bytes());
                Ok(())
            }
            Some(Node::Dir) => Err(FsError::IsADirectory),
            None => self.create(abs, Node::File(text.as_bytes().to_vec())),
        }
    }

    /// A file's contents.
    pub fn read(&self, path: &str) -> Result<&[u8], FsError> {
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

// ===== Saving to and loading from the data disk =====
//
// The whole file system is stored from sector 0 of the data disk:
//   "FERRITE1" | u32 body length | u32 entry count | entries...
// and each entry is
//   u8 kind (0 = directory, 1 = file) | u16 path length | path
//   | u32 data length | data
// All numbers are little-endian.

const MAGIC: &[u8; 8] = b"FERRITE1";
const HEADER: usize = 16;
/// The disk area the file system may use: 1 MiB.
const MAX_STORED: usize = 1024 * 1024;

impl FileSystem {
    /// Bytes the file system takes on disk.
    pub fn stored_size(&self) -> usize {
        HEADER
            + self
                .nodes
                .iter()
                .map(|(path, node)| 1 + 2 + path.len() + 4 + contents(node).len())
                .sum::<usize>()
    }

    /// Writes the whole file system to the data disk.
    pub fn save(&self) -> ata::Result<()> {
        let size = self.stored_size();
        if size > MAX_STORED {
            return Err("file system too big for the disk");
        }
        let mut out = SectorWriter::new();
        out.write(MAGIC)?;
        out.write(&((size - HEADER) as u32).to_le_bytes())?;
        out.write(&(self.nodes.len() as u32).to_le_bytes())?;
        for (path, node) in &self.nodes {
            let kind = match node {
                Node::Dir => 0u8,
                Node::File(_) => 1,
            };
            let data = contents(node);
            out.write(&[kind])?;
            out.write(&(path.len() as u16).to_le_bytes())?;
            out.write(path.as_bytes())?;
            out.write(&(data.len() as u32).to_le_bytes())?;
            out.write(data)?;
        }
        out.finish()
    }

    /// Reads the file system from the data disk. `Ok(None)` means the disk
    /// works but holds no file system yet.
    pub fn load() -> ata::Result<Option<FileSystem>> {
        ata::identify()?; // is there a data disk at all?
        let mut sector = [0u8; SECTOR_SIZE];
        ata::read_sector(0, &mut sector)?;
        if &sector[..8] != MAGIC {
            return Ok(None);
        }
        let body = u32::from_le_bytes(sector[8..12].try_into().unwrap()) as usize;
        let total = HEADER + body;
        if total > MAX_STORED {
            return Err("corrupt file system");
        }
        // Read every sector the file system uses into one buffer.
        let mut bytes = Vec::with_capacity(total.next_multiple_of(SECTOR_SIZE));
        bytes.extend_from_slice(&sector);
        for lba in 1..total.div_ceil(SECTOR_SIZE) {
            ata::read_sector(lba as u32, &mut sector)?;
            bytes.extend_from_slice(&sector);
        }
        parse(&bytes[..total])
            .map(Some)
            .ok_or("corrupt file system")
    }
}

/// A file's bytes (nothing for a directory).
fn contents(node: &Node) -> &[u8] {
    match node {
        Node::Dir => &[],
        Node::File(data) => data,
    }
}

/// Builds a file system from its stored bytes. `None` if they're malformed.
fn parse(bytes: &[u8]) -> Option<FileSystem> {
    let mut input = Reader { bytes, pos: HEADER };
    let count = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let mut fs = FileSystem::new();
    for _ in 0..count {
        let kind = input.take(1)?[0];
        let path_len = u16::from_le_bytes(input.take(2)?.try_into().ok()?) as usize;
        let path = core::str::from_utf8(input.take(path_len)?).ok()?;
        let data_len = u32::from_le_bytes(input.take(4)?.try_into().ok()?) as usize;
        let data = input.take(data_len)?;
        if !path.starts_with('/') {
            return None;
        }
        let node = match kind {
            0 => Node::Dir,
            1 => Node::File(data.to_vec()),
            _ => return None,
        };
        fs.nodes.insert(String::from(path), node);
    }
    Some(fs)
}

/// Reads a byte slice from front to back.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// The next `n` bytes, or `None` if there aren't that many left.
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(slice)
    }
}

/// Writes a stream of bytes to consecutive sectors from sector 0, one
/// sector at a time, without needing the whole stream in memory.
struct SectorWriter {
    buf: [u8; SECTOR_SIZE],
    used: usize,
    lba: u32,
}

impl SectorWriter {
    fn new() -> Self {
        SectorWriter {
            buf: [0; SECTOR_SIZE],
            used: 0,
            lba: 0,
        }
    }

    fn write(&mut self, mut data: &[u8]) -> ata::Result<()> {
        while !data.is_empty() {
            let n = data.len().min(SECTOR_SIZE - self.used);
            self.buf[self.used..self.used + n].copy_from_slice(&data[..n]);
            self.used += n;
            data = &data[n..];
            if self.used == SECTOR_SIZE {
                ata::write_sector(self.lba, &self.buf)?;
                self.lba += 1;
                self.used = 0;
            }
        }
        Ok(())
    }

    /// Writes the last, partly filled sector (zero-padded).
    fn finish(mut self) -> ata::Result<()> {
        if self.used > 0 {
            self.buf[self.used..].fill(0);
            ata::write_sector(self.lba, &self.buf)?;
        }
        Ok(())
    }
}
