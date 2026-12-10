#!/usr/bin/env sh
# Rebuilds ps_icons.gfx: PlayStation button glyphs (`platform_xbsx.input_icons.Main_Button_200..`).
# Needs Haxe 4, Pillow and a checkout of the VIper framework (for swf2gfx.py): set VIPER_SRC to it.
# The resulting ps_icons.gfx is committed so building the Rust mod doesn't need any of this.
#
#   VIPER_SRC=../viper sh movie/build.sh
set -eu
: "${VIPER_SRC:?set VIPER_SRC to a checkout of https://github.com/viper-community/viper}"
VIPER_SRC="$(cd "$VIPER_SRC" && pwd)"
cd "$(dirname "$0")"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
mkdir -p "$out/art" "$out/src/platform_xbsx/input_icons"

python3 -I ps_icons.py "$out/art"

for png in "$out"/art/Main_Button_*.png; do
  name="$(basename "$png" .png)"
  cat > "$out/src/platform_xbsx/input_icons/$name.hx" <<HX
package platform_xbsx.input_icons;

/** Bound to its timeline symbol by assemble.py. */
class $name extends flash.display.MovieClip {
	public function new() {
		super();
	}
}
HX
done

# The movie's root: loads the next movie in the chain ("input_icons_dsx_next.gfx": another icon
# movie such as viper_kbm's, or the game's own input_icons.gfx) into this movie's application
# domain. The alias and the class name are this mod's own, so the movie also chains cleanly when an
# older PlayStation prompts mod is still installed next to it.
cat > "$out/src/platform_xbsx/input_icons/ViperDsxIconsRoot.hx" <<HX
package platform_xbsx.input_icons;

class ViperDsxIconsRoot extends flash.display.MovieClip {
	static var nextMovie:flash.display.Loader;

	public function new() {
		super();
		nextMovie = new flash.display.Loader();
		nextMovie.contentLoaderInfo.addEventListener(flash.events.Event.COMPLETE, function(_) {
			// If we chained onto viper_kbm's ViperIconsRoot, it loads input_icons_game.gfx and
			// sets InputIconV2.assets itself; otherwise nextMovie IS the game's movie, so hand it
			// to InputIconV2.assets directly.
			try {
				var cls = nextMovie.content != null ? Type.getClassName(Type.getClass(nextMovie.content)) : "";
				if (cls != "platform_xbsx.input_icons.ViperIconsRoot") {
					var iv:Dynamic = flash.system.ApplicationDomain.currentDomain.getDefinition("rockstar.input_icons.InputIconV2");
					iv.assets = nextMovie;
				}
			} catch (e:Dynamic) {
			}
		});
		nextMovie.load(new flash.net.URLRequest("input_icons_dsx_next.gfx"),
			new flash.system.LoaderContext(false, flash.system.ApplicationDomain.currentDomain));
	}
}
HX

haxe -cp "$out/src" -swf "$out/ps_icons.swf" -swf-version 10 -D swf-header=64:64:30:000000 \
  -D no-swf-compress --macro 'include("platform_xbsx.input_icons")'
python3 -I assemble.py "$out/ps_icons.swf" "$out/art" "$out/ps_icons_full.swf" platform_xbsx.input_icons.ViperDsxIconsRoot
python3 -I "$VIPER_SRC/crates/viper/menu/swf2gfx.py" "$out/ps_icons_full.swf" ps_icons.gfx
printf 'ps_icons.gfx: %s bytes\n' "$(wc -c < ps_icons.gfx | tr -d ' ')"
