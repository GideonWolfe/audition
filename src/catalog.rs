use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use walkdir::WalkDir;

const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "wave", "aif", "aiff", "flac", "ogg", "oga", "opus", "mp3", "m4a", "aac", "caf",
];

#[derive(Clone, Debug)]
pub struct Sample {
    pub path: PathBuf,
    pub name: String,
    pub format: String,
    pub size_bytes: u64,
    /// None until background analysis finishes; unavailable is a cached result.
    pub bpm: Option<crate::bpm::BpmResult>,
}

impl Sample {
    pub fn is_in_folder(&self, folder: &Path) -> bool {
        self.path.starts_with(folder)
    }

    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new(""))
    }
}

#[derive(Debug)]
pub struct Folder {
    pub path: PathBuf,
    pub children: Vec<Arc<Folder>>,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub folders: Vec<Arc<Folder>>,
    pub samples: Vec<Sample>,
    pub warnings: Vec<String>,
}

pub fn audio_format(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    AUDIO_EXTENSIONS
        .contains(&extension.as_str())
        .then(|| extension.to_ascii_uppercase())
}

/// Discover files by extension; decoding and audio metadata are separate steps.
/// Roots should be absolute, canonical paths, as stored by `SourceConfig`.
/// Symlinks are deliberately skipped to avoid loops and escaping sample roots.
pub fn scan(roots: &[PathBuf]) -> Catalog {
    let mut catalog = Catalog::default();
    let mut seen_samples = HashSet::new();

    for root in roots {
        let mut children: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for entry in WalkDir::new(root).follow_links(false).sort_by_file_name() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    catalog.warnings.push(error.to_string());
                    continue;
                }
            };
            let path = entry.path();

            if entry.depth() == 0 && !entry.file_type().is_dir() {
                catalog
                    .warnings
                    .push(format!("{} is not a directory", path.display()));
                continue;
            }

            if entry.file_type().is_dir() && path != root {
                if let Some(parent) = path.parent() {
                    children
                        .entry(parent.to_owned())
                        .or_default()
                        .push(path.to_owned());
                }
            } else if entry.file_type().is_file() {
                let Some(format) = audio_format(path) else {
                    continue;
                };
                if seen_samples.contains(path) {
                    continue;
                }
                match entry.metadata() {
                    Ok(metadata) => {
                        seen_samples.insert(path.to_owned());
                        catalog.samples.push(Sample {
                            path: path.to_owned(),
                            name: entry.file_name().to_string_lossy().into_owned(),
                            format,
                            size_bytes: metadata.len(),
                            bpm: None,
                        });
                    }
                    Err(error) => catalog.warnings.push(error.to_string()),
                }
            }
        }
        // Keep unavailable roots visible so they can be removed or rescanned.
        catalog
            .folders
            .push(build_folder(root.clone(), &mut children));
    }

    catalog
        .samples
        .sort_by_cached_key(|sample| (sample.name.to_lowercase(), sample.path.clone()));
    catalog
}

fn build_folder(path: PathBuf, children: &mut BTreeMap<PathBuf, Vec<PathBuf>>) -> Arc<Folder> {
    let descendants = children
        .remove(&path)
        .unwrap_or_default()
        .into_iter()
        .map(|child| build_folder(child, children))
        .collect();
    Arc::new(Folder {
        path,
        children: descendants,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn recognizes_supported_extensions_case_insensitively() {
        for extension in AUDIO_EXTENSIONS {
            assert!(audio_format(Path::new(&format!("sound.{extension}"))).is_some());
        }
        assert_eq!(audio_format(Path::new("kick.WaV")), Some("WAV".into()));
        assert_eq!(audio_format(Path::new("snare.AIFF")), Some("AIFF".into()));
        for name in ["notes.txt", "kick.wav.bak", "README", "wav"] {
            assert_eq!(audio_format(Path::new(name)), None);
        }
    }

    #[test]
    fn scans_nested_samples_and_keeps_empty_directories() {
        let root = tempfile::tempdir().unwrap();
        let drums = root.path().join("Drums");
        fs::create_dir_all(drums.join("Empty")).unwrap();
        fs::create_dir(root.path().join(".hidden")).unwrap();
        fs::write(root.path().join("z-kick.WAV"), b"1234").unwrap();
        fs::write(drums.join("A-snare.flac"), b"12345678").unwrap();
        fs::write(root.path().join(".hidden/hat.aif"), b"12").unwrap();
        fs::write(root.path().join("notes.txt"), b"ignore").unwrap();

        let catalog = scan(&[root.path().to_owned()]);
        assert!(catalog.warnings.is_empty());
        assert_eq!(catalog.samples.len(), 3);
        assert_eq!(catalog.samples[0].name, "A-snare.flac");
        assert_eq!(catalog.samples[0].format, "FLAC");
        assert_eq!(catalog.samples[0].size_bytes, 8);
        assert_eq!(catalog.samples[0].folder(), drums);
        let folder = catalog.folders[0]
            .children
            .iter()
            .find(|folder| folder.path == drums)
            .unwrap();
        assert_eq!(folder.children[0].path, drums.join("Empty"));
    }

    #[test]
    fn overlapping_roots_do_not_duplicate_samples() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("Drums");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("kick.wav"), b"audio").unwrap();

        let catalog = scan(&[root.path().to_owned(), nested]);
        assert_eq!(catalog.samples.len(), 1);
        assert_eq!(catalog.folders.len(), 2);
    }

    #[test]
    fn missing_roots_report_warnings_without_hiding_other_samples() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        fs::write(root.path().join("kick.wav"), b"audio").unwrap();

        let catalog = scan(&[missing.clone(), root.path().to_owned()]);
        assert_eq!(catalog.samples.len(), 1);
        assert!(!catalog.warnings.is_empty());
        assert_eq!(catalog.folders[0].path, missing);
    }

    #[test]
    fn file_roots_are_not_treated_as_sample_directories() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("kick.wav");
        fs::write(&file, b"audio").unwrap();

        let catalog = scan(&[file]);
        assert!(catalog.samples.is_empty());
        assert_eq!(catalog.warnings.len(), 1);
    }

    #[test]
    fn folder_filter_is_recursive_and_component_aware() {
        let sample = Sample {
            path: "/samples/Drums/Kicks/kick.wav".into(),
            name: "kick.wav".into(),
            format: "WAV".into(),
            size_bytes: 0,
            bpm: None,
        };
        assert!(sample.is_in_folder(Path::new("/samples/Drums")));
        assert!(sample.is_in_folder(Path::new("/samples/Drums/Kicks")));
        assert!(!sample.is_in_folder(Path::new("/samples/Drum")));
        assert!(!sample.is_in_folder(Path::new("/samples/Synths")));
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symbolic_links_or_directory_loops() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(root.path().join("kick.wav"), b"audio").unwrap();
        fs::write(outside.path().join("snare.wav"), b"audio").unwrap();
        symlink(outside.path(), root.path().join("outside")).unwrap();
        symlink(root.path(), root.path().join("loop")).unwrap();
        symlink(root.path().join("kick.wav"), root.path().join("alias.wav")).unwrap();

        let catalog = scan(&[root.path().to_owned()]);
        assert_eq!(catalog.samples.len(), 1);
        assert_eq!(catalog.samples[0].name, "kick.wav");
        assert!(catalog.folders[0].children.is_empty());
    }

    #[test]
    fn empty_library_is_valid() {
        let catalog = scan(&[]);
        assert!(catalog.samples.is_empty());
        assert!(catalog.folders.is_empty());
        assert!(catalog.warnings.is_empty());
    }
}
