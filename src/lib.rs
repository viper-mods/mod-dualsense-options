//! PlayStation Controller (`viper_dualsense_options`) for GTA VI (VIper): everything for playing
//! with a PS5 DualSense or PS4 DualShock, in one mod with one menu.
//!
//! - **Adaptive Triggers & Rumble** ([`triggers`]): removes the R2 speed-limiter wall while
//!   driving (keeping the pedal weight and engine vibration), and switches L2 brake resistance,
//!   on-foot weapon triggers and rumble.
//! - **Button Prompts** ([`prompts`]): PlayStation button icons instead of the Xbox ones, in PS5
//!   monochrome or PS4 colour style.
//!
//! Each part has its own switch, so a player who wants only one of them turns the other off.
//! Settings live in the mod's config ([`settings`]); the first start carries over what DualSense
//! Options (v0.2.x) and PlayStation Button Prompts (v0.1.x) had saved.

#![no_std]

extern crate alloc;

// Host builds (the unit tests) stub out the Windows hooks, which leaves their helpers unused there.
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
mod detour;
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
mod prompt_art;
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
mod prompts;
mod settings;
#[cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]
mod triggers;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use core::cell::RefCell;

use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::{Flow, Game, Mod, Result, TaskId};

use settings::Settings;
use triggers::{HapticsMode, HookState};

viper::register!(register);

pub const MOD_VERSION: &str = env!("CARGO_PKG_VERSION");
const TICK_MS: u64 = 16; // ~60 Hz driving-state & XInput haptics tick

const PAGE_MAIN: u32 = 1;
const PAGE_TRIGGERS: u32 = 2;
const PAGE_PROMPTS: u32 = 3;

struct State {
    cfg: Settings,
    hooks: HookState,
    tick_task: Option<TaskId>,
    /// No `migrated` mark in the config yet: carry the older mods' settings over at start.
    needs_migration: bool,
}

type Shared = Rc<RefCell<State>>;

/// Hands the settings to both features, installs the HID hooks if the trigger part was just
/// switched on, and (with `save`) writes them to the mod's config.
fn apply(g: &Game<'_>, st: &mut State, save: bool) {
    triggers::publish_settings_atomics(&st.cfg);
    prompts::set_enabled(st.cfg.prompts_enabled);
    prompts::set_style(st.cfg.prompt_style);
    if st.cfg.triggers_enabled {
        st.hooks.install();
    }
    st.hooks.diag_dirty = true;
    if save {
        st.cfg.save(g);
    }
}

/// First start of this version: takes over DualSense Options' and PlayStation Button Prompts'
/// saved settings. Returns what was carried over, for the player's notice.
fn migrate(g: &Game<'_>, cfg: &mut Settings) -> Option<String> {
    let mut from = vec![];
    if let Some(t) = settings::legacy_triggers(&g.store()) {
        cfg.apply_legacy_triggers(t);
        from.push("DualSense Options");
    }
    if let Ok(text) = g.read_other_mod_text(settings::LEGACY_PROMPTS_PACKAGE, settings::LEGACY_PROMPTS_FILE) {
        let p = settings::legacy_prompts(&text);
        if p != settings::LegacyPrompts::default() {
            cfg.apply_legacy_prompts(p);
            from.push("PlayStation Button Prompts");
        }
    }
    let _ = g.settings().set(settings::KEY_MIGRATED, MOD_VERSION);
    viper::log!("dualsense: settings carried over from {}", if from.is_empty() { String::from("nothing (fresh install)") } else { from.join(" and ") });
    (!from.is_empty()).then(|| from.join(" and "))
}

// ---------------------------------------------------------------------------
// Menu: one page per part, opened from the main page
// ---------------------------------------------------------------------------

struct ControllerMenu {
    state: Shared,
}

fn on_off(on: bool) -> &'static str {
    if on {
        "On"
    } else {
        "Off"
    }
}

fn prompts_detail(cfg: &Settings) -> String {
    if cfg.prompts_enabled {
        String::from(cfg.prompt_style.label())
    } else {
        String::from("Off (Xbox prompts)")
    }
}

impl ControllerMenu {
    fn build(&self, page: u32) -> Page {
        let st = self.state.borrow();
        let cfg = &st.cfg;
        match page {
            PAGE_TRIGGERS => {
                let r2_desc = match cfg.r2_speed_limiter_driving {
                    triggers::R2SpeedLimiterMode::NoPlateauKeepFeel => {
                        "Default: Softens/strips speed-limiter plateau walls (0x02/0x22/0x25, mid-travel 0x01, steep 0x21 & 0x27) while keeping gentle R2 throttle weight & vibrations (0x06/0x26) intact."
                    }
                    triggers::R2SpeedLimiterMode::AllDrivingOff => {
                        "Sets R2 completely OFF (mode=0x05) while driving for zero R2 motor activity."
                    }
                    triggers::R2SpeedLimiterMode::NativeOn => {
                        "Passes all native game R2 adaptive trigger driving effects through untouched."
                    }
                };
                let rows = vec![
                    Row::toggle("Adaptive Triggers & Rumble", cfg.triggers_enabled).description(
                        "Master switch for this part. Off: the controller gets the game's trigger effects and rumble unchanged.",
                    ),
                    Row::action("R2 Speed Limiter (Driving)")
                        .detail(cfg.r2_speed_limiter_driving.label())
                        .description(r2_desc),
                    Row::toggle("L2 Brake Trigger Resistance", cfg.l2_brake_resistance)
                        .description("Keep or disable physical L2 adaptive brake trigger resistance while driving."),
                    Row::toggle("Keep Trigger Feel in Races", cfg.keep_feel_in_races)
                        .description("Off (default): the game's road feel on R2 (pot holes, curbs) comes through untouched. On: when the game keeps the triggers off for 2 s while you drive (street races, scripted drives), they get a light pedal instead; this can flatten some road feel."),
                    Row::toggle("Weapon Adaptive Triggers (On Foot)", cfg.weapon_triggers_on_foot)
                        .description("Keep or disable physical R2/L2 adaptive trigger effects while on foot (weapons)."),
                    Row::action("Haptics / Rumble")
                        .detail(cfg.haptics_mode.label())
                        .description("Scales DualSense rumble motors and XInput vibration: Full, Reduced (50%), or Off."),
                    Row::action("HID Hook")
                        .detail(triggers::format_hid_hook_row(&st.hooks))
                        .description(triggers::format_hook_detail(&st.hooks)),
                    Row::action("Last R2 Driving")
                        .detail(triggers::format_last_r2_driving_row())
                        .description("Last raw DualSense R2 mode & all 10 param bytes received while driving (before filtering). Press Enter to refresh."),
                    Row::action("Reset Trigger Settings")
                        .description("Restore the trigger and rumble settings to their defaults."),
                ];
                Page::new(PAGE_TRIGGERS, "Triggers & Rumble", rows)
            }
            PAGE_PROMPTS => {
                let note = if cfg.prompts_enabled && !prompts::is_installed() {
                    "Restart the game to load the PlayStation icons (they load while the game starts)."
                } else {
                    "Replaces Xbox A/B/X/Y, LB/LT/RB/RT, LS/RS, View & Menu prompts. Keyboard & mouse keycap prompts from a K&M mod still show while you use the keyboard."
                };
                let rows = vec![
                    Row::toggle("PlayStation Button Prompts", cfg.prompts_enabled).description(note),
                    Row::action("Icon Style")
                        .detail(cfg.prompt_style.label())
                        .description("Switch between PS5 DualSense monochrome and PS4 classic colored face buttons."),
                ];
                Page::new(PAGE_PROMPTS, "Button Prompts", rows)
            }
            _ => {
                let rows = vec![
                    Row::submenu("Adaptive Triggers & Rumble")
                        .detail(on_off(cfg.triggers_enabled))
                        .description("R2 speed-limiter wall while driving, L2 brake resistance, on-foot weapon triggers, rumble, diagnostics."),
                    Row::submenu("Button Prompts")
                        .detail(prompts_detail(cfg))
                        .description("PlayStation button icons instead of the Xbox ones, PS5 or PS4 style."),
                ];
                Page::new(PAGE_MAIN, format!("PlayStation Controller v{MOD_VERSION}"), rows)
            }
        }
    }

    /// Rebuilds the page on screen, keeping its selection.
    fn refresh(&self, menu: &mut Menu) {
        let Some(id) = menu.page().map(|p| p.id) else { return };
        let page = self.build(id);
        if let Some(cur) = menu.page_mut() {
            cur.title = page.title;
            cur.set_rows(page.rows);
        }
    }

    fn change(&self, g: &Game<'_>, f: impl FnOnce(&mut Settings) -> String) -> String {
        let mut st = self.state.borrow_mut();
        let msg = f(&mut st.cfg);
        apply(g, &mut st, true);
        msg
    }
}

impl MenuHandler for ControllerMenu {
    fn open(&mut self, _g: &Game<'_>) -> Result<Page> {
        Ok(self.build(PAGE_MAIN))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let notice = match event {
            Event::Selected { page: PAGE_MAIN, row: 0 } => {
                menu.push(self.build(PAGE_TRIGGERS));
                return Ok(());
            }
            Event::Selected { page: PAGE_MAIN, row: 1 } => {
                menu.push(self.build(PAGE_PROMPTS));
                return Ok(());
            }
            Event::Toggled { page: PAGE_TRIGGERS, row, on } => match row {
                0 => self.change(g, |c| {
                    c.triggers_enabled = on;
                    format!("Adaptive Triggers & Rumble: {}", on_off(on))
                }),
                2 => self.change(g, |c| {
                    c.l2_brake_resistance = on;
                    format!("L2 Brake Trigger Resistance: {}", on_off(on))
                }),
                3 => self.change(g, |c| {
                    c.keep_feel_in_races = on;
                    format!("Keep Trigger Feel in Races: {}", on_off(on))
                }),
                4 => self.change(g, |c| {
                    c.weapon_triggers_on_foot = on;
                    format!("Weapon Adaptive Triggers (On Foot): {}", on_off(on))
                }),
                _ => return Ok(()),
            },
            Event::Selected { page: PAGE_TRIGGERS, row } => match row {
                1 => self.change(g, |c| {
                    c.r2_speed_limiter_driving = c.r2_speed_limiter_driving.next();
                    format!("R2 Speed Limiter (Driving): {}", c.r2_speed_limiter_driving.label())
                }),
                5 => {
                    let msg = self.change(g, |c| {
                        c.haptics_mode = c.haptics_mode.next();
                        format!("Haptics / Rumble: {}", c.haptics_mode.label())
                    });
                    if self.state.borrow().cfg.haptics_mode == HapticsMode::Off {
                        triggers::stop_rumble();
                    }
                    msg
                }
                6 | 7 => {
                    let st = self.state.borrow();
                    triggers::write_diag_snapshot(g, &st.hooks, &st.cfg);
                    if row == 6 {
                        format!("HID Hook: {}", triggers::format_hid_hook_row(&st.hooks))
                    } else {
                        format!("Last R2 Driving: {}", triggers::format_last_r2_driving_row())
                    }
                }
                8 => self.change(g, |c| {
                    c.reset_triggers();
                    String::from("Trigger & rumble settings reset to defaults")
                }),
                _ => return Ok(()),
            },
            Event::Toggled { page: PAGE_PROMPTS, row: 0, on } => self.change(g, |c| {
                c.prompts_enabled = on;
                if on && !prompts::is_installed() {
                    String::from("PlayStation Prompts: ON (restart the game to load the icons)")
                } else if on {
                    String::from("PlayStation Prompts: ON")
                } else {
                    String::from("PlayStation Prompts: OFF (Xbox prompts restored)")
                }
            }),
            Event::Selected { page: PAGE_PROMPTS, row: 1 } => self.change(g, |c| {
                c.prompt_style = c.prompt_style.toggle();
                format!("PlayStation Prompts: {}", c.prompt_style.label())
            }),
            _ => return Ok(()),
        };
        let _ = g.notify(&notice);
        self.refresh(menu);
        Ok(())
    }

    fn tick(&mut self, _g: &Game<'_>, menu: &mut Menu) {
        // Live values (hook state, last R2 effect) and the main page's summaries after going back.
        self.refresh(menu);
    }
}

// ---------------------------------------------------------------------------
// Registration & lifecycle
// ---------------------------------------------------------------------------

/// An action that changes the settings and tells the player.
fn quick_action(m: &mut Mod, state: &Shared, name: &str, f: fn(&mut Settings) -> String) {
    let s = Rc::clone(state);
    m.unbound_action(name, move |g| {
        let mut st = s.borrow_mut();
        let msg = f(&mut st.cfg);
        apply(g, &mut st, true);
        g.notify(&msg)
    });
}

fn register(m: &mut Mod) {
    m.author("VIper").description(
        "PlayStation Controller: DualSense adaptive triggers (no R2 speed-limiter wall while driving, L2 brake, weapon triggers, rumble) and PlayStation button prompts (PS5 or PS4 style).",
    );

    let cfg = Settings::load_from(&*m);
    let needs_migration = m.setting(settings::KEY_MIGRATED).is_none();
    triggers::publish_settings_atomics(&cfg);
    prompts::set_enabled(cfg.prompts_enabled);
    prompts::set_style(cfg.prompt_style);

    // The icon hooks go in now, while the game boots and before its first UI movie loads; a
    // player who switched the prompts off doesn't get them at all.
    if cfg.prompts_enabled {
        let base = viper::hooks::game_base();
        let size = viper::hooks::game_size();
        if base != 0 && size != 0 {
            // SAFETY: `base..base + size` is the mapped Scarlett 1.0.2.1 game image, still booting.
            if let Err(e) = unsafe { prompts::install(base, size) } {
                viper::log!("ps-prompts: hook install failed: {e}");
            }
        }
    }

    let state: Shared = Rc::new(RefCell::new(State { cfg, hooks: HookState::new(), tick_task: None, needs_migration }));

    m.mod_menu(ControllerMenu { state: Rc::clone(&state) });

    // Optional quick actions (unbound; players bind them in the launcher's Key Bindings).
    quick_action(m, &state, "toggle_speed_limiter", |c| {
        c.r2_speed_limiter_driving = c.r2_speed_limiter_driving.next();
        format!("R2 Speed Limiter (Driving): {}", c.r2_speed_limiter_driving.label())
    });
    quick_action(m, &state, "toggle_ps_prompts", |c| {
        c.prompts_enabled = !c.prompts_enabled;
        format!("PlayStation Prompts: {}", if c.prompts_enabled { "ON" } else { "OFF" })
    });
    quick_action(m, &state, "cycle_prompt_style", |c| {
        c.prompt_style = c.prompt_style.toggle();
        format!("PlayStation Prompts: {}", c.prompt_style.label())
    });

    {
        let s = Rc::clone(&state);
        m.on_start(move |g| {
            let mut st = s.borrow_mut();
            let first_start = core::mem::take(&mut st.needs_migration);
            let carried = if first_start { migrate(g, &mut st.cfg) } else { None };
            // The first start saves everything once, with the `migrated` mark.
            apply(g, &mut st, first_start);
            let cfg = st.cfg;
            triggers::write_diag_snapshot(g, &st.hooks, &cfg);
            drop(st);
            if let Some(from) = carried {
                let _ = g.notify(&format!("PlayStation Controller: settings carried over from {from}"));
            }

            let s_tick = Rc::clone(&s);
            let task_id = g.every(TICK_MS, move |g| {
                let mut st = s_tick.borrow_mut();
                let cfg = st.cfg;
                triggers::tick(g, &mut st.hooks, &cfg);
                Ok(Flow::Continue)
            });
            s.borrow_mut().tick_task = Some(task_id);

            viper::log!(
                "dualsense v{} ready (triggers={}, r2_limiter={}, l2_brake={}, race_feel={}, weapon_triggers={}, haptics={}; prompts={} {}, icons {})",
                MOD_VERSION,
                on_off(cfg.triggers_enabled),
                cfg.r2_speed_limiter_driving.label(),
                cfg.l2_brake_resistance,
                cfg.keep_feel_in_races,
                cfg.weapon_triggers_on_foot,
                cfg.haptics_mode.label(),
                on_off(cfg.prompts_enabled),
                cfg.prompt_style.as_str(),
                if prompts::is_installed() { "hooked" } else { "not hooked" },
            );
            Ok(())
        });
    }

    {
        let s = Rc::clone(&state);
        m.on_unload(move |g| {
            let mut st = s.borrow_mut();
            if let Some(id) = st.tick_task.take() {
                g.cancel(id);
            }
            st.hooks.uninstall();
            prompts::uninstall();
            viper::log!("dualsense v{} unloaded cleanly", MOD_VERSION);
            Ok(())
        });
    }
}
