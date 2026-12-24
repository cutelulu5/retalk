//! Per-user XDG login entry. Opening or cancelling settings never changes it.
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub(super) struct Autostart {
    path: PathBuf,
    original: bool,
    pub enabled: bool,
}

impl Autostart {
    pub fn load() -> io::Result<Self> {
        let root = dirs::config_dir().ok_or_else(|| io::Error::other("找不到用户配置目录"))?;
        Self::read(&root)
    }

    pub(super) fn read(root: &Path) -> io::Result<Self> {
        let path = root.join("autostart/retalk.desktop");
        let enabled = match fs::read_to_string(&path) {
            Ok(entry) => !entry.lines().any(|line| {
                matches!(line.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false")
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        Ok(Self { path, original: enabled, enabled })
    }

    pub fn save(&self) -> io::Result<()> {
        if self.enabled == self.original {
            return Ok(());
        }
        if !self.enabled {
            return match fs::remove_file(&self.path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }

        let exec = exec_value(&executable(Path::new("/usr/bin/retalk"))?)?;
        let dir = self.path.parent().expect("autostart directory");
        fs::create_dir_all(dir)?;
        let mut file = NamedTempFile::new_in(dir)?;
        writeln!(file, "[Desktop Entry]\nType=Application\nName=ReTalk\nExec={exec}\nIcon=retalk\nTerminal=false")?;
        file.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

fn executable(installed: &Path) -> io::Result<PathBuf> {
    if installed.is_file() {
        Ok(installed.to_owned())
    } else {
        env::current_exe()
    }
}

// Exec has its own quoting rules, applied after desktop-string unescaping.
// Keep the usual /usr/bin/retalk unquoted and never introduce a shell.
fn exec_value(path: &Path) -> io::Result<String> {
    let path = path.to_str()
        .filter(|s| !s.contains(char::is_control))
        .ok_or_else(|| io::Error::other("可执行文件路径包含不支持的字符"))?;
    if path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b)) {
        return Ok(path.into());
    }
    let mut value = String::from("\"");
    for ch in path.chars() {
        match ch {
            '\\' => value.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                value.push_str(r"\\");
                value.push(ch);
            }
            '%' => value.push_str("%%"),
            _ => value.push(ch),
        }
    }
    value.push('"');
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_entry_only_changes_on_explicit_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autostart/retalk.desktop");
        let mut startup = Autostart::read(dir.path()).unwrap();
        assert!(!startup.enabled);
        startup.save().unwrap();
        assert!(!path.parent().unwrap().exists());
        startup.enabled = true;
        assert!(!path.exists());
        startup.save().unwrap();
        let entry = fs::read_to_string(&path).unwrap();
        let expected = exec_value(&executable(Path::new("/usr/bin/retalk")).unwrap()).unwrap();
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\n"));
        assert!(entry.lines().any(|line| line == format!("Exec={expected}")));
        assert!(!entry.contains("--settings"));

        let mut reloaded = Autostart::read(dir.path()).unwrap();
        assert!(reloaded.enabled);
        reloaded.enabled = false;
        reloaded.save().unwrap();
        assert!(!path.exists());
        reloaded.save().unwrap();
    }

    #[test]
    fn respects_desktop_disabled_entries_and_reports_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autostart/retalk.desktop");
        fs::create_dir(path.parent().unwrap()).unwrap();
        for flag in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            let raw = format!("[Desktop Entry]\nName=ReTalk\n{flag}\n");
            fs::write(&path, &raw).unwrap();
            let startup = Autostart::read(dir.path()).unwrap();
            assert!(!startup.enabled);
            startup.save().unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        fs::write(&path, [0xff]).unwrap();
        assert!(Autostart::read(dir.path()).is_err());
    }

    #[test]
    fn prefers_installed_binary_and_quotes_development_paths() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("retalk");
        assert_eq!(executable(&installed).unwrap(), env::current_exe().unwrap());
        fs::write(&installed, []).unwrap();
        assert_eq!(executable(&installed).unwrap(), installed);
        assert_eq!(exec_value(Path::new("/usr/bin/retalk")).unwrap(), "/usr/bin/retalk");
        assert_eq!(exec_value(Path::new("/tmp/My $app/100%/retalk")).unwrap(),
            r#""/tmp/My \\$app/100%%/retalk""#);
        assert!(exec_value(Path::new("/tmp/app\nExec=oops")).is_err());
    }
}
