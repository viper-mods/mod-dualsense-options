//! Inline function detours, shared by both hook sets: the HID write hooks in [`crate::triggers`]
//! (Windows system DLL exports) and the button-icon hooks in [`crate::prompts`] (game functions).
//!
//! A detour overwrites a function's first instructions with an absolute jump to the replacement
//! and copies them (RIP-relative operands fixed up) into a trampoline that jumps back, so the
//! replacement calls the original through [`Detour::trampoline`]. Detouring a function's entry
//! (instead of rewriting one `call` site) leaves the call sites untouched, so another mod that
//! patches those sites later still finds them as the game shipped them and simply calls into us.
//!
//! The instruction decoder and relocator are pure and covered by host tests.

/// Length of an absolute `jmp qword ptr [rip + 0]` stub (6 opcode bytes + 8-byte target).
pub const ABS_JMP_LEN: usize = 14;
/// Longest prologue copied into a trampoline.
pub const MAX_PROLOGUE_LEN: usize = 32;
/// Size of a trampoline page.
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
const PAGE_LEN: usize = 4096;

/// `jmp qword ptr [rip + 0]` followed by the 8-byte absolute target.
pub fn encode_abs_jmp(to: usize) -> [u8; ABS_JMP_LEN] {
    let mut bytes = [0u8; ABS_JMP_LEN];
    bytes[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    bytes[6..].copy_from_slice(&(to as u64).to_le_bytes());
    bytes
}

// ---------------------------------------------------------------------------
// Minimal x86-64 prologue instruction-length decoder & RIP-relative relocator
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedInsn {
    pub len: usize,
    /// Offset of a 4-byte RIP-relative `disp32` within this instruction, if any.
    pub rip_disp_offset: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedPrologue {
    pub total_len: usize,
    /// Up to 4 `(disp_offset_from_start, insn_end_from_start)` pairs for RIP-relative fixups.
    pub rip_fixups: [(usize, usize); 4],
    pub rip_fixup_count: usize,
}

fn decode_modrm(bytes: &[u8], pos: usize) -> Option<(usize, Option<usize>)> {
    let modrm = *bytes.get(pos)?;
    let modu = (modrm >> 6) & 3;
    let rm = modrm & 7;
    let mut cur = pos + 1;
    let mut rip_disp = None;

    if modu != 3 {
        if rm == 4 {
            let sib = *bytes.get(cur)?;
            cur += 1;
            let base = sib & 7;
            if modu == 0 && base == 5 {
                cur += 4;
            } else if modu == 1 {
                cur += 1;
            } else if modu == 2 {
                cur += 4;
            }
        } else if modu == 0 && rm == 5 {
            rip_disp = Some(cur);
            cur += 4;
        } else if modu == 1 {
            cur += 1;
        } else if modu == 2 {
            cur += 4;
        }
    }

    if cur > bytes.len() {
        return None;
    }
    Some((cur, rip_disp))
}

/// Decodes one x86-64 prologue instruction starting at `bytes[0]`.
/// Returns `None` for unsupported opcodes or control-flow instructions (`call`/`jmp`/`ret`)
/// so the hooker never corrupts an unexpected prologue.
pub fn decode_x64_insn(bytes: &[u8]) -> Option<DecodedInsn> {
    if bytes.is_empty() {
        return None;
    }
    let mut pos = 0usize;
    let mut has_66 = false;
    let mut rex_w = false;

    // Legacy prefixes
    while pos < bytes.len() && pos < 4 {
        match bytes[pos] {
            0x66 => {
                has_66 = true;
                pos += 1;
            }
            0x67 | 0xF0 | 0xF2 | 0xF3 | 0x2E | 0x3E | 0x26 | 0x36 | 0x64 | 0x65 => {
                pos += 1;
            }
            _ => break,
        }
    }

    // Optional REX prefix
    if let Some(&b) = bytes.get(pos) {
        if (0x40..=0x4F).contains(&b) {
            rex_w = (b & 0x08) != 0;
            pos += 1;
        }
    }

    let op = *bytes.get(pos)?;
    pos += 1;

    match op {
        // push/pop reg, nop
        0x50..=0x5F | 0x90 => Some(DecodedInsn {
            len: pos,
            rip_disp_offset: None,
        }),
        // push imm8 / mov r8, imm8 / test al, imm8
        0x6A | 0xA8 | 0xB0..=0xB7 => {
            let end = pos + 1;
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: None,
            })
        }
        // push imm32 / test eax, imm32
        0x68 | 0xA9 => {
            let end = pos + if has_66 { 2 } else { 4 };
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: None,
            })
        }
        // mov reg, imm32/imm64
        0xB8..=0xBF => {
            let imm = if rex_w {
                8
            } else if has_66 {
                2
            } else {
                4
            };
            let end = pos + imm;
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: None,
            })
        }
        // ALU / mov / lea / test / cmp / movsxd with ModRM only
        0x00..=0x03
        | 0x08..=0x0B
        | 0x20..=0x23
        | 0x28..=0x2B
        | 0x30..=0x33
        | 0x38..=0x3B
        | 0x63
        | 0x84
        | 0x85
        | 0x88..=0x8B
        | 0x8D => {
            let (end, rip) = decode_modrm(bytes, pos)?;
            Some(DecodedInsn {
                len: end,
                rip_disp_offset: rip,
            })
        }
        // ModRM + imm8
        0x6B | 0x80 | 0x83 | 0xC0 | 0xC1 | 0xC6 => {
            let (after_modrm, rip) = decode_modrm(bytes, pos)?;
            let end = after_modrm + 1;
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: rip,
            })
        }
        // ModRM + imm32 (or imm16 with 0x66)
        0x69 | 0x81 | 0xC7 => {
            let (after_modrm, rip) = decode_modrm(bytes, pos)?;
            let imm = if has_66 { 2 } else { 4 };
            let end = after_modrm + imm;
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: rip,
            })
        }
        // Group 3: test/not/neg/mul/div
        0xF6 | 0xF7 => {
            let modrm = *bytes.get(pos)?;
            let reg = (modrm >> 3) & 7;
            let (after_modrm, rip) = decode_modrm(bytes, pos)?;
            let imm = if reg == 0 || reg == 1 {
                if op == 0xF6 {
                    1
                } else if has_66 {
                    2
                } else {
                    4
                }
            } else {
                0
            };
            let end = after_modrm + imm;
            (end <= bytes.len()).then_some(DecodedInsn {
                len: end,
                rip_disp_offset: rip,
            })
        }
        // Group 5: only allow push r/m64 (reg == 6), inc/dec (reg == 0/1) — reject call/jmp
        0xFF => {
            let modrm = *bytes.get(pos)?;
            let reg = (modrm >> 3) & 7;
            if reg == 2 || reg == 3 || reg == 4 || reg == 5 {
                return None;
            }
            let (end, rip) = decode_modrm(bytes, pos)?;
            Some(DecodedInsn {
                len: end,
                rip_disp_offset: rip,
            })
        }
        // Two-byte 0x0F opcodes common in Windows x64 prologues
        0x0F => {
            let op2 = *bytes.get(pos)?;
            pos += 1;
            match op2 {
                // nop r/m, endbr64, movups/movss/movsd/movaps, cmovcc, xorps, movdqa/u, pxor, imul, movzx/movsx
                0x10 | 0x11 | 0x1E | 0x1F | 0x28 | 0x29 | 0x40..=0x4F | 0x57 | 0x6F | 0x7F
                | 0xAF | 0xB6 | 0xB7 | 0xBE | 0xBF | 0xEF => {
                    let (end, rip) = decode_modrm(bytes, pos)?;
                    Some(DecodedInsn {
                        len: end,
                        rip_disp_offset: rip,
                    })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Decodes whole instructions until `total_len >= min_len` (within `MAX_PROLOGUE_LEN`).
pub fn decode_x64_prologue(bytes: &[u8], min_len: usize) -> Option<DecodedPrologue> {
    let mut total = 0usize;
    let mut rip_fixups = [(0usize, 0usize); 4];
    let mut rip_fixup_count = 0usize;

    while total < min_len {
        let insn = decode_x64_insn(&bytes[total..])?;
        if insn.len == 0 || total + insn.len > MAX_PROLOGUE_LEN {
            return None;
        }
        if let Some(rel_off) = insn.rip_disp_offset {
            if rip_fixup_count >= rip_fixups.len() {
                return None;
            }
            rip_fixups[rip_fixup_count] = (total + rel_off, total + insn.len);
            rip_fixup_count += 1;
        }
        total += insn.len;
    }

    Some(DecodedPrologue {
        total_len: total,
        rip_fixups,
        rip_fixup_count,
    })
}

/// Copies `orig[..prologue.total_len]` into `tramp_out` and adjusts any RIP-relative `disp32`
/// operands for execution at `tramp_addr` instead of `target_addr`.
pub fn relocate_prologue(
    orig: &[u8],
    prologue: &DecodedPrologue,
    target_addr: usize,
    tramp_addr: usize,
    tramp_out: &mut [u8],
) -> bool {
    if prologue.total_len > orig.len() || prologue.total_len > tramp_out.len() {
        return false;
    }
    tramp_out[..prologue.total_len].copy_from_slice(&orig[..prologue.total_len]);

    for i in 0..prologue.rip_fixup_count {
        let (disp_off, insn_end) = prologue.rip_fixups[i];
        if disp_off + 4 > prologue.total_len {
            return false;
        }
        let old_disp = i32::from_le_bytes([
            orig[disp_off],
            orig[disp_off + 1],
            orig[disp_off + 2],
            orig[disp_off + 3],
        ]);
        let old_next_rip = target_addr.wrapping_add(insn_end) as i128;
        let new_next_rip = tramp_addr.wrapping_add(insn_end) as i128;
        let data_target = old_next_rip + (old_disp as i128);
        let Ok(new_disp) = i32::try_from(data_target - new_next_rip) else {
            return false;
        };
        tramp_out[disp_off..disp_off + 4].copy_from_slice(&new_disp.to_le_bytes());
    }
    true
}

// ---------------------------------------------------------------------------
// Installing and removing a detour (Windows x64)
// ---------------------------------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub use self::win::Detour;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod win {
    use super::*;
    use core::cell::UnsafeCell;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use viper::host::{self, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE};

    /// Allocates one read-write page within 1.75 GiB of `anchor` (searching upward and downward in
    /// 64 KiB steps), so RIP-relative operands copied next to `anchor` still reach their data.
    fn alloc_page_near(anchor: usize) -> Option<*mut u8> {
        const STEP: usize = 64 * 1024;
        const MAX_DIST: usize = 0x7000_0000;
        let api = host::api()?;
        let try_at = |addr: usize| -> Option<*mut u8> {
            // SAFETY: a hint address for a fresh reservation; VirtualAlloc refuses mapped ranges.
            let p = unsafe { (api.virtual_alloc)(addr as *const c_void, PAGE_LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
            (!p.is_null()).then_some(p.cast())
        };
        let base = anchor.checked_add(STEP - 1)? & !(STEP - 1);
        for step in 0..(MAX_DIST / STEP) {
            if let Some(p) = try_at(base.saturating_add(step * STEP)) {
                return Some(p);
            }
            if let Some(lo) = base.checked_sub((step + 1) * STEP) {
                if lo >= 0x10000 {
                    if let Some(p) = try_at(lo) {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    /// Writes `bytes` over code at `at` (made writable for the copy) and flushes the CPU's
    /// instruction cache for it.
    unsafe fn write_code(at: usize, bytes: &[u8]) -> bool {
        let Some(api) = host::api() else { return false };
        let mut old = 0u32;
        if (api.virtual_protect)(at as *const c_void, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
        let mut unused = 0u32;
        (api.virtual_protect)(at as *const c_void, bytes.len(), old, &mut unused);
        (api.flush_instruction_cache)((api.get_current_process)(), at as *const c_void, bytes.len());
        true
    }

    /// One inline detour, kept in a `static` so hooks can reach the trampoline.
    ///
    /// `repr(C)` with the trampoline address first, so an assembly stub can jump through the
    /// `static` itself (`jmp qword ptr [rip + DETOUR]`).
    #[repr(C)]
    pub struct Detour {
        trampoline: AtomicUsize,
        active: AtomicBool,
        target: AtomicUsize,
        orig_len: AtomicUsize,
        orig_bytes: UnsafeCell<[u8; MAX_PROLOGUE_LEN]>,
    }

    // SAFETY: `orig_bytes` is written only by `install` before `active` is set, and read only by
    // `uninstall` after `active` is cleared; both run on the mod's own thread.
    unsafe impl Sync for Detour {}

    impl Detour {
        pub const fn new() -> Self {
            Self {
                trampoline: AtomicUsize::new(0),
                active: AtomicBool::new(false),
                target: AtomicUsize::new(0),
                orig_len: AtomicUsize::new(0),
                orig_bytes: UnsafeCell::new([0u8; MAX_PROLOGUE_LEN]),
            }
        }

        pub fn is_active(&self) -> bool {
            self.active.load(Ordering::Acquire)
        }

        /// The address that runs the original function (0 before `install`).
        #[inline]
        pub fn trampoline(&self) -> usize {
            self.trampoline.load(Ordering::Acquire)
        }

        /// Detours the function at `target` to `replacement`.
        ///
        /// # Safety
        /// `target` must be the entry of a function whose first instructions no thread is executing
        /// while they are rewritten, and `replacement` must have the same signature and stay valid
        /// until [`Detour::uninstall`].
        pub unsafe fn install(&self, target: usize, replacement: usize) -> Result<(), &'static str> {
            if self.is_active() {
                return Ok(());
            }
            let Some(api) = host::api() else { return Err("win32_api_unavailable") };
            if target < 0x10000 {
                return Err("invalid_target");
            }
            let live = core::slice::from_raw_parts(target as *const u8, MAX_PROLOGUE_LEN);
            let prologue = decode_x64_prologue(live, ABS_JMP_LEN).ok_or("prologue_not_decodable")?;
            let tramp = alloc_page_near(target).ok_or("no_trampoline_page")?;
            let mut buf = [0xCCu8; MAX_PROLOGUE_LEN + ABS_JMP_LEN];
            if !relocate_prologue(live, &prologue, target, tramp as usize, &mut buf) {
                (api.virtual_free)(tramp.cast(), 0, MEM_RELEASE);
                return Err("prologue_not_relocatable");
            }
            let n = prologue.total_len;
            buf[n..n + ABS_JMP_LEN].copy_from_slice(&encode_abs_jmp(target + n));
            core::ptr::copy_nonoverlapping(buf.as_ptr(), tramp, n + ABS_JMP_LEN);
            let mut old = 0u32;
            if (api.virtual_protect)(tramp.cast(), PAGE_LEN, PAGE_EXECUTE_READ, &mut old) == 0 {
                (api.virtual_free)(tramp.cast(), 0, MEM_RELEASE);
                return Err("trampoline_protect_failed");
            }
            (api.flush_instruction_cache)((api.get_current_process)(), tramp.cast(), PAGE_LEN);

            (&mut *self.orig_bytes.get())[..n].copy_from_slice(&live[..n]);
            self.orig_len.store(n, Ordering::Release);
            self.target.store(target, Ordering::Release);
            self.trampoline.store(tramp as usize, Ordering::Release);
            self.active.store(true, Ordering::Release);
            if write_code(target, &encode_abs_jmp(replacement)) {
                Ok(())
            } else {
                self.active.store(false, Ordering::Release);
                self.trampoline.store(0, Ordering::Release);
                (api.virtual_free)(tramp.cast(), 0, MEM_RELEASE);
                Err("entry_protect_failed")
            }
        }

        /// Puts the original first instructions back. The trampoline page stays allocated, since a
        /// thread may still be running through it.
        ///
        /// # Safety
        /// As [`Detour::install`].
        pub unsafe fn uninstall(&self) {
            if !self.active.swap(false, Ordering::AcqRel) {
                return;
            }
            let target = self.target.load(Ordering::Acquire);
            let n = self.orig_len.load(Ordering::Acquire);
            if target < 0x10000 || n < ABS_JMP_LEN {
                return;
            }
            let saved = *self.orig_bytes.get();
            write_code(target, &saved[..ABS_JMP_LEN]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abs_jmp_encoding() {
        let b = encode_abs_jmp(0x1122_3344_5566_7788);
        assert_eq!(&b[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(u64::from_le_bytes(b[6..].try_into().unwrap()), 0x1122_3344_5566_7788);
    }

    /// The entry instructions of the three game functions `crate::prompts` detours (Scarlett
    /// 1.0.2.1) decode into whole instructions covering the 14-byte jump, with nothing to fix up.
    #[test]
    fn decodes_the_prompt_hook_prologues() {
        // push rsi; push rdi; push rbx; sub rsp, 0x160; mov qword [rsp+0x28], 0
        let url_lookup = [0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x60, 0x01, 0, 0, 0x48, 0xC7, 0x44, 0x24, 0x28, 0, 0, 0, 0, 0x48, 0x85, 0xD2];
        // push r15; push r14; push r12; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x40
        let icon_init = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8];
        // sub rsp, 0x28; mov [rsp+0x40], r8; mov [rsp+0x48], r9
        let sprintf = [0x48, 0x83, 0xEC, 0x28, 0x4C, 0x89, 0x44, 0x24, 0x40, 0x4C, 0x89, 0x4C, 0x24, 0x48, 0x48, 0x85];
        for (bytes, want) in [(&url_lookup[..], 19), (&icon_init[..], 14), (&sprintf[..], 14)] {
            let d = decode_x64_prologue(bytes, ABS_JMP_LEN).expect("decodes");
            assert_eq!(d.total_len, want);
            assert_eq!(d.rip_fixup_count, 0);
        }
    }

    #[test]
    fn x64_prologue_decoder_handles_win11_pic_and_rip_relative_prologues() {
        // Typical Win11 kernelbase!WriteFile PIC prologue:
        //   48 89 5C 24 08  mov [rsp+8], rbx    (5)
        //   48 89 6C 24 10  mov [rsp+10h], rbp  (5)
        //   48 89 74 24 18  mov [rsp+18h], rsi  (5) -> 15 bytes >= 14
        //   57              push rdi            (1)
        let pic_prologue: [u8; 20] = [
            0x48, 0x89, 0x5C, 0x24, 0x08,
            0x48, 0x89, 0x6C, 0x24, 0x10,
            0x48, 0x89, 0x74, 0x24, 0x18,
            0x57, 0x48, 0x83, 0xEC, 0x50,
        ];
        let dec = decode_x64_prologue(&pic_prologue, ABS_JMP_LEN).expect("PIC prologue");
        assert_eq!(dec.total_len, 15);
        assert_eq!(dec.rip_fixup_count, 0);

        // Typical MSVC /GS prologue with RIP-relative security cookie load:
        //   48 83 EC 58              sub rsp, 58h                 (4)
        //   48 8B 05 78 56 34 12     mov rax, [rip + 0x12345678]  (7) -> offset 4, disp at 7, end 11
        //   48 33 C4                 xor rax, rsp                 (3) -> total 14!
        let gs_prologue: [u8; 16] = [
            0x48, 0x83, 0xEC, 0x58,
            0x48, 0x8B, 0x05, 0x78, 0x56, 0x34, 0x12,
            0x48, 0x33, 0xC4,
            0x90, 0x90,
        ];
        let dec2 = decode_x64_prologue(&gs_prologue, ABS_JMP_LEN).expect("GS prologue");
        assert_eq!(dec2.total_len, 14);
        assert_eq!(dec2.rip_fixup_count, 1);
        assert_eq!(dec2.rip_fixups[0], (7, 11));

        // Relocate trampoline +0x10000 bytes higher -> disp32 must decrease by 0x10000.
        let target = 0x7FF8_1000_0000usize;
        let tramp = 0x7FF8_1001_0000usize;
        let mut out = [0u8; 32];
        assert!(relocate_prologue(&gs_prologue, &dec2, target, tramp, &mut out));
        let new_disp = i32::from_le_bytes([out[7], out[8], out[9], out[10]]);
        assert_eq!(new_disp, 0x1234_5678 - 0x1_0000);
    }
}
