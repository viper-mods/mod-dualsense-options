//! The mod's settings: one set for both features, kept in the `[mod]` section of the mod's config
//! (`mods\viper-dualsense-options\settings.toml` once saved, which a player may also edit):
//!
//! ```toml
//! [mod]
//! migrated = "0.3.0"                       # settings carried over from the older mods (once)
//! [mod.triggers]
//! enabled = true                           # adaptive triggers & rumble
//! r2_speed_limiter_driving = "no_plateau"  # no_plateau | all_off | on
//! l2_brake_resistance = true
//! keep_feel_in_races = false               # opt-in: costs the R2 road feel
//! weapon_triggers_on_foot = true
//! haptics_mode = "full"                    # full | reduced | off
//! [mod.prompts]
//! enabled = true                           # PlayStation button prompts
//! style = "ps5"                            # ps5 | ps4
//! ```
//!
//! Older versions kept their settings elsewhere; [`legacy_triggers`] and [`legacy_prompts`] read
//! those so the first start of this version carries them over.

use alloc::string::String;

use crate::prompt_art::PsStyle;
use crate::triggers::{HapticsMode, R2SpeedLimiterMode};

const KEY_TRIGGERS_ENABLED: &str = "triggers.enabled";
const KEY_R2_SPEED_LIMITER: &str = "triggers.r2_speed_limiter_driving";
const KEY_L2_BRAKE_RESISTANCE: &str = "triggers.l2_brake_resistance";
const KEY_KEEP_FEEL_IN_RACES: &str = "triggers.keep_feel_in_races";
const KEY_WEAPON_TRIGGERS_ON_FOOT: &str = "triggers.weapon_triggers_on_foot";
const KEY_HAPTICS_MODE: &str = "triggers.haptics_mode";
const KEY_PROMPTS_ENABLED: &str = "prompts.enabled";
const KEY_PROMPT_STYLE: &str = "prompts.style";
/// Set once the older mods' settings were carried over.
pub const KEY_MIGRATED: &str = "migrated";

/// DualSense Options up to v0.2.3 kept these in its key-value store (`store.txt`).
const LEGACY_R2_SPEED_LIMITER: &str = "r2_speed_limiter_driving";
const LEGACY_L2_BRAKE_RESISTANCE: &str = "l2_brake_resistance";
const LEGACY_WEAPON_TRIGGERS_ON_FOOT: &str = "weapon_triggers_on_foot";
const LEGACY_HAPTICS_MODE: &str = "haptics_mode";

/// The package (mod folder) of the PlayStation Button Prompts mod this one replaces.
pub const LEGACY_PROMPTS_PACKAGE: &str = "viper-ps-button-prompts";
/// Its saved settings file there (`[mod] enabled`, `[mod] style`).
pub const LEGACY_PROMPTS_FILE: &str = "settings.toml";

/// `true/false`, `yes/no`, `on/off`, `1/0` (any case).
pub fn parse_bool(s: &str) -> Option<bool> {
    let t = s.trim().trim_matches('"');
    if ["true", "yes", "on", "1"].iter().any(|w| t.eq_ignore_ascii_case(w)) {
        Some(true)
    } else if ["false", "no", "off", "0"].iter().any(|w| t.eq_ignore_ascii_case(w)) {
        Some(false)
    } else {
        None
    }
}

/// Somewhere settings are read from: the mod's config while it registers, its live settings, or
/// the old key-value store.
pub trait KvRead {
    fn get_str(&self, key: &str) -> Option<String>;
    fn get_bool(&self, key: &str) -> Option<bool> {
        self.get_str(key).as_deref().and_then(parse_bool)
    }
}

/// Somewhere settings are written to.
pub trait KvWrite {
    fn set_str(&mut self, key: &str, value: &str);
}

impl KvRead for viper::Mod {
    fn get_str(&self, key: &str) -> Option<String> {
        self.setting(key).map(String::from)
    }
}

impl KvRead for viper::Settings<'_> {
    fn get_str(&self, key: &str) -> Option<String> {
        self.get(key)
    }
}

impl KvWrite for viper::Settings<'_> {
    fn set_str(&mut self, key: &str, value: &str) {
        let _ = self.set(key, value);
    }
}

impl KvRead for viper::Store<'_> {
    fn get_str(&self, key: &str) -> Option<String> {
        self.get(key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Adaptive triggers & rumble on at all (off: the HID reports pass through unchanged).
    pub triggers_enabled: bool,
    /// How R2 adaptive trigger effects are filtered while driving.
    pub r2_speed_limiter_driving: R2SpeedLimiterMode,
    /// `true` (default): keeps the game's L2 brake resistance while driving.
    pub l2_brake_resistance: bool,
    /// `false` (default): the game's trigger effects while driving pass as they are, its short
    /// "Off"s included, which are part of the R2 road feel. `true`: a trigger the game keeps Off
    /// for a while (street races, scripted drives) gets the gentle pedal.
    pub keep_feel_in_races: bool,
    /// `true` (default): keeps the game's R2/L2 weapon trigger effects on foot.
    pub weapon_triggers_on_foot: bool,
    /// DualSense HID rumble motors and XInput vibration.
    pub haptics_mode: HapticsMode,
    /// PlayStation button prompts on at all (off: the game's Xbox prompts).
    pub prompts_enabled: bool,
    /// PS5 monochrome or PS4 coloured face buttons.
    pub prompt_style: PsStyle,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            triggers_enabled: true,
            r2_speed_limiter_driving: R2SpeedLimiterMode::NoPlateauKeepFeel,
            l2_brake_resistance: true,
            keep_feel_in_races: false,
            weapon_triggers_on_foot: true,
            haptics_mode: HapticsMode::Full,
            prompts_enabled: true,
            prompt_style: PsStyle::Ps5,
        }
    }
}

/// The trigger settings as an older version stored them, if it stored any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyTriggers {
    pub r2_speed_limiter_driving: R2SpeedLimiterMode,
    pub l2_brake_resistance: bool,
    pub weapon_triggers_on_foot: bool,
    pub haptics_mode: HapticsMode,
}

/// Reads an R2 mode as v0.2.x stored it (`no_plateau | all_off | on`, or a v0.2.0 boolean).
fn r2_mode(kv: &impl KvRead, key: &str) -> Option<R2SpeedLimiterMode> {
    let v = kv.get_str(key)?;
    let v = v.trim().trim_matches('"');
    Some(match v {
        "no_plateau" | "all_off" | "on" => R2SpeedLimiterMode::from_key_str(v),
        // v0.2.0 stored a boolean: true kept the game's effects.
        _ => match parse_bool(v) {
            Some(true) => R2SpeedLimiterMode::NativeOn,
            _ => R2SpeedLimiterMode::NoPlateauKeepFeel,
        },
    })
}

fn haptics(kv: &impl KvRead, key: &str) -> Option<HapticsMode> {
    kv.get_str(key).map(|v| HapticsMode::from_key_str(v.trim().trim_matches('"')))
}

impl Settings {
    pub fn load_from(kv: &impl KvRead) -> Self {
        let d = Self::default();
        Self {
            triggers_enabled: kv.get_bool(KEY_TRIGGERS_ENABLED).unwrap_or(d.triggers_enabled),
            r2_speed_limiter_driving: r2_mode(kv, KEY_R2_SPEED_LIMITER).unwrap_or(d.r2_speed_limiter_driving),
            l2_brake_resistance: kv.get_bool(KEY_L2_BRAKE_RESISTANCE).unwrap_or(d.l2_brake_resistance),
            keep_feel_in_races: kv.get_bool(KEY_KEEP_FEEL_IN_RACES).unwrap_or(d.keep_feel_in_races),
            weapon_triggers_on_foot: kv.get_bool(KEY_WEAPON_TRIGGERS_ON_FOOT).unwrap_or(d.weapon_triggers_on_foot),
            haptics_mode: haptics(kv, KEY_HAPTICS_MODE).unwrap_or(d.haptics_mode),
            prompts_enabled: kv.get_bool(KEY_PROMPTS_ENABLED).unwrap_or(d.prompts_enabled),
            prompt_style: kv.get_str(KEY_PROMPT_STYLE).map(|v| PsStyle::parse(v.trim_matches('"'))).unwrap_or(d.prompt_style),
        }
    }

    pub fn save_to(&self, kv: &mut impl KvWrite) {
        let b = |v: bool| if v { "true" } else { "false" };
        kv.set_str(KEY_TRIGGERS_ENABLED, b(self.triggers_enabled));
        kv.set_str(KEY_R2_SPEED_LIMITER, self.r2_speed_limiter_driving.key_str());
        kv.set_str(KEY_L2_BRAKE_RESISTANCE, b(self.l2_brake_resistance));
        kv.set_str(KEY_KEEP_FEEL_IN_RACES, b(self.keep_feel_in_races));
        kv.set_str(KEY_WEAPON_TRIGGERS_ON_FOOT, b(self.weapon_triggers_on_foot));
        kv.set_str(KEY_HAPTICS_MODE, self.haptics_mode.key_str());
        kv.set_str(KEY_PROMPTS_ENABLED, b(self.prompts_enabled));
        kv.set_str(KEY_PROMPT_STYLE, self.prompt_style.as_str());
    }

    /// Writes the settings to the mod's `settings.toml`.
    pub fn save(&self, g: &viper::Game<'_>) {
        let mut s = g.settings();
        self.save_to(&mut s);
        let _ = s.save();
    }

    /// The trigger part back to its defaults (the feature switch and the prompts stay).
    pub fn reset_triggers(&mut self) {
        let d = Self::default();
        self.r2_speed_limiter_driving = d.r2_speed_limiter_driving;
        self.l2_brake_resistance = d.l2_brake_resistance;
        self.keep_feel_in_races = d.keep_feel_in_races;
        self.weapon_triggers_on_foot = d.weapon_triggers_on_foot;
        self.haptics_mode = d.haptics_mode;
    }

    pub fn apply_legacy_triggers(&mut self, t: LegacyTriggers) {
        self.r2_speed_limiter_driving = t.r2_speed_limiter_driving;
        self.l2_brake_resistance = t.l2_brake_resistance;
        self.weapon_triggers_on_foot = t.weapon_triggers_on_foot;
        self.haptics_mode = t.haptics_mode;
    }

    pub fn apply_legacy_prompts(&mut self, p: LegacyPrompts) {
        if let Some(on) = p.enabled {
            self.prompts_enabled = on;
        }
        if let Some(style) = p.style {
            self.prompt_style = style;
        }
    }
}

/// DualSense Options v0.2.x settings from its key-value store; `None` if it never saved any.
pub fn legacy_triggers(kv: &impl KvRead) -> Option<LegacyTriggers> {
    let keys = [LEGACY_R2_SPEED_LIMITER, LEGACY_L2_BRAKE_RESISTANCE, LEGACY_WEAPON_TRIGGERS_ON_FOOT, LEGACY_HAPTICS_MODE];
    if !keys.iter().any(|k| kv.get_str(k).is_some()) {
        return None;
    }
    let d = Settings::default();
    Some(LegacyTriggers {
        r2_speed_limiter_driving: r2_mode(kv, LEGACY_R2_SPEED_LIMITER).unwrap_or(d.r2_speed_limiter_driving),
        l2_brake_resistance: kv.get_bool(LEGACY_L2_BRAKE_RESISTANCE).unwrap_or(d.l2_brake_resistance),
        weapon_triggers_on_foot: kv.get_bool(LEGACY_WEAPON_TRIGGERS_ON_FOOT).unwrap_or(d.weapon_triggers_on_foot),
        haptics_mode: haptics(kv, LEGACY_HAPTICS_MODE).unwrap_or(d.haptics_mode),
    })
}

/// What PlayStation Button Prompts v0.1.x saved (`[mod] enabled` and `[mod] style`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LegacyPrompts {
    pub enabled: Option<bool>,
    pub style: Option<PsStyle>,
}

/// Parses that mod's `settings.toml`: `key = value` lines in its `[mod]` section.
pub fn legacy_prompts(toml: &str) -> LegacyPrompts {
    let mut out = LegacyPrompts::default();
    let mut in_mod = false;
    for line in toml.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            in_mod = line == "[mod]";
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if !in_mod {
            continue;
        }
        let v = v.trim().trim_matches('"').trim_matches('\'');
        match k.trim().to_ascii_lowercase().as_str() {
            "enabled" => out.enabled = parse_bool(v),
            "style" => out.style = Some(PsStyle::parse(v)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryKv(BTreeMap<String, String>);

    impl KvRead for MemoryKv {
        fn get_str(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
    }

    impl KvWrite for MemoryKv {
        fn set_str(&mut self, key: &str, value: &str) {
            self.0.insert(String::from(key), String::from(value));
        }
    }

    #[test]
    fn settings_round_trip() {
        let mut kv = MemoryKv::default();
        assert_eq!(Settings::load_from(&kv), Settings::default());
        let custom = Settings {
            triggers_enabled: false,
            r2_speed_limiter_driving: R2SpeedLimiterMode::AllDrivingOff,
            l2_brake_resistance: false,
            keep_feel_in_races: true,
            weapon_triggers_on_foot: false,
            haptics_mode: HapticsMode::Reduced,
            prompts_enabled: false,
            prompt_style: PsStyle::Ps4,
        };
        custom.save_to(&mut kv);
        assert_eq!(Settings::load_from(&kv), custom);
        let mut reset = custom;
        reset.reset_triggers();
        assert_eq!(reset.r2_speed_limiter_driving, R2SpeedLimiterMode::NoPlateauKeepFeel);
        assert!(!reset.keep_feel_in_races);
        assert!(!reset.triggers_enabled && !reset.prompts_enabled);
    }

    #[test]
    fn legacy_store_settings_carry_over() {
        let mut kv = MemoryKv::default();
        assert_eq!(legacy_triggers(&kv), None);
        kv.set_str("r2_speed_limiter_driving", "all_off");
        kv.set_str("l2_brake_resistance", "false");
        kv.set_str("haptics_mode", "off");
        let t = legacy_triggers(&kv).unwrap();
        assert_eq!(t.r2_speed_limiter_driving, R2SpeedLimiterMode::AllDrivingOff);
        assert!(!t.l2_brake_resistance);
        assert!(t.weapon_triggers_on_foot);
        assert_eq!(t.haptics_mode, HapticsMode::Off);

        // v0.2.0 stored the R2 setting as a boolean.
        let mut old = MemoryKv::default();
        old.set_str("r2_speed_limiter_driving", "true");
        assert_eq!(legacy_triggers(&old).unwrap().r2_speed_limiter_driving, R2SpeedLimiterMode::NativeOn);
        old.set_str("r2_speed_limiter_driving", "false");
        assert_eq!(legacy_triggers(&old).unwrap().r2_speed_limiter_driving, R2SpeedLimiterMode::NoPlateauKeepFeel);
    }

    #[test]
    fn legacy_prompt_settings_carry_over() {
        let file = "# Saved by the mod; read on the next start on top of the other settings. Edit freely.\n\
                    [mod]\nenabled = \"false\"\nstyle = \"ps4\"\n\n[keys]\ntoggle = \"F9\"\n";
        let p = legacy_prompts(file);
        assert_eq!(p, LegacyPrompts { enabled: Some(false), style: Some(PsStyle::Ps4) });
        let mut s = Settings::default();
        s.apply_legacy_prompts(p);
        assert!(!s.prompts_enabled);
        assert_eq!(s.prompt_style, PsStyle::Ps4);

        assert_eq!(legacy_prompts("[mod]\nstyle = ps5\n"), LegacyPrompts { enabled: None, style: Some(PsStyle::Ps5) });
        assert_eq!(legacy_prompts("[other]\nenabled = false\n"), LegacyPrompts::default());
    }
}
