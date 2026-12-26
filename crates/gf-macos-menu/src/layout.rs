//! Which key types a letter on the user's keyboard layout. The window reads
//! a press by its key's place and the layout, not by the letter the event
//! carries: ⌘A pressed at the ANSI place of A is ⌘Q on a French keyboard.

use std::ffi::c_void;

use objc2_foundation::NSString;

type Ref = *const c_void;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: Ref;
    static kTISPropertyInputSourceID: Ref;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> Ref;
    fn TISCreateInputSourceList(properties: Ref, all_installed: u8) -> Ref;
    fn TISGetInputSourceProperty(source: Ref, key: Ref) -> Ref;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const u8,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        max: usize,
        length: *mut usize,
        typed: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Ref);
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
}

/// `kUCKeyActionDisplay`: what the key is labelled with.
const DISPLAY: u16 = 3;
/// `kUCKeyTranslateNoDeadKeysMask`.
const NO_DEAD_KEYS: u32 = 1;
/// The codes of the keys that type something, the keypad left out.
const TYPING_KEYS: std::ops::RangeInclusive<u16> = 0..=50;

/// The key that types `key` without modifiers now; `None` when none does (a
/// Korean or Russian layout has no Latin letters). Main thread only.
pub(crate) fn code_now(key: char) -> Option<u16> {
    // SAFETY: called on the main thread, as the Text Input Sources need;
    // the source is released once it has been read.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let code = code_in(source, key);
        CFRelease(source);
        code
    }
}

/// As the current layout's, for the layout macOS names `id`
/// (`com.apple.keylayout.French`), switched on or not.
#[doc(hidden)]
#[must_use]
pub fn code_on(id: &str, key: char) -> Option<u16> {
    // SAFETY: as `code_now`; the list owns its sources until it is
    // released, and an input source's ID is a CFString, which is an NSString.
    unsafe {
        let all = TISCreateInputSourceList(std::ptr::null(), 1);
        if all.is_null() {
            return None;
        }
        let code = (0..CFArrayGetCount(all))
            .map(|i| CFArrayGetValueAtIndex(all, i))
            .find(|source| {
                TISGetInputSourceProperty(*source, kTISPropertyInputSourceID)
                    .cast::<NSString>()
                    .as_ref()
                    .is_some_and(|name| name.to_string() == id)
            })
            .and_then(|source| code_in(source, key));
        CFRelease(all);
        code
    }
}

/// # Safety
/// `source` is a live input source, and this is the main thread.
unsafe fn code_in(source: Ref, key: char) -> Option<u16> {
    // SAFETY: the property is a CFData that lives as long as `source`, with
    // a keyboard layout in it.
    let (layout, keyboard) = unsafe {
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        if data.is_null() {
            return None;
        }
        (CFDataGetBytePtr(data), u32::from(LMGetKbdType()))
    };
    TYPING_KEYS.into_iter().find(|code| {
        let mut typed = [0_u16; 4];
        let mut length = 0;
        let mut dead_keys = 0;
        // SAFETY: the layout is alive, and the rest are places to write to
        // with their size.
        let status = unsafe {
            UCKeyTranslate(
                layout,
                *code,
                DISPLAY,
                0,
                keyboard,
                NO_DEAD_KEYS,
                &raw mut dead_keys,
                typed.len(),
                &raw mut length,
                typed.as_mut_ptr(),
            )
        };
        let typed = typed.get(..length).unwrap_or_default();
        status == 0 && String::from_utf16_lossy(typed).chars().eq([key])
    })
}
