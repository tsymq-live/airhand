#[derive(Clone, Debug, PartialEq)]
pub enum CursorBitmap {
    Rgba {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    MaskedColor {
        width: u32,
        height: u32,
        bgrm: Vec<u8>,
    },
    Monochrome {
        width: u32,
        height: u32,
        pitch: u32,
        bits: Vec<u8>,
    },
}

impl CursorBitmap {
    pub fn size(&self) -> (u32, u32) {
        match *self {
            Self::Rgba { width, height, .. }
            | Self::MaskedColor { width, height, .. }
            | Self::Monochrome { width, height, .. } => (width, height),
        }
    }

    pub fn valid(&self) -> bool {
        let (w, h) = self.size();
        let (w, h) = (w as usize, h as usize);
        w > 0
            && h > 0
            && match self {
                Self::Rgba { rgba, .. } => rgba.len() >= w * h * 4,
                Self::MaskedColor { bgrm, .. } => bgrm.len() >= w * h * 4,
                Self::Monochrome { pitch, bits, .. } => {
                    (*pitch as usize) * 8 >= w && bits.len() >= *pitch as usize * h * 2
                }
            }
    }

    fn apply(&self, cx: usize, cy: usize, px: &mut [u8]) {
        match self {
            Self::Rgba { width, rgba, .. } => {
                let i = (cy * *width as usize + cx) * 4;
                let (r, g, b, a) = (rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]);
                match a {
                    0 => {}
                    255 => px[..3].copy_from_slice(&[b, g, r]),
                    a => {
                        let a = a as u32;
                        let mix = |c: u8, d: u8| {
                            ((c as u32 * a + d as u32 * (255 - a) + 127) / 255) as u8
                        };
                        px[0] = mix(b, px[0]);
                        px[1] = mix(g, px[1]);
                        px[2] = mix(r, px[2]);
                    }
                }
            }
            Self::MaskedColor { width, bgrm, .. } => {
                let i = (cy * *width as usize + cx) * 4;
                let c = &bgrm[i..i + 3];
                if bgrm[i + 3] == 0 {
                    px[..3].copy_from_slice(c);
                } else {
                    px[0] ^= c[0];
                    px[1] ^= c[1];
                    px[2] ^= c[2];
                }
            }
            Self::Monochrome {
                height,
                pitch,
                bits,
                ..
            } => {
                let bit = |row: usize| (bits[row * *pitch as usize + cx / 8] >> (7 - cx % 8)) & 1;
                let and = if bit(cy) == 1 { 0xFF } else { 0 };
                let xor = if bit(cy + *height as usize) == 1 {
                    0xFF
                } else {
                    0
                };
                for c in &mut px[..3] {
                    *c = (*c & and) ^ xor;
                }
            }
        }
    }
}

pub fn bounds(
    cursor: &CursorBitmap,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (cw, ch) = cursor.size();
    let x0 = x.max(0) as i64;
    let y0 = y.max(0) as i64;
    let x1 = (x as i64 + cw as i64).min(w as i64);
    let y1 = (y as i64 + ch as i64).min(h as i64);
    (x0 < x1 && y0 < y1).then_some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
}

pub fn draw(
    cursor: &CursorBitmap,
    (x, y): (i32, i32),
    size: (u32, u32),
    buf: &mut [u8],
    pixel: impl Fn(u32, u32) -> Option<usize>,
) {
    if !cursor.valid() {
        return;
    }
    let Some((x0, y0, x1, y1)) = bounds(cursor, (x, y), size) else {
        return;
    };
    for fy in y0..y1 {
        for fx in x0..x1 {
            let Some(i) = pixel(fx, fy).filter(|&i| i + 4 <= buf.len()) else {
                continue;
            };
            let (cx, cy) = (
                (fx as i64 - x as i64) as usize,
                (fy as i64 - y as i64) as usize,
            );
            cursor.apply(cx, cy, &mut buf[i..i + 4]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, bgra: [u8; 4]) -> Vec<u8> {
        bgra.repeat((w * h) as usize)
    }

    fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        buf[i..i + 4].try_into().unwrap()
    }

    fn whole(w: u32) -> impl Fn(u32, u32) -> Option<usize> {
        move |x, y| Some(((y * w + x) * 4) as usize)
    }

    #[test]
    fn rgba_blends_and_clips() {
        let c = CursorBitmap::Rgba {
            width: 3,
            height: 1,
            rgba: vec![255, 0, 0, 255, 255, 255, 255, 128, 9, 9, 9, 0],
        };
        let (w, h) = (4, 2);
        let mut buf = frame(w, h, [0, 0, 0, 255]);
        draw(&c, (1, 1), (w, h), &mut buf, whole(w));
        assert_eq!(px(&buf, w, 1, 1), [0, 0, 255, 255], "red, BGRA");
        assert_eq!(
            px(&buf, w, 2, 1),
            [128, 128, 128, 255],
            "half white on black"
        );
        assert_eq!(px(&buf, w, 3, 1), [0, 0, 0, 255], "transparent");
        assert_eq!(px(&buf, w, 0, 0), [0, 0, 0, 255], "outside the cursor");

        let mut buf = frame(w, h, [7, 7, 7, 255]);
        draw(&c, (-2, 0), (w, h), &mut buf, whole(w));
        assert_eq!(
            px(&buf, w, 0, 0),
            [7, 7, 7, 255],
            "transparent pixel landed here"
        );
        draw(&c, (-1, 0), (w, h), &mut buf, whole(w));
        assert_eq!(px(&buf, w, 0, 0), [131, 131, 131, 255]);
        assert_eq!(bounds(&c, (4, 0), (w, h)), None);
        assert_eq!(bounds(&c, (0, -1), (w, h)), None);
        assert_eq!(bounds(&c, (-1, 1), (w, h)), Some((0, 1, 2, 2)));
    }

    #[test]
    fn masked_color_xors() {
        let c = CursorBitmap::MaskedColor {
            width: 3,
            height: 1,
            bgrm: vec![1, 2, 3, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0xFF],
        };
        let mut buf = frame(3, 1, [0x10, 0x20, 0x30, 255]);
        draw(&c, (0, 0), (3, 1), &mut buf, whole(3));
        assert_eq!(px(&buf, 3, 0, 0), [1, 2, 3, 255]);
        assert_eq!(px(&buf, 3, 1, 0), [0xEF, 0xDF, 0xCF, 255], "inverted");
        assert_eq!(px(&buf, 3, 2, 0), [0x10, 0x20, 0x30, 255], "transparent");
    }

    #[test]
    fn monochrome_masks() {
        let c = CursorBitmap::Monochrome {
            width: 4,
            height: 1,
            pitch: 1,
            bits: vec![0b0011_0000, 0b0101_0000],
        };
        let mut buf = frame(4, 1, [0x10, 0x20, 0x30, 255]);
        draw(&c, (0, 0), (4, 1), &mut buf, whole(4));
        assert_eq!(px(&buf, 4, 0, 0), [0, 0, 0, 255], "black");
        assert_eq!(px(&buf, 4, 1, 0), [255, 255, 255, 255], "white");
        assert_eq!(px(&buf, 4, 2, 0), [0x10, 0x20, 0x30, 255], "transparent");
        assert_eq!(px(&buf, 4, 3, 0), [0xEF, 0xDF, 0xCF, 255], "inverted");
    }

    #[test]
    fn draws_into_a_region() {
        let c = CursorBitmap::Rgba {
            width: 2,
            height: 2,
            rgba: [255, 255, 255, 255].repeat(4),
        };
        let mut region = vec![0u8; 2 * 2 * 4];
        draw(&c, (4, 5), (10, 10), &mut region, |x, y| {
            (x != 5 || y != 6).then(|| (((y - 5) * 2 + (x - 4)) * 4) as usize)
        });
        assert_eq!(&region[..12], &[255, 255, 255, 0].repeat(3)[..]);
        assert_eq!(&region[12..], &[0, 0, 0, 0], "skipped");

        let short = CursorBitmap::Rgba {
            width: 2,
            height: 2,
            rgba: vec![255; 8],
        };
        assert!(!short.valid());
        let mut buf = frame(2, 2, [0, 0, 0, 255]);
        draw(&short, (0, 0), (2, 2), &mut buf, whole(2));
        assert_eq!(buf, frame(2, 2, [0, 0, 0, 255]));
    }
}
