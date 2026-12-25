//! Per-user registration only. Reading preferences never creates registry keys.
use std::{env, io, path::Path};
use windows::core::HRESULT;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_registry::CURRENT_USER;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "ReTalk";

#[derive(Clone)]
pub(super) struct Autostart {
    original: Option<String>,
    pub enabled: bool,
}

impl Autostart {
    pub fn load() -> io::Result<Self> {
        let original = match CURRENT_USER.open(RUN).and_then(|key| key.get_string(VALUE)) {
            Ok(command) => Some(command),
            Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => None,
            Err(e) => return Err(io::Error::other(e)),
        };
        Ok(Self { enabled: original.is_some(), original })
    }

    pub fn save(&self) -> io::Result<()> {
        if self.enabled {
            let command = command(&env::current_exe()?)?;
            if self.original.as_deref() != Some(&command) {
                CURRENT_USER
                    .create(RUN)
                    .and_then(|key| key.set_string(VALUE, &command))
                    .map_err(io::Error::other)?;
            }
        } else if self.original.is_some() {
            match CURRENT_USER.options().write().open(RUN).and_then(|key| key.remove_value(VALUE)) {
                Ok(()) => (),
                Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => (),
                Err(e) => return Err(io::Error::other(e)),
            }
        }
        Ok(())
    }
}

fn command(exe: &Path) -> io::Result<String> {
    let text = exe
        .to_str()
        .filter(|s| !s.contains(['"', '\0']))
        .ok_or_else(|| io::Error::other("程序路径不可用"))?;
    Ok(format!(r#""{text}""#))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotes_the_executable_without_settings_switch_or_shell() {
        let path = Path::new(r"C:\应用 程序\ReTalk.exe");
        assert_eq!(command(path).unwrap(), r#""C:\应用 程序\ReTalk.exe""#);
    }
}
