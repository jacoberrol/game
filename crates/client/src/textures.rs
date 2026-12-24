//! Block textures: reading them, placeholders for missing ones, and smaller versions for
//! drawing far away.

use std::error::Error;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek};

use game_core::catalog::Look;

/// Width and height in pixels.
pub const SIZE: usize = 16;
/// The full size and each half of it down to one pixel.
pub const LEVELS: u32 = SIZE.ilog2() + 1;

/// See-through pixels have an alpha below this. `scene.wgsl` uses the same limit.
const VISIBLE_ALPHA: f32 = 0.5;

/// A texture that is needed, and what for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    pub name: String,
    pub look: Look,
}

/// Rows of sRGB pixels with alpha, from the top left.
type Pixels = Vec<[u8; 4]>;

/// The pixels of the named texture, `SIZE` x `SIZE`. Uses a placeholder if there is no
/// valid file.
pub fn load(name: &str, look: Look) -> Pixels {
    let path = format!(
        "{}/../../assets/textures/{name}.png",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut pixels = match File::open(&path) {
        Ok(file) => read_png(BufReader::new(file)).unwrap_or_else(|error| {
            eprintln!("cannot use {path}: {error}");
            placeholder(name, look)
        }),
        Err(_) => placeholder(name, look),
    };
    for [.., alpha] in &mut pixels {
        *alpha = if look == Look::Opaque || *alpha >= 128 {
            255
        } else {
            0
        };
    }
    pixels
}

fn read_png(file: impl BufRead + Seek) -> Result<Pixels, Box<dyn Error>> {
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let (width, height) = reader.info().size();
    if (width as usize, height as usize) != (SIZE, SIZE) {
        return Err(format!("it is {width} x {height} pixels, not {SIZE} x {SIZE}").into());
    }
    let mut bytes = vec![0; SIZE * SIZE * 4];
    let bytes_used = reader.next_frame(&mut bytes)?.buffer_size();
    let bytes = &bytes[..bytes_used];
    Ok(match reader.output_color_type().0 {
        png::ColorType::GrayscaleAlpha => {
            let pixels = bytes.as_chunks().0.iter();
            pixels
                .map(|&[gray, alpha]| [gray, gray, gray, alpha])
                .collect()
        }
        _ => bytes.as_chunks().0.to_vec(),
    })
}

/// Noise in a color of its own, both worked out from the name.
fn placeholder(name: &str, look: Look) -> Pixels {
    // The FNV-1a hash, which gives the same result on every computer.
    let mut random = name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    // The SplitMix64 random number generator, as a number from 0 to 1.
    let mut random = move || {
        random = random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = random;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((bits ^ (bits >> 31)) >> 40) as f32 / (1 << 24) as f32
    };

    let hue = random() * 6.0;
    let saturation = 0.25 + 0.4 * random();
    let brightness = 0.5 + 0.35 * random();
    let color = [0.0, 4.0, 2.0].map(|offset| {
        let strength = ((hue + offset) % 6.0 - 3.0).abs() - 1.0;
        brightness * (1.0 - saturation * (1.0 - strength.clamp(0.0, 1.0)))
    });
    // Plants are blades of different heights.
    let blades: [f32; SIZE] = std::array::from_fn(|_| random() * SIZE as f32);

    let mut pixels = Vec::with_capacity(SIZE * SIZE);
    for y in 0..SIZE {
        for blade in blades {
            let noise = 0.85 + 0.3 * random();
            let [r, g, b] = color.map(|channel| (channel * noise * 255.0) as u8);
            let visible = match look {
                Look::Opaque => true,
                Look::Cutout => random() < 0.75,
                Look::Cross => blade > (SIZE - y) as f32,
            };
            pixels.push([r, g, b, if visible { 255 } else { 0 }]);
        }
    }
    pixels
}

/// The texture at full size and every smaller size, each half as wide as the one before.
pub fn mipmaps(pixels: &Pixels) -> Vec<Pixels> {
    let mut level: Vec<[f32; 4]> = pixels
        .iter()
        .map(|&[r, g, b, a]| {
            let [r, g, b] = [r, g, b].map(to_linear);
            [r, g, b, f32::from(a) / 255.0]
        })
        .collect();
    let visible = |level: &[[f32; 4]]| level.iter().filter(|p| p[3] >= VISIBLE_ALPHA).count();
    let coverage = visible(&level) as f32 / level.len() as f32;
    // See-through pixels take the average color, so that their own does not show at edges.
    let average = average_color(&level);
    for pixel in &mut level {
        if pixel[3] == 0.0 {
            pixel[..3].copy_from_slice(&average);
        }
    }

    let mut levels = vec![to_bytes(&level)];
    let mut size = SIZE;
    while size > 1 {
        size /= 2;
        level = (0..size * size)
            .map(|index| {
                let (x, y) = (index % size * 2, index / size * 2);
                let from = [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .map(|(dx, dy)| level[(y + dy) * size * 2 + x + dx]);
                let [r, g, b] = average_color(&from);
                [
                    r,
                    g,
                    b,
                    from.iter().map(|pixel| pixel[3]).sum::<f32>() / 4.0,
                ]
            })
            .collect();
        let mut scaled = level.clone();
        keep_coverage(&mut scaled, coverage);
        levels.push(to_bytes(&scaled));
    }
    levels
}

/// The average of the pixels that can be seen, or of all if none can.
fn average_color(pixels: &[[f32; 4]]) -> [f32; 3] {
    let total: f32 = pixels.iter().map(|pixel| pixel[3]).sum();
    [0, 1, 2].map(|channel| {
        if total > 0.0 {
            pixels.iter().map(|p| p[channel] * p[3]).sum::<f32>() / total
        } else {
            pixels.iter().map(|p| p[channel]).sum::<f32>() / pixels.len() as f32
        }
    })
}

/// Changes alpha so that the given part of the pixels can be seen, and at least one. Averaging
/// alone would make leaves and plants thinner or thicker with distance.
fn keep_coverage(pixels: &mut [[f32; 4]], coverage: f32) {
    let count = ((coverage * pixels.len() as f32).round() as usize).max(1);
    // Many pixels have equal alpha. Among those, take some from all over the texture: the
    // number of pixels is a power of two, so an odd factor gives each a different place.
    let mut order: Vec<_> = (0..pixels.len()).collect();
    order.sort_by_key(|index| index * 37 % pixels.len());
    order.sort_by(|a, b| pixels[*b][3].total_cmp(&pixels[*a][3]));

    for (place, index) in order.into_iter().enumerate() {
        let alpha = &mut pixels[index][3];
        // Clear of the limit, so that blending with the next pixel does not hide it.
        *alpha = if place < count {
            alpha.max(VISIBLE_ALPHA + 0.1)
        } else {
            alpha.min(VISIBLE_ALPHA - 0.1)
        };
    }
}

fn to_linear(channel: u8) -> f32 {
    let channel = f32::from(channel) / 255.0;
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(channel: f32) -> u8 {
    let channel = if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    };
    (channel * 255.0).round() as u8
}

fn to_bytes(pixels: &[[f32; 4]]) -> Pixels {
    let bytes = |&[r, g, b, a]: &[f32; 4]| {
        let alpha = (a * 255.0).round() as u8;
        [to_srgb(r), to_srgb(g), to_srgb(b), alpha]
    };
    pixels.iter().map(bytes).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io::Cursor;

    use super::*;

    fn coverage(pixels: &Pixels) -> f32 {
        let visible = pixels.iter().filter(|pixel| pixel[3] >= 128).count();
        visible as f32 / pixels.len() as f32
    }

    #[test]
    fn placeholders_differ_by_name_and_stay_the_same() {
        let names = [
            "grass", "dirt", "rock", "log", "leaves", "ore_vein", "a", "b",
        ];
        let all: HashSet<_> = names.map(|name| placeholder(name, Look::Opaque)).into();

        assert_eq!(all.len(), names.len());
        for name in names {
            assert!(all.contains(&placeholder(name, Look::Opaque)));
        }
    }

    #[test]
    fn only_some_looks_have_see_through_pixels() {
        for name in ["a", "b", "c", "d"] {
            assert_eq!(coverage(&placeholder(name, Look::Opaque)), 1.0);
            for look in [Look::Cutout, Look::Cross] {
                let coverage = coverage(&placeholder(name, look));
                assert!((0.1..0.9).contains(&coverage), "{look:?} {coverage}");
            }
        }
    }

    #[test]
    fn missing_textures_get_a_placeholder() {
        let pixels = load("there is no such texture", Look::Cutout);
        assert_eq!(
            pixels,
            placeholder("there is no such texture", Look::Cutout)
        );
    }

    #[test]
    fn reads_png_files_of_the_right_size_only() {
        let png = |size: usize, color, pixel: &[u8]| {
            let mut file = Vec::new();
            let mut encoder = png::Encoder::new(&mut file, size as u32, size as u32);
            encoder.set_color(color);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixel.repeat(size * size)).unwrap();
            writer.finish().unwrap();
            read_png(Cursor::new(file))
        };

        for (color, pixel, expected) in [
            (png::ColorType::Rgba, &[1, 2, 3, 4][..], [1, 2, 3, 4]),
            (png::ColorType::Rgb, &[1, 2, 3], [1, 2, 3, 255]),
            (png::ColorType::Grayscale, &[7], [7, 7, 7, 255]),
        ] {
            assert_eq!(png(SIZE, color, pixel).unwrap(), [expected; SIZE * SIZE]);
        }
        assert!(png(SIZE * 2, png::ColorType::Rgb, &[1, 2, 3]).is_err());
        assert!(read_png(Cursor::new(b"not a png")).is_err());
    }

    #[test]
    fn smaller_versions_mix_light_and_not_srgb_values() {
        let checkerboard = (0..SIZE * SIZE)
            .map(|index| match (index + index / SIZE) % 2 {
                0 => [0, 0, 0, 255],
                _ => [255; 4],
            })
            .collect();

        let levels = mipmaps(&checkerboard);

        assert_eq!(levels.len(), LEVELS as usize);
        assert_eq!(levels[0], checkerboard);
        for (level, size) in levels[1..].iter().zip([8, 4, 2, 1]) {
            // Half of the light of white is 188 in sRGB.
            assert_eq!(*level, vec![[188, 188, 188, 255]; size * size]);
        }
    }

    #[test]
    fn see_through_textures_do_not_thin_out_when_smaller() {
        for look in [Look::Cutout, Look::Cross] {
            let levels = mipmaps(&placeholder("leaves", look));
            let full = coverage(&levels[0]);
            for level in &levels[1..] {
                let error = coverage(level) - full;
                // Within one pixel, which is a lot for the smallest sizes.
                assert!(error.abs() <= 1.0 / level.len() as f32, "{look:?} {error}");
            }
        }
    }

    #[test]
    fn the_color_of_see_through_pixels_does_not_show() {
        let half = (0..SIZE * SIZE)
            .map(|index| match index % SIZE {
                0..5 => [255, 0, 255, 0],
                _ => [0, 200, 0, 255],
            })
            .collect();

        for [r, g, b, _] in mipmaps(&half).concat() {
            assert_eq!([r, g, b], [0, 200, 0]);
        }
    }
}
