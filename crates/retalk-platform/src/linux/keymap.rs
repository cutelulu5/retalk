use crate::{HotkeyKey, HotkeySpec, PlatformResult};

// X11 core modifier bits. NumLock is Mod2 and CapsLock is Lock on UKUI.
const SHIFT: u16 = 1;
pub(super) const LOCK: u16 = 1 << 1;
pub(super) const CONTROL: u16 = 1 << 2;
const MOD1: u16 = 1 << 3;
pub(super) const MOD2: u16 = 1 << 4;
const MOD4: u16 = 1 << 6;
pub(super) const LOCK_STATES: [u16; 4] = [0, MOD2, LOCK, MOD2 | LOCK];

pub(super) struct Keymap {
    first: u8,
    per_code: usize,
    symbols: Vec<u32>,
}

impl Keymap {
    pub fn new(first: u8, per_code: u8, symbols: Vec<u32>) -> PlatformResult<Self> {
        if per_code == 0 || symbols.is_empty() {
            return Err("empty X11 keyboard mapping".into());
        }
        Ok(Self { first, per_code: usize::from(per_code), symbols })
    }

    pub fn code(&self, symbol: u32) -> PlatformResult<u8> {
        self.symbols.chunks_exact(self.per_code).enumerate()
            .filter_map(|(index, row)| {
                row.iter().position(|&s| s == symbol).map(|level| (level, index))
            })
            .min()
            .and_then(|(_, index)| self.first.checked_add(u8::try_from(index).ok()?))
            .ok_or_else(|| format!("no X11 keycode for keysym {symbol:#x}").into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub code: u8,
    pub modifiers: u16,
}

impl Binding {
    pub fn trigger(map: &Keymap, spec: HotkeySpec) -> PlatformResult<Self> {
        let symbol = match spec.key {
            HotkeyKey::Letter(c) if c.is_ascii_alphabetic() => c.to_ascii_lowercase() as u32,
            HotkeyKey::Digit(n @ 0..=9) => u32::from(b'0' + n),
            HotkeyKey::Function(n @ 1..=12) => 0xffbe + u32::from(n - 1), // XK_F1
            HotkeyKey::Space => 0x20,
            _ => return Err("invalid trigger key".into()),
        };
        let mut modifiers = 0;
        for (enabled, mask) in [
            (spec.ctrl, CONTROL), (spec.shift, SHIFT), (spec.alt, MOD1), (spec.super_key, MOD4),
        ] {
            if enabled {
                modifiers |= mask;
            }
        }
        Ok(Self { code: map.code(symbol)?, modifiers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_by_keysym_and_grabs_all_lock_combinations() {
        let map = Keymap::new(8, 2, vec![0, 0x72, 0x72, 0x52, 0xffc9, 0]).unwrap();
        let r = Binding::trigger(&map, HotkeySpec::parse("Alt+R").unwrap()).unwrap();
        assert_eq!(r.code, 9);
        assert_eq!(LOCK_STATES.map(|m| m | r.modifiers), [8, 24, 10, 26]);
        assert_eq!(Binding::trigger(&map, HotkeySpec::parse("F12").unwrap()).unwrap().code, 10);
        assert!(map.code(0x20).is_err());
    }
}
