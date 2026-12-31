//! Bungie's own pictures of the two guns that 75 Damage looks for.
//!
//! The only thing that is asked for without an API key, and none is sent. The
//! hashes and paths are from the public list of items, version
//! 245114.26.10.13.2000-1. The app keeps the pictures and asks only once.

use std::io::Cursor;

use image::codecs::jpeg::JpegDecoder;
use image::{ColorType, ImageDecoder};
use limiter_model::{Gun, GunPicture, GUN_PICTURE_SIZE};

use crate::api::{Response, Unreachable};

/// A gun as it is, or with an ornament.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GunLook {
    pub gun: Gun,
    /// The gun or its ornament.
    pub name: &'static str,
    /// Of that item.
    pub hash: u32,
    /// On `www.bungie.net`.
    pub path: &'static str,
}

/// Every look of both guns, the plain one first.
pub const GUN_LOOKS: [GunLook; 6] = [
    GunLook {
        gun: Gun::Duality,
        name: "Duality",
        hash: 3_460_576_091,
        path: "/common/destiny2_content/icons/084c8f65d56ce5d74718d49b17874315.jpg",
    },
    GunLook {
        gun: Gun::Duality,
        name: "Antiquity",
        hash: 1_929_437_677,
        path: "/common/destiny2_content/icons/ec28ff91d78fc95415f7ea31ccb112e2.jpg",
    },
    GunLook {
        gun: Gun::Duality,
        name: "Binary Function",
        hash: 3_756_164_435,
        path: "/common/destiny2_content/icons/7bef9fa3afda09a70bfd3ed6d4ae40e0.jpg",
    },
    GunLook {
        gun: Gun::Lorentz,
        name: "Lorentz Driver",
        hash: 3_761_898_871,
        path: "/common/destiny2_content/icons/4d6d145ff3a33a0a30407cc60d7e9e3b.jpg",
    },
    GunLook {
        gun: Gun::Lorentz,
        name: "Stable Prototype",
        hash: 1_352_091_900,
        path: "/common/destiny2_content/icons/d7182c9b516ca6f5d491cc65b0880bb7.jpg",
    },
    GunLook {
        gun: Gun::Lorentz,
        name: "Open Hands",
        hash: 3_789_077_741,
        path: "/common/destiny2_content/icons/f640c6472386c6261180538ab84a0a66.jpg",
    },
];

/// Fetches a file from `www.bungie.net` without a key, and never follows a
/// redirect.
pub trait IconTransport {
    fn icon(&mut self, path: &str) -> Result<Response, Unreachable>;
}

/// Fetches all pictures, in the order of [`GUN_LOOKS`]. If one fails, all do, and
/// the error says why. This takes a while.
pub fn load_gun_icons(transport: &mut dyn IconTransport) -> Result<Vec<GunPicture>, String> {
    let load = |look: &GunLook| {
        let answer = transport
            .icon(look.path)
            .map_err(|Unreachable| "www.bungie.net could not be reached".to_owned())?;
        if answer.status != 200 {
            let status = answer.status;
            return Err(format!("www.bungie.net answered with error {status}"));
        }
        let name = look.name;
        decode(&answer.body)
            .ok_or_else(|| format!("what came for {name} is not a picture of the right size"))
    };
    GUN_LOOKS.iter().map(load).collect()
}

/// Only a JPEG of exactly the right size. That is checked before the pixels are
/// read.
fn decode(bytes: &[u8]) -> Option<GunPicture> {
    let decoder = JpegDecoder::new(Cursor::new(bytes)).ok()?;
    let side = u32::try_from(GUN_PICTURE_SIZE).ok()?;
    if decoder.dimensions() != (side, side) || decoder.color_type() != ColorType::Rgb8 {
        return None;
    }
    let mut rgb = vec![0; GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3];
    decoder.read_image(&mut rgb).ok()?;
    GunPicture::new(&rgb)
}

#[cfg(test)]
mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::ExtendedColorType;

    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let pixels = [200, 40, 90].repeat((width * height) as usize);
        JpegEncoder::new(&mut bytes)
            .encode(&pixels, width, height, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    struct Fake {
        asked: Vec<String>,
        /// For every picture but the first.
        others: Result<Response, Unreachable>,
    }

    impl IconTransport for Fake {
        fn icon(&mut self, path: &str) -> Result<Response, Unreachable> {
            self.asked.push(path.to_owned());
            if self.asked.len() == 1 {
                return answer(200, jpeg(96, 96));
            }
            self.others.clone()
        }
    }

    fn answer(status: u16, body: Vec<u8>) -> Result<Response, Unreachable> {
        Ok(Response { status, body })
    }

    fn load(others: Result<Response, Unreachable>) -> (Result<Vec<GunPicture>, String>, usize) {
        let mut fake = Fake {
            asked: Vec::new(),
            others,
        };
        let result = load_gun_icons(&mut fake);
        (result, fake.asked.len())
    }

    #[test]
    fn every_look_is_asked_for_once() {
        let mut fake = Fake {
            asked: Vec::new(),
            others: answer(200, jpeg(96, 96)),
        };
        let icons = load_gun_icons(&mut fake).unwrap();
        assert_eq!(icons.len(), GUN_LOOKS.len());
        assert_eq!(fake.asked, GUN_LOOKS.map(|look| look.path));
        for (byte, wanted) in icons[0].rgb().iter().zip([200u8, 40, 90]) {
            assert!(byte.abs_diff(wanted) < 6, "red, green and blue: {byte}");
        }
        for gun in Gun::ALL {
            let looks: Vec<_> = GUN_LOOKS.iter().filter(|look| look.gun == gun).collect();
            assert_eq!((looks[0].name, looks.len()), (gun.label(), 3));
        }
        for look in GUN_LOOKS {
            let same = |other: &&GunLook| other.path == look.path || other.hash == look.hash;
            assert_eq!(GUN_LOOKS.iter().filter(same).count(), 1);
        }
    }

    #[test]
    fn anything_but_a_picture_of_that_size_is_refused() {
        let mut cut_off = jpeg(96, 96);
        cut_off.truncate(200);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend([0; 100]);
        for body in [jpeg(97, 96), jpeg(8, 8), png, b"<html>".to_vec(), vec![]] {
            let (result, asked) = load(answer(200, body));
            assert!(result.unwrap_err().contains("not a picture"));
            assert_eq!(asked, 2, "stops at the first failure");
        }
        // Whatever comes out, it must not panic.
        let _ = decode(&cut_off);
        let (result, _) = load(answer(302, jpeg(96, 96)));
        assert!(result.unwrap_err().contains("error 302"));
        let (result, _) = load(Err(Unreachable));
        assert!(result.unwrap_err().contains("could not be reached"));
    }
}
