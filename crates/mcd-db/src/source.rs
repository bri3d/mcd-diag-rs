//! Where MCD_Data_Output files come from at runtime — a loose directory
//! tree or a packed ZIP archive of the same layout.
//!
//! The diagnostics GUI ships a single `MCD_Data_Output.zip` (built by the
//! `pack-data` tool) and reads it directly via [`McdSource::Zip`]; the
//! extractor tools and the dev workflow still use [`McdSource::Dir`].
//!
//! All relative paths handed to an [`McdSource`] are forward-slash separated
//! and rooted at MCD_Data_Output, e.g.
//! `"PIDs/VW37X/BV_GatewUDS/MWB_BV_BV_GatewUDS.json"`.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Top-level section directories of an MCD_Data_Output tree.  Used to detect
/// whether a ZIP archive nests the tree under an extra root directory.
const SECTIONS: &[&str] = &[
    "PIDs",
    "Adapts",
    "Coding",
    "DTCs",
    "FreezeFrame",
    "BasicSettings",
    "OutputTests",
    "Patterns",
    "Routing",
];

/// A source of MCD_Data_Output files.
///
/// Cheap to [`Clone`] — a `Dir` clones a `PathBuf`, a `Zip` clones an `Arc`.
#[derive(Clone)]
pub enum McdSource {
    /// A loose directory tree (the original MCD_Data_Output layout).
    Dir(PathBuf),
    /// A packed ZIP archive of the same tree, opened for random-access reads.
    Zip(Arc<ZipSource>),
}

impl Default for McdSource {
    fn default() -> Self {
        McdSource::Dir(PathBuf::new())
    }
}

impl std::fmt::Debug for McdSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McdSource::Dir(p) => write!(f, "McdSource::Dir({})", p.display()),
            McdSource::Zip(z) => write!(f, "McdSource::Zip({})", z.path.display()),
        }
    }
}

/// A ZIP archive opened for random-access reads.
pub struct ZipSource {
    archive: Mutex<zip::ZipArchive<File>>,
    /// Every entry name in the archive, sorted — backs the directory listings.
    names: Vec<String>,
    /// Path the archive was opened from (diagnostics only).
    path: PathBuf,
    /// Common in-archive prefix: `""` for a flat archive, or `"<root>/"` when
    /// the tree was zipped together with its containing directory.
    prefix: String,
}

impl McdSource {
    /// A directory-tree source.
    pub fn dir(path: impl Into<PathBuf>) -> Self {
        McdSource::Dir(path.into())
    }

    /// Open a ZIP archive.  Reads the central directory once up front so that
    /// later directory listings are pure in-memory lookups.
    pub fn open_zip(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let file = File::open(&path)?;
        let archive = zip::ZipArchive::new(file).map_err(zip_to_io)?;
        let mut names: Vec<String> = archive.file_names().map(str::to_string).collect();
        names.sort();
        let prefix = detect_prefix(&names);
        Ok(McdSource::Zip(Arc::new(ZipSource {
            archive: Mutex::new(archive),
            names,
            path,
            prefix,
        })))
    }

    /// Whether this source is a packed ZIP archive.
    pub fn is_zip(&self) -> bool {
        matches!(self, McdSource::Zip(_))
    }

    /// A short human label for log lines (a ZIP file name or a directory path).
    pub fn describe(&self) -> String {
        match self {
            McdSource::Dir(p) => p.display().to_string(),
            McdSource::Zip(z) => z.path.display().to_string(),
        }
    }

    /// Read a file's full contents.  `rel` is forward-slash separated.
    pub fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        match self {
            McdSource::Dir(root) => std::fs::read(join_rel(root, rel)),
            McdSource::Zip(z) => {
                let name = format!("{}{}", z.prefix, rel);
                let mut archive = z.archive.lock().unwrap();
                let mut entry = archive.by_name(&name).map_err(zip_to_io)?;
                let mut buf = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut buf)?;
                Ok(buf)
            }
        }
    }

    /// Read a file as UTF-8 text (strict, like [`std::fs::read_to_string`]).
    pub fn read_to_string(&self, rel: &str) -> io::Result<String> {
        match self {
            McdSource::Dir(root) => std::fs::read_to_string(join_rel(root, rel)),
            McdSource::Zip(_) => {
                let bytes = self.read(rel)?;
                String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            }
        }
    }

    /// Whether `rel` names an existing file.
    pub fn file_exists(&self, rel: &str) -> bool {
        match self {
            McdSource::Dir(root) => join_rel(root, rel).is_file(),
            McdSource::Zip(z) => {
                let name = format!("{}{}", z.prefix, rel);
                z.names.binary_search(&name).is_ok()
            }
        }
    }

    /// Whether `rel` names an existing directory (i.e. has any children).
    pub fn dir_exists(&self, rel: &str) -> bool {
        match self {
            McdSource::Dir(root) => join_rel(root, rel).is_dir(),
            McdSource::Zip(z) => {
                let dir_prefix = format!("{}{}/", z.prefix, rel);
                let start = z
                    .names
                    .partition_point(|n| n.as_str() < dir_prefix.as_str());
                z.names
                    .get(start)
                    .map(|n| n.starts_with(&dir_prefix))
                    .unwrap_or(false)
            }
        }
    }

    /// List the immediate children of directory `rel` as `(files, subdirs)`.
    /// Both lists are sorted; a missing directory yields two empty lists.
    pub fn list(&self, rel: &str) -> (Vec<String>, Vec<String>) {
        match self {
            McdSource::Dir(root) => {
                let mut files = Vec::new();
                let mut dirs = Vec::new();
                if let Ok(rd) = std::fs::read_dir(join_rel(root, rel)) {
                    for entry in rd.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        match entry.file_type() {
                            Ok(ft) if ft.is_dir() => dirs.push(name),
                            Ok(ft) if ft.is_file() => files.push(name),
                            _ => {}
                        }
                    }
                }
                files.sort();
                dirs.sort();
                (files, dirs)
            }
            McdSource::Zip(z) => {
                let dir_prefix = if rel.is_empty() {
                    z.prefix.clone()
                } else {
                    format!("{}{}/", z.prefix, rel)
                };
                let start = z
                    .names
                    .partition_point(|n| n.as_str() < dir_prefix.as_str());
                let mut files = BTreeSet::new();
                let mut dirs = BTreeSet::new();
                for n in &z.names[start..] {
                    let Some(rest) = n.strip_prefix(&dir_prefix) else {
                        break;
                    };
                    if rest.is_empty() {
                        continue;
                    }
                    match rest.find('/') {
                        Some(i) => {
                            dirs.insert(rest[..i].to_string());
                        }
                        None => {
                            files.insert(rest.to_string());
                        }
                    }
                }
                (files.into_iter().collect(), dirs.into_iter().collect())
            }
        }
    }

    /// The on-disk path of `rel`, when this source is a directory.  Always
    /// `None` for a ZIP — used by the extractor tools, which only ever run
    /// against a directory tree (the ZIP omits the `Projects/` source data).
    pub fn file_path(&self, rel: &str) -> Option<PathBuf> {
        match self {
            McdSource::Dir(root) => Some(join_rel(root, rel)),
            McdSource::Zip(_) => None,
        }
    }
}

/// Join a forward-slash relative path onto a directory root.
fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        p.push(c);
    }
    p
}

/// Detect the common in-archive prefix.  A flat archive (`PIDs/...`) yields
/// `""`; one zipped with its parent directory (`MCD_Data_Output/PIDs/...`)
/// yields `"MCD_Data_Output/"`.
fn detect_prefix(names: &[String]) -> String {
    let section_at_root = names.iter().any(|n| {
        SECTIONS
            .iter()
            .any(|s| n.starts_with(s) && n[s.len()..].starts_with('/'))
    });
    if section_at_root {
        return String::new();
    }
    for n in names {
        if let Some(i) = n.find("/PIDs/") {
            return n[..=i].to_string();
        }
    }
    String::new()
}

fn zip_to_io(e: zip::result::ZipError) -> io::Error {
    use zip::result::ZipError;
    match e {
        ZipError::FileNotFound => io::Error::new(io::ErrorKind::NotFound, "entry not in archive"),
        ZipError::Io(io) => io,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Build a temp ZIP with the given `(entry name, content)` pairs.
    fn make_zip(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut zw = zip::ZipWriter::new(f.reopen().unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
        f
    }

    #[test]
    fn zip_flat_read_and_list() {
        let zip = make_zip(&[
            ("PIDs/VW37X/BV_X/MWB_BV_BV_X.json", b"[]"),
            ("PIDs/VW37X/BV_X/MWB_EV_X_001.json", b"[1]"),
            ("Routing/VW37X/routing.json", b"{}"),
        ]);
        let src = McdSource::open_zip(zip.path()).unwrap();

        assert!(src.is_zip());
        assert_eq!(src.read("Routing/VW37X/routing.json").unwrap(), b"{}");
        assert_eq!(
            src.read_to_string("PIDs/VW37X/BV_X/MWB_BV_BV_X.json")
                .unwrap(),
            "[]"
        );
        assert!(src.file_exists("PIDs/VW37X/BV_X/MWB_EV_X_001.json"));
        assert!(!src.file_exists("PIDs/VW37X/BV_X/missing.json"));
        assert!(src.dir_exists("PIDs/VW37X/BV_X"));
        assert!(!src.dir_exists("PIDs/VW37X/BV_Y"));

        let (_, platforms) = src.list("PIDs");
        assert_eq!(platforms, ["VW37X"]);
        let (files, _) = src.list("PIDs/VW37X/BV_X");
        assert_eq!(files, ["MWB_BV_BV_X.json", "MWB_EV_X_001.json"]);

        // A ZIP exposes no on-disk paths, and a missing entry is an error.
        assert!(src.file_path("anything").is_none());
        assert!(src.read("nope/x.json").is_err());
    }

    #[test]
    fn zip_nested_root_prefix_is_detected() {
        // PowerShell `Compress-Archive` of the folder nests the tree under an
        // extra root directory — the relative API must hide that.
        let zip = make_zip(&[("MCD_Data_Output/PIDs/VW37X/BV_X/MWB_BV_BV_X.json", b"[]")]);
        let src = McdSource::open_zip(zip.path()).unwrap();
        assert_eq!(src.read("PIDs/VW37X/BV_X/MWB_BV_BV_X.json").unwrap(), b"[]");
        let (_, platforms) = src.list("PIDs");
        assert_eq!(platforms, ["VW37X"]);
        assert!(src.dir_exists("PIDs/VW37X/BV_X"));
    }

    #[test]
    fn dir_source_lists_and_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let bv = tmp.path().join("PIDs").join("VW37X").join("BV_X");
        std::fs::create_dir_all(&bv).unwrap();
        std::fs::write(bv.join("MWB_BV_BV_X.json"), b"[]").unwrap();

        let src = McdSource::dir(tmp.path());
        assert!(!src.is_zip());
        assert!(src.dir_exists("PIDs/VW37X/BV_X"));
        assert!(!src.dir_exists("PIDs/VW37X/BV_Y"));
        assert_eq!(src.read("PIDs/VW37X/BV_X/MWB_BV_BV_X.json").unwrap(), b"[]");
        let (files, dirs) = src.list("PIDs/VW37X");
        assert_eq!(files, Vec::<String>::new());
        assert_eq!(dirs, ["BV_X"]);
        assert!(src.file_path("PIDs/VW37X/BV_X/MWB_BV_BV_X.json").is_some());
    }
}
