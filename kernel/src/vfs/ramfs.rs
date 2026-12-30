use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{FileSystem, Metadata, NodeType, VfsError};

enum Inode {
    File(Vec<u8>),
    Directory(BTreeMap<String, Inode>),
}

/// Safe in-memory hierarchical filesystem implementing [`FileSystem`].
pub struct RamFs {
    root: Inode,
}

impl Default for RamFs {
    fn default() -> Self {
        Self::new()
    }
}

impl RamFs {
    pub fn new() -> Self {
        Self {
            root: Inode::Directory(BTreeMap::new()),
        }
    }

    fn parse_components(path: &str) -> Result<Vec<&str>, VfsError> {
        if !path.starts_with('/') {
            return Err(VfsError::InvalidPath);
        }
        if path == "/" {
            return Ok(Vec::new());
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        let mut components = Vec::new();
        for part in trimmed[1..].split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return Err(VfsError::InvalidPath);
            }
            components.push(part);
        }
        Ok(components)
    }

    fn resolve(&self, components: &[&str]) -> Result<&Inode, VfsError> {
        let mut current = &self.root;
        for &part in components {
            match current {
                Inode::Directory(entries) => {
                    current = entries.get(part).ok_or(VfsError::NotFound)?;
                }
                Inode::File(_) => return Err(VfsError::NotDirectory),
            }
        }
        Ok(current)
    }

    fn resolve_mut(&mut self, components: &[&str]) -> Result<&mut Inode, VfsError> {
        let mut current = &mut self.root;
        for &part in components {
            match current {
                Inode::Directory(entries) => {
                    current = entries.get_mut(part).ok_or(VfsError::NotFound)?;
                }
                Inode::File(_) => return Err(VfsError::NotDirectory),
            }
        }
        Ok(current)
    }

    fn parent_dir_mut<'a>(
        &mut self,
        components: &[&'a str],
    ) -> Result<(&mut BTreeMap<String, Inode>, &'a str), VfsError> {
        let (&name, parent_parts) = components.split_last().ok_or(VfsError::InvalidPath)?;
        match self.resolve_mut(parent_parts)? {
            Inode::Directory(entries) => Ok((entries, name)),
            Inode::File(_) => Err(VfsError::NotDirectory),
        }
    }
}

impl FileSystem for RamFs {
    fn stat(&self, path: &str) -> Result<Metadata, VfsError> {
        let components = Self::parse_components(path)?;
        let node = self.resolve(&components)?;
        match node {
            Inode::File(data) => Ok(Metadata {
                node_type: NodeType::File,
                size: data.len(),
            }),
            Inode::Directory(entries) => Ok(Metadata {
                node_type: NodeType::Directory,
                size: entries.len(),
            }),
        }
    }

    fn read(&self, path: &str, offset: usize, buf: &mut [u8]) -> Result<usize, VfsError> {
        let components = Self::parse_components(path)?;
        match self.resolve(&components)? {
            Inode::File(data) => {
                if offset >= data.len() || buf.is_empty() {
                    return Ok(0);
                }
                let available = data.len() - offset;
                let to_copy = available.min(buf.len());
                buf[..to_copy].copy_from_slice(&data[offset..offset + to_copy]);
                Ok(to_copy)
            }
            Inode::Directory(_) => Err(VfsError::IsDirectory),
        }
    }

    fn write(&mut self, path: &str, offset: usize, data: &[u8]) -> Result<usize, VfsError> {
        let components = Self::parse_components(path)?;
        match self.resolve_mut(&components)? {
            Inode::File(content) => {
                let end = offset.checked_add(data.len()).ok_or(VfsError::InvalidPath)?;
                if end > content.len() {
                    content.resize(end, 0);
                }
                content[offset..end].copy_from_slice(data);
                Ok(data.len())
            }
            Inode::Directory(_) => Err(VfsError::IsDirectory),
        }
    }

    fn create_file(&mut self, path: &str) -> Result<(), VfsError> {
        let components = Self::parse_components(path)?;
        let (entries, name) = self.parent_dir_mut(&components)?;
        if entries.contains_key(name) {
            return Err(VfsError::AlreadyExists);
        }
        entries.insert(name.to_string(), Inode::File(Vec::new()));
        Ok(())
    }

    fn create_dir(&mut self, path: &str) -> Result<(), VfsError> {
        let components = Self::parse_components(path)?;
        let (entries, name) = self.parent_dir_mut(&components)?;
        if entries.contains_key(name) {
            return Err(VfsError::AlreadyExists);
        }
        entries.insert(name.to_string(), Inode::Directory(BTreeMap::new()));
        Ok(())
    }

    fn truncate(&mut self, path: &str) -> Result<(), VfsError> {
        let components = Self::parse_components(path)?;
        match self.resolve_mut(&components)? {
            Inode::File(content) => {
                content.clear();
                Ok(())
            }
            Inode::Directory(_) => Err(VfsError::IsDirectory),
        }
    }

    fn remove(&mut self, path: &str) -> Result<(), VfsError> {
        let components = Self::parse_components(path)?;
        let (entries, name) = self.parent_dir_mut(&components)?;
        match entries.get(name) {
            None => return Err(VfsError::NotFound),
            Some(Inode::Directory(children)) if !children.is_empty() => {
                return Err(VfsError::NotEmpty);
            }
            Some(_) => {}
        }
        entries.remove(name);
        Ok(())
    }

    fn list_dir(&self, path: &str) -> Result<Vec<String>, VfsError> {
        let components = Self::parse_components(path)?;
        match self.resolve(&components)? {
            Inode::Directory(entries) => Ok(entries.keys().cloned().collect()),
            Inode::File(_) => Err(VfsError::NotDirectory),
        }
    }
}
