use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use streuen_chat::VideoFrame;

/// Convert a Streuen RGB24 `VideoFrame` into a GPU-ready `gpui::RenderImage`.
///
/// GPUI's `RenderImage` expects BGRA pixel byte order (`[B, G, R, A]`).
pub fn video_frame_to_render_image(frame: &VideoFrame) -> Option<Arc<RenderImage>> {
    if !frame.is_valid() {
        return None;
    }
    let w = frame.width as u32;
    let h = frame.height as u32;
    let pixel_count = (w as usize) * (h as usize);
    let mut bgra = Vec::with_capacity(pixel_count * 4);

    for rgb in frame.rgb.as_chunks::<3>().0 {
        bgra.push(rgb[2]); // B
        bgra.push(rgb[1]); // G
        bgra.push(rgb[0]); // R
        bgra.push(255);    // A
    }

    let img = RgbaImage::from_raw(w, h, bgra)?;
    let frames = SmallVec::from_elem(Frame::new(img), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_valid_rgb_frame_to_render_image() {
        let frame = VideoFrame {
            width: 4,
            height: 3,
            rgb: [200, 100, 50].repeat(12),
        };
        let rendered = video_frame_to_render_image(&frame);
        assert!(rendered.is_some());
    }

    #[test]
    fn rejects_invalid_rgb_frame() {
        let bad = VideoFrame {
            width: 4,
            height: 4,
            rgb: vec![0; 10],
        };
        assert!(video_frame_to_render_image(&bad).is_none());
    }
}
