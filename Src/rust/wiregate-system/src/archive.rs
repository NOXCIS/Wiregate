// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! 7z snapshot archives with SHA-256 manifests, compatible with the Python
//! `ArchiveUtils` payload layout.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Result, SystemError};

pub const MANIFEST_NAME: &str = "wiregate_manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub file_checksums: BTreeMap<String, String>,
    pub combined_checksum: String,
    pub timestamp: String,
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct CreatedArchive {
    pub bytes: Vec<u8>,
    pub checksums: BTreeMap<String, String>,
    pub combined_checksum: String,
    pub manifest: ArchiveManifest,
}

#[derive(Debug, Clone)]
pub struct VerifiedArchive {
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: ArchiveManifest,
}

pub fn file_checksums(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    let mut checksums = BTreeMap::new();
    for (name, contents) in files {
        checksums.insert(name.clone(), hex_digest(contents));
    }
    checksums
}

pub fn combined_checksum(checksums: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (name, checksum) in checksums {
        hasher.update(format!("{name}:{checksum}").as_bytes());
    }
    hex(&hasher.finalize())
}

pub fn create_archive(
    files: BTreeMap<String, Vec<u8>>,
    version: impl Into<String>,
) -> Result<CreatedArchive> {
    let checksums = file_checksums(&files);
    let combined = combined_checksum(&checksums);
    let manifest = ArchiveManifest {
        file_checksums: checksums.clone(),
        combined_checksum: combined.clone(),
        timestamp: chrono::Local::now().to_rfc3339(),
        version: version.into(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    let temp =
        tempfile::TempDir::new().map_err(|err| SystemError::Archive(format!("tempdir: {err}")))?;
    let source = temp.path().join("source");
    std::fs::create_dir_all(&source)?;
    for (name, contents) in &files {
        let path = safe_join(&source, name)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, contents)?;
    }
    std::fs::write(source.join(MANIFEST_NAME), &manifest_bytes)?;

    let archive_path = temp.path().join("snapshot.7z");
    sevenz_rust::compress_to_path(&source, &archive_path)
        .map_err(|err| SystemError::Archive(format!("7z compression failed: {err}")))?;
    let bytes = std::fs::read(&archive_path)?;

    Ok(CreatedArchive {
        bytes,
        checksums,
        combined_checksum: combined,
        manifest,
    })
}

pub fn verify_archive(archive_bytes: &[u8]) -> Result<VerifiedArchive> {
    let temp =
        tempfile::TempDir::new().map_err(|err| SystemError::Archive(format!("tempdir: {err}")))?;
    let archive_path = temp.path().join("archive.7z");
    std::fs::write(&archive_path, archive_bytes)?;
    let extracted_root = temp.path().join("extracted");
    std::fs::create_dir_all(&extracted_root)?;

    sevenz_rust::decompress_with_extract_fn(
        std::fs::File::open(&archive_path)?,
        &extracted_root,
        |entry, reader, destination| {
            if entry.is_directory() {
                std::fs::create_dir_all(destination).map_err(sevenz_rust::Error::io)?;
                return Ok(true);
            }
            let normalized = normalize_entry_name(entry.name()).ok_or_else(|| {
                sevenz_rust::Error::other("archive entry escapes extraction root")
            })?;
            let target = extracted_root.join(normalized);
            if !target.starts_with(&extracted_root) {
                return Err(sevenz_rust::Error::other("archive entry escapes root"));
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(sevenz_rust::Error::io)?;
            }
            let mut output = std::fs::File::create(&target).map_err(sevenz_rust::Error::io)?;
            std::io::copy(reader, &mut output).map_err(sevenz_rust::Error::io)?;
            Ok(true)
        },
    )
    .map_err(|err| SystemError::Archive(format!("7z extraction failed: {err}")))?;

    let mut extracted: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    collect_files(&extracted_root, &extracted_root, &mut extracted)?;

    let manifest_bytes = extracted
        .remove(MANIFEST_NAME)
        .ok_or_else(|| SystemError::Archive("No manifest found in archive".to_string()))?;
    let manifest: ArchiveManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|err| SystemError::Archive(format!("Invalid manifest format: {err}")))?;

    let mut current = BTreeMap::new();
    for (name, contents) in &extracted {
        let expected = manifest
            .file_checksums
            .get(name)
            .ok_or_else(|| SystemError::Archive(format!("No checksum found for file: {name}")))?;
        let actual = hex_digest(contents);
        if &actual != expected {
            return Err(SystemError::Archive(format!(
                "Checksum mismatch for file: {name}"
            )));
        }
        current.insert(name.clone(), actual);
    }
    if combined_checksum(&current) != manifest.combined_checksum {
        return Err(SystemError::Archive(
            "Combined checksum verification failed".to_string(),
        ));
    }

    Ok(VerifiedArchive {
        files: extracted,
        manifest,
    })
}

pub async fn create_archive_async(
    files: BTreeMap<String, Vec<u8>>,
    version: String,
) -> Result<CreatedArchive> {
    tokio::task::spawn_blocking(move || create_archive(files, version))
        .await
        .map_err(|err| SystemError::Archive(err.to_string()))?
}

pub async fn verify_archive_async(bytes: Vec<u8>) -> Result<VerifiedArchive> {
    tokio::task::spawn_blocking(move || verify_archive(&bytes))
        .await
        .map_err(|err| SystemError::Archive(err.to_string()))?
}

/// Recursively hash a directory into `name -> sha256`, matching the format used
/// by 7z backup snapshots.
pub fn snapshot_directory(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    collect_files(root, root, &mut files)?;
    Ok(files)
}

fn collect_files(
    root: &Path,
    directory: &Path,
    output: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_files(root, &path, output)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|err| SystemError::Archive(err.to_string()))?;
            let name = relative.to_string_lossy().replace('\\', "/");
            let mut file = std::fs::File::open(&path)?;
            let mut contents = Vec::new();
            file.read_to_end(&mut contents)?;
            output.insert(name, contents);
        }
    }
    Ok(())
}

fn safe_join(root: &Path, name: &str) -> Result<PathBuf> {
    let normalized = normalize_entry_name(name)
        .ok_or_else(|| SystemError::Archive(format!("unsafe archive entry: {name}")))?;
    Ok(root.join(normalized))
}

fn normalize_entry_name(name: &str) -> Option<PathBuf> {
    let cleaned = name.trim_start_matches("./").trim_start_matches('/');
    if cleaned.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for component in Path::new(cleaned).components() {
        match component {
            std::path::Component::Normal(value) => path.push(value),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

fn hex_digest(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_verifies_snapshot() {
        let mut files = BTreeMap::new();
        files.insert("wg0.conf".to_string(), b"[Interface]\n".to_vec());
        files.insert("nested/db.redis".to_string(), b"key=value\n".to_vec());
        let created = create_archive(files.clone(), "1.0.0").unwrap();
        let verified = verify_archive(&created.bytes).unwrap();
        assert_eq!(verified.files, files);
        assert_eq!(verified.manifest.version, "1.0.0");
    }

    #[test]
    fn rejects_manifest_tampering() {
        let mut files = BTreeMap::new();
        files.insert("wg0.conf".to_string(), b"one".to_vec());
        let created = create_archive(files, "1.0.0").unwrap();
        let mut corrupted = created.bytes.clone();
        let position = corrupted.len() / 2;
        corrupted[position] ^= 0xff;
        assert!(verify_archive(&corrupted).is_err());
    }

    #[test]
    fn checksum_algorithm_matches_python() {
        let mut files = BTreeMap::new();
        files.insert("a".to_string(), b"abc".to_vec());
        let checksums = file_checksums(&files);
        assert_eq!(
            checksums["a"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let combined = combined_checksum(&checksums);
        let mut hasher = Sha256::new();
        hasher.update(b"a:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(combined, hex(&hasher.finalize()));
    }
}
