//! Turns a provider's image into a finished texture: shrink, match the palette, check tiling.

use std::io::Cursor;

/// Width and height of a finished texture.
pub const SIZE: usize = 16;

/// See-through pixels are always stored as this, so they compare as equal.
const CLEAR: [u8; 4] = [0; 4];

/// A square image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    size: usize,
    pixels: Vec<[u8; 4]>,
}

impl Picture {
    pub fn from_fn(size: usize, pixel: impl Fn(usize, usize) -> [u8; 4]) -> Self {
        let pixels = (0..size * size)
            .map(|i| pixel(i % size, i / size))
            .collect();
        Self { size, pixels }
    }

    pub fn at(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.size + x]
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
        let mut data = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or("the image is too large")?
        ];
        let info = reader
            .next_frame(&mut data)
            .map_err(|error| error.to_string())?;
        if info.width != info.height {
            return Err(format!(
                "the image is {} x {}, not square",
                info.width, info.height
            ));
        }
        let channels = info.color_type.samples();
        let pixels = data[..info.buffer_size()]
            .chunks_exact(channels)
            .map(|p| match *p {
                [v] => [v, v, v, 255],
                [v, a] => [v, v, v, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => unreachable!("PNG pixels have one to four channels"),
            })
            .collect();
        Ok(Self {
            size: info.width as usize,
            pixels,
        })
    }

    /// Makes every pixel of these colors see-through. Each color must be in the picture.
    pub fn clear(&mut self, colors: &[[u8; 3]]) -> Result<(), String> {
        let has_color = |[r, g, b, a]: [u8; 4], color| a > 0 && [r, g, b] == color;
        for &color in colors {
            if !self.pixels.iter().any(|&pixel| has_color(pixel, color)) {
                let [r, g, b] = color;
                return Err(format!(
                    "its `clear` color {r:02x}{g:02x}{b:02x} is not in the raw image"
                ));
            }
        }
        for pixel in &mut self.pixels {
            if colors.iter().any(|&color| has_color(*pixel, color)) {
                *pixel = CLEAR;
            }
        }
        Ok(())
    }

    pub fn has_see_through(&self) -> bool {
        self.pixels.contains(&CLEAR)
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        encode_png(self.size, self.size, &self.pixels)
    }
}

fn encode_png(width: usize, height: usize, pixels: &[[u8; 4]]) -> Result<Vec<u8>, String> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels.as_flattened()))
        .map_err(|error| error.to_string())?;
    Ok(file)
}

/// Averages equal squares of pixels down to `SIZE`.
pub fn shrink(picture: &Picture) -> Result<Picture, String> {
    if picture.size == 0 || !picture.size.is_multiple_of(SIZE) {
        return Err(format!(
            "the image is {0} x {0}, not a multiple of {SIZE}",
            picture.size
        ));
    }
    let step = picture.size / SIZE;
    Ok(Picture::from_fn(SIZE, |x, y| {
        let mut color = [0; 3];
        let mut alpha = 0;
        for source_y in y * step..(y + 1) * step {
            for source_x in x * step..(x + 1) * step {
                let [r, g, b, a] = picture.at(source_x, source_y).map(u64::from);
                // See-through pixels have a meaningless color, so weigh by alpha.
                for (sum, value) in color.iter_mut().zip([r, g, b]) {
                    *sum += value * a;
                }
                alpha += a;
            }
        }
        if alpha == 0 {
            return CLEAR;
        }
        let count = (step * step) as u64;
        let [r, g, b] = color.map(|sum| ((sum + alpha / 2) / alpha) as u8);
        [r, g, b, ((alpha + count / 2) / count) as u8]
    }))
}

/// Reads a color written as `rrggbb`.
pub fn parse_color(text: &str) -> Result<[u8; 3], String> {
    let bad = || format!("{text:?} is not a color like 6b4731");
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let value = u32::from_str_radix(text, 16).map_err(|_| bad())?;
    let [_, r, g, b] = value.to_be_bytes();
    Ok([r, g, b])
}

/// Reads one `rrggbb` color per line.
pub fn parse_palette(text: &str) -> Result<Vec<[u8; 3]>, String> {
    let colors = text
        .lines()
        .map(parse_color)
        .collect::<Result<Vec<_>, _>>()?;
    if colors.is_empty() {
        return Err("the palette is empty".into());
    }
    Ok(colors)
}

/// Replaces every pixel with the palette color that looks closest, fully solid. Mostly
/// see-through pixels become fully see-through if that is allowed, and are an error if not.
pub fn match_palette(
    picture: &Picture,
    palette: &[[u8; 3]],
    transparent: bool,
) -> Result<Picture, String> {
    let palette: Vec<_> = palette.iter().map(|&color| (color, oklab(color))).collect();
    let mut result = picture.clone();
    for pixel in &mut result.pixels {
        let [r, g, b, a] = *pixel;
        if a < 128 {
            if !transparent {
                return Err("it has see-through pixels, which its manifest entry forbids".into());
            }
            *pixel = CLEAR;
            continue;
        }
        let wanted = oklab([r, g, b]);
        let distance = |lab: &[f32; 3]| -> f32 {
            lab.iter().zip(wanted).map(|(a, b)| (a - b) * (a - b)).sum()
        };
        let ([r, g, b], _) = palette
            .iter()
            .min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)))
            .ok_or("the palette is empty")?;
        *pixel = [*r, *g, *b, 255];
    }
    Ok(result)
}

/// Converts to Oklab, where distance between colors is close to how different they look.
fn oklab(color: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = color.map(|value| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Checks that opposite edges meet without a visible seam.
///
/// A seam is a step across the edges that is over twice the typical step between neighboring
/// rows or columns inside the image, and larger than any of them. The second part lets bricks
/// and planks through: their joints are strong lines, and one often falls on the edge.
pub fn check_tiling(picture: &Picture) -> Result<(), String> {
    let across_columns = |line, along| picture.at(line, along);
    let across_rows = |line, along| picture.at(along, line);
    if has_seam(picture.size, across_columns) {
        return Err("it does not tile: its left and right edges do not match".into());
    }
    if has_seam(picture.size, across_rows) {
        return Err("it does not tile: its top and bottom edges do not match".into());
    }
    Ok(())
}

fn has_seam(size: usize, at: impl Fn(usize, usize) -> [u8; 4]) -> bool {
    let step = |line: usize| -> u32 {
        (0..size)
            .flat_map(|along| {
                let next = at((line + 1) % size, along);
                at(line, along).into_iter().zip(next)
            })
            .map(|(a, b)| u32::from(a.abs_diff(b)))
            .sum()
    };
    let inside: Vec<u32> = (0..size - 1).map(step).collect();
    let edge = step(size - 1);
    let largest = inside.iter().copied().max().unwrap_or(0);
    let total: u32 = inside.iter().sum();
    edge > largest && edge * inside.len() as u32 > 2 * total
}

/// Draws each texture enlarged, next to a 3 x 3 tiled view, two textures per row.
pub fn sheet(textures: &[Picture]) -> Result<Vec<u8>, String> {
    const VIEW: usize = SIZE * 12;
    const GAP: usize = 8;
    const CELL: usize = VIEW + GAP;
    const VIEWS_PER_ROW: usize = 4;
    const BACKGROUND: [u8; 4] = [128, 128, 128, 255];

    let width = GAP + CELL * VIEWS_PER_ROW;
    let height = GAP + CELL * (textures.len() * 2).div_ceil(VIEWS_PER_ROW);
    let mut pixels = vec![BACKGROUND; width * height];
    for (index, texture) in textures.iter().enumerate() {
        for (view, zoom) in [(index * 2, 12), (index * 2 + 1, 4)] {
            let left = GAP + CELL * (view % VIEWS_PER_ROW);
            let top = GAP + CELL * (view / VIEWS_PER_ROW);
            for y in 0..VIEW {
                for x in 0..VIEW {
                    let color = texture.at(x / zoom % SIZE, y / zoom % SIZE);
                    if color != CLEAR {
                        pixels[(top + y) * width + left + x] = color;
                    }
                }
            }
        }
    }
    encode_png(width, height, &pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [200, 30, 30, 255];
    const BLUE: [u8; 4] = [30, 30, 200, 255];

    fn gray(value: usize) -> [u8; 4] {
        let value = value as u8;
        [value, value, value, 255]
    }

    #[test]
    fn shrinking_enlarged_pixels_gives_the_original() {
        let original = Picture::from_fn(16, |x, y| gray(x * 16 + y));
        let enlarged = Picture::from_fn(64, |x, y| original.at(x / 4, y / 4));
        assert_eq!(shrink(&enlarged).unwrap(), original);
    }

    #[test]
    fn shrinking_ignores_the_color_of_see_through_pixels() {
        let half = Picture::from_fn(32, |x, _| if x % 2 == 0 { RED } else { [0, 255, 0, 0] });
        assert_eq!(shrink(&half).unwrap().at(0, 0), [200, 30, 30, 128]);
    }

    #[test]
    fn sizes_that_do_not_divide_evenly_are_rejected() {
        assert!(shrink(&Picture::from_fn(24, |_, _| RED)).is_err());
        assert!(shrink(&Picture::from_fn(8, |_, _| RED)).is_err());
    }

    #[test]
    fn every_pixel_becomes_the_closest_palette_color() {
        let palette = parse_palette("c81e1e\n1e1ec8\n").unwrap();
        let picture = Picture::from_fn(16, |x, _| {
            if x < 8 {
                [170, 60, 50, 255]
            } else {
                [60, 60, 150, 200]
            }
        });
        let matched = match_palette(&picture, &palette, false).unwrap();
        assert_eq!(
            matched,
            Picture::from_fn(16, |x, _| if x < 8 { RED } else { BLUE })
        );
    }

    #[test]
    fn only_the_listed_colors_become_see_through() {
        let mut picture = Picture::from_fn(16, |x, _| match x {
            0 => RED,
            1 => [200, 30, 31, 255],
            _ => BLUE,
        });
        assert!(!picture.has_see_through());
        picture.clear(&[[200, 30, 30]]).unwrap();
        assert!(picture.has_see_through());
        assert_eq!(
            picture,
            Picture::from_fn(16, |x, _| match x {
                0 => CLEAR,
                1 => [200, 30, 31, 255],
                _ => BLUE,
            })
        );
    }

    #[test]
    fn a_clear_color_must_be_in_the_picture() {
        // The color of a see-through pixel does not count.
        let mut picture = Picture::from_fn(16, |x, _| if x == 0 { [1, 2, 3, 0] } else { RED });
        let error = picture.clear(&[[200, 30, 30], [1, 2, 3]]).unwrap_err();
        assert!(error.contains("010203"), "{error}");
    }

    #[test]
    fn see_through_pixels_need_permission() {
        let palette = parse_palette("c81e1e").unwrap();
        let picture = Picture::from_fn(16, |x, _| [200, 30, 30, if x < 8 { 100 } else { 180 }]);
        assert!(match_palette(&picture, &palette, false).is_err());
        assert_eq!(
            match_palette(&picture, &palette, true).unwrap(),
            Picture::from_fn(16, |x, _| if x < 8 { CLEAR } else { RED })
        );
    }

    #[test]
    fn the_shared_palette_is_valid() {
        let palette = parse_palette(include_str!("../../../assets/palette.hex")).unwrap();
        assert_eq!(palette.len(), 32);
        assert!(parse_palette("6b4731\n#ffffff").is_err());
        assert!(parse_palette("").is_err());
    }

    #[test]
    fn a_gradient_does_not_tile() {
        assert!(check_tiling(&Picture::from_fn(16, |x, _| gray(x * 10))).is_err());
        assert!(check_tiling(&Picture::from_fn(16, |_, y| gray(y * 10))).is_err());
    }

    #[test]
    fn repeating_patterns_tile() {
        let plain = Picture::from_fn(16, |_, _| RED);
        let speckled = Picture::from_fn(16, |x, y| gray((x * 7 + y * 13) % 5 * 20));
        // A mortar line on the last row makes the step across the edge a strong one.
        let bricks = Picture::from_fn(16, |x, y| {
            let joint = if y < 8 { 3 } else { 11 };
            if y % 8 == 7 || x == joint { RED } else { BLUE }
        });
        for picture in [plain, speckled, bricks] {
            check_tiling(&picture).unwrap();
        }
    }

    #[test]
    fn png_files_round_trip() {
        let picture = Picture::from_fn(16, |x, y| if x > y { RED } else { CLEAR });
        assert_eq!(
            Picture::decode(&picture.encode().unwrap()).unwrap(),
            picture
        );
        assert!(Picture::decode(b"not a png").is_err());
    }

    #[test]
    fn the_sheet_shows_each_texture_enlarged_and_tiled() {
        let texture = Picture::from_fn(16, |x, _| if x == 0 { RED } else { BLUE });
        let bytes = sheet(&[texture]).unwrap();
        let mut reader = png::Decoder::new(Cursor::new(&bytes)).read_info().unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut data).unwrap();
        let red_in_first_row = data[8 * info.line_size..][..info.line_size]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == RED)
            .count();
        // One column at 12 times the size, then three at 4 times.
        assert_eq!(red_in_first_row, 12 + 3 * 4);
    }
}
