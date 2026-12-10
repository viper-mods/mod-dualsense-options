//! PlayStation button prompts: serves an icon movie with PlayStation glyphs and swaps the game's
//! Xbox button icons for them (GTA VI Scarlett 1.0.2.1).
//!
//! Three game functions are detoured at their entry ([`crate::detour`]):
//! - `0x01A3_0100`, the movie-name lookup of Scaleform `URLBuilder::BuildURL`: serves
//!   `ps_icons.gfx` for `input_icons.gfx`, and resolves the movie's own `input_icons_dsx_next.gfx`
//!   to whatever `input_icons.gfx` was before (the game's movie).
//! - `0x05CD_EBD0`, `InputIconV2` init: swaps Xbox button IDs for PlayStation IDs (`200..223`) for
//!   the duration of the call, restoring the Xbox ID afterwards.
//! - `0x00BB_7840`, a `sprintf` with three callers, only when its format is the game's
//!   `"platform_xbsx.input_icons.Main_Button_%d"`: formats the PlayStation ID instead.
//!
//! Detouring the functions instead of their call sites leaves the call sites as the game shipped
//! them. A keyboard-and-mouse prompts mod (such as `viper_kbm`) that patches those call sites after
//! us still installs, and calls the original functions, which are now ours: it maps icons to its
//! keycaps first (IDs `100..199`, which we leave alone) and we map the controller ones.

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::prompt_art::PsStyle;

/// The icon movie (`movie/ps_icons.gfx`, built by `movie/build.sh` from art drawn by
/// `movie/ps_icons.py`): `platform_xbsx.input_icons.Main_Button_200..223`.
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
pub static PS_ICONS_GFX: &[u8] = include_bytes!("../movie/ps_icons.gfx");

static ENABLED: AtomicBool = AtomicBool::new(true);
static STYLE: AtomicU8 = AtomicU8::new(PsStyle::Ps5 as u8);
static INSTALLED: AtomicBool = AtomicBool::new(false);

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Release);
}

pub fn current_style() -> PsStyle {
    PsStyle::from_u8(STYLE.load(Ordering::Acquire))
}

pub fn set_style(style: PsStyle) {
    STYLE.store(style as u8, Ordering::Release);
}

/// Whether the hooks are in (they can only go in while the game boots).
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod runtime {
    use super::*;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicU32, AtomicUsize};

    use crate::detour::Detour;
    use crate::prompt_art::map_xbox_to_ps;
    use viper::host::Mutex;

    /// The movie-name lookup called by Scaleform `URLBuilder::BuildURL` (its only caller).
    const URL_LOOKUP_RVA: u32 = 0x01A3_0100;
    /// `InputIconV2.initializePress/Hold/Mash/Rotate` (two callers, both icon code).
    const ICON_INIT_RVA: u32 = 0x05CD_EBD0;
    /// A `sprintf` (three callers: the icon name, a prompt style suffix and a hash label).
    const SPRINTF_RVA: u32 = 0x00BB_7840;
    /// The game's `sprintf(buf, "platform_xbsx.input_icons.Main_Button_%d", id)` call: the
    /// `lea rdx, [rip + disp32]` 10 bytes before it names the format string.
    const MAIN_BUTTON_FMT_CALL: u32 = 0x02A5_2F7D;
    const MAIN_BUTTON_FMT: &[u8] = b"platform_xbsx.input_icons.Main_Button_%d\0";

    static URL_LOOKUP: Detour = Detour::new();
    static ICON_INIT: Detour = Detour::new();
    static SPRINTF: Detour = Detour::new();
    /// Address of the game's `Main_Button_%d` format string (0 if it wasn't found).
    static MAIN_BUTTON_FMT_PTR: AtomicUsize = AtomicUsize::new(0);
    static TRACE_COUNT: AtomicU32 = AtomicU32::new(0);

    /// NUL-terminated `memory:$<addr>,<len>,0:input_icons.gfx` URL for `PS_ICONS_GFX`.
    static PS_ICONS_URL: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    fn c_str<'a>(p: *const u8, max: usize) -> Option<&'a str> {
        if p.is_null() {
            return None;
        }
        // SAFETY: callers pass a NUL-terminated C string; the scan stops at `max`.
        unsafe {
            let mut n = 0usize;
            while n < max && *p.add(n) != 0 {
                n += 1;
            }
            core::str::from_utf8(core::slice::from_raw_parts(p, n)).ok()
        }
    }

    #[inline]
    fn should_remap() -> bool {
        is_installed() && is_enabled()
    }

    unsafe extern "system" fn hook_url_lookup(mgr: *mut c_void, name: *const u8) -> *const u8 {
        let orig: unsafe extern "system" fn(*mut c_void, *const u8) -> *const u8 =
            core::mem::transmute(URL_LOOKUP.trampoline());
        // Our movie's root loads the next movie in the chain under this alias.
        if c_str(name, 256) == Some("input_icons_dsx_next.gfx") {
            return orig(mgr, c"input_icons.gfx".as_ptr().cast());
        }
        let res = orig(mgr, name);
        if c_str(name, 256) == Some("input_icons.gfx") {
            let ours = PS_ICONS_URL.lock();
            if !ours.is_empty() {
                return ours.as_ptr();
            }
        }
        res
    }

    unsafe extern "system" fn hook_icon_init(icon: *mut u8, value: *mut u8, reset: u8) -> f64 {
        let orig: unsafe extern "system" fn(*mut u8, *mut u8, u8) -> f64 =
            core::mem::transmute(ICON_INIT.trampoline());
        if icon.is_null() || reset != 0 || !should_remap() {
            return orig(icon, value, reset);
        }
        let id_ptr = icon.cast::<u32>();
        let id = id_ptr.read_unaligned();
        // IDs from 100 up are keyboard keycaps (or ours already): leave them.
        let Some(ps_id) = (id < 100).then(|| map_xbox_to_ps(id, current_style())).flatten() else {
            return orig(icon, value, reset);
        };
        let new_id = ps_id.button_id();
        if TRACE_COUNT.fetch_add(1, Ordering::Relaxed) < 24 {
            viper::log!("ps-prompts: initIcon {id} -> {new_id}");
        }
        id_ptr.write_unaligned(new_id);
        let r = orig(icon, value, reset);
        id_ptr.write_unaligned(id);
        r
    }

    // `sprintf` is variadic and one of its callers passes stack arguments, so its detour is a
    // stub that leaves the stack alone: every call goes straight on to the original, except the
    // icon-name one (format `Main_Button_%d`, three arguments), which goes to
    // `main_button_sprintf`.
    extern "C" {
        fn viper_dualsense_options_sprintf_hook();
    }

    core::arch::global_asm!(
        ".text",
        ".p2align 4",
        ".globl viper_dualsense_options_sprintf_hook",
        "viper_dualsense_options_sprintf_hook:",
        "cmp rdx, qword ptr [rip + {fmt}]",
        "je 2f",
        // `Detour` keeps the trampoline address as its first field.
        "jmp qword ptr [rip + {tramp}]",
        "2:",
        "jmp {handler}",
        fmt = sym MAIN_BUTTON_FMT_PTR,
        tramp = sym SPRINTF,
        handler = sym main_button_sprintf,
    );

    unsafe extern "C" fn main_button_sprintf(dst: *mut u8, fmt: *const u8, icon_id: u32) -> i32 {
        let orig: unsafe extern "C" fn(*mut u8, *const u8, u32) -> i32 =
            core::mem::transmute(SPRINTF.trampoline());
        if should_remap() && icon_id < 100 {
            if let Some(ps_id) = map_xbox_to_ps(icon_id, current_style()) {
                return orig(dst, fmt, ps_id.button_id());
            }
        }
        orig(dst, fmt, icon_id)
    }

    /// The `Main_Button_%d` format string the game passes at its icon-name call, checked by content.
    unsafe fn find_main_button_fmt(image_base: usize, image_size: usize) -> Option<usize> {
        let call = MAIN_BUTTON_FMT_CALL as usize;
        if call < 10 || call + 5 > image_size {
            return None;
        }
        let lea = core::slice::from_raw_parts((image_base + call - 10) as *const u8, 7);
        if lea[..3] != [0x48, 0x8D, 0x15] {
            return None;
        }
        let disp = i32::from_le_bytes([lea[3], lea[4], lea[5], lea[6]]) as isize;
        let at = (image_base + call - 3).wrapping_add_signed(disp);
        if at < image_base || at + MAIN_BUTTON_FMT.len() > image_base + image_size {
            return None;
        }
        (core::slice::from_raw_parts(at as *const u8, MAIN_BUTTON_FMT.len()) == MAIN_BUTTON_FMT).then_some(at)
    }

    pub unsafe fn install(image_base: usize, image_size: usize) -> Result<(), String> {
        for rva in [URL_LOOKUP_RVA, ICON_INIT_RVA, SPRINTF_RVA] {
            if rva as usize + crate::detour::MAX_PROLOGUE_LEN > image_size {
                return Err(format!("function {rva:#x} outside the game image"));
            }
        }
        let fmt = find_main_button_fmt(image_base, image_size)
            .ok_or_else(|| String::from("Main_Button format string not found (unsupported game build)"))?;
        MAIN_BUTTON_FMT_PTR.store(fmt, Ordering::Release);

        let gfx = PS_ICONS_GFX;
        let mut url = format!("memory:${:016X},{},0:input_icons.gfx", gfx.as_ptr() as usize, gfx.len()).into_bytes();
        url.push(0);
        *PS_ICONS_URL.lock() = url;

        INSTALLED.store(true, Ordering::Release);
        let hooks: [(&Detour, u32, usize, &str); 3] = [
            (&URL_LOOKUP, URL_LOOKUP_RVA, hook_url_lookup as *const () as usize, "movie lookup"),
            (&ICON_INIT, ICON_INIT_RVA, hook_icon_init as *const () as usize, "icon init"),
            (&SPRINTF, SPRINTF_RVA, viper_dualsense_options_sprintf_hook as *const () as usize, "icon name"),
        ];
        for (i, (d, rva, hook, what)) in hooks.iter().enumerate() {
            if let Err(e) = d.install(image_base + *rva as usize, *hook) {
                for (done, ..) in &hooks[..i] {
                    done.uninstall();
                }
                INSTALLED.store(false, Ordering::Release);
                return Err(format!("{what} ({rva:#x}): {e}"));
            }
        }
        viper::log!("ps-prompts: installed ({} bytes ps_icons.gfx)", gfx.len());
        Ok(())
    }

    pub unsafe fn uninstall() {
        INSTALLED.store(false, Ordering::Release);
        for d in [&SPRINTF, &ICON_INIT, &URL_LOOKUP] {
            d.uninstall();
        }
    }
}

/// Installs the icon-movie and button-glyph hooks.
///
/// # Safety
/// `image_base..image_base + image_size` must be the mapped Scarlett 1.0.2.1 game image, and the
/// game must not be running the hooked functions yet (call it while the mod registers).
pub unsafe fn install(image_base: usize, image_size: usize) -> Result<(), alloc::string::String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        runtime::install(image_base, image_size)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        let _ = (image_base, image_size);
        Ok(())
    }
}

/// Removes the hooks (when a rebuilt copy of the mod replaces this one).
pub fn uninstall() {
    // SAFETY: restores the bytes `install` replaced; the trampolines stay valid.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    unsafe {
        runtime::uninstall()
    }
}
