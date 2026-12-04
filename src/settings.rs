use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crossterm::event::KeyCode;

pub const DEFAULT_COLOR: [u8; 3] = [235, 32, 48];
const PRESETS: [[u8; 3]; 8] = [
    DEFAULT_COLOR,
    [45, 140, 255],
    [45, 210, 100],
    [175, 100, 45],
    [255, 185, 35],
    [165, 80, 255],
    [30, 220, 210],
    [170, 180, 190],
];

pub fn parse_color(text: &str) -> Result<[u8; 3], &'static str> {
    let bytes = text.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err("Invalid color: use #RRGGBB (six hex digits)");
    }
    Ok([
        u8::from_str_radix(&text[1..3], 16).unwrap(),
        u8::from_str_radix(&text[3..5], 16).unwrap(),
        u8::from_str_radix(&text[5..7], 16).unwrap(),
    ])
}

pub fn hex(color: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2])
}

pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })
        .map(|p| p.join("ascii-eye/color"))
}

pub fn load(path: &Path) -> [u8; 3] {
    // Bounded input: broken or unexpectedly large config files are ignored.
    use std::io::Read;
    let mut text = String::new();
    let result = fs::File::open(path).and_then(|f| f.take(128).read_to_string(&mut text));
    if result.is_ok() {
        parse_color(text.trim()).unwrap_or(DEFAULT_COLOR)
    } else {
        DEFAULT_COLOR
    }
}

pub fn save(path: &Path, color: [u8; 3]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("No config directory"))?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        fs::write(&temp, format!("{}\n", hex(color)))?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub struct Settings {
    pub input: String,
    pub preview: [u8; 3],
    pub message: &'static str,
    pub channel: usize,
    replace: bool,
    preset: usize,
}

impl Settings {
    pub fn new(color: [u8; 3]) -> Self {
        Self {
            input: hex(color),
            preview: color,
            channel: 0,
            replace: true,
            preset: PRESETS.iter().position(|c| *c == color).unwrap_or(0),
            message: "Type a hex color; preview updates when valid",
        }
    }
    fn refresh(&mut self) {
        match parse_color(&self.input) {
            Ok(color) => {
                self.preview = color;
                self.message = "Valid color - Enter to apply and save";
            }
            Err(error) => self.message = error,
        }
    }
    pub fn edit(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char(c) if c == '#' || c.is_ascii_hexdigit() => {
                if self.replace {
                    self.input.clear();
                    self.replace = false;
                }
                if self.input.is_empty() && c != '#' {
                    self.input.push('#');
                }
                if self.input.len() < 7 {
                    self.input.push(c);
                }
                self.refresh();
            }
            KeyCode::Backspace => {
                self.replace = false;
                self.input.pop();
                self.refresh();
            }
            KeyCode::Delete => {
                self.replace = false;
                self.input.clear();
                self.refresh();
            }
            KeyCode::Left | KeyCode::Right => {
                self.preset = (self.preset
                    + if key == KeyCode::Right {
                        1
                    } else {
                        PRESETS.len() - 1
                    })
                    % PRESETS.len();
                self.preview = PRESETS[self.preset];
                self.input = hex(self.preview);
                self.replace = true;
                self.refresh();
            }
            KeyCode::Tab => {
                self.channel = (self.channel + 1) % 3;
            }
            KeyCode::Up | KeyCode::Down => {
                let value = &mut self.preview[self.channel];
                *value = if key == KeyCode::Up {
                    value.saturating_add(5)
                } else {
                    value.saturating_sub(5)
                };
                self.input = hex(self.preview);
                self.replace = true;
                self.refresh();
            }
            _ => self.message = "Use hex digits, Backspace, Delete or arrow keys",
        }
    }
    pub fn confirm(&mut self) -> Option<[u8; 3]> {
        match parse_color(&self.input) {
            Ok(color) => Some(color),
            Err(error) => {
                self.message = error;
                None
            }
        }
    }
    pub fn lines(&self) -> [String; 8] {
        [
            "+--------------- SETTINGS ----------------+".into(),
            format!("| Color: {}_   (first typing replaces)", self.input),
            format!(
                "| R:{:3} G:{:3} B:{:3}   channel: {}",
                self.preview[0],
                self.preview[1],
                self.preview[2],
                ["R", "G", "B"][self.channel]
            ),
            "| Left/Right: red blue green brown gold".into(),
            "|             purple cyan grey presets".into(),
            "| Tab: R/G/B   Up/Down: +/-5".into(),
            "| Enter: apply/save   Esc/S: cancel".into(),
            format!("| {}", self.message),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parsing_is_strict_and_supports_every_channel() {
        assert_eq!(parse_color("#12abEF"), Ok([18, 171, 239]));
        for invalid in [
            "",
            "ffffff",
            "#12345",
            "#1234567",
            "#GG0000",
            "#12é00",
            "#000000\n",
        ] {
            assert!(parse_color(invalid).is_err());
        }
        for n in 0..=255 {
            let c = [n, 255 - n, n / 2];
            assert_eq!(parse_color(&hex(c)), Ok(c));
        }
    }
    #[test]
    fn editing_validation_preview_and_controls() {
        let mut s = Settings::new(DEFAULT_COLOR);
        for c in "#12345".chars() {
            s.edit(KeyCode::Char(c));
        }
        assert_eq!(s.preview, DEFAULT_COLOR);
        assert!(s.confirm().is_none());
        s.edit(KeyCode::Char('6'));
        assert_eq!(s.confirm(), Some([18, 52, 86]));
        s.edit(KeyCode::Backspace);
        assert!(s.confirm().is_none());
        s.edit(KeyCode::Char('F'));
        assert_eq!(s.preview, [18, 52, 95]);
        s.edit(KeyCode::Tab);
        s.edit(KeyCode::Up);
        assert_eq!(s.preview, [18, 57, 95]);
        s.edit(KeyCode::Right);
        assert_eq!(s.preview, PRESETS[1]);
        assert!(s.lines().iter().all(|line| line.is_ascii()));
    }
    #[test]
    fn persistence_roundtrip_and_bad_config() {
        let dir = std::env::temp_dir().join(format!("ascii-eye-test-{}", std::process::id()));
        let path = dir.join("nested/color");
        assert_eq!(load(&path), DEFAULT_COLOR);
        save(&path, [3, 241, 97]).unwrap();
        assert_eq!(load(&path), [3, 241, 97]);
        fs::write(&path, "not a color").unwrap();
        assert_eq!(load(&path), DEFAULT_COLOR);
        fs::write(&path, vec![b'x'; 1000]).unwrap();
        assert_eq!(load(&path), DEFAULT_COLOR);
        assert!(save(&path.join("impossible"), DEFAULT_COLOR).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
