# PlayStation Controller (DualSense)

Everything for playing GTA VI with a PS5 DualSense or PS4 DualShock, in one mod with one menu:

* **Adaptive Triggers & Rumble**: removes the R2 speed-limiter wall while driving and keeps the
  pedal weight and engine vibration; switches for L2 brake resistance, on-foot weapon triggers and
  rumble (full, reduced, off); hook and R2 diagnostics.
* **Button Prompts**: PlayStation button icons (Cross, Circle, Square, Triangle, L1/L2/L3,
  R1/R2/R3, Touchpad, Options) instead of the Xbox ones, in PS5 monochrome or PS4 colour style.
  Keyboard-and-mouse keycap prompts from a K&M mod keep working while you use the keyboard.

Each part has its own switch in the mod's menu. This mod replaces the store's *DualSense Options*
and *PlayStation Button Prompts*, and takes over their saved settings on its first start.

A [VIper](https://github.com/viper-community/viper) mod for GTA VI. Install it from the mod store
in the VIper launcher.

## Settings

The menu (its key is in the launcher's Key Bindings) saves to
`mods\viper-dualsense-options\settings.toml`, which you may also edit:

```toml
[mod.triggers]
enabled = true                           # adaptive triggers & rumble
r2_speed_limiter_driving = "no_plateau"  # no_plateau | all_off | on
l2_brake_resistance = true
weapon_triggers_on_foot = true
haptics_mode = "full"                    # full | reduced | off
[mod.prompts]
enabled = true                           # PlayStation button prompts
style = "ps5"                            # ps5 | ps4
```

Unbound actions you can bind: `toggle_speed_limiter`, `toggle_ps_prompts`, `cycle_prompt_style`.

## Building

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked
```

The DLL is `target/x86_64-pc-windows-msvc/release/viper_dualsense_options.dll`.

The icon movie `movie/ps_icons.gfx` is committed. To rebuild it (Haxe 4, Python 3 with Pillow and a
checkout of the VIper framework): `VIPER_SRC=<viper checkout> sh movie/build.sh`. The icons are
drawn by `movie/ps_icons.py`; nothing in the movie comes from the game.

## Releasing

Bump `version` in `Cargo.toml`, add a `## v<version>` section to `CHANGELOG.md`, and merge the
change into `main` through a pull request. GitHub Actions builds and attests the DLL, and the
VIper marketplace publishes it after its checks. See
[docs/mod-repos.md](https://github.com/viper-community/viper/blob/main/docs/mod-repos.md).

Don't edit `.github/` or `CODEOWNERS`: they come from the VIper template.

## License

GPL-3.0-or-later. See `LICENSE`. The Barlow font in `movie/fonts/` is under the SIL Open Font
License (`movie/fonts/OFL.txt`).
