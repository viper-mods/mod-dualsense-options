# Changelog

## v0.3.8

- **Fixed: double presses in mod menus.** With several mods installed, one tap of an arrow key,
  Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing
  the menu). Built on VIper 08494111, which stops the controller copy that older mods needed from
  being read a second time; one updated mod with a menu fixes it for every mod menu.

## v0.3.7

- **Fix: the road feel on R2 is back.** Since v0.3.5 the throttle trigger sat at one constant
  resistance while driving: you no longer felt pot holes, curbs and the road surface. The game
  makes that feel partly by switching the trigger off for moments, and v0.3.5 replaced every
  such "off" with a fixed pedal. Now every trigger effect the game sends while you drive reaches
  the controller as it is again, as in v0.3.4; only the speed-limiter wall is still removed.
- The v0.3.5 race fix is now an option, **Keep Trigger Feel in Races** (Triggers & Rumble page,
  off by default). On, it only steps in when the game has kept a trigger off for 2 seconds while
  you drive (street races, scripted drives), and then gives it a light pedal; the game's short
  "offs" (the road feel) still pass. It can still flatten some road feel, so leave it off unless
  your triggers go dead in races.
- A speed-limiter wall the mod strips becomes "off" again, as in v0.3.4, not a fixed pedal.

## v0.3.6

- **New controller chord: View + D-pad down** (hold it, 600 ms) opens the mod menus, instead of L3 + R3, which also is the game's focus mode. Change it with `pad_menu_chord` under `[viper]` in this mod's settings (for example `"L3+R3"` for the old one), and `pad_menu_hold_ms` for the hold time. Every mod uses the same chord. Arrow keys and controller buttons count once in menus. New: `game_language` under `[viper]` runs the game in any of its 13 languages, Japanese included (VIper 3b3fe10f).

## v0.3.5

- **Adaptive triggers stay on in street races and scripted drives.** In some scripted car
  sequences, street races among them, the game itself sends "triggers off" for the whole sequence,
  and the mod passed that through, so R2/L2 went dead until the race ended. Now, while you drive
  (driver seat, game not paused) with *R2 Speed Limiter* on its default *Off (No Plateau, Keep
  Feel)*, an "off" from the game is replaced by the pedal feel the game gave this car earlier in
  the drive (or the game's own gentle pedal weight). L2 keeps its brake feel the same way unless
  *L2 Brake Trigger Resistance* is off.
- A speed-limiter wall the mod strips while driving now becomes that pedal feel instead of an
  empty trigger, as *Keep Feel* promises.
- Unchanged: on foot, in the pause menu, and with *Off (All R2 Driving Effects Off)* or *On
  (Native Game Default)* the game's effects go through as before; races (and their catch-up) are
  not touched.
- The log says once per drive when the mod kept the feel; `diag.txt` counts it (`feel_kept`).

## v0.3.4

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.3.3

- **Controller menus**: this mod's menu now works with a controller, a native DualSense included. Press **L3 + R3** to open it (with several mods, pick it in the "VIper Mods" list); the D-pad or left stick moves, A / Cross selects, B / Circle goes back, LB / RB change pages, and L3 + R3 closes it. `[viper] pad_menu = false` in its settings turns this off (VIper aa18256e).

## v0.3.2

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.3.1

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- Shorter page title so it fits: "Triggers & Rumble".

## v0.3.0

- **PlayStation Controller (DualSense)**: DualSense Options and PlayStation Button Prompts are now
  one mod with one menu. The menu has a page per part, *Adaptive Triggers & Rumble* and *Button
  Prompts*, and each part has its own on/off switch.
- Button prompts (from PlayStation Button Prompts v0.1.1): PlayStation icons in PS5 monochrome or
  PS4 colour style. They are on by default; switch them off in *Button Prompts* to keep the Xbox
  icons.
- The icon hooks now sit on the game functions rather than on their call sites, so a keyboard and
  mouse prompts mod still installs next to this one: its keycaps show while you use the keyboard,
  PlayStation icons while you use the controller.
- Settings move to the mod's config (`mods\viper-dualsense-options\settings.toml`). The first start
  carries over the trigger settings DualSense Options saved and the prompt settings (on/off, style)
  PlayStation Button Prompts saved.
- Hotkeys: the menu keeps DualSense Options' menu key; PlayStation Button Prompts' own menu key is
  gone (its page is in this menu). Its unbound actions are renamed `toggle` -> `toggle_ps_prompts`
  and `cycle_style` -> `cycle_prompt_style`; a key you had bound to them needs binding again.
  `toggle_speed_limiter` is unchanged.
- "Reset to Defaults" is now "Reset Trigger Settings" and leaves the prompt settings alone.
- If PlayStation Button Prompts is still installed, uninstall it: this mod does the same.

## v0.2.3

- First commit of this repository (moved out of the VIper monorepo, where it was
  `mods/examples/dualsense-options`). Same behaviour as the store's v0.2.3.
