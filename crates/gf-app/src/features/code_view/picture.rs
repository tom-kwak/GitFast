//! Pictures in place of the text of image files. They are decoded (an SVG
//! drawn) once, off the UI thread, and never kept larger than a screen
//! can show.

use crate::theme::space;
use std::cell::Cell;
use std::io::Cursor;
use std::path::Path;

use iced::widget::canvas::{self, Canvas, Geometry};
use iced::widget::image::{Handle, Image};
use iced::widget::{Stack, column, container, responsive};
use iced::{
    Color, ContentFit, Element, Length, Point, Rectangle, Renderer, Size, Theme, alignment, mouse,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use resvg::{tiny_skia, usvg};

use super::Message;
use crate::theme::{Tokens, style};
use crate::widgets::{dim, format};

/// Longest side kept, in pixels: a file view on a large 2× screen.
const MAX_SIDE: u32 = 2560;
/// Decoded bytes a file may ask for. A small file can claim any size.
const MAX_DECODED: u64 = 512 * 1024 * 1024;
/// SVG files are drawn at least this large: icons are a few units wide.
const MIN_DRAWN: f32 = 256.0;
/// Drawing a larger one could take seconds.
const MAX_SVG_BYTES: usize = 1024 * 1024;
/// A square of the pattern behind transparent pictures.
const SQUARE: f32 = 8.0;

pub struct Picture {
    handle: Handle,
    /// The file's own size.
    size: (u32, u32),
    /// Its size on screen when there is room.
    shown: Size,
    transparent: bool,
    format: &'static str,
    bytes: u64,
}

impl std::fmt::Debug for Picture {
    // Without the pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("size", &self.size)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

fn has_extension(path: &Path, any: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| any.iter().any(|one| ext.eq_ignore_ascii_case(one)))
}

/// Named like an image file (SVG is text and not one of these).
pub fn is_image(path: &Path) -> bool {
    has_extension(
        path,
        &[
            "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "ico", "cur",
        ],
    )
}

/// The picture in `bytes`, or why it cannot be shown. `None`: not an image
/// (a Git LFS pointer has the image's name but is text).
pub fn decode(path: &Path, bytes: &[u8]) -> Option<Result<Picture, String>> {
    let format = is_image(path)
        .then(|| image::guess_format(bytes).ok())
        .flatten()?;
    let name = match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        _ => return Some(Err("this image format is not supported".into())),
    };
    Some(raster(bytes, format, name).map_err(|e| e.to_string()))
}

fn raster(
    bytes: &[u8],
    format: ImageFormat,
    name: &'static str,
) -> Result<Picture, image::ImageError> {
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
    if decoder.total_bytes() > MAX_DECODED {
        return Err(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory),
        ));
    }
    // Phones store how the camera was held instead of turning the picture.
    let turned = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turned);
    let size = (picture.width(), picture.height());
    if size.0.max(size.1) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let pixels = picture.into_rgba8();
    let transparent = pixels.pixels().any(|pixel| pixel[3] < u8::MAX);
    #[allow(clippy::cast_precision_loss)]
    let shown = Size::new(size.0 as f32, size.1 as f32);
    Ok(Picture {
        size,
        shown,
        transparent,
        format: name,
        bytes: bytes.len() as u64,
        handle: Handle::from_rgba(pixels.width(), pixels.height(), pixels.into_raw()),
    })
}

/// The drawing an SVG file describes. `None`: another file, or one that is
/// shown as its text.
pub fn drawing(path: &Path, text: &str) -> Option<Picture> {
    if !has_extension(path, &["svg"]) || text.len() > MAX_SVG_BYTES {
        return None;
    }
    let mut options = usvg::Options::default();
    // A file of the repository must not pull in others from the disk.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    // Slow, and few drawings have text.
    if text.contains("<text") {
        options.fontdb_mut().load_system_fonts();
    }
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let longest = width.max(height);
    let larger = (MIN_DRAWN / longest).max(1.0);
    #[allow(clippy::cast_precision_loss)]
    let scale = (larger * 2.0).min(MAX_SIDE as f32 / longest);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixels = |side: f32| (side.ceil() as u32).max(1);
    let (across, down) = (pixels(width * scale), pixels(height * scale));
    let mut pixmap = tiny_skia::Pixmap::new(across, down)?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut rgba = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        rgba.extend([color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Some(Picture {
        size: (pixels(width), pixels(height)),
        shown: Size::new(width * larger, height * larger),
        transparent: rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] < u8::MAX),
        format: "SVG",
        bytes: text.len() as u64,
        handle: Handle::from_rgba(across, down, rgba),
    })
}

impl Picture {
    /// In the middle, whole, and no larger than it is; its size below.
    pub fn view<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let (width, height) = self.size;
        let facts = format!(
            "{width} × {height} · {} · {}",
            self.format,
            format::bytes(self.bytes)
        );
        let picture = responsive(move |room| {
            let fit = (room.width / self.shown.width)
                .min(room.height / self.shown.height)
                .min(1.0);
            let picture = Image::new(self.handle.clone())
                .content_fit(ContentFit::Fill)
                .width(Length::Fill)
                .height(Length::Fill);
            let mut layers = Stack::new()
                .width(Length::Fixed((self.shown.width * fit).max(1.0)))
                .height(Length::Fixed((self.shown.height * fit).max(1.0)));
            if self.transparent {
                // Black and white both stand out from these.
                let colors = [0.4, 0.5].map(|amount| style::tint(t.bg, t.fg, amount));
                layers = layers.push(
                    Canvas::new(Squares(colors))
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
            container(layers.push(picture)).center(Length::Fill).into()
        });
        column![
            container(picture).height(Length::Fill),
            container(dim(t, facts))
                .width(Length::Fill)
                .align_x(alignment::Horizontal::Center),
        ]
        .spacing(space::M)
        .padding(space::L)
        .into()
    }
}

/// The checkered pattern behind what is transparent.
struct Squares([Color; 2]);

#[derive(Default)]
struct Drawn {
    geometry: canvas::Cache,
    colors: Cell<Option<[Color; 2]>>,
}

impl<M> canvas::Program<M> for Squares {
    type State = Drawn;

    fn draw(
        &self,
        state: &Drawn,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        if state.colors.replace(Some(self.0)) != Some(self.0) {
            state.geometry.clear();
        }
        vec![state.geometry.draw(renderer, bounds.size(), |frame| {
            let [ground, square] = self.0;
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), ground);
            let (mut y, mut odd) = (0.0, false);
            while y < bounds.height {
                let mut x = if odd { SQUARE } else { 0.0 };
                while x < bounds.width {
                    let size =
                        Size::new(SQUARE.min(bounds.width - x), SQUARE.min(bounds.height - y));
                    frame.fill_rectangle(Point::new(x, y), size, square);
                    x += 2.0 * SQUARE;
                }
                y += SQUARE;
                odd = !odd;
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let picture = DynamicImage::new_rgb8(width, height);
        // Icons always have an alpha channel.
        let picture = if format == ImageFormat::Ico {
            DynamicImage::ImageRgba8(picture.to_rgba8())
        } else {
            picture
        };
        picture.write_to(&mut bytes, format).expect("encoded");
        bytes.into_inner()
    }

    #[test]
    fn every_supported_format_is_decoded_whatever_its_extension_says() {
        for (format, name) in [
            (ImageFormat::Png, "PNG"),
            (ImageFormat::Jpeg, "JPEG"),
            (ImageFormat::Gif, "GIF"),
            (ImageFormat::WebP, "WebP"),
            (ImageFormat::Bmp, "BMP"),
            (ImageFormat::Ico, "ICO"),
        ] {
            let bytes = encoded(12, 8, format);
            let picture = decode(Path::new("a.PNG"), &bytes)
                .expect("an image")
                .expect("decoded");
            assert_eq!((picture.size, picture.format), ((12, 8), name));
            assert!(!picture.transparent);
        }
    }

    #[test]
    fn a_large_picture_is_kept_smaller_but_tells_its_own_size() {
        let bytes = encoded(5120, 10, ImageFormat::Png);
        let picture = decode(Path::new("wide.png"), &bytes)
            .expect("an image")
            .expect("decoded");
        assert_eq!(picture.size, (5120, 10));
        let Handle::Rgba { width, .. } = picture.handle else {
            panic!("pixels")
        };
        assert_eq!(width, MAX_SIDE);
    }

    #[test]
    fn a_broken_image_says_so_and_other_files_are_not_images() {
        let mut cut = encoded(12, 8, ImageFormat::Png);
        cut.truncate(40);
        assert!(matches!(decode(Path::new("a.png"), &cut), Some(Err(_))));
        let pointer = b"version https://git-lfs.github.com/spec/v1\n";
        assert!(decode(Path::new("a.png"), pointer).is_none());
        // `BM` starts a bitmap, and this text.
        assert!(decode(Path::new("notes.txt"), b"BMW\n").is_none());
    }

    #[test]
    fn a_drawing_is_drawn_large_enough_to_see() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="8" height="8" fill="#f00"/></svg>"##;
        let picture = drawing(Path::new("icon.svg"), svg).expect("drawn");
        assert_eq!(picture.size, (16, 8));
        assert_eq!(picture.shown, Size::new(256.0, 128.0));
        assert!(picture.transparent);
        let Handle::Rgba { pixels, .. } = &picture.handle else {
            panic!("pixels")
        };
        assert_eq!(pixels[..4], [255, 0, 0, 255]);
        assert!(drawing(Path::new("icon.svg"), "<svg").is_none());
        assert!(drawing(Path::new("icon.xml"), svg).is_none());
    }
}
