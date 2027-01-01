//! Draws the track that is playing: as an overlay widget, and small for a tile
//! on Home. Each place keeps its own [`CoverTexture`].

use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    pos2, vec2, Color32, ColorImage, Context, FontId, Painter, Pos2, Rect, Shape, TextureHandle,
    TextureOptions, Vec2,
};
use image::{imageops::FilterType, ImageReader, Limits};
use limiter_model::{NowPlaying, PlayState, Track};

use crate::inputs::{Look, Painted};
use crate::theme::{semibold, ui_font, Accent, HINT, TEXT, TRACK};
use crate::widgets::{clock, elided, picture, text_elided};

/// Widest and narrowest the overlay widget gets.
pub const MAX_WIDTH: f32 = 300.0;
const MIN_WIDTH: f32 = 180.0;
/// Height of the Home tile's content.
pub const TILE_HEIGHT: f32 = 48.0;
/// Covers with a longer side are refused.
const MAX_COVER_SIDE: u32 = 2048;
/// Enough to decode the largest cover allowed.
const MAX_DECODE_BYTES: u64 = 32 * 1024 * 1024;
/// Side of the texture, in pixels.
const TEXTURE_SIDE: u32 = 192;

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_COVER_SIDE);
    limits.max_image_height = Some(MAX_COVER_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut image = reader.decode().ok()?;
    if image.width().max(image.height()) > TEXTURE_SIDE {
        image = image.resize(TEXTURE_SIDE, TEXTURE_SIDE, FilterType::Triangle);
    }
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// The one texture of the cover that is shown.
#[derive(Default)]
pub struct CoverTexture {
    /// The bytes it was made from, and `None` if they are no picture.
    shown: Option<(Arc<[u8]>, Option<TextureHandle>)>,
}

impl CoverTexture {
    /// The texture for these bytes, decoded only when they are new. With
    /// `None` it is freed.
    pub fn show(&mut self, ctx: &Context, cover: Option<&Arc<[u8]>>) -> Option<&TextureHandle> {
        let Some(cover) = cover else {
            self.shown = None;
            return None;
        };
        let known = self
            .shown
            .as_ref()
            .is_some_and(|(bytes, _)| Arc::ptr_eq(bytes, cover) || bytes == cover);
        if !known {
            let texture =
                decode(cover).map(|image| ctx.load_texture("cover", image, TextureOptions::LINEAR));
            self.shown = Some((cover.clone(), texture));
        }
        self.shown.as_ref()?.1.as_ref()
    }

    /// Frees it, for when the place that shows it is gone.
    pub fn clear(&mut self) {
        self.shown = None;
    }
}

/// When the shown second changes. `None` if it will not.
fn next_second(track: &Track, now: Instant) -> Option<Duration> {
    let position = track.position_at(now);
    let moving =
        track.state == PlayState::Playing && !track.length.is_zero() && position < track.length;
    moving.then(|| {
        let left = 1000 - u64::from(position.subsec_millis());
        Duration::from_millis(left + 1)
    })
}

/// Where the texts of the widget start.
fn text_left(picture: bool) -> f32 {
    if picture {
        64.0
    } else {
        10.0
    }
}

fn fraction(track: &Track, now: Instant) -> f32 {
    if track.length.is_zero() {
        return 0.0;
    }
    let done = track.position_at(now).as_secs_f32() / track.length.as_secs_f32();
    done.clamp(0.0, 1.0)
}

/// One line, cut with `…` at `width`, with its left middle at `at`.
fn line(
    painter: &Painter,
    at: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> Shape {
    let galley = elided(painter, width, text, font, color);
    let at = at - vec2(0.0, galley.size().y / 2.0);
    Shape::galley(at, galley, color)
}

fn pause_sign(shapes: &mut Vec<Shape>, center: Pos2, scale: f32, color: Color32) {
    for side in [-3.0, 3.0] {
        let bar = Rect::from_center_size(center + vec2(side * scale, 0.0), vec2(3.0, 11.0) * scale);
        shapes.push(Shape::rect_filled(bar, scale, color));
    }
}

/// The overlay widget. It is empty unless there is a track.
pub struct Widget<'a> {
    pub now_playing: &'a NowPlaying,
    /// The user's settings of these names.
    pub cover: bool,
    pub progress: bool,
}

/// Unscaled width of the texts' room in the overlay widget, and of all of it.
fn widths(painter: &Painter, track: &Track, picture: bool) -> (f32, f32) {
    let width = |text: &str, font| {
        let galley = painter.layout_no_wrap(text.to_owned(), font, Color32::WHITE);
        galley.size().x
    };
    let paused = if track.state == PlayState::Paused {
        20.0
    } else {
        0.0
    };
    let fixed = text_left(picture) + paused + 10.0;
    let text = width(&track.title, semibold(13.0)).max(width(&track.artist, ui_font(11.0)));
    let all = (fixed + text.ceil()).clamp(MIN_WIDTH, MAX_WIDTH);
    (all - fixed, all)
}

impl Widget<'_> {
    pub fn paint(
        &self,
        painter: &Painter,
        texture: &mut CoverTexture,
        look: Look,
        now: Instant,
    ) -> Painted {
        let NowPlaying::Track(track) = self.now_playing else {
            texture.clear();
            return Painted {
                shapes: Vec::new(),
                size: Vec2::ZERO,
                repaint: None,
            };
        };
        let Look { colors, scale } = look;
        let cover = track.cover.as_ref().filter(|_| self.cover);
        let texture = texture.show(painter.ctx(), cover);
        let (text_width, width) = widths(painter, track, texture.is_some());
        let size = vec2(width, 60.0) * scale;
        let mut shapes = vec![Shape::rect_filled(
            Rect::from_min_size(Pos2::ZERO, size),
            8.0 * scale,
            colors.background,
        )];
        if let Some(texture) = texture {
            let rect = Rect::from_min_size(pos2(6.0, 6.0) * scale, Vec2::splat(48.0) * scale);
            shapes.push(picture(texture, rect, Color32::WHITE));
        }
        let left = text_left(texture.is_some());
        let font = |font: FontId| FontId::new(font.size * scale, font.family);
        shapes.push(line(
            painter,
            pos2(left, 16.0) * scale,
            text_width * scale,
            &track.title,
            font(semibold(13.0)),
            colors.text,
        ));
        shapes.push(line(
            painter,
            pos2(left, 33.0) * scale,
            text_width * scale,
            &track.artist,
            font(ui_font(11.0)),
            colors.value,
        ));
        if track.state == PlayState::Paused {
            let at = pos2(width - 14.0, 24.0) * scale;
            pause_sign(&mut shapes, at, scale, colors.off);
        }
        let mut repaint = None;
        if self.progress && !track.length.is_zero() {
            let bar = Rect::from_min_max(pos2(left, 47.0), pos2(width - 10.0, 50.0)) * scale;
            let mut done = bar;
            done.set_width(bar.width() * fraction(track, now));
            let faint = colors.off.gamma_multiply(0.4);
            shapes.push(Shape::rect_filled(bar, 1.5 * scale, faint));
            shapes.push(Shape::rect_filled(done, 1.5 * scale, colors.highlight));
            repaint = next_second(track, now);
        }
        Painted {
            shapes,
            size,
            repaint,
        }
    }
}

/// Draws the Home tile into `rect`, which is [`TILE_HEIGHT`] high, on the
/// window's background. Returns when to draw again.
pub fn paint_tile(
    painter: &Painter,
    rect: Rect,
    now_playing: &NowPlaying,
    cover: &mut CoverTexture,
    accent: Accent,
    now: Instant,
) -> Option<Duration> {
    let track = match now_playing {
        NowPlaying::Track(track) => track,
        other => {
            cover.clear();
            let text = match other {
                NowPlaying::Failed(_) => "Cannot read what Spotify plays",
                _ => "Spotify is not running",
            };
            let at = rect.left_center();
            let hint = accent.readable(HINT);
            text_elided(painter, at, rect.width(), text, ui_font(12.0), hint);
            return None;
        }
    };
    let mut left = rect.left();
    if let Some(texture) = cover.show(painter.ctx(), track.cover.as_ref()) {
        let side = Vec2::splat(TILE_HEIGHT);
        let square = Rect::from_min_size(rect.min, side);
        painter.add(picture(texture, square, Color32::WHITE));
        left += TILE_HEIGHT + 10.0;
    }
    let time = if track.length.is_zero() {
        String::new()
    } else {
        format!(
            "{} / {}",
            clock(track.position_at(now)),
            clock(track.length)
        )
    };
    let galley = painter.layout_no_wrap(time, ui_font(11.0), accent.readable(HINT));
    let time_width = galley.size().x;
    let at = pos2(rect.right() - time_width, rect.top() + 25.0);
    painter.galley(at, galley, HINT);
    let width = rect.right() - left;
    let title = pos2(left, rect.top() + 11.0);
    let color = accent.readable(TEXT);
    let paused = track.state == PlayState::Paused;
    let title_width = width - if paused { 18.0 } else { 0.0 };
    let font = semibold(13.0);
    text_elided(painter, title, title_width, &track.title, font, color);
    if paused {
        let mut shapes = Vec::new();
        let at = pos2(rect.right() - 7.0, title.y);
        pause_sign(&mut shapes, at, 1.0, accent.readable(HINT));
        painter.extend(shapes);
    }
    text_elided(
        painter,
        pos2(left, rect.top() + 31.0),
        width - time_width - 8.0,
        &track.artist,
        ui_font(11.0),
        accent.readable(HINT),
    );
    if !track.length.is_zero() {
        let bar = Rect::from_min_max(
            pos2(left, rect.bottom() - 4.0),
            pos2(rect.right(), rect.bottom() - 1.0),
        );
        let mut done = bar;
        done.set_width(bar.width() * fraction(track, now));
        painter.rect_filled(bar, 1.5, TRACK);
        painter.rect_filled(done, 1.5, accent.main);
    }
    next_second(track, now)
}

#[cfg(test)]
mod tests {
    use eframe::egui::RawInput;
    use image::{ImageFormat, RgbImage};
    use limiter_model::Settings;

    use super::*;
    use crate::theme::{install_fonts, WidgetColors};

    fn with_painter(test: impl FnOnce(&Painter)) {
        let ctx = Context::default();
        install_fonts(&ctx);
        let mut test = Some(test);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            if let Some(test) = test.take() {
                test(ui.painter());
            }
        });
        output.textures_delta.clear();
    }

    fn look() -> Look {
        let o = Settings::default();
        Look {
            colors: WidgetColors::new(None, o.general.accent, o.overlay.background_color, 1.0),
            scale: 1.0,
        }
    }

    fn png(width: u32, height: u32) -> Arc<[u8]> {
        let mut out = Cursor::new(Vec::new());
        RgbImage::new(width, height)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner().into()
    }

    fn track(state: PlayState, title: &str) -> Track {
        Track {
            title: title.into(),
            artist: title.into(),
            album: String::new(),
            state,
            position: Duration::from_millis(10_300),
            read_at: Instant::now(),
            length: Duration::from_secs(60),
            cover: None,
        }
    }

    fn widget(now_playing: &NowPlaying) -> Widget<'_> {
        Widget {
            now_playing,
            cover: true,
            progress: true,
        }
    }

    #[test]
    fn broken_and_huge_covers_are_refused() {
        assert!(decode(&[]).is_none());
        assert!(decode(b"not a picture").is_none());
        let whole = png(64, 64);
        assert!(decode(&whole[..whole.len() / 2]).is_none());
        assert!(decode(&png(MAX_COVER_SIDE + 1, 1)).is_none());
        assert!(decode(&png(1, MAX_COVER_SIDE + 1)).is_none());
        let large = decode(&png(1000, 500)).unwrap();
        assert_eq!(large.resolution(), [TEXTURE_SIDE as usize, 96]);
    }

    #[test]
    fn one_texture_is_kept_and_freed() {
        let ctx = Context::default();
        let textures = || ctx.tex_manager().read().num_allocated();
        let before = textures();
        let mut cover = CoverTexture::default();
        let first = png(8, 8);
        let id = cover.show(&ctx, Some(&first)).unwrap().id();
        assert_eq!(cover.show(&ctx, Some(&first)).unwrap().id(), id);
        assert_ne!(cover.show(&ctx, Some(&png(9, 9))).unwrap().id(), id);
        assert_eq!(textures(), before + 1);
        assert!(cover.show(&ctx, None).is_none());
        assert_eq!(textures(), before);
        let broken: Arc<[u8]> = vec![1, 2, 3].into();
        assert!(cover.show(&ctx, Some(&broken)).is_none());
        assert_eq!(textures(), before);
    }

    #[test]
    fn a_cover_that_is_no_picture_takes_no_room() {
        with_painter(|painter| {
            let mut texture = CoverTexture::default();
            let mut playing = track(PlayState::Playing, &"wide title ".repeat(3));
            let mut size = |playing: &Track| {
                let playing = NowPlaying::Track(playing.clone());
                let widget = widget(&playing);
                let painted = widget.paint(painter, &mut texture, look(), Instant::now());
                painted.size.x
            };
            let without = size(&playing);
            playing.cover = Some(vec![1, 2, 3].into());
            assert_eq!(size(&playing), without);
            playing.cover = Some(png(8, 8));
            assert_eq!(size(&playing), without + 54.0);
        });
    }

    #[test]
    fn long_texts_are_cut_and_the_width_is_limited() {
        with_painter(|painter| {
            let long = "a very long name ".repeat(40);
            let playing = NowPlaying::Track(track(PlayState::Playing, &long));
            let mut texture = CoverTexture::default();
            let painted = widget(&playing).paint(painter, &mut texture, look(), Instant::now());
            assert_eq!(painted.size, vec2(MAX_WIDTH, 60.0));
            let texts: Vec<_> = painted
                .shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::Text(t) => Some((t.pos.x + t.galley.size().x, t.galley.elided)),
                    _ => None,
                })
                .collect();
            assert_eq!(texts.len(), 2);
            assert!(texts.iter().all(|(right, cut)| *cut && *right <= MAX_WIDTH));
            let short = NowPlaying::Track(track(PlayState::Playing, "a"));
            let twice = Look {
                scale: 2.0,
                ..look()
            };
            let painted = widget(&short).paint(painter, &mut texture, twice, Instant::now());
            assert_eq!(painted.size, vec2(MIN_WIDTH, 60.0) * 2.0);
        });
    }

    #[test]
    fn the_home_tile_draws_a_track_inside_its_place() {
        with_painter(|painter| {
            let mut playing = track(PlayState::Playing, &"long name ".repeat(40));
            playing.cover = Some(png(8, 8));
            let now = playing.read_at;
            let playing = NowPlaying::Track(playing);
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(260.0, TILE_HEIGHT));
            let accent = Accent::new(limiter_model::Rgb(10, 175, 151));
            let mut cover = CoverTexture::default();
            let repaint = paint_tile(painter, rect, &playing, &mut cover, accent, now);
            assert_eq!(repaint, Some(Duration::from_millis(701)));
            assert!(cover.shown.is_some());
            painter.for_each_shape(|shape| {
                let bounds = shape.shape.visual_bounding_rect();
                assert!(rect.expand(0.5).contains_rect(bounds), "{bounds:?}");
            });
        });
    }

    #[test]
    fn nothing_without_a_track_and_repaints_each_second_only_when_needed() {
        with_painter(|painter| {
            let mut texture = CoverTexture::default();
            let now = Instant::now();
            let mut paint = |w: Widget<'_>| w.paint(painter, &mut texture, look(), now);
            let playing = track(PlayState::Playing, "a");
            let later = next_second(&playing, playing.read_at).unwrap();
            assert_eq!(later, Duration::from_millis(701));
            let playing = NowPlaying::Track(playing);
            let repaint = paint(widget(&playing)).repaint.unwrap();
            assert!(repaint <= Duration::from_millis(1001) && repaint > Duration::ZERO);
            let hidden_bar = Widget {
                progress: false,
                ..widget(&playing)
            };
            assert_eq!(paint(hidden_bar).repaint, None);
            let paused = NowPlaying::Track(track(PlayState::Paused, "a"));
            let shown = paint(widget(&paused));
            assert_eq!(shown.repaint, None);
            assert!(shown.size.x > 0.0);
            let mut ended = track(PlayState::Playing, "a");
            ended.position = ended.length;
            assert_eq!(next_second(&ended, now), None);
            for none in [NowPlaying::NotRunning, NowPlaying::Failed("why".into())] {
                let painted = paint(widget(&none));
                assert!(painted.shapes.is_empty() && painted.size == Vec2::ZERO);
                assert_eq!(painted.repaint, None);
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(260.0, TILE_HEIGHT));
                let accent = Accent::new(limiter_model::Rgb(10, 175, 151));
                let mut cover = CoverTexture::default();
                let repaint = paint_tile(painter, rect, &none, &mut cover, accent, now);
                assert_eq!(repaint, None);
            }
        });
    }
}
