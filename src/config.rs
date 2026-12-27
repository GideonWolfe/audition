use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct SourceConfig {
    #[serde(default)]
    pub roots: Vec<PathBuf>,
}

impl SourceConfig {
    /// A missing configuration means a new library; malformed files remain errors.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(contents) => serde_json::from_slice(&contents)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Atomically replace the settings file so failed writes do not truncate it.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(temporary.as_file_mut(), self).map_err(io::Error::other)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    /// Normalize aliases and reject files. Overlapping roots are allowed.
    pub fn add_root(&mut self, path: &Path) -> io::Result<bool> {
        let root = path.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The sample source must be a directory",
            ));
        }
        if self.roots.contains(&root) {
            return Ok(false);
        }
        self.roots.push(root);
        Ok(true)
    }

    /// Remove only the source setting; never delete its directory or samples.
    pub fn remove_root(&mut self, path: &Path) {
        self.roots.retain(|root| root != path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_starts_with_no_roots() {
        let directory = tempfile::tempdir().unwrap();
        let config = SourceConfig::load(&directory.path().join("missing.json")).unwrap();
        assert!(config.roots.is_empty());
    }

    #[test]
    fn saves_and_replaces_config_in_a_new_directory() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config/audition/sources.json");
        let mut config = SourceConfig::default();
        config.add_root(directory.path()).unwrap();
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);

        config.remove_root(directory.path());
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), SourceConfig::default());
        assert!(directory.path().is_dir());
    }

    #[test]
    fn rejects_malformed_config_without_overwriting_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sources.json");
        fs::write(&path, b"not json").unwrap();
        assert_eq!(
            SourceConfig::load(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), b"not json");
    }

    #[test]
    fn canonicalizes_roots_and_suppresses_duplicates() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = SourceConfig::default();
        assert!(config.add_root(directory.path()).unwrap());
        assert!(!config.add_root(&directory.path().join(".")).unwrap());
        assert_eq!(config.roots, vec![directory.path().canonicalize().unwrap()]);
    }

    #[test]
    fn rejects_files_and_missing_directories() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("kick.wav");
        fs::write(&file, b"audio").unwrap();
        let mut config = SourceConfig::default();
        assert_eq!(
            config.add_root(&file).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(config.add_root(&directory.path().join("missing")).is_err());
        assert!(config.roots.is_empty());
    }

    #[test]
    fn failed_save_preserves_previous_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sources.json");
        SourceConfig::default().save(&path).unwrap();
        let before = fs::read(&path).unwrap();

        // A path containing invalid UTF-8 cannot be represented in JSON.
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;

            let config = SourceConfig {
                roots: vec![PathBuf::from(OsString::from_vec(vec![0xff]))],
            };
            assert!(config.save(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }
}
