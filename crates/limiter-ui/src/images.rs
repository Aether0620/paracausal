//! User-chosen images, loaded from disk once and kept as textures.

use std::collections::HashMap;

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{imageops::FilterType, ImageReader};
use limiter_model::{Gun, GunPicture, GUN_PICTURE_SIZE};

/// Larger images are scaled down before upload.
const MAX_SIDE: u32 = 2048;

#[derive(Default)]
pub struct Images {
    loaded: HashMap<String, Result<TextureHandle, String>>,
    guns: HashMap<Gun, (GunPicture, TextureHandle)>,
}

impl Images {
    /// The texture for `path`, or why it cannot be shown.
    pub fn get(&mut self, ctx: &Context, path: &str) -> Result<TextureHandle, String> {
        if let Some(entry) = self.loaded.get(path) {
            return entry.clone();
        }
        let entry = decode(path).map(|image| ctx.load_texture(path, image, TextureOptions::LINEAR));
        self.loaded.insert(path.to_owned(), entry.clone());
        entry
    }

    /// The texture for the picture of a gun.
    pub fn gun(&mut self, ctx: &Context, gun: Gun, picture: &GunPicture) -> TextureHandle {
        if let Some((_, texture)) = self.guns.get(&gun).filter(|(old, _)| old == picture) {
            return texture.clone();
        }
        let size = [GUN_PICTURE_SIZE; 2];
        let image = ColorImage::from_rgb(size, picture.rgb());
        let texture = ctx.load_texture(gun.label(), image, TextureOptions::LINEAR);
        self.guns.insert(gun, (picture.clone(), texture.clone()));
        texture
    }

    /// Read the file again next time, in case it changed.
    pub fn forget(&mut self, path: &str) {
        self.loaded.remove(path);
    }
}

fn decode(path: &str) -> Result<ColorImage, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| format!("Could not open the image: {e}"))?;
    let mut image = reader
        .decode()
        .map_err(|e| format!("Could not read the image: {e}"))?;
    if image.width() > MAX_SIDE || image.height() > MAX_SIDE {
        image = image.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_an_error() {
        assert!(decode("Z:\\no\\such\\image.png").is_err());
    }
}
