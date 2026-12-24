//! Copy native clipboard handles before replacing them. Never retain a borrowed
//! GetClipboardData handle after closing the clipboard.
use crate::PlatformResult;
use ::windows::{
    core::{w, Error, PCWSTR},
    Win32::{
        Foundation::{GetLastError, SetLastError, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND},
        Graphics::Gdi::{CopyEnhMetaFileW, HENHMETAFILE},
        System::{
            Com::{
                STGMEDIUM, STGMEDIUM_0, TYMED_ENHMF, TYMED_GDI, TYMED_HGLOBAL, TYMED_MFPICT,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
                GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
                SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
            Ole::{
                OleDuplicateData, ReleaseStgMedium, CF_BITMAP, CF_DSPBITMAP, CF_DSPENHMETAFILE,
                CF_DSPMETAFILEPICT, CF_ENHMETAFILE, CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE,
                CF_UNICODETEXT, CLIPBOARD_FORMAT,
            },
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        },
    },
};
use std::{mem::ManuallyDrop, thread, time::Duration};

pub(super) fn sequence() -> u32 {
    // SAFETY: This function only reads a counter for the current window station.
    unsafe { GetClipboardSequenceNumber() }
}

/// EmptyClipboard requires an actual owner for the following SetClipboardData.
/// A private message-only STATIC window never receives focus.
pub(super) struct Clipboard(HWND);

impl Clipboard {
    pub fn new() -> PlatformResult<Self> {
        // SAFETY: STATIC is a system class. No user-data pointer or custom
        // procedure is passed. HWND_MESSAGE keeps this window invisible.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0),
                0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None,
            )?
        };
        Ok(Self(hwnd))
    }

    pub fn open(&self) -> PlatformResult<Open<'_>> {
        for attempt in 0..=20 {
            // SAFETY: self owns the live HWND for the returned guard's lifetime.
            match unsafe { OpenClipboard(Some(self.0)) } {
                Ok(()) => return Ok(Open { _owner: self }),
                Err(error) if attempt == 20 => return Err(error.into()),
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        unreachable!()
    }

    pub fn restore(&self, backup: Snapshot, expected: u32) -> PlatformResult<()> {
        let mut open = self.open()?;
        if expected == sequence() {
            open.replace(backup)?;
        }
        Ok(())
    }

    pub fn is_owner(&self) -> bool {
        // SAFETY: Query a borrowed handle and compare it to our live private window.
        unsafe { GetClipboardOwner() }.is_ok_and(|window| window == self.0)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: Destroy the owned message window on its creating thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

pub(super) struct Open<'a> {
    _owner: &'a Clipboard,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        // SAFETY: The guard was constructed only after OpenClipboard succeeded.
        let _ = unsafe { CloseClipboard() };
    }
}

pub(super) struct Snapshot(Vec<Entry>);

struct Entry {
    format: CLIPBOARD_FORMAT,
    handle: HANDLE,
}

impl Entry {
    fn duplicate(format: CLIPBOARD_FORMAT) -> PlatformResult<Self> {
        if format == CF_OWNERDISPLAY {
            return Err("owner-rendered clipboard cannot be backed up".into());
        }
        // SAFETY: The clipboard is open. The source handle is borrowed only
        // while making a format-aware copy, including bitmap and palette handles.
        let src = unsafe { GetClipboardData(u32::from(format.0))? };
        let handle = match format {
            CF_ENHMETAFILE | CF_DSPENHMETAFILE => {
                // SAFETY: The source is an enhanced metafile. A null filename
                // requests a second memory-based metafile, never a disk file.
                HANDLE(unsafe { CopyEnhMetaFileW(HENHMETAFILE(src.0), PCWSTR::null()) }.0)
            }
            _ => {
                let kind = match format {
                    CF_DSPBITMAP => CF_BITMAP,
                    CF_DSPMETAFILEPICT => CF_METAFILEPICT,
                    _ => format,
                };
                // SAFETY: The handle and format came from the same open clipboard entry.
                unsafe { OleDuplicateData(src, kind, GMEM_MOVEABLE) }
            }
        };
        if handle.0.is_null() {
            return Err("failed to duplicate clipboard format".into());
        }
        Ok(Self { format, handle })
    }

    fn unicode(text: &str) -> PlatformResult<Self> {
        if text.contains('\0') {
            return Err("clipboard text contains an embedded NUL".into());
        }
        let utf16: Vec<_> = text.encode_utf16().chain(Some(0)).collect();
        // SAFETY: The allocation request includes the terminator and uses the
        // movable global memory required by CF_UNICODETEXT.
        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(utf16.as_slice()))? };
        let entry = Self { format: CF_UNICODETEXT, handle: HANDLE(mem.0) };
        // SAFETY: mem is owned by entry and large enough for the entire slice.
        let ptr = unsafe { GlobalLock(mem) }.cast::<u16>();
        if ptr.is_null() {
            return Err(Error::from_thread().into());
        }
        // SAFETY: The fresh allocation and the Vec are disjoint. No pointer
        // into the allocation is used after the matching unlock.
        unsafe {
            ptr.copy_from_nonoverlapping(utf16.as_ptr(), utf16.len());
            let _ = GlobalUnlock(mem);
        }
        Ok(entry)
    }

    fn publish(self) -> PlatformResult<()> {
        // SAFETY: This entry owns its duplicated handle until successful transfer.
        unsafe { SetClipboardData(u32::from(self.format.0), Some(self.handle))? };
        std::mem::forget(self); // The system now owns the handle.
        Ok(())
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        let kind = match self.format {
            CF_BITMAP | CF_DSPBITMAP | CF_PALETTE => TYMED_GDI,
            CF_METAFILEPICT | CF_DSPMETAFILEPICT => TYMED_MFPICT,
            CF_ENHMETAFILE | CF_DSPENHMETAFILE => TYMED_ENHMF,
            _ => TYMED_HGLOBAL,
        };
        let mut medium = STGMEDIUM {
            tymed: kind.0 as u32,
            u: STGMEDIUM_0 { hGlobal: HGLOBAL(self.handle.0) },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        // SAFETY: The handle-sized members of this union have the same layout.
        // tymed selects the proper deallocator for this unpublished duplicate.
        unsafe { ReleaseStgMedium(&mut medium) };
    }
}

impl Open<'_> {
    pub fn snapshot(&self) -> PlatformResult<Snapshot> {
        let mut entries = Vec::new();
        let mut format = 0;
        loop {
            // SAFETY: The clipboard stays open throughout enumeration. Zero
            // indicates either end of enumeration or an error via GetLastError.
            unsafe {
                SetLastError(ERROR_SUCCESS);
                format = EnumClipboardFormats(format);
                if format == 0 {
                    let error = GetLastError();
                    if error != ERROR_SUCCESS {
                        return Err(Error::from_thread().into());
                    }
                    break;
                }
            }
            entries.push(Entry::duplicate(CLIPBOARD_FORMAT(format.try_into()?))?);
        }
        Ok(Snapshot(entries))
    }

    pub fn text(&self) -> PlatformResult<Option<String>> {
        let format = u32::from(CF_UNICODETEXT.0);
        // SAFETY: The guard holds the clipboard open for the entire read.
        if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            return Ok(None);
        }
        // SAFETY: CF_UNICODETEXT uses a movable HGLOBAL. Bound the read by
        // GlobalSize instead of trusting a terminator in another app's data.
        let mem = HGLOBAL(unsafe { GetClipboardData(format)? }.0);
        // SAFETY: The system owns mem until the clipboard is closed.
        let size = unsafe { GlobalSize(mem) };
        if size < 2 || size > isize::MAX as usize {
            return Err("invalid clipboard text allocation".into());
        }
        // SAFETY: GlobalLock pins the UTF-16 data inside the allocation.
        let ptr = unsafe { GlobalLock(mem) }.cast::<u16>();
        if ptr.is_null() {
            return Err(Error::from_thread().into());
        }
        // SAFETY: Global memory is aligned for u16 and the slice stays inside
        // the locked region. Copy to owned Rust text before unlocking.
        let text = unsafe {
            let units = std::slice::from_raw_parts(ptr, size / 2);
            let end = units.iter().position(|&v| v == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(mem);
            text
        };
        Ok((!text.is_empty()).then_some(text))
    }

    pub fn put_text(&mut self, text: &str, backup: &mut Snapshot) -> PlatformResult<()> {
        let entry = Entry::unicode(text)?;
        // SAFETY: The current thread holds the clipboard open with a live HWND.
        unsafe { EmptyClipboard()? };
        if let Err(error) = entry.publish() {
            self.replace(Snapshot(std::mem::take(&mut backup.0)))?;
            return Err(error);
        }
        Ok(())
    }

    fn replace(&mut self, backup: Snapshot) -> PlatformResult<()> {
        // SAFETY: Clipboard ownership remains with this guard during restoration.
        unsafe { EmptyClipboard()? };
        let mut result = Ok(());
        for entry in backup.0 {
            // Continue restoring other formats even after a failed transfer.
            result = result.and(entry.publish());
        }
        result
    }
}
