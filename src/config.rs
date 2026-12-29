use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DockMode {
    #[default]
    Top,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub dock_mode: DockMode,
    pub monitor_device: String,
    pub top_x_ratio: f32,
    pub side_y_ratio: f32,
    pub hide_on_fullscreen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dock_mode: DockMode::Top,
            monitor_device: String::new(),
            top_x_ratio: 0.5,
            side_y_ratio: 0.5,
            hide_on_fullscreen: true,
        }
    }
}

impl Config {
    pub fn dock_ratio(&self) -> f32 {
        match self.dock_mode {
            DockMode::Top => self.top_x_ratio,
            DockMode::Left | DockMode::Right => self.side_y_ratio,
        }
    }

    fn path() -> io::Result<PathBuf> {
        let exe = std::env::current_exe()?;
        let appdata = std::env::var_os("APPDATA");
        Ok(Self::path_for(&exe, appdata.as_deref().map(Path::new)))
    }

    fn path_for(exe: &Path, appdata: Option<&Path>) -> PathBuf {
        let portable = exe.with_file_name("config.toml");
        if portable.is_file() {
            return portable;
        }
        match appdata.filter(|path| path.is_absolute()) {
            Some(appdata) => appdata.join("XiLan").join("config.toml"),
            None => portable,
        }
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(fs::read_to_string)
            .map(|contents| Self::parse(&contents))
            .unwrap_or_default()
    }

    fn parse(contents: &str) -> Self {
        let mut config = Self::default();
        for line in contents.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "dock_mode" => {
                    config.dock_mode = match value.trim_matches('"') {
                        "left" => DockMode::Left,
                        "right" => DockMode::Right,
                        _ => DockMode::Top,
                    };
                }
                "monitor_device" => {
                    if let Some(device) = value
                        .strip_prefix('"')
                        .and_then(|text| text.strip_suffix('"'))
                    {
                        config.monitor_device = device.replace("\\\\", "\\");
                    }
                }
                key @ ("top_x_ratio" | "side_y_ratio") => {
                    if let Ok(ratio) = value.parse::<f32>()
                        && ratio.is_finite()
                    {
                        let position = if key == "top_x_ratio" {
                            &mut config.top_x_ratio
                        } else {
                            &mut config.side_y_ratio
                        };
                        *position = ratio.clamp(0.0, 1.0);
                    }
                }
                "hide_on_fullscreen" => {
                    if let Ok(hide) = value.parse::<bool>() {
                        config.hide_on_fullscreen = hide;
                    }
                }
                _ => {}
            }
        }
        config
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::path()?)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let pending = path.with_extension("toml.tmp");
        let dock = match self.dock_mode {
            DockMode::Top => "top",
            DockMode::Left => "left",
            DockMode::Right => "right",
        };
        let result = (|| {
            let mut file = File::create(&pending)?;
            writeln!(file, "dock_mode = \"{dock}\"")?;
            writeln!(
                file,
                "monitor_device = \"{}\"",
                self.monitor_device.replace('\\', "\\\\")
            )?;
            writeln!(file, "top_x_ratio = {}", self.top_x_ratio)?;
            writeln!(file, "side_y_ratio = {}", self.side_y_ratio)?;
            writeln!(file, "hide_on_fullscreen = {}", self.hide_on_fullscreen)?;
            file.sync_all()?;
            drop(file);
            unsafe {
                MoveFileExW(
                    &HSTRING::from(pending.as_os_str()),
                    &HSTRING::from(path.as_os_str()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(pending);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("xilan-config-{}-{sequence}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("create configuration test directory: {error}"),
                }
            }
        }

        fn exe(&self) -> PathBuf {
            self.0.join("bin").join("xilan.exe")
        }

        fn appdata(&self) -> PathBuf {
            self.0.join("roaming")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn prefers_existing_portable_settings() {
        let fixture = Fixture::new();
        let portable = fixture.exe().with_file_name("config.toml");
        let roaming = Config::path_for(&fixture.exe(), Some(&fixture.appdata()));
        Config::default().save_to(&roaming).unwrap();
        let mut config = Config {
            dock_mode: DockMode::Left,
            ..Config::default()
        };
        config.save_to(&portable).unwrap();

        let selected = Config::path_for(&fixture.exe(), Some(&fixture.appdata()));
        assert_eq!(selected, portable);
        config.top_x_ratio = 0.18;
        config.side_y_ratio = 0.80;
        config.hide_on_fullscreen = false;
        config.save_to(&selected).unwrap();
        let loaded = Config::parse(&fs::read_to_string(&selected).unwrap());
        assert_eq!(loaded.dock_mode, DockMode::Left);
        assert_eq!(loaded.top_x_ratio, 0.18);
        assert_eq!(loaded.side_y_ratio, 0.80);
        assert!(!loaded.hide_on_fullscreen);
        assert_eq!(
            Config::parse(&fs::read_to_string(roaming).unwrap()).dock_mode,
            DockMode::Top
        );
    }

    #[test]
    fn first_run_resolves_to_appdata_without_writing() {
        let fixture = Fixture::new();
        let appdata = fixture.appdata();
        assert_eq!(
            Config::path_for(&fixture.exe(), Some(&appdata)),
            appdata.join("XiLan").join("config.toml")
        );
        assert!(!appdata.exists());
    }

    #[test]
    fn saving_creates_the_appdata_directory() {
        let fixture = Fixture::new();
        let path = Config::path_for(&fixture.exe(), Some(&fixture.appdata()));
        assert!(!path.parent().unwrap().exists());
        Config::default().save_to(&path).unwrap();
        assert!(path.is_file());
        assert!(!path.with_extension("toml.tmp").exists());
        assert!(!fixture.exe().with_file_name("config.toml").exists());
    }

    #[test]
    fn falls_back_when_appdata_is_unavailable() {
        let fixture = Fixture::new();
        let portable = fixture.exe().with_file_name("config.toml");
        for appdata in [None, Some(Path::new("")), Some(Path::new("relative"))] {
            assert_eq!(Config::path_for(&fixture.exe(), appdata), portable);
        }
        Config::default().save_to(&portable).unwrap();
        assert!(portable.is_file());
    }

    #[test]
    fn old_settings_center_only_the_top_and_invalid_ratios_are_safe() {
        let old = Config::parse("dock_mode = \"left\"\nside_y_ratio = 0.12");
        assert_eq!(old.dock_ratio(), 0.12);
        assert_eq!(old.top_x_ratio, 0.5);
        for (value, expected) in [("NaN", 0.5), ("inf", 0.5), ("-0.2", 0.0), ("2", 1.0)] {
            assert_eq!(
                Config::parse(&format!("top_x_ratio = {value}")).dock_ratio(),
                expected
            );
        }
    }

    #[test]
    fn restores_valid_values_and_recovers_from_invalid_input() {
        let mut config =
            Config::parse("dock_mode = \"right\"\nside_y_ratio = 0.75\nhide_on_fullscreen = false");
        assert_eq!(config.dock_mode, DockMode::Right);
        assert_eq!(config.side_y_ratio, 0.75);
        assert!(!config.hide_on_fullscreen);
        let slash = char::from(92);
        let device = format!("{slash}{slash}.{slash}DISPLAY2");
        let escaped = device.replace(slash, &format!("{slash}{slash}"));
        config = Config::parse(&format!(
            "monitor_device = \"{escaped}\"\nside_y_ratio = NaN"
        ));
        assert_eq!(config.monitor_device, device);
        assert_eq!(config.side_y_ratio, 0.5);
        assert!(config.hide_on_fullscreen);
        assert_eq!(Config::parse("side_y_ratio = -2.0").side_y_ratio, 0.0);
    }
}
