//! PlayStation button glyph IDs and Xbox -> PlayStation icon mapping.
//!
//! IDs start at 200 so they never collide with GTA VI's native Xbox button IDs (`0..50`)
//! or `viper-kbm`'s Keyboard & Mouse keycap IDs (`100..199`).

/// Visual style for PlayStation face buttons.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum PsStyle {
    /// PS5 DualSense monochrome white/ink style (matches GTA VI's native flat HUD aesthetic).
    Ps5 = 0,
    /// PS4 DualShock classic colored symbols (Blue ✕, Red ○, Pink □, Green △) on dark charcoal.
    Ps4 = 1,
}

impl PsStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ps5 => "ps5",
            Self::Ps4 => "ps4",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ps5 => "PS5 (Monochrome)",
            Self::Ps4 => "PS4 (Classic Colors)",
        }
    }

    pub fn parse(raw: &str) -> Self {
        let s = raw.trim();
        if s.eq_ignore_ascii_case("ps4") || s.eq_ignore_ascii_case("classic") || s == "1" {
            Self::Ps4
        } else {
            Self::Ps5
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Ps5 => Self::Ps4,
            Self::Ps4 => Self::Ps5,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        if v == 1 {
            Self::Ps4
        } else {
            Self::Ps5
        }
    }
}

/// Every PlayStation button glyph exported in `movie/ps_icons.gfx` as
/// `platform_xbsx.input_icons.Main_Button_<id>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(u16)]
pub enum PsButtonId {
    // PS5 Monochrome face buttons (200..203)
    CrossPs5 = 200,
    CirclePs5 = 201,
    SquarePs5 = 202,
    TrianglePs5 = 203,
    // Bumpers, Triggers, Stick Clicks, System buttons (204..211, shared across PS5 & PS4)
    L1 = 204,
    L2 = 205,
    R1 = 206,
    R2 = 207,
    L3 = 208,
    R3 = 209,
    Touchpad = 210,
    Options = 211,
    // PS4 Classic Color face buttons (220..223)
    CrossPs4 = 220,
    CirclePs4 = 221,
    SquarePs4 = 222,
    TrianglePs4 = 223,
}

impl PsButtonId {
    #[cfg(test)]
    pub const ALL: &'static [PsButtonId] = &[
        Self::CrossPs5,
        Self::CirclePs5,
        Self::SquarePs5,
        Self::TrianglePs5,
        Self::L1,
        Self::L2,
        Self::R1,
        Self::R2,
        Self::L3,
        Self::R3,
        Self::Touchpad,
        Self::Options,
        Self::CrossPs4,
        Self::CirclePs4,
        Self::SquarePs4,
        Self::TrianglePs4,
    ];

    pub const fn button_id(self) -> u32 {
        self as u16 as u32
    }
}

/// Maps a native GTA VI (Scarlett 1.0.2.1) Xbox `Main_Button_<id>` icon ID to its
/// PlayStation counterpart for the active [`PsStyle`].
///
/// D-pad (`4..=11`) and directional stick icons (`12..=15`, `17..=24`, `26..=29`) are
/// universal across controllers and return `None` to keep the native glyphs.
pub const fn map_xbox_to_ps(icon_id: u32, style: PsStyle) -> Option<PsButtonId> {
    Some(match icon_id {
        // Left / Right stick click
        16 => PsButtonId::L3,
        25 => PsButtonId::R3,
        // Face buttons (A / B / X / Y -> Cross / Circle / Square / Triangle)
        30 => match style {
            PsStyle::Ps5 => PsButtonId::CrossPs5,
            PsStyle::Ps4 => PsButtonId::CrossPs4,
        },
        31 => match style {
            PsStyle::Ps5 => PsButtonId::CirclePs5,
            PsStyle::Ps4 => PsButtonId::CirclePs4,
        },
        32 => match style {
            PsStyle::Ps5 => PsButtonId::SquarePs5,
            PsStyle::Ps4 => PsButtonId::SquarePs4,
        },
        33 => match style {
            PsStyle::Ps5 => PsButtonId::TrianglePs5,
            PsStyle::Ps4 => PsButtonId::TrianglePs4,
        },
        // Bumpers & Triggers (LB / LT / RB / RT -> L1 / L2 / R1 / R2)
        34 => PsButtonId::L1,
        35 => PsButtonId::L2,
        36 => PsButtonId::R1,
        37 => PsButtonId::R2,
        // View / Back -> Touchpad, Menu / Start -> Options
        38 => PsButtonId::Touchpad,
        39 => PsButtonId::Options,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_contains_every_ps_button_symbol() {
        let gfx = crate::prompts::PS_ICONS_GFX;
        for &id in PsButtonId::ALL {
            let name = alloc::format!("platform_xbsx.input_icons.Main_Button_{}\0", id.button_id());
            assert!(
                gfx.windows(name.len()).any(|w| w == name.as_bytes()),
                "missing symbol {name:?} in ps_icons.gfx"
            );
        }
    }

    #[test]
    fn maps_all_xbox_buttons_in_both_styles() {
        // PS5 Monochrome
        assert_eq!(map_xbox_to_ps(30, PsStyle::Ps5), Some(PsButtonId::CrossPs5));
        assert_eq!(map_xbox_to_ps(31, PsStyle::Ps5), Some(PsButtonId::CirclePs5));
        assert_eq!(map_xbox_to_ps(32, PsStyle::Ps5), Some(PsButtonId::SquarePs5));
        assert_eq!(map_xbox_to_ps(33, PsStyle::Ps5), Some(PsButtonId::TrianglePs5));
        assert_eq!(map_xbox_to_ps(34, PsStyle::Ps5), Some(PsButtonId::L1));
        assert_eq!(map_xbox_to_ps(35, PsStyle::Ps5), Some(PsButtonId::L2));
        assert_eq!(map_xbox_to_ps(36, PsStyle::Ps5), Some(PsButtonId::R1));
        assert_eq!(map_xbox_to_ps(37, PsStyle::Ps5), Some(PsButtonId::R2));
        assert_eq!(map_xbox_to_ps(16, PsStyle::Ps5), Some(PsButtonId::L3));
        assert_eq!(map_xbox_to_ps(25, PsStyle::Ps5), Some(PsButtonId::R3));
        assert_eq!(map_xbox_to_ps(38, PsStyle::Ps5), Some(PsButtonId::Touchpad));
        assert_eq!(map_xbox_to_ps(39, PsStyle::Ps5), Some(PsButtonId::Options));

        // PS4 Classic Colors
        assert_eq!(map_xbox_to_ps(30, PsStyle::Ps4), Some(PsButtonId::CrossPs4));
        assert_eq!(map_xbox_to_ps(31, PsStyle::Ps4), Some(PsButtonId::CirclePs4));
        assert_eq!(map_xbox_to_ps(32, PsStyle::Ps4), Some(PsButtonId::SquarePs4));
        assert_eq!(map_xbox_to_ps(33, PsStyle::Ps4), Some(PsButtonId::TrianglePs4));
        assert_eq!(map_xbox_to_ps(34, PsStyle::Ps4), Some(PsButtonId::L1));

        // Universal D-pad / sticks and K&M IDs are left untouched
        assert_eq!(map_xbox_to_ps(4, PsStyle::Ps5), None);
        assert_eq!(map_xbox_to_ps(12, PsStyle::Ps5), None);
        assert_eq!(map_xbox_to_ps(100, PsStyle::Ps5), None);
        assert_eq!(map_xbox_to_ps(200, PsStyle::Ps5), None);
    }

    struct SwfBitReader<'a> {
        data: &'a [u8],
        byte_pos: usize,
        bit_pos: u8,
    }

    impl<'a> SwfBitReader<'a> {
        fn new(data: &'a [u8], pos: usize) -> Self {
            Self { data, byte_pos: pos, bit_pos: 0 }
        }

        fn ub(&mut self, n: u32) -> u32 {
            let mut v = 0u32;
            for _ in 0..n {
                let bit = (self.data[self.byte_pos] >> (7 - self.bit_pos)) & 1;
                v = (v << 1) | bit as u32;
                self.bit_pos += 1;
                if self.bit_pos == 8 {
                    self.bit_pos = 0;
                    self.byte_pos += 1;
                }
            }
            v
        }

        fn sb(&mut self, n: u32) -> i32 {
            let v = self.ub(n);
            if n > 0 && (v & (1 << (n - 1))) != 0 {
                (v as i32) - (1 << n)
            } else {
                v as i32
            }
        }

        fn align(&mut self) {
            if self.bit_pos != 0 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
        }

        fn rect(&mut self) -> (i32, i32, i32, i32) {
            let n = self.ub(5);
            let r = (self.sb(n), self.sb(n), self.sb(n), self.sb(n));
            self.align();
            r
        }

        fn skip_matrix(&mut self) {
            if self.ub(1) != 0 {
                let nb = self.ub(5);
                let _ = (self.sb(nb), self.sb(nb));
            }
            if self.ub(1) != 0 {
                let nb = self.ub(5);
                let _ = (self.sb(nb), self.sb(nb));
            }
            let nb = self.ub(5);
            let _ = (self.sb(nb), self.sb(nb));
            self.align();
        }
    }

    #[cfg(unix)]
    fn zlib_decompress(src: &[u8], expected_len: usize) -> alloc::vec::Vec<u8> {
        #[link(name = "z")]
        extern "C" {
            fn uncompress(
                dest: *mut u8,
                dest_len: *mut core::ffi::c_ulong,
                source: *const u8,
                source_len: core::ffi::c_ulong,
            ) -> core::ffi::c_int;
        }
        let mut out = alloc::vec![0u8; expected_len];
        let mut dest_len = expected_len as core::ffi::c_ulong;
        let rc = unsafe {
            uncompress(
                out.as_mut_ptr(),
                &mut dest_len,
                src.as_ptr(),
                src.len() as core::ffi::c_ulong,
            )
        };
        assert_eq!(rc, 0, "zlib uncompress failed with code {rc}");
        assert_eq!(dest_len as usize, expected_len);
        out
    }

    fn point_in_polygon(px: i32, py: i32, poly: &[(i32, i32)]) -> bool {
        let mut inside = false;
        let n = poly.len();
        for i in 0..n {
            let (x1, y1) = poly[i];
            let (x2, y2) = poly[(i + 1) % n];
            if ((y1 > py) != (y2 > py))
                && ((px as f64)
                    < (x2 - x1) as f64 * (py - y1) as f64 / (y2 - y1) as f64 + x1 as f64)
            {
                inside = !inside;
            }
        }
        inside
    }

    #[test]
    fn icons_have_transparent_corners_and_tight_pressed_safe_silhouettes() {
        let gfx = crate::prompts::PS_ICONS_GFX;
        assert_eq!(&gfx[..3], b"GFX", "ps_icons.gfx must have GFX signature");
        let nbits = (gfx[8] >> 3) as usize;
        let mut o = 8 + (5 + 4 * nbits + 7) / 8 + 4;

        let mut bitmaps: alloc::vec::Vec<(u16, usize, usize, alloc::vec::Vec<u8>)> =
            alloc::vec::Vec::new();
        let mut shapes: alloc::vec::Vec<(u16, u16, (i32, i32, i32, i32), alloc::vec::Vec<(i32, i32)>)> =
            alloc::vec::Vec::new();

        while o < gfx.len() {
            let h = u16::from_le_bytes([gfx[o], gfx[o + 1]]);
            let code = h >> 6;
            let mut length = (h & 63) as usize;
            o += 2;
            if length == 63 {
                length = u32::from_le_bytes([gfx[o], gfx[o + 1], gfx[o + 2], gfx[o + 3]]) as usize;
                o += 4;
            }
            let body = &gfx[o..o + length];
            o += length;

            if code == 36 {
                let cid = u16::from_le_bytes([body[0], body[1]]);
                let fmt = body[2];
                let w = u16::from_le_bytes([body[3], body[4]]) as usize;
                let h2 = u16::from_le_bytes([body[5], body[6]]) as usize;
                assert_eq!(fmt, 5, "bitmap {cid} must be 32-bit ARGB (format 5)");
                #[cfg(unix)]
                {
                    let raw = zlib_decompress(&body[7..], w * h2 * 4);
                    // Verify all 4 corner/background pixels are fully transparent (alpha == 0)
                    for &(cx, cy) in &[(0, 0), (w - 1, 0), (0, h2 - 1), (w - 1, h2 - 1)] {
                        let idx = (cy * w + cx) * 4;
                        assert_eq!(
                            raw[idx], 0,
                            "bitmap {cid} corner ({cx},{cy}) must have alpha == 0"
                        );
                        assert_eq!(
                            &raw[idx..idx + 4],
                            &[0, 0, 0, 0],
                            "bitmap {cid} corner ({cx},{cy}) must be premultiplied transparent"
                        );
                    }
                    // Verify interior button pixel is opaque (alpha > 0)
                    let center_idx = ((h2 / 2) * w + (w / 2)) * 4;
                    assert!(
                        raw[center_idx] > 0,
                        "bitmap {cid} center pixel must be opaque (alpha > 0)"
                    );
                    bitmaps.push((cid, w, h2, raw));
                }
            } else if code == 2 {
                let cid = u16::from_le_bytes([body[0], body[1]]);
                let mut br = SwfBitReader::new(body, 2);
                let bounds = br.rect();
                assert_eq!(body[br.byte_pos], 1, "shape {cid} expected 1 fill style");
                br.byte_pos += 1;
                assert_eq!(body[br.byte_pos], 0x41, "shape {cid} expected clipped bitmap fill");
                br.byte_pos += 1;
                let bmp_id = u16::from_le_bytes([body[br.byte_pos], body[br.byte_pos + 1]]);
                br.byte_pos += 2;
                br.skip_matrix();
                assert_eq!(body[br.byte_pos], 0, "shape {cid} expected 0 line styles");
                br.byte_pos += 1;
                let fb = br.ub(4);
                let lb = br.ub(4);
                assert_eq!((fb, lb), (1, 0));

                let mut pts = alloc::vec::Vec::new();
                let (mut x, mut y) = (0i32, 0i32);
                loop {
                    if br.ub(1) == 0 {
                        let flags = br.ub(5);
                        if flags == 0 {
                            break;
                        }
                        if (flags & 1) != 0 {
                            let mb = br.ub(5);
                            x = br.sb(mb);
                            y = br.sb(mb);
                            pts.push((x, y));
                        }
                        if (flags & 2) != 0 {
                            assert_eq!(br.ub(fb), 1);
                        }
                    } else {
                        assert_eq!(br.ub(1), 1, "expected StraightEdgeRecord");
                        let nb = br.ub(4) + 2;
                        let (dx, dy) = if br.ub(1) != 0 {
                            (br.sb(nb), br.sb(nb))
                        } else if br.ub(1) != 0 {
                            (0, br.sb(nb))
                        } else {
                            (br.sb(nb), 0)
                        };
                        x += dx;
                        y += dy;
                        pts.push((x, y));
                    }
                }
                assert!(pts.len() >= 48, "shape {cid} must be a tight silhouette, not a square box");
                assert_eq!(pts.first(), pts.last(), "shape {cid} polygon must be closed");
                pts.pop();

                // Verify none of the 4 full-canvas corners are covered by the vector silhouette
                // (so Scaleform's Pressed state ColorTransform/mask never renders a black box)
                for &(cx, cy) in &[(0, 0), (1280, 0), (0, 1280), (1280, 1280)] {
                    assert!(
                        !point_in_polygon(cx, cy, &pts),
                        "shape {cid} must not cover canvas corner ({cx},{cy})"
                    );
                }
                assert!(
                    point_in_polygon(640, 640, &pts),
                    "shape {cid} must cover button center (640,640)"
                );
                shapes.push((cid, bmp_id, bounds, pts));
            }

            if code == 0 {
                break;
            }
        }

        assert_eq!(
            shapes.len(),
            PsButtonId::ALL.len(),
            "expected one DefineShape per PlayStation button"
        );
        #[cfg(unix)]
        {
            assert_eq!(bitmaps.len(), PsButtonId::ALL.len());
            for (sid, bmp_id, _bounds, pts) in &shapes {
                let &(_, w, h2, ref raw) = bitmaps
                    .iter()
                    .find(|b| b.0 == *bmp_id)
                    .expect("matching bitmap for shape");
                for &(vx, vy) in pts {
                    let px = ((vx as f64 / 10.0).round() as isize).clamp(0, (w - 1) as isize) as usize;
                    let py = ((vy as f64 / 10.0).round() as isize).clamp(0, (h2 - 1) as isize) as usize;
                    let a = raw[(py * w + px) * 4];
                    assert!(
                        a >= 250,
                        "shape {sid} silhouette vertex ({vx},{vy}) sampled low alpha {a} in bmp {bmp_id}"
                    );
                }
            }
        }
    }
}
