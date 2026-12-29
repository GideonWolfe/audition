use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// An sRGB/RGBA accent, validated before it reaches CSS or Pango markup.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct AccentColor(String);

impl TryFrom<String> for AccentColor {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !matches!(value.len(), 7 | 9)
            || !value.starts_with('#')
            || !value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(
                "theme.accent_color must be null or a color in #RRGGBB or #RRGGBBAA format".into(),
            );
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl From<AccentColor> for String {
    fn from(color: AccentColor) -> Self {
        color.0
    }
}

impl AccentColor {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn rgb(&self) -> &str {
        &self.0[..7]
    }

    /// Eight-bit opacity; RGB-only accents are fully opaque.
    pub fn alpha(&self) -> u8 {
        if self.0.len() == 9 {
            u8::from_str_radix(&self.0[7..9], 16).expect("AccentColor contains validated hex alpha")
        } else {
            u8::MAX
        }
    }

    pub fn is_opaque(&self) -> bool {
        self.alpha() == u8::MAX
    }

    /// GTK CSS supports rgba(); Pango uses separate RGB and alpha attributes.
    pub fn css_color(&self) -> String {
        if self.is_opaque() {
            return self.rgb().to_owned();
        }
        let channels = [1, 3, 5].map(|start| {
            u8::from_str_radix(&self.0[start..start + 2], 16)
                .expect("AccentColor contains validated hex channels")
        });
        format!(
            "rgba({}, {}, {}, {:.8})",
            channels[0],
            channels[1],
            channels[2],
            f64::from(self.alpha()) / 255.0
        )
    }

    /// Choose black or white for opaque selected backgrounds. For translucent
    /// colors, callers must retain theme text or account for the real backdrop.
    pub fn foreground(&self) -> &'static str {
        let channels = [1, 3, 5].map(|start| {
            let channel = u8::from_str_radix(&self.0[start..start + 2], 16)
                .expect("AccentColor contains validated hex channels")
                as f64
                / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        let luminance = channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
        let black_contrast = (luminance + 0.05) / 0.05;
        let white_contrast = 1.05 / (luminance + 0.05);
        if black_contrast >= white_contrast {
            "#000000"
        } else {
            "#ffffff"
        }
    }
}

/// Keep GTK's theme unless an app accent is explicitly configured.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    pub accent_color: Option<AccentColor>,
}

/// Stable settings keys, independent of the displayed table headings.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SampleColumn {
    Name,
    Format,
    Folder,
    Size,
    Bpm,
}

impl SampleColumn {
    pub const ALL: [Self; 5] = [
        Self::Name,
        Self::Format,
        Self::Folder,
        Self::Size,
        Self::Bpm,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Name => "Sample",
            Self::Format => "Format",
            Self::Folder => "Folder",
            Self::Size => "Size",
            Self::Bpm => "BPM",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct SourceConfig {
    #[serde(default)]
    pub roots: Vec<PathBuf>,
    #[serde(default)]
    pub theme: ThemeConfig,
    /// Missing settings keep all current and future columns visible.
    #[serde(default)]
    pub hidden_columns: Vec<SampleColumn>,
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
    fn column_visibility_defaults_and_survives_source_changes() {
        let mut config: SourceConfig = serde_json::from_str(r#"{"roots":[]}"#).unwrap();
        assert!(config.hidden_columns.is_empty());
        config.hidden_columns = vec![SampleColumn::Folder, SampleColumn::Bpm];
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings/sources.json");
        config.add_root(directory.path()).unwrap();
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);
        config.remove_root(directory.path());
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["hidden_columns"], serde_json::json!(["folder", "bpm"]));

        config.hidden_columns = SampleColumn::ALL.to_vec();
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);
        assert!(serde_json::from_str::<SourceConfig>(r#"{"hidden_columns":["typo"]}"#).is_err());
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
                ..SourceConfig::default()
            };
            assert!(config.save(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn legacy_and_missing_theme_configs_inherit_gtk() {
        for json in [
            r#"{"roots":[]}"#,
            r#"{"theme":{}}"#,
            r#"{"theme":{"accent_color":null}}"#,
        ] {
            let config: SourceConfig = serde_json::from_str(json).unwrap();
            assert_eq!(config.theme, ThemeConfig::default());
        }
        let example: SourceConfig =
            serde_json::from_str(include_str!("../config.example.json")).unwrap();
        assert_eq!(example, SourceConfig::default());
    }

    #[test]
    fn accent_colors_are_validated_and_normalized() {
        let color = AccentColor::try_from("#Aa33FF".to_owned()).unwrap();
        assert_eq!(color.as_str(), "#aa33ff");
        assert_eq!(serde_json::to_string(&color).unwrap(), "\"#aa33ff\"");
        for invalid in [
            "",
            "red",
            "123456",
            "#abc",
            "#1234567",
            "#123456789",
            "#123456zz",
            "#12ggff",
            "#112233; color: red",
            "#é1234",
        ] {
            assert!(AccentColor::try_from(invalid.to_owned()).is_err());
        }
        assert!(
            serde_json::from_str::<SourceConfig>(r##"{"theme":{"accent_colour":"#123456"}}"##)
                .is_err()
        );
    }

    #[test]
    fn accent_foreground_is_readable_on_light_and_dark_colors() {
        for (color, foreground) in [
            ("#ffffff", "#000000"),
            ("#ffcc00", "#000000"),
            ("#000000", "#ffffff"),
            ("#003366", "#ffffff"),
        ] {
            assert_eq!(
                AccentColor::try_from(color.to_owned())
                    .unwrap()
                    .foreground(),
                foreground
            );
        }
    }

    #[test]
    fn rgba_accents_preserve_and_normalize_alpha() {
        for (input, normalized, alpha) in [
            ("#Aa33FF80", "#aa33ff80", 128),
            ("#Aa33FF00", "#aa33ff00", 0),
            ("#Aa33FFFF", "#aa33ffff", 255),
            ("#Aa33FF", "#aa33ff", 255),
        ] {
            let color = AccentColor::try_from(input.to_owned()).unwrap();
            assert_eq!(color.as_str(), normalized);
            assert_eq!(color.rgb(), "#aa33ff");
            assert_eq!(color.alpha(), alpha);
            assert_eq!(color.is_opaque(), alpha == 255);
            let json = serde_json::to_string(&color).unwrap();
            assert_eq!(serde_json::from_str::<AccentColor>(&json).unwrap(), color);
        }
        let translucent = AccentColor::try_from("#7c3aed80".to_owned()).unwrap();
        assert_eq!(translucent.css_color(), "rgba(124, 58, 237, 0.50196078)");
        assert_eq!(
            AccentColor::try_from("#11223300".to_owned())
                .unwrap()
                .css_color(),
            "rgba(17, 34, 51, 0.00000000)"
        );
        assert_eq!(
            AccentColor::try_from("#112233ff".to_owned())
                .unwrap()
                .css_color(),
            "#112233"
        );
    }

    #[test]
    fn rgba_theme_survives_settings_save_and_source_changes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sources.json");
        let mut config: SourceConfig =
            serde_json::from_str(r##"{"theme":{"accent_color":"#3366FF80"}}"##).unwrap();
        config.add_root(directory.path()).unwrap();
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);
        config.remove_root(directory.path());
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap().theme, config.theme);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["theme"]["accent_color"], "#3366ff80");
    }

    #[test]
    fn theme_survives_source_changes_and_atomic_saves() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sources.json");
        let mut config = SourceConfig {
            theme: ThemeConfig {
                accent_color: Some(AccentColor::try_from("#7C3AED".to_owned()).unwrap()),
            },
            ..SourceConfig::default()
        };
        config.add_root(directory.path()).unwrap();
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap(), config);
        config.remove_root(directory.path());
        config.save(&path).unwrap();
        assert_eq!(SourceConfig::load(&path).unwrap().theme, config.theme);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"]["accent_color"], "#7c3aed");
    }

    #[test]
    fn invalid_theme_is_reported_without_overwriting_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sources.json");
        let contents = br#"{"roots":[],"theme":{"accent_color":"not a color"}}"#;
        fs::write(&path, contents).unwrap();
        let error = SourceConfig::load(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("theme.accent_color"));
        assert_eq!(fs::read(&path).unwrap(), contents);
    }
}
