//! Adaptive triggers & rumble: rewrites the DualSense's HID output reports on their way to the
//! controller (USB `0x02` 48/64-byte and Bluetooth `0x31` 78-byte reports, the latter with their
//! IEEE CRC-32 recomputed), at every Windows in-process HID write path (`kernelbase!WriteFile`,
//! `kernel32!WriteFile`, `kernelbase!DeviceIoControl` `IOCTL_HID_SET_OUTPUT_REPORT` and
//! `hid!HidD_SetOutputReport`, with an IAT fallback):
//!
//! - **R2 Speed Limiter (Driving)**: `Off (No Plateau, Keep Feel)` (default) strips or softens only
//!   the speed-limiter plateau walls (`0x02` Section, `0x22` Bow, `0x25` Weapon, mid-travel `0x01`
//!   walls, steep `0x21` Feedback and late `0x27` Slope walls) and keeps the pedal weight, engine
//!   and road vibration (`0x06`/`0x26`) and smooth curves; `Off (All R2 Driving Effects Off)` sets
//!   R2 to `0x05` while driving; `On (Native Game Default)` passes everything through.
//! - **L2 Brake Trigger Resistance** while driving, on or off.
//! - **Driving feel kept**: while the player drives (game not paused) in the default mode, a trigger
//!   "Off" from the game (scripted drives, street races) is replaced by this drive's pedal effect.
//! - **Weapon Adaptive Triggers (On Foot)**, on or off.
//! - **Haptics / Rumble**: full, reduced (50 %) or off, in the HID reports and through XInput.
//! - Diagnostics: the hook state and the last R2 effect in the menu, each distinct R2 effect in
//!   the log, and a snapshot in `diag.txt` in the mod's folder.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use viper::Game;

use crate::settings::Settings;

// ---------------------------------------------------------------------------
// Sony DualSense HID Output Report constants
// ---------------------------------------------------------------------------

/// DualSense USB Output Report ID (`0x02`), standard length (48 bytes), and padded USB packet length (64 bytes).
pub const DS_USB_REPORT_ID: u8 = 0x02;
pub const DS_USB_REPORT_LEN: usize = 48;
pub const DS_USB_PADDED_REPORT_LEN: usize = 64;
/// Payload start offset inside a USB `0x02` report (`buf[1..48]`).
pub const DS_USB_PAYLOAD_OFFSET: usize = 1;

/// Windows HID `IOCTL_HID_SET_OUTPUT_REPORT` (`CTL_CODE(0x0B, 101, METHOD_IN_DIRECT, FILE_ANY_ACCESS)`).
pub const IOCTL_HID_SET_OUTPUT_REPORT: u32 = 0x000B_0195;

/// DualSense Bluetooth Output Report ID (`0x31`) and standard report length (78 bytes).
pub const DS_BT_REPORT_ID: u8 = 0x31;
pub const DS_BT_REPORT_LEN: usize = 78;
/// Payload start offset inside a Bluetooth `0x31` report (`buf[2..49]`).
pub const DS_BT_PAYLOAD_OFFSET: usize = 2;
/// Offset of the 4-byte little-endian CRC-32 trailer in a Bluetooth `0x31` report.
pub const DS_BT_CRC_OFFSET: usize = 74;
/// Sony DualSense Bluetooth output report CRC-32 header seed byte.
pub const DS_BT_CRC_SEED: u8 = 0xA2;

/// `valid_flag0` bitmasks (`payload[0]`).
#[cfg_attr(not(test), allow(dead_code))] // used by the host tests
pub const FLAG0_COMPATIBLE_VIBRATION: u8 = 0x01;
#[cfg_attr(not(test), allow(dead_code))] // used by the host tests
pub const FLAG0_HAPTICS_SELECT: u8 = 0x02;
pub const FLAG0_RIGHT_TRIGGER_ENABLE: u8 = 0x04;
pub const FLAG0_LEFT_TRIGGER_ENABLE: u8 = 0x08;

/// Payload byte offsets relative to `payload_offset`:
/// - `0`: `valid_flag0`
/// - `1`: `valid_flag1`
/// - `2`: `motor_right`
/// - `3`: `motor_left`
/// - `10..21`: Right Trigger (R2) Adaptive Effect (11 bytes: `mode` + 10 params)
/// - `21..32`: Left Trigger (L2) Adaptive Effect (11 bytes: `mode` + 10 params)
pub const PAYLOAD_VALID_FLAG0: usize = 0;
pub const PAYLOAD_MOTOR_RIGHT: usize = 2;
pub const PAYLOAD_MOTOR_LEFT: usize = 3;
pub const PAYLOAD_R2_EFFECT: usize = 10;
pub const PAYLOAD_L2_EFFECT: usize = 21;
pub const TRIGGER_EFFECT_LEN: usize = 11;

/// DualSense adaptive trigger mode opcodes.
pub const TRIGGER_MODE_OFF: u8 = 0x05;
pub const TRIGGER_MODE_CONTINUOUS: u8 = 0x01;
pub const TRIGGER_MODE_SECTION: u8 = 0x02;
pub const TRIGGER_MODE_VIBRATION_LEGACY: u8 = 0x06;
pub const TRIGGER_MODE_FEEDBACK: u8 = 0x21;
pub const TRIGGER_MODE_BOW: u8 = 0x22;
pub const TRIGGER_MODE_WEAPON: u8 = 0x25;
pub const TRIGGER_MODE_VIBRATION: u8 = 0x26;
pub const TRIGGER_MODE_SLOPE_FEEDBACK: u8 = 0x27;

/// Gentle linear pedal weight used when softening a mid-travel `0x01`/`0x27` wall into `0x01`.
pub const GENTLE_PEDAL_RESISTANCE_FORCE: u8 = 0x28;
/// Gentle uniform full-travel `0x21` Feedback params: all 10 zones active (`0x03FF`) at
/// force level 1 (`packed = 0`), matching GTA VI's native smooth gas-pedal weight with zero plateau.
pub const GENTLE_FEEDBACK_0X21_PARAMS: [u8; 10] = [0xFF, 0x03, 0, 0, 0, 0, 0, 0, 0, 0];

pub const fn trigger_mode_name(mode: u8) -> &'static str {
    match mode {
        0x00 | TRIGGER_MODE_OFF => "Off",
        TRIGGER_MODE_CONTINUOUS => "Continuous",
        TRIGGER_MODE_SECTION => "Section",
        TRIGGER_MODE_VIBRATION_LEGACY => "VibrationLegacy",
        TRIGGER_MODE_FEEDBACK => "Feedback10Zone",
        TRIGGER_MODE_BOW => "Bow",
        TRIGGER_MODE_WEAPON => "Weapon",
        TRIGGER_MODE_VIBRATION => "Vibration",
        TRIGGER_MODE_SLOPE_FEEDBACK => "SlopeFeedback",
        _ => "Other",
    }
}


// ---------------------------------------------------------------------------
// Settings types
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum R2SpeedLimiterMode {
    /// Default: strips ONLY speed-limiter plateau walls (`0x02`, `0x22`, `0x25`, steep `0x21`)
    /// while preserving natural driving R2 pedal resistance (`0x01`), vibrations (`0x06`/`0x26`),
    /// and slope feedback (`0x27`).
    NoPlateauKeepFeel = 0,
    /// Forces R2 completely off (`0x05`) while driving.
    AllDrivingOff = 1,
    /// Passes all R2 driving effects through untouched.
    NativeOn = 2,
}

impl R2SpeedLimiterMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoPlateauKeepFeel => "Off (No Plateau, Keep Feel)",
            Self::AllDrivingOff => "Off (All R2 Driving Effects Off)",
            Self::NativeOn => "On (Native Game Default)",
        }
    }

    pub const fn key_str(self) -> &'static str {
        match self {
            Self::NoPlateauKeepFeel => "no_plateau",
            Self::AllDrivingOff => "all_off",
            Self::NativeOn => "on",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::NoPlateauKeepFeel => Self::AllDrivingOff,
            Self::AllDrivingOff => Self::NativeOn,
            Self::NativeOn => Self::NoPlateauKeepFeel,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AllDrivingOff,
            2 => Self::NativeOn,
            _ => Self::NoPlateauKeepFeel,
        }
    }

    pub fn from_key_str(s: &str) -> Self {
        match s {
            "all_off" => Self::AllDrivingOff,
            "on" | "true" => Self::NativeOn,
            _ => Self::NoPlateauKeepFeel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HapticsMode {
    Full = 0,
    Reduced = 1,
    Off = 2,
}

impl HapticsMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Reduced => "Reduced (50%)",
            Self::Off => "Off",
        }
    }

    pub const fn key_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Reduced => "reduced",
            Self::Off => "off",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Full => Self::Reduced,
            Self::Reduced => Self::Off,
            Self::Off => Self::Full,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Reduced,
            2 => Self::Off,
            _ => Self::Full,
        }
    }

    pub fn from_key_str(s: &str) -> Self {
        match s {
            "reduced" => Self::Reduced,
            "off" => Self::Off,
            _ => Self::Full,
        }
    }

    #[inline]
    pub const fn scale_motor(self, raw: u8) -> u8 {
        match self {
            Self::Full => raw,
            Self::Reduced => raw / 2,
            Self::Off => 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Lock-free shared policy & live telemetry atomics (read from WriteFile thread)
// ---------------------------------------------------------------------------

static IS_DRIVING: AtomicBool = AtomicBool::new(false);
/// Driving and the game not paused: the hooks keep the driving feel (`DrivingFeel`).
static FEEL_ACTIVE: AtomicBool = AtomicBool::new(false);
static FEEL_R2: EffectSlot = EffectSlot::new();
static FEEL_L2: EffectSlot = EffectSlot::new();
/// Reports where an `Off` from the game was replaced by the driving feel.
static FEEL_RESTORED_PKTS: AtomicU64 = AtomicU64::new(0);

/// One 11-byte trigger effect shared between the game's I/O threads, behind a sequence count
/// (odd while written; a writer that finds it odd skips, a reader that sees it change retries).
struct EffectSlot {
    seq: AtomicU32,
    lo: AtomicU64,
    hi: AtomicU32,
}

impl EffectSlot {
    const fn new() -> Self {
        Self { seq: AtomicU32::new(0), lo: AtomicU64::new(0), hi: AtomicU32::new(0) }
    }

    fn load(&self) -> [u8; TRIGGER_EFFECT_LEN] {
        for _ in 0..4 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                continue;
            }
            let lo = self.lo.load(Ordering::Acquire).to_le_bytes();
            let hi = self.hi.load(Ordering::Acquire).to_le_bytes();
            if self.seq.load(Ordering::Acquire) == s1 {
                let mut e = [0u8; TRIGGER_EFFECT_LEN];
                e[..8].copy_from_slice(&lo);
                e[8..].copy_from_slice(&hi[..3]);
                return e;
            }
        }
        [0; TRIGGER_EFFECT_LEN]
    }

    fn store(&self, e: [u8; TRIGGER_EFFECT_LEN]) {
        let s = self.seq.load(Ordering::Relaxed);
        if s & 1 != 0
            || self
                .seq
                .compare_exchange(s, s.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        let mut lo = [0u8; 8];
        lo.copy_from_slice(&e[..8]);
        self.lo.store(u64::from_le_bytes(lo), Ordering::Release);
        self.hi.store(u32::from_le_bytes([e[8], e[9], e[10], 0]), Ordering::Release);
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }
}
/// The feature's own switch: off, the hooks pass every report through unchanged.
static TRIGGERS_ACTIVE: AtomicBool = AtomicBool::new(true);
static CFG_R2_LIMITER_MODE: AtomicU8 = AtomicU8::new(R2SpeedLimiterMode::NoPlateauKeepFeel as u8);
static CFG_L2_BRAKE: AtomicBool = AtomicBool::new(true);
static CFG_WEAPON_TRIGGERS: AtomicBool = AtomicBool::new(true);
static CFG_HAPTICS_MODE: AtomicU8 = AtomicU8::new(HapticsMode::Full as u8);

static USB_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
static BT_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
static MODIFIED_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
static PLATEAU_FILTERED_PKTS: AtomicU64 = AtomicU64::new(0);
/// Per-hook capture counters so diagnostics reveal which Windows HID write path is active.
static WF_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
static HIDD_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
static IOCTL_PKT_COUNT: AtomicU32 = AtomicU32::new(0);
/// 0 = None seen yet, 1 = USB, 2 = Bluetooth.
static LAST_TRANSPORT: AtomicU8 = AtomicU8::new(0);
/// Live incoming R2 adaptive trigger diagnostics (recorded before filtering, all 10 param bytes).
static LAST_R2_HI: AtomicU64 = AtomicU64::new(0);
static LAST_R2_LO: AtomicU64 = AtomicU64::new(0);
/// Live incoming R2 adaptive trigger diagnostics captured specifically while driving (all 10 param bytes).
static LAST_DRIVING_R2_HI: AtomicU64 = AtomicU64::new(0);
static LAST_DRIVING_R2_LO: AtomicU64 = AtomicU64::new(0);

/// Full 10-byte R2 adaptive trigger signature `(driving, mode, params[0..10])`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct R2Signature {
    pub driving: bool,
    pub mode: u8,
    pub params: [u8; 10],
}

/// Lock-free ring buffer for passing distinct `(driving, r2_mode, params[0..10])` signatures
/// from the HID hook thread to the 60 Hz main tick thread for one-time `viper.log` & `diag.txt` output.
const R2_SIG_RING_LEN: usize = 32;
const R2_SIG_VALID_BIT: u64 = 1u64 << 63;

struct R2SigSlot {
    /// 0 = empty, 1 = writing, 2 = ready
    state: AtomicU8,
    hi: AtomicU64,
    lo: AtomicU64,
}

impl R2SigSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            hi: AtomicU64::new(0),
            lo: AtomicU64::new(0),
        }
    }
}

static R2_SIG_RING: [R2SigSlot; R2_SIG_RING_LEN] = [const { R2SigSlot::new() }; R2_SIG_RING_LEN];
static R2_SIG_HEAD: AtomicU32 = AtomicU32::new(0);
static R2_SIG_LAST_ENQ_HI: AtomicU64 = AtomicU64::new(0);
static R2_SIG_LAST_ENQ_LO: AtomicU64 = AtomicU64::new(0);

#[inline]
pub const fn pack_r2_signature(driving: bool, mode: u8, params: [u8; 10]) -> (u64, u64) {
    let hi = R2_SIG_VALID_BIT
        | ((driving as u64) << 40)
        | ((mode as u64) << 32)
        | ((params[0] as u64) << 8)
        | (params[1] as u64);
    let lo = u64::from_be_bytes([
        params[2], params[3], params[4], params[5], params[6], params[7], params[8], params[9],
    ]);
    (hi, lo)
}

#[inline]
pub const fn unpack_r2_signature(hi: u64, lo: u64) -> R2Signature {
    let driving = ((hi >> 40) & 1) != 0;
    let mode = ((hi >> 32) & 0xFF) as u8;
    let tail = lo.to_be_bytes();
    let params = [
        ((hi >> 8) & 0xFF) as u8,
        (hi & 0xFF) as u8,
        tail[0],
        tail[1],
        tail[2],
        tail[3],
        tail[4],
        tail[5],
        tail[6],
        tail[7],
    ];
    R2Signature {
        driving,
        mode,
        params,
    }
}

#[inline]
pub fn record_incoming_r2_telemetry(raw: &[u8], transport: DualSenseTransport, driving: bool) {
    let payload_off = match transport {
        DualSenseTransport::Usb => DS_USB_PAYLOAD_OFFSET,
        DualSenseTransport::Bluetooth => DS_BT_PAYLOAD_OFFSET,
    };
    let r2_off = payload_off + PAYLOAD_R2_EFFECT;
    if raw.len() < r2_off + TRIGGER_EFFECT_LEN {
        return;
    }
    let valid_flag0 = raw[payload_off + PAYLOAD_VALID_FLAG0];
    if (valid_flag0 & FLAG0_RIGHT_TRIGGER_ENABLE) == 0 {
        return;
    }
    let r2_mode = raw[r2_off];
    let p = [
        raw[r2_off + 1],
        raw[r2_off + 2],
        raw[r2_off + 3],
        raw[r2_off + 4],
        raw[r2_off + 5],
        raw[r2_off + 6],
        raw[r2_off + 7],
        raw[r2_off + 8],
        raw[r2_off + 9],
        raw[r2_off + 10],
    ];
    let (hi, lo) = pack_r2_signature(driving, r2_mode, p);
    LAST_R2_LO.store(lo, Ordering::Relaxed);
    LAST_R2_HI.store(hi, Ordering::Release);
    if driving {
        LAST_DRIVING_R2_LO.store(lo, Ordering::Relaxed);
        LAST_DRIVING_R2_HI.store(hi, Ordering::Release);
    }

    let prev_hi = R2_SIG_LAST_ENQ_HI.load(Ordering::Relaxed);
    let prev_lo = R2_SIG_LAST_ENQ_LO.load(Ordering::Relaxed);
    if prev_hi != hi || prev_lo != lo {
        R2_SIG_LAST_ENQ_HI.store(hi, Ordering::Relaxed);
        R2_SIG_LAST_ENQ_LO.store(lo, Ordering::Relaxed);
        let idx = (R2_SIG_HEAD.fetch_add(1, Ordering::Relaxed) as usize) & (R2_SIG_RING_LEN - 1);
        let slot = &R2_SIG_RING[idx];
        if slot
            .state
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            slot.hi.store(hi, Ordering::Relaxed);
            slot.lo.store(lo, Ordering::Relaxed);
            slot.state.store(2, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidPolicy {
    pub is_driving: bool,
    pub r2_speed_limiter_driving: R2SpeedLimiterMode,
    pub l2_brake_resistance: bool,
    pub weapon_triggers_on_foot: bool,
    pub haptics_mode: HapticsMode,
    /// Keeps the driving trigger feel when the game turns a trigger off while the player drives.
    pub driving_feel: DrivingFeel,
}

/// The driving feel the hooks hold on to while the player drives (in the driver seat, game not
/// paused). Some scripted drives, street races among them, have the game send `Off` for both
/// triggers for the whole sequence (bobinson, 2026-12-11: "during the whole race the adaptive
/// triggers were off"); while `active`, an `Off` on R2/L2 is replaced by the last pedal effect the
/// game sent in this vehicle (`r2`/`l2`, mode 0 = none yet), else the game's own gentle `0x21`
/// pedal weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrivingFeel {
    pub active: bool,
    pub r2: [u8; TRIGGER_EFFECT_LEN],
    pub l2: [u8; TRIGGER_EFFECT_LEN],
}

impl DrivingFeel {
    pub const NONE: Self = Self {
        active: false,
        r2: [0; TRIGGER_EFFECT_LEN],
        l2: [0; TRIGGER_EFFECT_LEN],
    };
}

/// The game's own gentle driving pedal: `0x21` with all ten zones at force 1.
pub const DEFAULT_PEDAL_EFFECT: [u8; TRIGGER_EFFECT_LEN] =
    [TRIGGER_MODE_FEEDBACK, 0xFF, 0x03, 0, 0, 0, 0, 0, 0, 0, 0];

/// Pedal-weight effects worth keeping while driving (not vibrations, which are momentary).
#[inline]
pub const fn is_pedal_effect(mode: u8) -> bool {
    matches!(mode, TRIGGER_MODE_CONTINUOUS | TRIGGER_MODE_FEEDBACK | TRIGGER_MODE_SLOPE_FEEDBACK)
}

#[inline]
pub const fn is_off_effect(mode: u8) -> bool {
    mode == 0x00 || mode == TRIGGER_MODE_OFF
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeelStep {
    Untouched,
    Restored,
    Remember([u8; TRIGGER_EFFECT_LEN]),
}

/// While driving: an `Off` effect on this trigger becomes `remembered` (or the default pedal); a
/// pedal effect is handed back to be remembered. Reports that don't set this trigger are left alone.
fn keep_driving_feel(
    payload: &mut [u8],
    effect_offset: usize,
    enable_flag: u8,
    remembered: [u8; TRIGGER_EFFECT_LEN],
) -> FeelStep {
    if (payload[PAYLOAD_VALID_FLAG0] & enable_flag) == 0 {
        return FeelStep::Untouched;
    }
    let effect = &mut payload[effect_offset..effect_offset + TRIGGER_EFFECT_LEN];
    if is_off_effect(effect[0]) {
        let with = if is_pedal_effect(remembered[0]) { remembered } else { DEFAULT_PEDAL_EFFECT };
        effect.copy_from_slice(&with);
        return FeelStep::Restored;
    }
    if is_pedal_effect(effect[0]) {
        let mut e = [0u8; TRIGGER_EFFECT_LEN];
        e.copy_from_slice(effect);
        return FeelStep::Remember(e);
    }
    FeelStep::Untouched
}

impl HidPolicy {
    /// Changes nothing: what the hooks apply while the feature is switched off.
    pub const PASSTHROUGH: Self = Self {
        is_driving: false,
        r2_speed_limiter_driving: R2SpeedLimiterMode::NativeOn,
        l2_brake_resistance: true,
        weapon_triggers_on_foot: true,
        haptics_mode: HapticsMode::Full,
        driving_feel: DrivingFeel::NONE,
    };
}

/// Hands the settings to the HID hooks (which run on the game's I/O threads).
pub fn publish_settings_atomics(s: &Settings) {
    TRIGGERS_ACTIVE.store(s.triggers_enabled, Ordering::Relaxed);
    CFG_R2_LIMITER_MODE.store(s.r2_speed_limiter_driving as u8, Ordering::Relaxed);
    CFG_L2_BRAKE.store(s.l2_brake_resistance, Ordering::Relaxed);
    CFG_WEAPON_TRIGGERS.store(s.weapon_triggers_on_foot, Ordering::Relaxed);
    CFG_HAPTICS_MODE.store(s.haptics_mode as u8, Ordering::Relaxed);
}

#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
#[inline]
fn snapshot_policy() -> HidPolicy {
    if !TRIGGERS_ACTIVE.load(Ordering::Relaxed) {
        return HidPolicy::PASSTHROUGH;
    }
    HidPolicy {
        is_driving: IS_DRIVING.load(Ordering::Relaxed),
        r2_speed_limiter_driving: R2SpeedLimiterMode::from_u8(
            CFG_R2_LIMITER_MODE.load(Ordering::Relaxed),
        ),
        l2_brake_resistance: CFG_L2_BRAKE.load(Ordering::Relaxed),
        weapon_triggers_on_foot: CFG_WEAPON_TRIGGERS.load(Ordering::Relaxed),
        haptics_mode: HapticsMode::from_u8(CFG_HAPTICS_MODE.load(Ordering::Relaxed)),
        driving_feel: if FEEL_ACTIVE.load(Ordering::Relaxed) {
            DrivingFeel { active: true, r2: FEEL_R2.load(), l2: FEEL_L2.load() }
        } else {
            DrivingFeel::NONE
        },
    }
}

// ---------------------------------------------------------------------------
// DualSense HID Output Report parsing, CRC-32, and surgical policy rewriting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DualSenseTransport {
    Usb,
    Bluetooth,
}

/// Standard IEEE 802.3 CRC-32 (polynomial `0xEDB88320`, reflected).
#[inline]
fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

/// Computes standard IEEE 802.3 CRC-32 over `data`.
#[cfg_attr(not(test), allow(dead_code))] // used by the host tests
pub fn crc32_ieee(data: &[u8]) -> u32 {
    !crc32_update(0xFFFF_FFFF, data)
}

/// Computes the Sony DualSense Bluetooth output report CRC-32 over `[0xA2, report_prefix]`.
///
/// For a 78-byte `0x31` Bluetooth report, `report_prefix` is `&report[0..74]`, and the
/// returned little-endian `u32` is written into `&mut report[74..78]`.
pub fn dualsense_bt_crc32(report_prefix: &[u8]) -> u32 {
    let crc = crc32_update(0xFFFF_FFFF, &[DS_BT_CRC_SEED]);
    !crc32_update(crc, report_prefix)
}

/// Fast-path classification of a candidate HID output report buffer.
///
/// - USB: 48-byte buffer starting with `0x02`, OR 64-byte zero-padded USB interrupt packet
///   starting with `0x02` where `buf[48..64]` are all zero.
/// - Bluetooth: exact 78-byte buffer starting with `0x31` whose trailing 4 bytes at
///   `[74..78]` match the Sony DualSense BT CRC-32 (`0xA2` seed).
#[inline]
pub fn classify_dualsense_report(buf: &[u8]) -> Option<DualSenseTransport> {
    let len = buf.len();
    if len == DS_USB_REPORT_LEN && buf[0] == DS_USB_REPORT_ID {
        return Some(DualSenseTransport::Usb);
    }
    if len == DS_USB_PADDED_REPORT_LEN
        && buf[0] == DS_USB_REPORT_ID
        && buf[DS_USB_REPORT_LEN..].iter().all(|&b| b == 0)
    {
        return Some(DualSenseTransport::Usb);
    }
    if len == DS_BT_REPORT_LEN && buf[0] == DS_BT_REPORT_ID {
        let expected = u32::from_le_bytes([buf[74], buf[75], buf[76], buf[77]]);
        if dualsense_bt_crc32(&buf[..DS_BT_CRC_OFFSET]) == expected {
            return Some(DualSenseTransport::Bluetooth);
        }
    }
    None
}

#[inline]
fn set_trigger_off(payload: &mut [u8], effect_offset: usize, enable_flag: u8) -> bool {
    let mut changed = false;
    if (payload[PAYLOAD_VALID_FLAG0] & enable_flag) == 0 {
        payload[PAYLOAD_VALID_FLAG0] |= enable_flag;
        changed = true;
    }
    let effect = &mut payload[effect_offset..effect_offset + TRIGGER_EFFECT_LEN];
    if effect[0] != TRIGGER_MODE_OFF {
        effect[0] = TRIGGER_MODE_OFF;
        changed = true;
    }
    for b in &mut effect[1..] {
        if *b != 0 {
            *b = 0;
            changed = true;
        }
    }
    changed
}

#[inline]
fn set_trigger_gentle_continuous(
    payload: &mut [u8],
    effect_offset: usize,
    enable_flag: u8,
    force: u8,
) -> bool {
    let mut changed = false;
    if (payload[PAYLOAD_VALID_FLAG0] & enable_flag) == 0 {
        payload[PAYLOAD_VALID_FLAG0] |= enable_flag;
        changed = true;
    }
    let effect = &mut payload[effect_offset..effect_offset + TRIGGER_EFFECT_LEN];
    if effect[0] != TRIGGER_MODE_CONTINUOUS {
        effect[0] = TRIGGER_MODE_CONTINUOUS;
        changed = true;
    }
    if effect[1] != 0 {
        effect[1] = 0; // start position 0 (smooth from beginning of pull)
        changed = true;
    }
    if effect[2] != force {
        effect[2] = force;
        changed = true;
    }
    for b in &mut effect[3..] {
        if *b != 0 {
            *b = 0;
            changed = true;
        }
    }
    changed
}

#[inline]
fn set_trigger_feedback_0x21(
    payload: &mut [u8],
    effect_offset: usize,
    enable_flag: u8,
    params: [u8; 10],
) -> bool {
    let mut changed = false;
    if (payload[PAYLOAD_VALID_FLAG0] & enable_flag) == 0 {
        payload[PAYLOAD_VALID_FLAG0] |= enable_flag;
        changed = true;
    }
    let effect = &mut payload[effect_offset..effect_offset + TRIGGER_EFFECT_LEN];
    if effect[0] != TRIGGER_MODE_FEEDBACK {
        effect[0] = TRIGGER_MODE_FEEDBACK;
        changed = true;
    }
    for (dst, &src) in effect[1..].iter_mut().zip(params.iter()) {
        if *dst != src {
            *dst = src;
            changed = true;
        }
    }
    changed
}

/// Encodes 10 per-zone force levels (`0` = inactive, `1..=8` = active with packed strength `f - 1`)
/// into DualSense `0x21` (`MultiPositionFeedback`) 10-byte parameters.
pub fn encode_feedback_0x21_zones(forces: [u8; 10]) -> [u8; 10] {
    let mut mask: u16 = 0;
    let mut packed: u32 = 0;
    for (i, &f) in forces.iter().enumerate() {
        if f > 0 {
            mask |= 1u16 << i;
            let raw_strength = f.saturating_sub(1).min(7) as u32;
            packed |= raw_strength << (i * 3);
        }
    }
    let mut out = [0u8; 10];
    out[0..2].copy_from_slice(&mask.to_le_bytes());
    out[2..6].copy_from_slice(&packed.to_le_bytes());
    out
}

/// Decodes the 10-zone DualSense `0x21` Feedback curve (`params[0..2]` = 10-bit active zone mask,
/// `params[2..6]` = 10 x 3-bit packed zone strengths `0..=7`) into per-zone force levels `[u8; 10]`,
/// where `0` = zone inactive and `1..=8` = active zone force (`packed_strength + 1`).
pub fn decode_feedback_0x21_zones(params: &[u8]) -> [u8; 10] {
    let mut forces = [0u8; 10];
    if params.len() < 6 {
        return forces;
    }
    let mask = u16::from_le_bytes([params[0], params[1]]) & 0x03FF;
    let packed = u32::from_le_bytes([params[2], params[3], params[4], params[5]]);
    for (i, slot) in forces.iter_mut().enumerate() {
        if ((mask >> i) & 1) != 0 {
            *slot = (((packed >> (i * 3)) & 0x07) as u8) + 1;
        }
    }
    forces
}

/// Returns `true` if a `0x01` Continuous Resistance effect encodes a mid-travel plateau wall:
/// `params[0]` = start position (`0..=255`), `params[1]` = force (`0..=255`).
/// A start position `>= 0x20` with strong force `>= 0x60` feels like a sudden brick wall
/// partway through the R2 pull, whereas gentle full-travel pedal weight starts near `0x00`.
#[inline]
pub fn is_continuous_0x01_plateau_wall(params: &[u8]) -> bool {
    if params.len() < 2 {
        return false;
    }
    let start_pos = params[0];
    let force = params[1];
    start_pos >= 0x20 && force >= 0x60
}

/// Returns `true` if a `0x21` 10-zone Feedback curve contains a mid/late-travel plateau wall or spike:
/// - **Localized mid/late-travel zone(s)** (`mask != 0 && (mask & 0x0007) == 0`), where early zones
///   0, 1, 2 are all inactive and resistance only engages partway through the pull (e.g. `0x0080`
///   zone 7 speed-limiter bump at ANY force level `1..=8`), OR
/// - **Sharp 1-zone cliff/spike** (`f[k] >= 4 && f[k] - f[k-1] >= 3` for `k in 1..10`, or
///   `f[k] >= 3 && f[k] - f[k-1] >= 2` for `k in 2..10`), OR
/// - **Steep 2-zone wall** after low/zero early travel (`f[k] >= 5`, `f[k-2] <= 2`, and
///   `f[k] - f[k-2] >= 4`) for `k in 2..10`, OR
/// - **Steep 3-zone wall** after low/zero early travel (`f[k] >= 5`, `f[k-3] <= 2`, and
///   `f[k] - f[k-3] >= 4`) for `k in 3..10`, OR
/// - **Mid-travel resistance shelf** after free travel (`f[k] >= 1`, `f[k-1] == 0`, `f[k-2] == 0`)
///   for `k in 2..10`.
pub fn is_feedback_0x21_plateau_wall(params: &[u8]) -> bool {
    if params.len() < 6 {
        return false;
    }
    let mask = u16::from_le_bytes([params[0], params[1]]) & 0x03FF;
    if mask != 0 && (mask & 0x0007) == 0 {
        return true;
    }
    let f = decode_feedback_0x21_zones(params);
    for k in 1..10 {
        if f[k] >= 4 && f[k].saturating_sub(f[k - 1]) >= 3 {
            return true;
        }
    }
    for k in 2..10 {
        if f[k] >= 3 && f[k].saturating_sub(f[k - 1]) >= 2 {
            return true;
        }
        if f[k] >= 5 && f[k - 2] <= 2 && f[k].saturating_sub(f[k - 2]) >= 4 {
            return true;
        }
        if f[k] >= 1 && f[k - 1] == 0 && f[k - 2] == 0 {
            return true;
        }
    }
    for k in 3..10 {
        if f[k] >= 5 && f[k - 3] <= 2 && f[k].saturating_sub(f[k - 3]) >= 4 {
            return true;
        }
    }
    false
}

/// Returns `true` if a `0x27` Slope Feedback effect encodes a mid-travel or steep ramp wall:
/// - `params[0]`: `start_pos = params[0] & 0x0F`, `end_pos = (params[0] >> 4) & 0x0F` (`0..=9`).
/// - `params[1]`: `start_strength = params[1] & 0x07`, `end_strength = (params[1] >> 3) & 0x07` (`0..=7`).
pub fn is_slope_0x27_plateau_wall(params: &[u8]) -> bool {
    if params.len() < 2 {
        return false;
    }
    let start_pos = params[0] & 0x0F;
    let end_pos = (params[0] >> 4) & 0x0F;
    let start_strength = params[1] & 0x07;
    let end_strength = (params[1] >> 3) & 0x07;

    if start_pos >= 2 && (start_strength >= 3 || end_strength >= 5) {
        return true;
    }
    if end_pos > start_pos
        && (end_pos - start_pos) <= 4
        && end_strength >= 5
        && end_strength.saturating_sub(start_strength) >= 3
    {
        return true;
    }
    false
}

/// Selectively strips or softens ONLY speed-limiter plateau walls on R2 while keeping
/// gentle full-travel pedal resistance (`0x01`), throttle/engine/road vibrations (`0x06`/`0x26`),
/// smooth progressive slope feedback (`0x27`), and smooth `0x21` curves untouched.
#[inline]
fn filter_r2_plateau_only(payload: &mut [u8]) -> bool {
    if (payload[PAYLOAD_VALID_FLAG0] & FLAG0_RIGHT_TRIGGER_ENABLE) == 0 {
        return false;
    }
    match payload[PAYLOAD_R2_EFFECT] {
        // Section (0x02), Bow (0x22), Weapon (0x25) walls -> strip to Off (0x05).
        TRIGGER_MODE_SECTION | TRIGGER_MODE_BOW | TRIGGER_MODE_WEAPON => {
            set_trigger_off(payload, PAYLOAD_R2_EFFECT, FLAG0_RIGHT_TRIGGER_ENABLE)
        }
        // Continuous Resistance (0x01) -> soften ONLY if it starts mid-travel with strong force.
        TRIGGER_MODE_CONTINUOUS => {
            let params = &payload[PAYLOAD_R2_EFFECT + 1..PAYLOAD_R2_EFFECT + TRIGGER_EFFECT_LEN];
            if is_continuous_0x01_plateau_wall(params) {
                set_trigger_gentle_continuous(
                    payload,
                    PAYLOAD_R2_EFFECT,
                    FLAG0_RIGHT_TRIGGER_ENABLE,
                    GENTLE_PEDAL_RESISTANCE_FORCE,
                )
            } else {
                false
            }
        }
        // Feedback 10-zone curve (0x21) -> replace localized mid/late-travel walls (e.g. zone 7
        // `0x0080` speed limiter) with smooth uniform full-travel `0x21` pedal weight, or flatten
        // mid/late strength spikes on full-travel `0x21` down to the early-zone baseline.
        TRIGGER_MODE_FEEDBACK => {
            let params = &payload[PAYLOAD_R2_EFFECT + 1..PAYLOAD_R2_EFFECT + TRIGGER_EFFECT_LEN];
            if is_feedback_0x21_plateau_wall(params) {
                let mask = u16::from_le_bytes([params[0], params[1]]) & 0x03FF;
                let f = decode_feedback_0x21_zones(params);
                let replacement = if (mask & 0x0007) == 0 || f[0] == 0 {
                    GENTLE_FEEDBACK_0X21_PARAMS
                } else {
                    let mut baseline = u8::MAX;
                    for &v in &f[0..4] {
                        if v > 0 && v < baseline {
                            baseline = v;
                        }
                    }
                    if baseline == u8::MAX {
                        GENTLE_FEEDBACK_0X21_PARAMS
                    } else {
                        encode_feedback_0x21_zones([baseline; 10])
                    }
                };
                set_trigger_feedback_0x21(
                    payload,
                    PAYLOAD_R2_EFFECT,
                    FLAG0_RIGHT_TRIGGER_ENABLE,
                    replacement,
                )
            } else {
                false
            }
        }
        // Slope Feedback (0x27) -> soften ONLY if it starts mid-travel or forms a steep late wall.
        TRIGGER_MODE_SLOPE_FEEDBACK => {
            let params = &payload[PAYLOAD_R2_EFFECT + 1..PAYLOAD_R2_EFFECT + TRIGGER_EFFECT_LEN];
            if is_slope_0x27_plateau_wall(params) {
                set_trigger_gentle_continuous(
                    payload,
                    PAYLOAD_R2_EFFECT,
                    FLAG0_RIGHT_TRIGGER_ENABLE,
                    GENTLE_PEDAL_RESISTANCE_FORCE,
                )
            } else {
                false
            }
        }
        // Preserve 0x06/0x26 (Vibration) and any other non-plateau driving effects untouched.
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[derive(Default)]
pub struct PolicyOutcome {
    pub modified: bool,
    pub plateau_filtered: bool,
    /// An `Off` from the game was replaced by the driving feel.
    pub feel_restored: bool,
    /// Pedal effects (after filtering) to remember as this drive's feel.
    pub remember_r2: Option<[u8; TRIGGER_EFFECT_LEN]>,
    pub remember_l2: Option<[u8; TRIGGER_EFFECT_LEN]>,
}

/// Applies the surgical DualSense policy to a mutable copy of a DualSense HID report and
/// returns both whether any byte changed and whether an R2 plateau/driving effect was filtered.
///
/// When `transport == Bluetooth` and any byte changed, automatically recomputes and writes the
/// exact DualSense BT CRC-32 (`0xA2` seed) into `report[74..78]`.
pub fn apply_dualsense_policy_detailed(
    report: &mut [u8],
    transport: DualSenseTransport,
    policy: HidPolicy,
) -> PolicyOutcome {
    let payload_off = match transport {
        DualSenseTransport::Usb => {
            if report.len() < DS_USB_REPORT_LEN {
                return PolicyOutcome::default();
            }
            DS_USB_PAYLOAD_OFFSET
        }
        DualSenseTransport::Bluetooth => {
            if report.len() < DS_BT_REPORT_LEN {
                return PolicyOutcome::default();
            }
            DS_BT_PAYLOAD_OFFSET
        }
    };

    let mut modified = false;
    let mut plateau_filtered = false;
    let mut feel_restored = false;
    let mut remember_r2 = None;
    let mut remember_l2 = None;
    {
        let payload = &mut report[payload_off..payload_off + 47];

        // 1. Adaptive trigger policy (surgical by driving vs on-foot state).
        if policy.is_driving {
            match policy.r2_speed_limiter_driving {
                R2SpeedLimiterMode::NoPlateauKeepFeel => {
                    if filter_r2_plateau_only(payload) {
                        modified = true;
                        plateau_filtered = true;
                    }
                    if policy.driving_feel.active {
                        match keep_driving_feel(
                            payload,
                            PAYLOAD_R2_EFFECT,
                            FLAG0_RIGHT_TRIGGER_ENABLE,
                            policy.driving_feel.r2,
                        ) {
                            FeelStep::Restored => {
                                modified = true;
                                feel_restored = true;
                            }
                            FeelStep::Remember(e) => remember_r2 = Some(e),
                            FeelStep::Untouched => {}
                        }
                    }
                }
                R2SpeedLimiterMode::AllDrivingOff => {
                    if set_trigger_off(payload, PAYLOAD_R2_EFFECT, FLAG0_RIGHT_TRIGGER_ENABLE) {
                        modified = true;
                        plateau_filtered = true;
                    }
                }
                R2SpeedLimiterMode::NativeOn => {}
            }
            if !policy.l2_brake_resistance {
                modified |= set_trigger_off(payload, PAYLOAD_L2_EFFECT, FLAG0_LEFT_TRIGGER_ENABLE);
            } else if policy.driving_feel.active
                && policy.r2_speed_limiter_driving == R2SpeedLimiterMode::NoPlateauKeepFeel
            {
                match keep_driving_feel(
                    payload,
                    PAYLOAD_L2_EFFECT,
                    FLAG0_LEFT_TRIGGER_ENABLE,
                    policy.driving_feel.l2,
                ) {
                    FeelStep::Restored => {
                        modified = true;
                        feel_restored = true;
                    }
                    FeelStep::Remember(e) => remember_l2 = Some(e),
                    FeelStep::Untouched => {}
                }
            }
        } else if !policy.weapon_triggers_on_foot {
            modified |= set_trigger_off(payload, PAYLOAD_R2_EFFECT, FLAG0_RIGHT_TRIGGER_ENABLE);
            modified |= set_trigger_off(payload, PAYLOAD_L2_EFFECT, FLAG0_LEFT_TRIGGER_ENABLE);
        }

        // 2. DualSense haptics / rumble motor scaling.
        if policy.haptics_mode != HapticsMode::Full {
            let old_r = payload[PAYLOAD_MOTOR_RIGHT];
            let old_l = payload[PAYLOAD_MOTOR_LEFT];
            let new_r = policy.haptics_mode.scale_motor(old_r);
            let new_l = policy.haptics_mode.scale_motor(old_l);
            if new_r != old_r {
                payload[PAYLOAD_MOTOR_RIGHT] = new_r;
                modified = true;
            }
            if new_l != old_l {
                payload[PAYLOAD_MOTOR_LEFT] = new_l;
                modified = true;
            }
        }
    }

    // 3. Recompute Bluetooth CRC-32 whenever a 0x31 packet was modified.
    if modified && transport == DualSenseTransport::Bluetooth {
        let crc = dualsense_bt_crc32(&report[..DS_BT_CRC_OFFSET]);
        report[DS_BT_CRC_OFFSET..DS_BT_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
    }

    PolicyOutcome {
        modified,
        plateau_filtered,
        feel_restored,
        remember_r2,
        remember_l2,
    }
}

/// Applies the surgical DualSense policy to a mutable copy of a DualSense HID report.
///
/// Returns `true` if any byte in `report` was modified. When `transport == Bluetooth`
/// and any byte changed, automatically recomputes and writes the exact DualSense BT
/// CRC-32 (`0xA2` seed) into `report[74..78]`.
#[cfg_attr(not(test), allow(dead_code))] // used by the host tests
pub fn apply_dualsense_policy(
    report: &mut [u8],
    transport: DualSenseTransport,
    policy: HidPolicy,
) -> bool {
    apply_dualsense_policy_detailed(report, transport, policy).modified
}

/// Host-testable filter for `DeviceIoControl` buffers: only intercepts
/// `IOCTL_HID_SET_OUTPUT_REPORT` (`0x000B0195`) carrying a valid DualSense USB/BT report.
#[cfg_attr(not(test), allow(dead_code))] // used by the host tests
pub fn filter_ioctl_hid_output_report(
    ioctl_code: u32,
    report: &mut [u8],
    policy: HidPolicy,
) -> Option<(DualSenseTransport, PolicyOutcome)> {
    if ioctl_code != IOCTL_HID_SET_OUTPUT_REPORT {
        return None;
    }
    let transport = classify_dualsense_report(report)?;
    let outcome = apply_dualsense_policy_detailed(report, transport, policy);
    Some((transport, outcome))
}


// ---------------------------------------------------------------------------
// Windows x64 HID Hook Engine
// (`kernelbase!WriteFile` + `kernel32!WriteFile` + `kernelbase!DeviceIoControl`
//  + `hid!HidD_SetOutputReport`, with automatic IAT fallback)
// ---------------------------------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod hid_hook {
    use super::*;
    use crate::detour::Detour;
    use core::cell::UnsafeCell;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use viper::host::{self as win32, PAGE_READWRITE};

    const FILE_TYPE_DISK: u32 = 0x0001;
    const FILE_TYPE_PIPE: u32 = 0x0003;

    type WriteFileFn =
        unsafe extern "system" fn(*mut c_void, *const u8, u32, *mut u32, *mut c_void) -> i32;
    type DeviceIoControlFn = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const u8,
        u32,
        *mut u8,
        u32,
        *mut u32,
        *mut c_void,
    ) -> i32;
    type HidDSetOutputReportFn = unsafe extern "system" fn(*mut c_void, *const u8, u32) -> u8;
    type GetFileTypeFn = unsafe extern "system" fn(*mut c_void) -> u32;

    /// Lock-free 32-slot static ring buffer for asynchronous (`OVERLAPPED`) DualSense HID writes
    /// so modified packets remain valid in static memory even when `WriteFile`/`DeviceIoControl`
    /// returns `ERROR_IO_PENDING`.
    const RING_SLOTS: usize = 32;

    struct OverlappedRing {
        slots: [UnsafeCell<[u8; DS_BT_REPORT_LEN]>; RING_SLOTS],
        next: AtomicUsize,
    }

    // SAFETY: each write claims a unique slot index atomically; HID output writes complete
    // within a few ms while 32 slots cover >128 ms even at 250 Hz.
    unsafe impl Sync for OverlappedRing {}

    impl OverlappedRing {
        const fn new() -> Self {
            const EMPTY: UnsafeCell<[u8; DS_BT_REPORT_LEN]> =
                UnsafeCell::new([0u8; DS_BT_REPORT_LEN]);
            Self {
                slots: [EMPTY; RING_SLOTS],
                next: AtomicUsize::new(0),
            }
        }

        #[inline]
        unsafe fn alloc_slot(&self) -> *mut [u8; DS_BT_REPORT_LEN] {
            let idx = self.next.fetch_add(1, Ordering::Relaxed) & (RING_SLOTS - 1);
            self.slots[idx].get()
        }
    }

    static OVERLAPPED_RING: OverlappedRing = OverlappedRing::new();

    /// One hooked export: an inline detour, or (when its prologue can't be detoured) IAT entries
    /// redirected in every loaded module.
    struct HookSlot {
        active: AtomicBool,
        is_iat: AtomicBool,
        /// The export itself, which the hook calls when the IAT fallback is in use.
        trampoline: AtomicUsize,
        inline: Detour,
    }

    impl HookSlot {
        const fn new() -> Self {
            Self {
                active: AtomicBool::new(false),
                is_iat: AtomicBool::new(false),
                trampoline: AtomicUsize::new(0),
                inline: Detour::new(),
            }
        }

        /// What the hook calls to run the original: the detour's trampoline (set before the
        /// detour goes live), or the export itself under the IAT fallback.
        #[inline]
        fn original(&self) -> usize {
            match self.inline.trampoline() {
                0 => self.trampoline.load(Ordering::Acquire),
                t => t,
            }
        }
    }

    const MAX_IAT_PATCHES: usize = 64;
    struct IatPatch {
        slot_addr: AtomicUsize,
        orig_val: AtomicUsize,
    }
    impl IatPatch {
        const fn new() -> Self {
            Self {
                slot_addr: AtomicUsize::new(0),
                orig_val: AtomicUsize::new(0),
            }
        }
    }
    static IAT_PATCHES: [IatPatch; MAX_IAT_PATCHES] = [const { IatPatch::new() }; MAX_IAT_PATCHES];
    static IAT_PATCH_COUNT: AtomicUsize = AtomicUsize::new(0);

    static WRITE_FILE_KB_HOOK: HookSlot = HookSlot::new();
    static WRITE_FILE_K32_HOOK: HookSlot = HookSlot::new();
    static DEVICE_IOCTL_HOOK: HookSlot = HookSlot::new();
    static HID_SET_OUTPUT_HOOK: HookSlot = HookSlot::new();
    static GET_FILE_TYPE_FN: AtomicUsize = AtomicUsize::new(0);
    /// Reentry guard: stores current thread ID (`gs:[0x48]`) while inside `HidD_SetOutputReport`
    /// so its internal `DeviceIoControl` call doesn't double-process or overwrite `LAST_R2_MODE`.
    static ACTIVE_HIDD_TID: AtomicU32 = AtomicU32::new(0);

    #[inline]
    unsafe fn current_tid() -> u32 {
        let tid: u32;
        core::arch::asm!(
            "mov {:e}, gs:[0x48]",
            out(reg) tid,
            options(nostack, pure, readonly)
        );
        tid
    }

    #[inline]
    unsafe fn peb_ptr() -> *const u8 {
        let peb: *const u8;
        core::arch::asm!(
            "mov {}, gs:[0x60]",
            out(reg) peb,
            options(nostack, pure, readonly)
        );
        peb
    }

    #[inline]
    const fn is_candidate_report_len(n: u32) -> bool {
        n == DS_USB_REPORT_LEN as u32
            || n == DS_USB_PADDED_REPORT_LEN as u32
            || n == DS_BT_REPORT_LEN as u32
    }

    /// Follows up to 4 unconditional jump thunks (`FF 25 disp32`, `48 FF 25 disp32`, `E9 rel32`)
    /// so we hook the real implementation (e.g. `kernel32!WriteFile` -> `kernelbase!WriteFile`).
    unsafe fn follow_thunks(mut addr: usize) -> usize {
        for _ in 0..4 {
            if addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
                break;
            }
            let b = core::slice::from_raw_parts(addr as *const u8, 8);
            if b[0] == 0xFF && b[1] == 0x25 {
                let disp = i32::from_le_bytes([b[2], b[3], b[4], b[5]]) as isize;
                let ptr_addr = (addr + 6).wrapping_add_signed(disp) as *const usize;
                let next = *ptr_addr;
                if next >= 0x10000 && next != addr {
                    addr = next;
                    continue;
                }
            } else if b[0] == 0x48 && b[1] == 0xFF && b[2] == 0x25 {
                let disp = i32::from_le_bytes([b[3], b[4], b[5], b[6]]) as isize;
                let ptr_addr = (addr + 7).wrapping_add_signed(disp) as *const usize;
                let next = *ptr_addr;
                if next >= 0x10000 && next != addr {
                    addr = next;
                    continue;
                }
            } else if b[0] == 0xE9 {
                let disp = i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as isize;
                let next = (addr + 5).wrapping_add_signed(disp);
                if next >= 0x10000 && next != addr {
                    addr = next;
                    continue;
                }
            }
            break;
        }
        addr
    }

    /// Fallback IAT hooker: walks every loaded PE32+ module in `PEB.Ldr.InMemoryOrderModuleList`
    /// and redirects any IAT slot pointing to `raw_target` or `followed_target` to `replacement`.
    unsafe fn iat_patch_all_modules(
        raw_target: usize,
        followed_target: usize,
        replacement: usize,
    ) -> usize {
        let Some(api) = win32::api() else {
            return 0;
        };
        let peb = peb_ptr();
        if peb.is_null() {
            return 0;
        }
        let ldr = *(peb.add(0x18) as *const *const u8);
        if ldr.is_null() {
            return 0;
        }
        let head = ldr.add(0x20);
        let mut cur = *(head as *const *const u8);
        let mut patched = 0usize;

        for _ in 0..512 {
            if cur.is_null() || cur == head {
                break;
            }
            let dll_base = *(cur.add(0x20) as *const *const u8);
            cur = *(cur as *const *const u8);
            if dll_base.is_null() || (dll_base as usize) < 0x10000 {
                continue;
            }
            if *(dll_base as *const u16) != 0x5A4D {
                continue;
            }
            let e_lfanew = *(dll_base.add(0x3C) as *const u32) as usize;
            if e_lfanew == 0 || e_lfanew > 0x1000 {
                continue;
            }
            let nt = dll_base.add(e_lfanew);
            if *(nt as *const u32) != 0x0000_4550 || *(nt.add(0x18) as *const u16) != 0x020B {
                continue;
            }
            let num_dirs = *(nt.add(0x84) as *const u32);
            if num_dirs < 2 {
                continue;
            }
            // DataDirectory[1] = Import Directory at nt + 0x90
            let import_rva = *(nt.add(0x90) as *const u32) as usize;
            let import_size = *(nt.add(0x94) as *const u32) as usize;
            if import_rva == 0 || import_size < 20 {
                continue;
            }

            let mut desc = dll_base.add(import_rva);
            for _ in 0..256 {
                let first_thunk = *(desc.add(0x10) as *const u32) as usize;
                let name_rva = *(desc.add(0x0C) as *const u32) as usize;
                if first_thunk == 0 && name_rva == 0 {
                    break;
                }
                desc = desc.add(20);
                if first_thunk == 0 {
                    continue;
                }
                let mut iat = dll_base.add(first_thunk) as *mut usize;
                for _ in 0..4096 {
                    let val = *iat;
                    if val == 0 {
                        break;
                    }
                    if (val == raw_target || val == followed_target) && val != replacement {
                        let idx = IAT_PATCH_COUNT.load(Ordering::Relaxed);
                        if idx < MAX_IAT_PATCHES {
                            let mut old = 0u32;
                            if (api.virtual_protect)(
                                iat.cast(),
                                core::mem::size_of::<usize>(),
                                PAGE_READWRITE,
                                &mut old,
                            ) != 0
                            {
                                *iat = replacement;
                                let mut unused = 0u32;
                                (api.virtual_protect)(
                                    iat.cast(),
                                    core::mem::size_of::<usize>(),
                                    old,
                                    &mut unused,
                                );
                                let slot_i = IAT_PATCH_COUNT.fetch_add(1, Ordering::AcqRel);
                                if slot_i < MAX_IAT_PATCHES {
                                    IAT_PATCHES[slot_i]
                                        .slot_addr
                                        .store(iat as usize, Ordering::Release);
                                    IAT_PATCHES[slot_i].orig_val.store(val, Ordering::Release);
                                }
                                patched += 1;
                            }
                        }
                    }
                    iat = iat.add(1);
                }
            }
        }
        patched
    }

    unsafe fn install_slot(
        slot: &HookSlot,
        raw_target: *const c_void,
        replacement: *const c_void,
    ) -> core::result::Result<&'static str, &'static str> {
        if slot.active.load(Ordering::Acquire) {
            return Ok("already_active");
        }
        let target = follow_thunks(raw_target as usize);
        if target < 0x10000 {
            return Err("invalid_target");
        }

        if slot.inline.install(target, replacement as usize).is_ok() {
            slot.is_iat.store(false, Ordering::Release);
            slot.active.store(true, Ordering::Release);
            return Ok("inline");
        }

        // Inline detour failed (e.g. unusual prologue or trampoline alloc) -> automatic IAT fallback!
        slot.trampoline.store(target, Ordering::Release);
        slot.is_iat.store(true, Ordering::Release);
        slot.active.store(true, Ordering::Release);
        let patched = iat_patch_all_modules(raw_target as usize, target, replacement as usize);
        if patched > 0 {
            Ok("iat_fallback")
        } else {
            slot.active.store(false, Ordering::Release);
            slot.is_iat.store(false, Ordering::Release);
            Err("inline_and_iat_failed")
        }
    }

    unsafe fn uninstall_slot(slot: &HookSlot) {
        if slot.active.swap(false, Ordering::AcqRel) && !slot.is_iat.load(Ordering::Acquire) {
            slot.inline.uninstall();
        }
    }

    unsafe fn restore_iat_patches() {
        let Some(api) = win32::api() else {
            return;
        };
        let count = IAT_PATCH_COUNT.swap(0, Ordering::AcqRel).min(MAX_IAT_PATCHES);
        for i in 0..count {
            let slot_addr = IAT_PATCHES[i].slot_addr.swap(0, Ordering::AcqRel);
            let orig_val = IAT_PATCHES[i].orig_val.swap(0, Ordering::AcqRel);
            if slot_addr < 0x10000 || orig_val == 0 {
                continue;
            }
            let iat = slot_addr as *mut usize;
            let mut old = 0u32;
            if (api.virtual_protect)(
                iat.cast(),
                core::mem::size_of::<usize>(),
                PAGE_READWRITE,
                &mut old,
            ) != 0
            {
                *iat = orig_val;
                let mut unused = 0u32;
                (api.virtual_protect)(
                    iat.cast(),
                    core::mem::size_of::<usize>(),
                    old,
                    &mut unused,
                );
            }
        }
    }

    #[inline]
    fn is_non_hid_file_handle(h_file: *mut c_void) -> bool {
        let f_addr = GET_FILE_TYPE_FN.load(Ordering::Relaxed);
        if f_addr == 0 {
            return false;
        }
        // SAFETY: resolved once from kernelbase/kernel32 during hook install.
        let get_file_type: GetFileTypeFn = unsafe { core::mem::transmute(f_addr) };
        let ft = unsafe { get_file_type(h_file) };
        ft == FILE_TYPE_DISK || ft == FILE_TYPE_PIPE
    }

    #[inline]
    fn record_transport(transport: DualSenseTransport, outcome: PolicyOutcome) {
        match transport {
            DualSenseTransport::Usb => {
                USB_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
                LAST_TRANSPORT.store(1, Ordering::Relaxed);
            }
            DualSenseTransport::Bluetooth => {
                BT_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
                LAST_TRANSPORT.store(2, Ordering::Relaxed);
            }
        }
        if outcome.modified {
            MODIFIED_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        if outcome.plateau_filtered {
            PLATEAU_FILTERED_PKTS.fetch_add(1, Ordering::Relaxed);
        }
        if outcome.feel_restored {
            FEEL_RESTORED_PKTS.fetch_add(1, Ordering::Relaxed);
        }
        // Only while the tick still says "driving", so a report in flight as the player leaves
        // can't leave a stale feel behind for the next vehicle.
        if FEEL_ACTIVE.load(Ordering::Relaxed) {
            if let Some(e) = outcome.remember_r2 {
                if FEEL_R2.load() != e {
                    FEEL_R2.store(e);
                }
            }
            if let Some(e) = outcome.remember_l2 {
                if FEEL_L2.load() != e {
                    FEEL_L2.store(e);
                }
            }
        }
    }

    #[inline]
    unsafe fn handle_write_file_common(
        slot: &HookSlot,
        h_file: *mut c_void,
        lp_buffer: *const u8,
        n_bytes: u32,
        lp_written: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32 {
        let tramp = slot.original();
        if tramp == 0 {
            return 0;
        }
        let orig: WriteFileFn = core::mem::transmute(tramp);

        // Ultra-fast path: non-DualSense lengths exit in <10 instructions with zero overhead.
        if !slot.active.load(Ordering::Relaxed)
            || lp_buffer.is_null()
            || !is_candidate_report_len(n_bytes)
        {
            return orig(h_file, lp_buffer, n_bytes, lp_written, lp_overlapped);
        }

        let first = *lp_buffer;
        let candidate_usb = (n_bytes == DS_USB_REPORT_LEN as u32
            || n_bytes == DS_USB_PADDED_REPORT_LEN as u32)
            && first == DS_USB_REPORT_ID;
        let candidate_bt = n_bytes == DS_BT_REPORT_LEN as u32 && first == DS_BT_REPORT_ID;
        if !candidate_usb && !candidate_bt {
            return orig(h_file, lp_buffer, n_bytes, lp_written, lp_overlapped);
        }

        // For USB writes, skip disk files & pipes so we never touch non-HID I/O.
        if candidate_usb && is_non_hid_file_handle(h_file) {
            return orig(h_file, lp_buffer, n_bytes, lp_written, lp_overlapped);
        }

        let len = n_bytes as usize;
        let raw = core::slice::from_raw_parts(lp_buffer, len);
        let Some(transport) = classify_dualsense_report(raw) else {
            return orig(h_file, lp_buffer, n_bytes, lp_written, lp_overlapped);
        };

        WF_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
        let policy = snapshot_policy();
        record_incoming_r2_telemetry(raw, transport, policy.is_driving);
        let mut stack_buf = [0u8; DS_BT_REPORT_LEN];
        stack_buf[..len].copy_from_slice(raw);
        let outcome = apply_dualsense_policy_detailed(&mut stack_buf[..len], transport, policy);
        record_transport(transport, outcome);

        if !outcome.modified {
            return orig(h_file, lp_buffer, n_bytes, lp_written, lp_overlapped);
        }

        if lp_overlapped.is_null() {
            orig(h_file, stack_buf.as_ptr(), n_bytes, lp_written, lp_overlapped)
        } else {
            // Overlapped HID I/O may read the buffer asynchronously after WriteFile returns.
            let slot_ptr = OVERLAPPED_RING.alloc_slot().cast::<u8>();
            core::ptr::copy_nonoverlapping(stack_buf.as_ptr(), slot_ptr, len);
            orig(h_file, slot_ptr, n_bytes, lp_written, lp_overlapped)
        }
    }

    unsafe extern "system" fn hooked_write_file_kb(
        h_file: *mut c_void,
        lp_buffer: *const u8,
        n_bytes: u32,
        lp_written: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32 {
        handle_write_file_common(
            &WRITE_FILE_KB_HOOK,
            h_file,
            lp_buffer,
            n_bytes,
            lp_written,
            lp_overlapped,
        )
    }

    unsafe extern "system" fn hooked_write_file_k32(
        h_file: *mut c_void,
        lp_buffer: *const u8,
        n_bytes: u32,
        lp_written: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32 {
        handle_write_file_common(
            &WRITE_FILE_K32_HOOK,
            h_file,
            lp_buffer,
            n_bytes,
            lp_written,
            lp_overlapped,
        )
    }

    unsafe extern "system" fn hooked_device_io_control(
        h_device: *mut c_void,
        dw_io_control_code: u32,
        lp_in_buffer: *const u8,
        n_in_buffer_size: u32,
        lp_out_buffer: *mut u8,
        n_out_buffer_size: u32,
        lp_bytes_returned: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32 {
        let tramp = DEVICE_IOCTL_HOOK.original();
        if tramp == 0 {
            return 0;
        }
        let orig: DeviceIoControlFn = core::mem::transmute(tramp);

        if !DEVICE_IOCTL_HOOK.active.load(Ordering::Relaxed)
            || dw_io_control_code != IOCTL_HID_SET_OUTPUT_REPORT
            || lp_in_buffer.is_null()
            || !is_candidate_report_len(n_in_buffer_size)
            || ACTIVE_HIDD_TID.load(Ordering::Relaxed) == current_tid()
        {
            return orig(
                h_device,
                dw_io_control_code,
                lp_in_buffer,
                n_in_buffer_size,
                lp_out_buffer,
                n_out_buffer_size,
                lp_bytes_returned,
                lp_overlapped,
            );
        }

        let len = n_in_buffer_size as usize;
        let raw = core::slice::from_raw_parts(lp_in_buffer, len);
        let Some(transport) = classify_dualsense_report(raw) else {
            return orig(
                h_device,
                dw_io_control_code,
                lp_in_buffer,
                n_in_buffer_size,
                lp_out_buffer,
                n_out_buffer_size,
                lp_bytes_returned,
                lp_overlapped,
            );
        };

        IOCTL_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
        let policy = snapshot_policy();
        record_incoming_r2_telemetry(raw, transport, policy.is_driving);
        let mut stack_buf = [0u8; DS_BT_REPORT_LEN];
        stack_buf[..len].copy_from_slice(raw);
        let outcome = apply_dualsense_policy_detailed(&mut stack_buf[..len], transport, policy);
        record_transport(transport, outcome);

        if !outcome.modified {
            return orig(
                h_device,
                dw_io_control_code,
                lp_in_buffer,
                n_in_buffer_size,
                lp_out_buffer,
                n_out_buffer_size,
                lp_bytes_returned,
                lp_overlapped,
            );
        }

        if lp_overlapped.is_null() {
            orig(
                h_device,
                dw_io_control_code,
                stack_buf.as_ptr(),
                n_in_buffer_size,
                lp_out_buffer,
                n_out_buffer_size,
                lp_bytes_returned,
                lp_overlapped,
            )
        } else {
            let slot_ptr = OVERLAPPED_RING.alloc_slot().cast::<u8>();
            core::ptr::copy_nonoverlapping(stack_buf.as_ptr(), slot_ptr, len);
            orig(
                h_device,
                dw_io_control_code,
                slot_ptr,
                n_in_buffer_size,
                lp_out_buffer,
                n_out_buffer_size,
                lp_bytes_returned,
                lp_overlapped,
            )
        }
    }

    unsafe extern "system" fn hooked_hid_set_output_report(
        hid_device: *mut c_void,
        report_buf: *const u8,
        report_len: u32,
    ) -> u8 {
        let tramp = HID_SET_OUTPUT_HOOK.original();
        if tramp == 0 {
            return 0;
        }
        let orig: HidDSetOutputReportFn = core::mem::transmute(tramp);

        if !HID_SET_OUTPUT_HOOK.active.load(Ordering::Relaxed)
            || report_buf.is_null()
            || !is_candidate_report_len(report_len)
        {
            return orig(hid_device, report_buf, report_len);
        }

        let len = report_len as usize;
        let raw = core::slice::from_raw_parts(report_buf, len);
        let Some(transport) = classify_dualsense_report(raw) else {
            return orig(hid_device, report_buf, report_len);
        };

        HIDD_PKT_COUNT.fetch_add(1, Ordering::Relaxed);
        let policy = snapshot_policy();
        record_incoming_r2_telemetry(raw, transport, policy.is_driving);
        let mut stack_buf = [0u8; DS_BT_REPORT_LEN];
        stack_buf[..len].copy_from_slice(raw);
        let outcome = apply_dualsense_policy_detailed(&mut stack_buf[..len], transport, policy);
        record_transport(transport, outcome);

        let tid = current_tid();
        ACTIVE_HIDD_TID.store(tid, Ordering::Relaxed);
        let res = if !outcome.modified {
            orig(hid_device, report_buf, report_len)
        } else {
            orig(hid_device, stack_buf.as_ptr(), report_len)
        };
        ACTIVE_HIDD_TID.store(0, Ordering::Relaxed);
        res
    }

    pub struct HookInstallReport {
        pub write_file_kb: &'static str,
        pub write_file_k32: &'static str,
        pub device_ioctl: &'static str,
        pub hid_set_output: &'static str,
    }

    pub fn install() -> HookInstallReport {
        unsafe {
            // Resolve GetFileType for USB non-HID handle filtering.
            if let Some(f) = win32::resolve_proc("kernelbase.dll", "GetFileType")
                .or_else(|| win32::resolve_proc("kernel32.dll", "GetFileType"))
            {
                GET_FILE_TYPE_FN.store(f as usize, Ordering::Release);
            }

            let wf_kb_raw = win32::resolve_proc("kernelbase.dll", "WriteFile");
            let wf_kb_followed = wf_kb_raw.map(|p| follow_thunks(p as usize)).unwrap_or(0);
            let wf_kb_status = if let Some(wf) = wf_kb_raw {
                match install_slot(
                    &WRITE_FILE_KB_HOOK,
                    wf,
                    hooked_write_file_kb as *const c_void,
                ) {
                    Ok(s) => s,
                    Err(e) => e,
                }
            } else {
                "not_found"
            };

            // Deduplicate kernel32!WriteFile by resolved address so we never double-hook when forwarded.
            let wf_k32_status = if let Some(wf) = win32::resolve_proc("kernel32.dll", "WriteFile") {
                let k32_followed = follow_thunks(wf as usize);
                if k32_followed != 0 && k32_followed == wf_kb_followed {
                    "fwd_to_kb"
                } else {
                    match install_slot(
                        &WRITE_FILE_K32_HOOK,
                        wf,
                        hooked_write_file_k32 as *const c_void,
                    ) {
                        Ok(s) => s,
                        Err(e) => e,
                    }
                }
            } else {
                "not_found"
            };

            let ioctl_status = if let Some(io) =
                win32::resolve_proc("kernelbase.dll", "DeviceIoControl")
                    .or_else(|| win32::resolve_proc("kernel32.dll", "DeviceIoControl"))
            {
                match install_slot(
                    &DEVICE_IOCTL_HOOK,
                    io,
                    hooked_device_io_control as *const c_void,
                ) {
                    Ok(s) => s,
                    Err(e) => e,
                }
            } else {
                "not_found"
            };

            let hid_status = try_install_hid();

            HookInstallReport {
                write_file_kb: wf_kb_status,
                write_file_k32: wf_k32_status,
                device_ioctl: ioctl_status,
                hid_set_output: hid_status,
            }
        }
    }

    unsafe fn try_install_hid() -> &'static str {
        if HID_SET_OUTPUT_HOOK.active.load(Ordering::Acquire) {
            return "already_active";
        }
        if let Some(h) = win32::resolve_proc("hid.dll", "HidD_SetOutputReport") {
            match install_slot(
                &HID_SET_OUTPUT_HOOK,
                h,
                hooked_hid_set_output_report as *const c_void,
            ) {
                Ok(s) => s,
                Err(e) => e,
            }
        } else {
            "hid_not_loaded"
        }
    }

    /// Retries hooking `hid.dll!HidD_SetOutputReport` if `hid.dll` was loaded dynamically
    /// after `on_start`. Returns `Some(status)` if it just installed.
    pub fn retry_hid_if_needed() -> Option<&'static str> {
        if HID_SET_OUTPUT_HOOK.active.load(Ordering::Relaxed) {
            return None;
        }
        let s = unsafe { try_install_hid() };
        if s == "hid_not_loaded" {
            None
        } else {
            Some(s)
        }
    }

    pub fn uninstall() {
        unsafe {
            uninstall_slot(&WRITE_FILE_KB_HOOK);
            uninstall_slot(&WRITE_FILE_K32_HOOK);
            uninstall_slot(&DEVICE_IOCTL_HOOK);
            uninstall_slot(&HID_SET_OUTPUT_HOOK);
            restore_iat_patches();
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod hid_hook {
    pub struct HookInstallReport {
        pub write_file_kb: &'static str,
        pub write_file_k32: &'static str,
        pub device_ioctl: &'static str,
        pub hid_set_output: &'static str,
    }

    pub fn install() -> HookInstallReport {
        HookInstallReport {
            write_file_kb: "host_stub",
            write_file_k32: "host_stub",
            device_ioctl: "host_stub",
            hid_set_output: "host_stub",
        }
    }

    pub fn retry_hid_if_needed() -> Option<&'static str> {
        None
    }

    pub fn uninstall() {}
}

// ---------------------------------------------------------------------------
// Optional XInput rumble dampening via already-loaded XInput DLLs (zero imports)
// ---------------------------------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod xinput_haptics {
    use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputVibration {
        left_motor_speed: u16,
        right_motor_speed: u16,
    }

    type XInputSetStateFn = unsafe extern "system" fn(u32, *const XInputVibration) -> u32;

    static STATE: AtomicU8 = AtomicU8::new(0); // 0=uninit, 1=init, 2=ready, 3=unavailable
    static FN_PTR: AtomicUsize = AtomicUsize::new(0);

    unsafe fn resolve_loaded_xinput_set_state() -> Option<XInputSetStateFn> {
        const DLLS: [&str; 3] = ["xinput1_4.dll", "xinput9_1_0.dll", "xinput1_3.dll"];
        for dll in DLLS {
            if let Some(base) = viper::host::find_module(dll) {
                if let Some(f) = viper::host::find_export(base, "XInputSetState") {
                    return Some(core::mem::transmute(f));
                }
            }
        }
        None
    }

    fn set_state_fn() -> Option<XInputSetStateFn> {
        match STATE.load(Ordering::Acquire) {
            2 => {
                let addr = FN_PTR.load(Ordering::Relaxed);
                Some(unsafe { core::mem::transmute(addr) })
            }
            3 => None,
            0 => {
                if STATE
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    match unsafe { resolve_loaded_xinput_set_state() } {
                        Some(f) => {
                            FN_PTR.store(f as usize, Ordering::Relaxed);
                            STATE.store(2, Ordering::Release);
                            Some(f)
                        }
                        None => {
                            STATE.store(3, Ordering::Release);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn zero_all_motors() {
        let Some(f) = set_state_fn() else {
            return;
        };
        let zero = XInputVibration {
            left_motor_speed: 0,
            right_motor_speed: 0,
        };
        for user_index in 0..4u32 {
            if viper::host::xinput_get_state(user_index).is_some() {
                unsafe {
                    let _ = f(user_index, &zero);
                }
            }
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod xinput_haptics {
    pub fn zero_all_motors() {}
}

// ---------------------------------------------------------------------------
// Hook state, diagnostics & 60 Hz driving-state tick
// ---------------------------------------------------------------------------

const MAX_LOGGED_R2_SIGS: usize = 64;
const HID_RETRY_TICKS: u64 = 120; // ~2 s at 60 Hz
const DIAG_FILE_NAME: &str = "diag.txt";

/// What the HID hooks report, plus the diagnostics gathered from them. Owned by the mod's state.
pub struct HookState {
    /// Whether `hid_hook::install` ran (it runs once, when the feature is first on).
    pub installed: bool,
    tick_count: u64,
    wf_kb_status: &'static str,
    wf_k32_status: &'static str,
    ioctl_status: &'static str,
    hid_hook_status: &'static str,
    seen_r2_sigs: Vec<R2Signature>,
    pub diag_dirty: bool,
    /// The vehicle the player drives (0 = none) and the game-paused detector for `DrivingFeel`.
    drive: DriveTracker,
    /// `FEEL_RESTORED_PKTS` when the current drive started (one log line per drive).
    feel_restored_at_start: u64,
    feel_logged: bool,
}

/// Decides whether the hooks keep the driving feel: in the driver seat and the game not paused
/// (the game timer stood still for `PAUSED_AFTER_TICKS` ticks). Pure, so the host tests cover it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriveTracker {
    vehicle: usize,
    last_timer: u32,
    still_ticks: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriveStep {
    /// Keep the driving feel now.
    pub feel_active: bool,
    /// A new drive (other vehicle, or back in the driver seat): forget the remembered feel.
    pub new_drive: bool,
}

const PAUSED_AFTER_TICKS: u32 = 3;

impl DriveTracker {
    /// `driven` = the vehicle whose driver is the player (0 = not driving); `timer` = game timer.
    pub fn step(&mut self, driven: usize, timer: u32) -> DriveStep {
        let new_drive = driven != 0 && driven != self.vehicle;
        if timer == self.last_timer {
            self.still_ticks = self.still_ticks.saturating_add(1);
        } else {
            self.still_ticks = 0;
        }
        self.last_timer = timer;
        self.vehicle = driven;
        DriveStep {
            feel_active: driven != 0 && self.still_ticks < PAUSED_AFTER_TICKS,
            new_drive,
        }
    }
}

impl HookState {
    pub fn new() -> Self {
        Self {
            installed: false,
            tick_count: 0,
            wf_kb_status: "off",
            wf_k32_status: "off",
            ioctl_status: "off",
            hid_hook_status: "off",
            seen_r2_sigs: Vec::new(),
            diag_dirty: true,
            drive: DriveTracker::default(),
            feel_restored_at_start: 0,
            feel_logged: false,
        }
    }

    /// Installs the HID write hooks (once).
    pub fn install(&mut self) {
        if self.installed {
            return;
        }
        let r = hid_hook::install();
        self.installed = true;
        self.wf_kb_status = r.write_file_kb;
        self.wf_k32_status = r.write_file_k32;
        self.ioctl_status = r.device_ioctl;
        self.hid_hook_status = r.hid_set_output;
        self.diag_dirty = true;
        viper::log!(
            "dualsense: HID hooks WF_kb={} WF_k32={} IOCTL={} HidD={}",
            r.write_file_kb,
            r.write_file_k32,
            r.device_ioctl,
            r.hid_set_output
        );
    }

    pub fn uninstall(&mut self) {
        if self.installed {
            hid_hook::uninstall();
            self.installed = false;
        }
        IS_DRIVING.store(false, Ordering::Relaxed);
        FEEL_ACTIVE.store(false, Ordering::Relaxed);
    }
}

pub fn format_hid_hook_row(st: &HookState) -> String {
    if !TRIGGERS_ACTIVE.load(Ordering::Relaxed) {
        return String::from(if st.installed { "Off (passing through)" } else { "Off" });
    }
    let total_pkts = USB_PKT_COUNT
        .load(Ordering::Relaxed)
        .saturating_add(BT_PKT_COUNT.load(Ordering::Relaxed));
    let filtered = PLATEAU_FILTERED_PKTS.load(Ordering::Relaxed);
    let transport = match LAST_TRANSPORT.load(Ordering::Relaxed) {
        1 => "USB",
        2 => "BT",
        _ => "",
    };
    if total_pkts > 0 {
        format!("OK ({} pkts={}, filt={})", transport, total_pkts, filtered)
    } else {
        format!(
            "Waiting (WF:{} IOCTL:{} HidD:{})",
            st.wf_kb_status, st.ioctl_status, st.hid_hook_status
        )
    }
}

pub fn format_hook_detail(st: &HookState) -> String {
    format!(
        "WF_kb={} WF_k32={} IOCTL={} HidD={} | hits(wf={} ioctl={} hidd={}) mod={} | State: {}. Enter refreshes & saves diag.txt in the mod's folder.",
        st.wf_kb_status,
        st.wf_k32_status,
        st.ioctl_status,
        st.hid_hook_status,
        WF_PKT_COUNT.load(Ordering::Relaxed),
        IOCTL_PKT_COUNT.load(Ordering::Relaxed),
        HIDD_PKT_COUNT.load(Ordering::Relaxed),
        MODIFIED_PKT_COUNT.load(Ordering::Relaxed),
        if IS_DRIVING.load(Ordering::Relaxed) { "Driving" } else { "On Foot" },
    )
}

fn format_params_10(p: [u8; 10]) -> String {
    format!(
        "[{:02X} {:02X} {:02X} {:02X} {:02X} {:02X} {:02X} {:02X} {:02X} {:02X}]",
        p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8], p[9]
    )
}

pub fn format_last_r2_driving_row() -> String {
    let drv_hi = LAST_DRIVING_R2_HI.load(Ordering::Acquire);
    if (drv_hi & R2_SIG_VALID_BIT) != 0 {
        let drv_lo = LAST_DRIVING_R2_LO.load(Ordering::Relaxed);
        let sig = unpack_r2_signature(drv_hi, drv_lo);
        format!(
            "mode=0x{:02X} ({}) {}",
            sig.mode,
            trigger_mode_name(sig.mode),
            format_params_10(sig.params),
        )
    } else {
        let any_hi = LAST_R2_HI.load(Ordering::Acquire);
        if (any_hi & R2_SIG_VALID_BIT) != 0 {
            let any_lo = LAST_R2_LO.load(Ordering::Relaxed);
            let sig = unpack_r2_signature(any_hi, any_lo);
            format!(
                "On-foot only: 0x{:02X} {}",
                sig.mode,
                format_params_10(sig.params),
            )
        } else {
            String::from("None yet — drive & press R2")
        }
    }
}

pub fn write_diag_snapshot(g: &Game<'_>, st: &HookState, cfg: &Settings) {
    let mut out = format!(
        "PlayStation Controller v{} adaptive trigger diagnostics\n\
         Feature: {}\n\
         Hooks: kernelbase!WriteFile={} kernel32!WriteFile={} DeviceIoControl={} HidD_SetOutputReport={}\n\
         Packets: usb={} bt={} modified={} plateau_filtered={} feel_kept={} (wf={} ioctl={} hidd={})\n\
         State: {} | R2 Mode: {} | L2 Brake: {} | Weapon On-Foot: {} | Haptics: {}\n\
         Last R2 Driving: {}\n\
         Distinct R2 Signatures ({}):\n",
        crate::MOD_VERSION,
        if cfg.triggers_enabled { "on" } else { "off" },
        st.wf_kb_status,
        st.wf_k32_status,
        st.ioctl_status,
        st.hid_hook_status,
        USB_PKT_COUNT.load(Ordering::Relaxed),
        BT_PKT_COUNT.load(Ordering::Relaxed),
        MODIFIED_PKT_COUNT.load(Ordering::Relaxed),
        PLATEAU_FILTERED_PKTS.load(Ordering::Relaxed),
        FEEL_RESTORED_PKTS.load(Ordering::Relaxed),
        WF_PKT_COUNT.load(Ordering::Relaxed),
        IOCTL_PKT_COUNT.load(Ordering::Relaxed),
        HIDD_PKT_COUNT.load(Ordering::Relaxed),
        if IS_DRIVING.load(Ordering::Relaxed) { "Driving" } else { "On Foot" },
        cfg.r2_speed_limiter_driving.label(),
        cfg.l2_brake_resistance,
        cfg.weapon_triggers_on_foot,
        cfg.haptics_mode.label(),
        format_last_r2_driving_row(),
        st.seen_r2_sigs.len(),
    );
    for &sig in &st.seen_r2_sigs {
        out.push_str(&format!(
            "  - {} mode=0x{:02X} ({}) params={}\n",
            if sig.driving { "driving" } else { "on_foot" },
            sig.mode,
            trigger_mode_name(sig.mode),
            format_params_10(sig.params),
        ));
    }
    let _ = g.write_mod_file(DIAG_FILE_NAME, out.as_bytes());
}

fn drain_and_log_distinct_r2_sigs(seen: &mut Vec<R2Signature>) -> bool {
    let mut added = false;
    for slot in &R2_SIG_RING {
        if slot.state.load(Ordering::Acquire) != 2 {
            continue;
        }
        let hi = slot.hi.load(Ordering::Relaxed);
        let lo = slot.lo.load(Ordering::Relaxed);
        slot.state.store(0, Ordering::Release);
        if (hi & R2_SIG_VALID_BIT) == 0 {
            continue;
        }
        let sig = unpack_r2_signature(hi, lo);
        if seen.len() >= MAX_LOGGED_R2_SIGS || seen.contains(&sig) {
            continue;
        }
        seen.push(sig);
        added = true;
        viper::log!(
            "dualsense: R2 sig ({}) mode=0x{:02X} ({}) params={}",
            if sig.driving { "driving" } else { "on_foot" },
            sig.mode,
            trigger_mode_name(sig.mode),
            format_params_10(sig.params),
        );
    }
    added
}

/// One 60 Hz step: driving state for the HID hooks, XInput rumble scaling, the late `hid.dll`
/// hook and the diagnostics file.
pub fn tick(g: &Game<'_>, st: &mut HookState, cfg: &Settings) {
    if !st.installed || !cfg.triggers_enabled {
        return;
    }
    st.tick_count = st.tick_count.wrapping_add(1);
    if drain_and_log_distinct_r2_sigs(&mut st.seen_r2_sigs) {
        st.diag_dirty = true;
    }
    // Retry hooking hid.dll!HidD_SetOutputReport if hid.dll was lazy-loaded after the install.
    if st.hid_hook_status == "hid_not_loaded" && (st.tick_count % HID_RETRY_TICKS) == 0 {
        if let Some(new_status) = hid_hook::retry_hid_if_needed() {
            st.hid_hook_status = new_status;
            st.diag_dirty = true;
            viper::log!("dualsense: late-attached hid.dll!HidD_SetOutputReport ({})", new_status);
        }
    }
    if st.diag_dirty && (st.tick_count % 30 == 0 || st.tick_count == 1) {
        st.diag_dirty = false;
        write_diag_snapshot(g, st, cfg);
    }

    // Keep XInput vibration in sync for controllers using XInput alongside DualSense HID.
    match cfg.haptics_mode {
        HapticsMode::Full => {}
        HapticsMode::Off => xinput_haptics::zero_all_motors(),
        HapticsMode::Reduced => {
            if (st.tick_count & 1) == 0 {
                xinput_haptics::zero_all_motors();
            }
        }
    }

    // The vehicle whose driver seat the player is in (driving), or 0 (on foot / passenger).
    let driven = match g.player() {
        Ok(me) => match me.vehicle() {
            Ok(Some(veh)) => {
                let mine = veh
                    .driver()
                    .ok()
                    .flatten()
                    .is_some_and(|drv| drv.address() == me.address());
                if mine { veh.address() } else { 0 }
            }
            _ => 0,
        },
        Err(_) => 0,
    };
    let step = st.drive.step(driven, viper::commands::game_timer(g));
    if step.new_drive {
        FEEL_R2.store([0; TRIGGER_EFFECT_LEN]);
        FEEL_L2.store([0; TRIGGER_EFFECT_LEN]);
        st.feel_restored_at_start = FEEL_RESTORED_PKTS.load(Ordering::Relaxed);
        st.feel_logged = false;
    }
    IS_DRIVING.store(driven != 0, Ordering::Relaxed);
    FEEL_ACTIVE.store(step.feel_active, Ordering::Relaxed);
    if driven != 0
        && !st.feel_logged
        && FEEL_RESTORED_PKTS.load(Ordering::Relaxed) != st.feel_restored_at_start
    {
        st.feel_logged = true;
        st.diag_dirty = true;
        let (r2, l2) = (FEEL_R2.load(), FEEL_L2.load());
        viper::log!(
            "dualsense: the game turned the triggers off while driving (scripted drive or race); keeping the driving feel (R2 {}, L2 {})",
            if is_pedal_effect(r2[0]) { trigger_mode_name(r2[0]) } else { "default pedal" },
            if is_pedal_effect(l2[0]) { trigger_mode_name(l2[0]) } else { "default pedal" },
        );
    }
}

/// Stops XInput rumble at once (when rumble is switched off).
pub fn stop_rumble() {
    xinput_haptics::zero_all_motors();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a realistic 48-byte DualSense USB `0x02` output report with active R2 & L2 effects
    /// and rumble motors.
    fn sample_usb_report() -> [u8; DS_USB_REPORT_LEN] {
        let mut r = [0u8; DS_USB_REPORT_LEN];
        r[0] = DS_USB_REPORT_ID;
        r[1] = FLAG0_COMPATIBLE_VIBRATION
            | FLAG0_HAPTICS_SELECT
            | FLAG0_RIGHT_TRIGGER_ENABLE
            | FLAG0_LEFT_TRIGGER_ENABLE;
        r[2] = 0x04; // lightbar valid_flag1
        r[3] = 180; // motor_right
        r[4] = 120; // motor_left
        // R2 adaptive trigger: Section resistance wall (mode = 0x02)
        r[11] = 0x02;
        r[12] = 0x40;
        r[13] = 0x80;
        r[14] = 0xFF;
        // L2 adaptive trigger: Continuous resistance (mode = 0x01)
        r[22] = 0x01;
        r[23] = 0x20;
        r[24] = 0xB0;
        // Lightbar RGB at tail
        r[45] = 0x10;
        r[46] = 0x80;
        r[47] = 0xFF;
        r
    }

    /// Builds a realistic 78-byte DualSense Bluetooth `0x31` output report with valid CRC-32.
    fn sample_bt_report() -> [u8; DS_BT_REPORT_LEN] {
        let mut r = [0u8; DS_BT_REPORT_LEN];
        r[0] = DS_BT_REPORT_ID;
        r[1] = 0x12; // seq=1, tag=0x02
        r[2] = FLAG0_COMPATIBLE_VIBRATION
            | FLAG0_HAPTICS_SELECT
            | FLAG0_RIGHT_TRIGGER_ENABLE
            | FLAG0_LEFT_TRIGGER_ENABLE;
        r[3] = 0x04;
        r[4] = 200; // motor_right
        r[5] = 90; // motor_left
        // R2 adaptive trigger at bytes 12..23
        r[12] = 0x02;
        r[13] = 0x55;
        r[14] = 0x99;
        r[15] = 0xEE;
        // L2 adaptive trigger at bytes 23..34
        r[23] = 0x01;
        r[24] = 0x33;
        r[25] = 0x77;
        // Compute valid Sony DualSense BT CRC-32 (`0xA2` seed)
        let crc = dualsense_bt_crc32(&r[..DS_BT_CRC_OFFSET]);
        r[DS_BT_CRC_OFFSET..DS_BT_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        r
    }

    #[test]
    fn ieee_crc32_matches_standard_test_vector() {
        assert_eq!(crc32_ieee(&[]), 0x0000_0000);
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);

        // DualSense BT CRC-32 is IEEE CRC-32 over `[0xA2, payload...]`.
        let mut with_seed = Vec::with_capacity(10);
        with_seed.push(DS_BT_CRC_SEED);
        with_seed.extend_from_slice(b"123456789");
        assert_eq!(dualsense_bt_crc32(b"123456789"), crc32_ieee(&with_seed));
    }

    fn usb_report_with_r2(mode: u8, params: [u8; 10]) -> [u8; DS_USB_REPORT_LEN] {
        let mut r = sample_usb_report();
        r[11] = mode;
        r[12..22].copy_from_slice(&params);
        r
    }

    fn bt_report_with_r2(mode: u8, params: [u8; 10]) -> [u8; DS_BT_REPORT_LEN] {
        let mut r = sample_bt_report();
        r[12] = mode;
        r[13..23].copy_from_slice(&params);
        let crc = dualsense_bt_crc32(&r[..DS_BT_CRC_OFFSET]);
        r[DS_BT_CRC_OFFSET..DS_BT_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        r
    }

    #[test]
    fn no_plateau_mode_strips_section_bow_and_weapon_walls_and_preserves_l2_and_rumble() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        for wall_mode in [TRIGGER_MODE_SECTION, TRIGGER_MODE_BOW, TRIGGER_MODE_WEAPON] {
            let mut pkt = usb_report_with_r2(
                wall_mode,
                [0x04, 0x07, 0x06, 0x00, 0, 0, 0, 0, 0, 0],
            );
            let orig = pkt;
            assert_eq!(classify_dualsense_report(&pkt), Some(DualSenseTransport::Usb));

            let outcome =
                apply_dualsense_policy_detailed(&mut pkt, DualSenseTransport::Usb, policy);
            assert!(outcome.modified, "wall mode 0x{:02X} should be stripped", wall_mode);
            assert!(outcome.plateau_filtered);

            // R2 trigger block (bytes 11..22) is set to Off (0x05) with zeroed params.
            assert_ne!(pkt[1] & FLAG0_RIGHT_TRIGGER_ENABLE, 0);
            assert_eq!(pkt[11], TRIGGER_MODE_OFF);
            assert_eq!(&pkt[12..22], &[0u8; 10]);

            // L2 trigger block (bytes 22..33), rumble motors (3..5), and lightbar (45..48) stay untouched!
            assert_eq!(&pkt[22..33], &orig[22..33]);
            assert_eq!(pkt[3], orig[3]);
            assert_eq!(pkt[4], orig[4]);
            assert_eq!(&pkt[45..48], &orig[45..48]);
        }
    }

    #[test]
    fn no_plateau_mode_softens_steep_0x21_wall_but_preserves_smooth_0x21_curve() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // 1. Steep mid-travel plateau wall: [0, 0, 0, 0, 6, 6, 6, 6, 0, 0] -> rewritten to smooth uniform 0x21!
        let wall_params = encode_feedback_0x21_zones([0, 0, 0, 0, 6, 6, 6, 6, 0, 0]);
        assert!(is_feedback_0x21_plateau_wall(&wall_params));
        let mut wall_pkt = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, wall_params);
        let wall_orig = wall_pkt;
        let outcome =
            apply_dualsense_policy_detailed(&mut wall_pkt, DualSenseTransport::Usb, policy);
        assert!(outcome.modified);
        assert!(outcome.plateau_filtered);
        assert_eq!(wall_pkt[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&wall_pkt[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);
        // L2 and rumble untouched
        assert_eq!(&wall_pkt[22..33], &wall_orig[22..33]);
        assert_eq!(wall_pkt[3], wall_orig[3]);
        assert_eq!(wall_pkt[4], wall_orig[4]);

        // 2. Smooth progressive 0x21 gas pedal curve: [1, 1, 2, 2, 3, 3, 4, 4, 5, 5] -> untouched!
        let smooth_params = encode_feedback_0x21_zones([1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
        assert!(!is_feedback_0x21_plateau_wall(&smooth_params));
        let mut smooth_pkt = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, smooth_params);
        let smooth_orig = smooth_pkt;
        let outcome =
            apply_dualsense_policy_detailed(&mut smooth_pkt, DualSenseTransport::Usb, policy);
        assert!(!outcome.modified);
        assert!(!outcome.plateau_filtered);
        assert_eq!(smooth_pkt, smooth_orig);
    }

    #[test]
    fn no_plateau_mode_preserves_continuous_vibration_and_slope_driving_effects() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        for kept_mode in [
            TRIGGER_MODE_CONTINUOUS,
            TRIGGER_MODE_VIBRATION_LEGACY,
            TRIGGER_MODE_VIBRATION,
            TRIGGER_MODE_SLOPE_FEEDBACK,
        ] {
            let mut pkt = usb_report_with_r2(
                kept_mode,
                [0x10, 0x55, 0x20, 0x08, 0x01, 0, 0, 0, 0, 0],
            );
            let orig = pkt;
            let outcome =
                apply_dualsense_policy_detailed(&mut pkt, DualSenseTransport::Usb, policy);
            assert!(
                !outcome.modified && !outcome.plateau_filtered,
                "driving feel mode 0x{:02X} must pass through untouched",
                kept_mode
            );
            assert_eq!(pkt, orig);
        }
    }

    #[test]
    fn no_plateau_mode_softens_0x01_mid_travel_wall_and_preserves_gentle_pedal() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // Mid-travel speed-limiter wall: start=0x70, force=0xFF -> softened to gentle 0x01!
        let mut wall = usb_report_with_r2(
            TRIGGER_MODE_CONTINUOUS,
            [0x70, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        assert!(is_continuous_0x01_plateau_wall(&wall[12..22]));
        let outcome = apply_dualsense_policy_detailed(&mut wall, DualSenseTransport::Usb, policy);
        assert!(outcome.modified && outcome.plateau_filtered);
        assert_eq!(wall[11], TRIGGER_MODE_CONTINUOUS);
        assert_eq!(wall[12], 0x00);
        assert_eq!(wall[13], GENTLE_PEDAL_RESISTANCE_FORCE);

        // Gentle full-travel pedal weight: start=0x08, force=0x40 -> untouched!
        let mut gentle = usb_report_with_r2(
            TRIGGER_MODE_CONTINUOUS,
            [0x08, 0x40, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        let gentle_orig = gentle;
        assert!(!is_continuous_0x01_plateau_wall(&gentle[12..22]));
        let outcome2 =
            apply_dualsense_policy_detailed(&mut gentle, DualSenseTransport::Usb, policy);
        assert!(!outcome2.modified && !outcome2.plateau_filtered);
        assert_eq!(gentle, gentle_orig);
    }

    #[test]
    fn no_plateau_mode_softens_0x21_3zone_ramp_and_mid_travel_shelf() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // 3-zone ramp wall: [0, 0, 0, 2, 4, 6, 6, 6, 6, 6]
        let ramp_params = encode_feedback_0x21_zones([0, 0, 0, 2, 4, 6, 6, 6, 6, 6]);
        assert!(is_feedback_0x21_plateau_wall(&ramp_params));
        let mut pkt = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, ramp_params);
        let out = apply_dualsense_policy_detailed(&mut pkt, DualSenseTransport::Usb, policy);
        assert!(out.modified && out.plateau_filtered);
        assert_eq!(pkt[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&pkt[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);

        // Mid-travel shelf after free travel: [0, 0, 0, 0, 3, 3, 3, 3, 3, 3]
        let shelf_params = encode_feedback_0x21_zones([0, 0, 0, 0, 3, 3, 3, 3, 3, 3]);
        assert!(is_feedback_0x21_plateau_wall(&shelf_params));
        let mut pkt2 = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, shelf_params);
        let out2 = apply_dualsense_policy_detailed(&mut pkt2, DualSenseTransport::Usb, policy);
        assert!(out2.modified && out2.plateau_filtered);
        assert_eq!(pkt2[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&pkt2[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);
    }

    #[test]
    fn captured_0x21_speed_limiter_packets() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // 1. Exact captured zone-7 speed-limiter bump at level 1 (`packed = 0` -> force 1 on zone 7):
        //    driving mode=0x21 params=[80 00 00 00 00 00 00 00 00 00]
        let p_zone7_lvl1 = [0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(
            decode_feedback_0x21_zones(&p_zone7_lvl1),
            [0, 0, 0, 0, 0, 0, 0, 1, 0, 0]
        );
        assert!(is_feedback_0x21_plateau_wall(&p_zone7_lvl1));
        let mut pkt1 = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, p_zone7_lvl1);
        let out1 = apply_dualsense_policy_detailed(&mut pkt1, DualSenseTransport::Usb, policy);
        assert!(out1.modified && out1.plateau_filtered);
        assert_eq!(pkt1[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&pkt1[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);

        // 2. Zone-7 speed-limiter bump at max force (level 8, packed=7 << 21 -> params[4]=0xE0):
        //    driving mode=0x21 params=[80 00 00 00 E0 00 00 00 00 00]
        let p_zone7_max = [0x80, 0x00, 0x00, 0x00, 0xE0, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(
            decode_feedback_0x21_zones(&p_zone7_max),
            [0, 0, 0, 0, 0, 0, 0, 8, 0, 0]
        );
        assert!(is_feedback_0x21_plateau_wall(&p_zone7_max));
        let mut pkt2 = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, p_zone7_max);
        let out2 = apply_dualsense_policy_detailed(&mut pkt2, DualSenseTransport::Usb, policy);
        assert!(out2.modified && out2.plateau_filtered);
        assert_eq!(pkt2[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&pkt2[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);

        // 3. Exact captured uniform full-travel gas pedal weight (all 10 zones at force level 1):
        //    driving mode=0x21 params=[FF 03 00 00 00 00 00 00 00 00] -> MUST be preserved untouched!
        let p_uniform = [0xFF, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(
            decode_feedback_0x21_zones(&p_uniform),
            [1, 1, 1, 1, 1, 1, 1, 1, 1, 1]
        );
        assert!(!is_feedback_0x21_plateau_wall(&p_uniform));
        let mut pkt3 = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, p_uniform);
        let orig3 = pkt3;
        let out3 = apply_dualsense_policy_detailed(&mut pkt3, DualSenseTransport::Usb, policy);
        assert!(!out3.modified && !out3.plateau_filtered);
        assert_eq!(pkt3, orig3);

        // 4. Full-travel pedal weight + zone-7 spike (level 8 at zone 7):
        //    driving mode=0x21 params=[FF 03 00 00 E0 00 00 00 00 00] -> flatten zone 7 spike to uniform baseline!
        let p_full_spike = [0xFF, 0x03, 0x00, 0x00, 0xE0, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(
            decode_feedback_0x21_zones(&p_full_spike),
            [1, 1, 1, 1, 1, 1, 1, 8, 1, 1]
        );
        assert!(is_feedback_0x21_plateau_wall(&p_full_spike));
        let mut pkt4 = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, p_full_spike);
        let out4 = apply_dualsense_policy_detailed(&mut pkt4, DualSenseTransport::Usb, policy);
        assert!(out4.modified && out4.plateau_filtered);
        assert_eq!(pkt4[11], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&pkt4[12..22], &GENTLE_FEEDBACK_0X21_PARAMS);
    }

    #[test]
    fn no_plateau_mode_softens_0x27_slope_wall_and_preserves_smooth_slope() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // Late-travel slope wall: start_pos=4, end_pos=8, start_strength=3, end_strength=7
        let wall_params = [4 | (8 << 4), 3 | (7 << 3), 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(is_slope_0x27_plateau_wall(&wall_params));
        let mut wall = usb_report_with_r2(TRIGGER_MODE_SLOPE_FEEDBACK, wall_params);
        let out = apply_dualsense_policy_detailed(&mut wall, DualSenseTransport::Usb, policy);
        assert!(out.modified && out.plateau_filtered);
        assert_eq!(wall[11], TRIGGER_MODE_CONTINUOUS);
        assert_eq!(wall[12], 0x00);
        assert_eq!(wall[13], GENTLE_PEDAL_RESISTANCE_FORCE);

        // Smooth full-travel progressive slope: start_pos=0, end_pos=9, start_strength=1, end_strength=4
        let smooth_params = [0 | (9 << 4), 1 | (4 << 3), 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!is_slope_0x27_plateau_wall(&smooth_params));
        let mut smooth = usb_report_with_r2(TRIGGER_MODE_SLOPE_FEEDBACK, smooth_params);
        let smooth_orig = smooth;
        let out2 = apply_dualsense_policy_detailed(&mut smooth, DualSenseTransport::Usb, policy);
        assert!(!out2.modified && !out2.plateau_filtered);
        assert_eq!(smooth, smooth_orig);
    }

    #[test]
    fn padded_64_byte_usb_and_ioctl_hid_set_output_report_filtering() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // 1. 64-byte zero-padded USB 0x02 report with mid-travel 0x01 wall
        let mut padded = [0u8; DS_USB_PADDED_REPORT_LEN];
        let base = usb_report_with_r2(
            TRIGGER_MODE_CONTINUOUS,
            [0x60, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        padded[..DS_USB_REPORT_LEN].copy_from_slice(&base);
        assert_eq!(
            classify_dualsense_report(&padded),
            Some(DualSenseTransport::Usb)
        );
        // Non-matching IOCTL passes through untouched.
        assert!(filter_ioctl_hid_output_report(0x000B_0191, &mut padded, policy).is_none());
        // IOCTL_HID_SET_OUTPUT_REPORT filters it!
        let (tr, outcome) = filter_ioctl_hid_output_report(
            IOCTL_HID_SET_OUTPUT_REPORT,
            &mut padded,
            policy,
        )
        .expect("IOCTL USB report filtered");
        assert_eq!(tr, DualSenseTransport::Usb);
        assert!(outcome.modified && outcome.plateau_filtered);
        assert_eq!(padded[11], TRIGGER_MODE_CONTINUOUS);
        assert_eq!(padded[12], 0x00);
        assert_eq!(padded[13], GENTLE_PEDAL_RESISTANCE_FORCE);
        assert_eq!(&padded[48..64], &[0u8; 16]);

        // 2. Non-zero trailing bytes in 64-byte packet are rejected (no false positives)
        let mut non_zero_pad = padded;
        non_zero_pad[60] = 0xAA;
        assert_eq!(classify_dualsense_report(&non_zero_pad), None);

        // 3. Bluetooth 0x31 report via IOCTL_HID_SET_OUTPUT_REPORT recomputes valid CRC-32
        let mut bt = bt_report_with_r2(
            TRIGGER_MODE_CONTINUOUS,
            [0x70, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        let (tr_bt, out_bt) =
            filter_ioctl_hid_output_report(IOCTL_HID_SET_OUTPUT_REPORT, &mut bt, policy)
                .expect("IOCTL BT report filtered");
        assert_eq!(tr_bt, DualSenseTransport::Bluetooth);
        assert!(out_bt.modified && out_bt.plateau_filtered);
        assert_eq!(bt[12], TRIGGER_MODE_CONTINUOUS);
        assert_eq!(bt[13], 0x00);
        assert_eq!(bt[14], GENTLE_PEDAL_RESISTANCE_FORCE);
        let expected_crc = dualsense_bt_crc32(&bt[..DS_BT_CRC_OFFSET]);
        assert_eq!(&bt[74..78], &expected_crc.to_le_bytes());
        assert_eq!(
            classify_dualsense_report(&bt),
            Some(DualSenseTransport::Bluetooth)
        );
    }

    #[test]
    fn all_driving_off_mode_zeros_all_r2_driving_effects_to_0x05() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::AllDrivingOff,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        for mode in [
            TRIGGER_MODE_CONTINUOUS,
            TRIGGER_MODE_SECTION,
            TRIGGER_MODE_VIBRATION,
            TRIGGER_MODE_SLOPE_FEEDBACK,
        ] {
            let mut pkt = usb_report_with_r2(mode, [0x20, 0x60, 0x30, 0x00, 0, 0, 0, 0, 0, 0]);
            let orig = pkt;
            let outcome =
                apply_dualsense_policy_detailed(&mut pkt, DualSenseTransport::Usb, policy);
            assert!(outcome.modified);
            assert!(outcome.plateau_filtered);
            assert_eq!(pkt[11], TRIGGER_MODE_OFF);
            assert_eq!(&pkt[12..22], &[0u8; 10]);
            // L2 and rumble still untouched
            assert_eq!(&pkt[22..33], &orig[22..33]);
            assert_eq!(pkt[3], orig[3]);
            assert_eq!(pkt[4], orig[4]);
        }
    }

    #[test]
    fn usb_on_foot_preserves_weapon_r2_even_when_driving_limiter_is_off() {
        let mut pkt = sample_usb_report();
        let orig = pkt;
        let policy = HidPolicy {
            is_driving: false,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: false,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };
        assert!(!apply_dualsense_policy(&mut pkt, DualSenseTransport::Usb, policy));
        assert_eq!(pkt, orig);
    }

    #[test]
    fn usb_driving_speed_limiter_on_passes_r2_untouched() {
        let mut pkt = sample_usb_report();
        let orig = pkt;
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NativeOn,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };
        assert!(!apply_dualsense_policy(&mut pkt, DualSenseTransport::Usb, policy));
        assert_eq!(pkt, orig);
    }

    #[test]
    fn bt_selective_plateau_filtering_recomputes_exact_crc32() {
        let policy = HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };

        // 1. Bluetooth 0x02 Section wall -> stripped to 0x05 + valid CRC-32
        let mut pkt = sample_bt_report();
        let orig = pkt;
        assert_eq!(
            classify_dualsense_report(&pkt),
            Some(DualSenseTransport::Bluetooth)
        );
        let outcome =
            apply_dualsense_policy_detailed(&mut pkt, DualSenseTransport::Bluetooth, policy);
        assert!(outcome.modified && outcome.plateau_filtered);
        assert_ne!(pkt[2] & FLAG0_RIGHT_TRIGGER_ENABLE, 0);
        assert_eq!(pkt[12], TRIGGER_MODE_OFF);
        assert_eq!(&pkt[13..23], &[0u8; 10]);
        assert_eq!(&pkt[23..34], &orig[23..34]);
        assert_eq!(pkt[4], orig[4]);
        assert_eq!(pkt[5], orig[5]);
        assert_ne!(&pkt[74..78], &orig[74..78]);
        let expected_crc = dualsense_bt_crc32(&pkt[..DS_BT_CRC_OFFSET]);
        assert_eq!(&pkt[74..78], &expected_crc.to_le_bytes());
        assert_eq!(
            classify_dualsense_report(&pkt),
            Some(DualSenseTransport::Bluetooth)
        );

        // 2. Bluetooth steep 0x21 plateau wall -> rewritten to smooth uniform 0x21 + valid CRC-32
        let wall_params = encode_feedback_0x21_zones([0, 0, 0, 5, 6, 6, 6, 6, 6, 6]);
        let mut bt_wall = bt_report_with_r2(TRIGGER_MODE_FEEDBACK, wall_params);
        let bt_wall_orig = bt_wall;
        let outcome2 =
            apply_dualsense_policy_detailed(&mut bt_wall, DualSenseTransport::Bluetooth, policy);
        assert!(outcome2.modified && outcome2.plateau_filtered);
        assert_eq!(bt_wall[12], TRIGGER_MODE_FEEDBACK);
        assert_eq!(&bt_wall[13..23], &GENTLE_FEEDBACK_0X21_PARAMS);
        assert_ne!(&bt_wall[74..78], &bt_wall_orig[74..78]);
        let expected_crc2 = dualsense_bt_crc32(&bt_wall[..DS_BT_CRC_OFFSET]);
        assert_eq!(&bt_wall[74..78], &expected_crc2.to_le_bytes());
        assert_eq!(
            classify_dualsense_report(&bt_wall),
            Some(DualSenseTransport::Bluetooth)
        );

        // 3. Bluetooth 0x26 Vibration -> untouched, CRC unchanged
        let mut bt_vib = bt_report_with_r2(TRIGGER_MODE_VIBRATION, [0x01, 0x0F, 0x40, 0x20, 0, 0, 0, 0, 0, 0]);
        let bt_vib_orig = bt_vib;
        let outcome3 =
            apply_dualsense_policy_detailed(&mut bt_vib, DualSenseTransport::Bluetooth, policy);
        assert!(!outcome3.modified && !outcome3.plateau_filtered);
        assert_eq!(bt_vib, bt_vib_orig);
    }

    #[test]
    fn haptics_scaling_full_reduced_and_off() {
        // Reduced (50%) on USB
        let mut usb = sample_usb_report();
        let policy_reduced = HidPolicy {
            is_driving: false,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Reduced,
            driving_feel: DrivingFeel::NONE,
        };
        assert!(apply_dualsense_policy(
            &mut usb,
            DualSenseTransport::Usb,
            policy_reduced
        ));
        assert_eq!(usb[3], 90); // 180 / 2
        assert_eq!(usb[4], 60); // 120 / 2

        // Off on Bluetooth (also recomputes valid CRC-32!)
        let mut bt = sample_bt_report();
        let policy_off = HidPolicy {
            is_driving: false,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NativeOn,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Off,
            driving_feel: DrivingFeel::NONE,
        };
        assert!(apply_dualsense_policy(
            &mut bt,
            DualSenseTransport::Bluetooth,
            policy_off
        ));
        assert_eq!(bt[4], 0);
        assert_eq!(bt[5], 0);
        let expected_crc = dualsense_bt_crc32(&bt[..DS_BT_CRC_OFFSET]);
        assert_eq!(&bt[74..78], &expected_crc.to_le_bytes());
    }

    #[test]
    fn non_dualsense_packets_and_bad_bt_crc_pass_through() {
        // Wrong length
        assert_eq!(classify_dualsense_report(&[0x02; 32]), None);
        assert_eq!(classify_dualsense_report(&[0x31; 64]), None);
        // Wrong report ID
        assert_eq!(classify_dualsense_report(&[0x01; 48]), None);
        assert_eq!(classify_dualsense_report(&[0x05; 78]), None);
        // 78-byte 0x31 packet with corrupted CRC-32 is rejected
        let mut bad_bt = sample_bt_report();
        bad_bt[74] ^= 0x01;
        assert_eq!(classify_dualsense_report(&bad_bt), None);
    }

    #[test]
    fn on_foot_weapon_triggers_off_disables_both_r2_and_l2() {
        let mut pkt = sample_usb_report();
        let policy = HidPolicy {
            is_driving: false,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NativeOn,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: false,
            haptics_mode: HapticsMode::Full,
            driving_feel: DrivingFeel::NONE,
        };
        assert!(apply_dualsense_policy(&mut pkt, DualSenseTransport::Usb, policy));
        assert_eq!(pkt[11], TRIGGER_MODE_OFF);
        assert_eq!(&pkt[12..22], &[0u8; 10]);
        assert_eq!(pkt[22], TRIGGER_MODE_OFF);
        assert_eq!(&pkt[23..33], &[0u8; 10]);
    }

    #[test]
    fn r2_signature_pack_unpack_round_trip() {
        let p1 = [0x80, 0x00, 0x00, 0x00, 0xE0, 0x11, 0x22, 0x33, 0x44, 0x55];
        let (hi, lo) = pack_r2_signature(true, TRIGGER_MODE_FEEDBACK, p1);
        assert_ne!(hi & R2_SIG_VALID_BIT, 0);
        assert_eq!(
            unpack_r2_signature(hi, lo),
            R2Signature {
                driving: true,
                mode: TRIGGER_MODE_FEEDBACK,
                params: p1,
            }
        );

        let p2 = [0xFF, 0x03, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];
        let (hi2, lo2) = pack_r2_signature(false, TRIGGER_MODE_FEEDBACK, p2);
        assert_eq!(
            unpack_r2_signature(hi2, lo2),
            R2Signature {
                driving: false,
                mode: TRIGGER_MODE_FEEDBACK,
                params: p2,
            }
        );
    }

    // --- Driving feel during scripted drives / street races (bobinson, 2026-12-11) ---

    fn race_policy(feel: DrivingFeel) -> HidPolicy {
        HidPolicy {
            is_driving: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            driving_feel: feel,
        }
    }

    const ACTIVE: DrivingFeel = DrivingFeel {
        active: true,
        r2: [0; TRIGGER_EFFECT_LEN],
        l2: [0; TRIGGER_EFFECT_LEN],
    };

    /// What the game sends for the whole race: both triggers `0x05` Off (as in the tester's log).
    fn usb_both_off() -> [u8; DS_USB_REPORT_LEN] {
        let mut r = usb_report_with_r2(TRIGGER_MODE_OFF, [0; 10]);
        r[22..33].copy_from_slice(&[TRIGGER_MODE_OFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        r
    }

    #[test]
    fn race_off_is_replaced_by_default_pedal_while_driving() {
        let mut r = usb_both_off();
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert!(out.modified && out.feel_restored);
        assert_eq!(&r[11..22], &DEFAULT_PEDAL_EFFECT);
        assert_eq!(&r[22..33], &DEFAULT_PEDAL_EFFECT);
        // Mode 0x00 (unset effect) counts as Off too.
        let mut r = usb_report_with_r2(0x00, [0; 10]);
        apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert_eq!(&r[11..22], &DEFAULT_PEDAL_EFFECT);
    }

    #[test]
    fn race_off_is_replaced_by_the_remembered_feel_of_this_drive() {
        let r2 = [TRIGGER_MODE_FEEDBACK, 0xFF, 0x03, 0x49, 0x92, 0x24, 0x09, 0, 0, 0, 0];
        let l2 = [TRIGGER_MODE_CONTINUOUS, 0x00, 0x30, 0, 0, 0, 0, 0, 0, 0, 0];
        let feel = DrivingFeel { active: true, r2, l2 };
        let mut r = usb_both_off();
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(feel));
        assert!(out.feel_restored);
        assert_eq!(&r[11..22], &r2);
        assert_eq!(&r[22..33], &l2);
    }

    #[test]
    fn race_off_on_bluetooth_gets_a_valid_crc() {
        let mut r = bt_report_with_r2(TRIGGER_MODE_OFF, [0; 10]);
        r[23..34].copy_from_slice(&[TRIGGER_MODE_OFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let crc = dualsense_bt_crc32(&r[..DS_BT_CRC_OFFSET]);
        r[DS_BT_CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Bluetooth, race_policy(ACTIVE));
        assert!(out.feel_restored);
        assert_eq!(&r[12..23], &DEFAULT_PEDAL_EFFECT);
        assert_eq!(&r[23..34], &DEFAULT_PEDAL_EFFECT);
        assert_eq!(classify_dualsense_report(&r), Some(DualSenseTransport::Bluetooth));
    }

    #[test]
    fn game_pedal_effects_pass_through_and_are_remembered() {
        // The game's normal driving pedal from the tester's log: 0x21 [FF 03 00 ...].
        let mut r = usb_report_with_r2(TRIGGER_MODE_FEEDBACK, GENTLE_FEEDBACK_0X21_PARAMS);
        let before = r;
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert!(!out.modified && !out.feel_restored);
        assert_eq!(r, before);
        assert_eq!(out.remember_r2, Some(DEFAULT_PEDAL_EFFECT));
        assert_eq!(out.remember_l2.map(|e| e[0]), Some(TRIGGER_MODE_CONTINUOUS));
        // Vibrations are passed through but not remembered as the pedal feel.
        let mut r = usb_report_with_r2(TRIGGER_MODE_VIBRATION, [0xFF, 0x03, 1, 2, 3, 4, 0, 0, 0x20, 0]);
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert_eq!(r[11], TRIGGER_MODE_VIBRATION);
        assert_eq!(out.remember_r2, None);
    }

    #[test]
    fn stripped_plateau_wall_keeps_the_feel_instead_of_off_while_driving() {
        let mut r = usb_report_with_r2(TRIGGER_MODE_SECTION, [0x40, 0x80, 0xFF, 0, 0, 0, 0, 0, 0, 0]);
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert!(out.plateau_filtered && out.feel_restored);
        assert_eq!(&r[11..22], &DEFAULT_PEDAL_EFFECT);
    }

    #[test]
    fn off_passes_when_not_driving_paused_or_other_modes() {
        // Paused / on foot / feel not active: the game's Off goes through.
        let mut r = usb_both_off();
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(DrivingFeel::NONE));
        assert!(!out.modified);
        assert_eq!(r[11], TRIGGER_MODE_OFF);
        let mut on_foot = race_policy(ACTIVE);
        on_foot.is_driving = false;
        let mut r = usb_both_off();
        assert!(!apply_dualsense_policy(&mut r, DualSenseTransport::Usb, on_foot));
        // "Off (All R2 Driving Effects Off)" keeps R2 off; "On (Native)" changes nothing.
        let mut all_off = race_policy(ACTIVE);
        all_off.r2_speed_limiter_driving = R2SpeedLimiterMode::AllDrivingOff;
        let mut r = usb_both_off();
        apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, all_off);
        assert_eq!(r[11], TRIGGER_MODE_OFF);
        assert_eq!(r[22], TRIGGER_MODE_OFF);
        let mut native = race_policy(ACTIVE);
        native.r2_speed_limiter_driving = R2SpeedLimiterMode::NativeOn;
        let mut r = usb_both_off();
        assert!(!apply_dualsense_policy(&mut r, DualSenseTransport::Usb, native));
        // L2 brake resistance switched off still means L2 off.
        let mut no_l2 = race_policy(ACTIVE);
        no_l2.l2_brake_resistance = false;
        let mut r = usb_both_off();
        apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, no_l2);
        assert_eq!(&r[11..22], &DEFAULT_PEDAL_EFFECT);
        assert_eq!(r[22], TRIGGER_MODE_OFF);
    }

    #[test]
    fn reports_that_dont_set_a_trigger_leave_it_alone() {
        let mut r = usb_both_off();
        r[1] &= !(FLAG0_RIGHT_TRIGGER_ENABLE | FLAG0_LEFT_TRIGGER_ENABLE);
        let out = apply_dualsense_policy_detailed(&mut r, DualSenseTransport::Usb, race_policy(ACTIVE));
        assert!(!out.modified && !out.feel_restored);
        assert_eq!(r[11], TRIGGER_MODE_OFF);
    }

    #[test]
    fn drive_tracker_follows_driver_seat_pause_and_new_drives() {
        let mut t = DriveTracker::default();
        // On foot.
        assert_eq!(t.step(0, 100), DriveStep { feel_active: false, new_drive: false });
        // Gets in car A at the wheel: a new drive, feel active.
        assert_eq!(t.step(0xA000, 133), DriveStep { feel_active: true, new_drive: true });
        // Race in car A: timer runs, feel stays active, same drive.
        for i in 0..100u32 {
            let s = t.step(0xA000, 166 + i * 33);
            assert!(s.feel_active && !s.new_drive);
        }
        // Pause menu: the timer stands still; after a few ticks the game's Off is let through.
        let frozen = 166 + 99 * 33;
        assert!(t.step(0xA000, frozen).feel_active);
        assert!(t.step(0xA000, frozen).feel_active);
        assert!(!t.step(0xA000, frozen).feel_active);
        // Unpaused: active again, still the same drive.
        assert_eq!(t.step(0xA000, frozen + 33), DriveStep { feel_active: true, new_drive: false });
        // Out of the car, then into car B: a new drive (the remembered feel is reset).
        assert!(!t.step(0, frozen + 66).feel_active);
        assert_eq!(t.step(0xB000, frozen + 99), DriveStep { feel_active: true, new_drive: true });
        // Back into the same car after leaving it also starts a new drive.
        t.step(0, frozen + 132);
        assert!(t.step(0xB000, frozen + 165).new_drive);
    }

    #[test]
    fn effect_slot_round_trips_all_eleven_bytes() {
        let slot = EffectSlot::new();
        assert_eq!(slot.load(), [0; TRIGGER_EFFECT_LEN]);
        let e = [0x21, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        slot.store(e);
        assert_eq!(slot.load(), e);
        slot.store([0; TRIGGER_EFFECT_LEN]);
        assert_eq!(slot.load(), [0; TRIGGER_EFFECT_LEN]);
    }
}
