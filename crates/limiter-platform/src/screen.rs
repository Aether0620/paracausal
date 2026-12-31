//! Reading colours from the game's part of the screen.
//!
//! Every function takes the game area, from [`crate::game::window_rect`], and
//! reads nothing outside it. Another window in front of the game is read
//! instead of the game, so check the focus first.
//!
//! Positions are physical pixels, so the app must be DPI aware. It is once it
//! has opened an egui window.

use std::ffi::c_void;

use thiserror::Error;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    COLORONCOLOR, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};

/// Most points per axis read for an average.
const GRID: (u32, u32) = (64, 36);

/// Why the screen could not be read.
#[derive(Debug, Error)]
pub enum ScreenError {
    /// The position is not inside the game, or the game area is empty.
    #[error("the position is outside the game window")]
    OutsideGame,
    /// Windows refused.
    #[error("could not read the screen: {0}")]
    Windows(windows::core::Error),
}

/// A colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

/// An area in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    /// Left edge. Negative on a monitor left of the main one.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl ScreenRect {
    /// Whether a pixel is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let inside = |position: i32, start: i32, size: u32| {
            (0..i64::from(size)).contains(&(i64::from(position) - i64::from(start)))
        };
        inside(x, self.x, self.width) && inside(y, self.y, self.height)
    }
}

/// A copy of a part of the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Red, green and blue of every pixel, top row first.
    pub rgb: Vec<u8>,
}

/// Copies an area at its real size. What is outside the game is black. An area
/// that is outside it completely, or larger than any screen, is refused.
///
/// This can take as long as a frame of the monitor.
pub fn region(game: ScreenRect, area: ScreenRect) -> Result<Picture, ScreenError> {
    copy_region(ScreenDc::get()?.0, game, area)
}

fn copy_region(source: HDC, game: ScreenRect, area: ScreenRect) -> Result<Picture, ScreenError> {
    const MAX_SIDE: u32 = 16_384;
    // The part of one axis in both: where it starts, and how long it is.
    let shared = |start: i32, size: u32, game_start: i32, game_size: u32| {
        let end = |start: i32, size: u32| i64::from(start) + i64::from(size);
        let from = i64::from(start.max(game_start));
        let length = end(start, size).min(end(game_start, game_size)) - from;
        Some((i32::try_from(from).ok()?, i32::try_from(length).ok()?)).filter(|(_, l)| *l > 0)
    };
    let across = shared(area.x, area.width, game.x, game.width);
    let down = shared(area.y, area.height, game.y, game.height);
    let (Some((x, width)), Some((y, height))) = (across, down) else {
        return Err(ScreenError::OutsideGame);
    };
    if area.width.max(area.height) > MAX_SIDE {
        return Err(ScreenError::OutsideGame);
    }
    // New bitmaps are black.
    let canvas = Canvas::new(area.width, area.height)?;
    // SAFETY: both device contexts are valid.
    unsafe {
        let (left, top) = (x - area.x, y - area.y);
        BitBlt(
            canvas.dc,
            left,
            top,
            width,
            height,
            Some(source),
            x,
            y,
            SRCCOPY,
        )
        .map_err(ScreenError::Windows)?;
        // Drawing may be queued, and the pixels are read directly.
        let _ = GdiFlush();
    }
    let mut rgb = Vec::with_capacity(canvas.pixels().len() * 3);
    for pixel in canvas.pixels() {
        let [b, g, r, _] = pixel.to_le_bytes();
        rgb.extend([r, g, b]);
    }
    Ok(Picture {
        width: area.width,
        height: area.height,
        rgb,
    })
}

/// Reads one pixel inside the game area.
pub fn pixel(game: ScreenRect, x: i32, y: i32) -> Result<Rgb, ScreenError> {
    if !game.contains(x, y) {
        return Err(ScreenError::OutsideGame);
    }
    let area = ScreenRect {
        x,
        y,
        width: 1,
        height: 1,
    };
    average(ScreenDc::get()?.0, area)
}

/// Reads several pixels that are close together, with one copy of the screen.
/// `None` for those outside the game area.
pub fn pixels(game: ScreenRect, points: &[(i32, i32)]) -> Result<Vec<Option<Rgb>>, ScreenError> {
    read_points(ScreenDc::get()?.0, game, points)
}

fn read_points(
    source: HDC,
    game: ScreenRect,
    points: &[(i32, i32)],
) -> Result<Vec<Option<Rgb>>, ScreenError> {
    let inside = || points.iter().filter(|(x, y)| game.contains(*x, *y));
    let range = |values: &mut dyn Iterator<Item = i32>| {
        values.fold(None, |range: Option<(i32, i32)>, v| {
            Some(range.map_or((v, v), |(low, high)| (low.min(v), high.max(v))))
        })
    };
    let (Some((left, right)), Some((top, bottom))) = (
        range(&mut inside().map(|p| p.0)),
        range(&mut inside().map(|p| p.1)),
    ) else {
        return Ok(vec![None; points.len()]);
    };
    let area = ScreenRect {
        x: left,
        y: top,
        width: left.abs_diff(right) + 1,
        height: top.abs_diff(bottom) + 1,
    };
    let canvas = Canvas::new(area.width, area.height)?;
    copy(source, area, &canvas)?;
    let pixels = canvas.pixels();
    let read = |&(x, y): &(i32, i32)| {
        if !game.contains(x, y) {
            return None;
        }
        let index = y.abs_diff(top) as usize * area.width as usize + x.abs_diff(left) as usize;
        let [b, g, r, _] = pixels.get(index)?.to_le_bytes();
        Some(Rgb { r, g, b })
    };
    Ok(points.iter().map(read).collect())
}

/// Average colour of the game area, from an even grid of up to 64 x 36 points.
pub fn average_color(game: ScreenRect) -> Result<Rgb, ScreenError> {
    if game.width == 0 || game.height == 0 {
        return Err(ScreenError::OutsideGame);
    }
    average(ScreenDc::get()?.0, game)
}

/// Copies an area of the source, scaled to the size of the canvas.
fn copy(source: HDC, area: ScreenRect, canvas: &Canvas) -> Result<(), ScreenError> {
    // SAFETY: both device contexts are valid.
    unsafe {
        SetStretchBltMode(canvas.dc, COLORONCOLOR);
        StretchBlt(
            canvas.dc,
            0,
            0,
            canvas.width as i32,
            canvas.height as i32,
            Some(source),
            area.x,
            area.y,
            area.width as i32,
            area.height as i32,
            SRCCOPY,
        )
        .ok()
        .map_err(ScreenError::Windows)?;
        // Drawing may be queued, and the pixels are read directly.
        let _ = GdiFlush();
    }
    Ok(())
}

fn average(source: HDC, area: ScreenRect) -> Result<Rgb, ScreenError> {
    let canvas = Canvas::new(area.width.min(GRID.0), area.height.min(GRID.1))?;
    copy(source, area, &canvas)?;
    let pixels = canvas.pixels();
    let mean = |shift: u32| {
        let sum: u32 = pixels.iter().map(|p| p >> shift & 0xFF).sum();
        (sum / pixels.len() as u32) as u8
    };
    Ok(Rgb {
        r: mean(16),
        g: mean(8),
        b: mean(0),
    })
}

fn last_error() -> ScreenError {
    ScreenError::Windows(windows::core::Error::from_win32())
}

struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Result<Self, ScreenError> {
        // SAFETY: no pointers involved.
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() {
            return Err(last_error());
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: from GetDC, on this same thread since HDC is not Send.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// A bitmap in memory that can be drawn to. Pixels are 0x00RRGGBB.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Result<Self, ScreenError> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative = top row first.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the pointers are valid, and everything created is released
        // here on an error or in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(last_error());
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) => Ok(Self {
                    dc,
                    bitmap,
                    old_bitmap: SelectObject(dc, bitmap.into()),
                    bits: bits.cast(),
                    width,
                    height,
                }),
                Err(error) => {
                    let _ = DeleteDC(dc);
                    Err(ScreenError::Windows(error))
                }
            }
        }
    }

    fn pixels(&self) -> &[u32] {
        // SAFETY: the bitmap has this many 32-bit pixels and lives as long as
        // `self`.
        unsafe { std::slice::from_raw_parts(self.bits, (self.width * self.height) as usize) }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: created in `new`. A bitmap must be deselected to be deleted.
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// These read a bitmap in memory, never the screen.
#[cfg(test)]
mod tests {
    use std::sync::{Mutex, PoisonError};

    use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};

    use super::*;

    /// Held by every test that makes a canvas: one of them counts the graphics
    /// objects of the whole process.
    static CANVAS: Mutex<()> = Mutex::new(());

    #[test]
    fn averages_an_area_without_leaking() {
        let _turn = CANVAS.lock().unwrap_or_else(PoisonError::into_inner);
        let source = Canvas::new(200, 100).unwrap();
        // Left half red, right half blue.
        for i in 0..200 * 100 {
            let color = if i % 200 < 100 { 0xFF0000 } else { 0x0000FF };
            // SAFETY: inside the bitmap, and nothing holds a reference to it.
            unsafe { source.bits.add(i).write(color) };
        }
        let area = |x, y, width, height| ScreenRect {
            x,
            y,
            width,
            height,
        };
        let color = |r, g, b| Rgb { r, g, b };
        let read = |area| average(source.dc, area).unwrap();
        assert_eq!(read(area(0, 0, 200, 100)), color(127, 0, 127));
        assert_eq!(read(area(0, 0, 100, 100)), color(255, 0, 0));
        assert_eq!(read(area(99, 50, 1, 1)), color(255, 0, 0));
        assert_eq!(read(area(100, 50, 1, 1)), color(0, 0, 255));
        // Only the left 150 columns count as the game here.
        let game = area(0, 0, 150, 100);
        let points = [(99, 3), (100, 90), (150, 3), (-1, 3)];
        let (red, blue) = (color(255, 0, 0), color(0, 0, 255));
        assert_eq!(
            read_points(source.dc, game, &points).unwrap(),
            [Some(red), Some(blue), None, None]
        );
        let outside = read_points(source.dc, game, &points[2..]).unwrap();
        assert_eq!(outside, [None, None]);

        // SAFETY: no pointers involved.
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = count();
        assert_ne!(before, 0);
        for _ in 0..500 {
            read(area(0, 0, 200, 100));
        }
        assert_eq!(count(), before);
    }

    #[test]
    fn a_region_is_copied_at_full_size_and_black_outside_the_game() {
        let _turn = CANVAS.lock().unwrap_or_else(PoisonError::into_inner);
        let source = Canvas::new(40, 30).unwrap();
        for i in 0..40 * 30 {
            // SAFETY: inside the bitmap, and nothing holds a reference to it.
            unsafe {
                source
                    .bits
                    .add(i)
                    .write(0x01_0000 * (i as u32 % 40) + i as u32 / 40)
            };
        }
        let area = |x, y, width, height| ScreenRect {
            x,
            y,
            width,
            height,
        };
        let game = area(10, 5, 20, 20);
        let picture = copy_region(source.dc, game, area(8, 4, 5, 3)).unwrap();
        assert_eq!((picture.width, picture.height), (5, 3));
        let pixel = |x: usize, y: usize| &picture.rgb[(y * 5 + x) * 3..][..3];
        assert_eq!(pixel(0, 0), [0, 0, 0]);
        assert_eq!(pixel(4, 0), [0, 0, 0]);
        assert_eq!(pixel(1, 1), [0, 0, 0]);
        // Column as red, row as blue.
        assert_eq!(pixel(2, 1), [10, 0, 5]);
        assert_eq!(pixel(4, 2), [12, 0, 6]);
        for outside in [
            area(30, 5, 4, 4),
            area(0, 0, 10, 5),
            area(12, 6, 0, 4),
            area(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
            area(10, 5, 20_000, 4),
        ] {
            assert!(copy_region(source.dc, game, outside).is_err());
        }
    }

    #[test]
    fn pixels_outside_the_game_are_refused() {
        let game = ScreenRect {
            x: -100,
            y: 0,
            width: 100,
            height: 50,
        };
        assert!(game.contains(-100, 0) && game.contains(-1, 49));
        for (x, y) in [
            (-101, 0),
            (0, 0),
            (-50, 50),
            (-50, -1),
            (i32::MAX, i32::MIN),
        ] {
            assert!(matches!(pixel(game, x, y), Err(ScreenError::OutsideGame)));
        }
        assert!(average_color(ScreenRect { width: 0, ..game }).is_err());
    }
}
