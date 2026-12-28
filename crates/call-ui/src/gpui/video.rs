use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use streuen_chat::VideoFrame;
use streuen_storage::UserId;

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
        bgra.push(255); // A
    }

    let img = RgbaImage::from_raw(w, h, bgra)?;
    let frames = SmallVec::from_elem(Frame::new(img), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

/// Generation-tracked GPU texture cache for live local & remote camera and screen-share streams.
///
/// Tracks monotonic frame generation counters so unchanged frames never trigger RGB cloning or
/// GPU texture uploads, and queues superseded `RenderImage`s for explicit `window.drop_image(...)`
/// cleanup to avoid GPU atlas leaks.
#[derive(Default)]
pub struct GpuiVideoTextureCache {
    pub local_image: Option<Arc<RenderImage>>,
    pub remote_images: BTreeMap<UserId, Arc<RenderImage>>,
    pub local_screen_image: Option<Arc<RenderImage>>,
    pub remote_screen_images: BTreeMap<UserId, Arc<RenderImage>>,
    last_local_gen: u64,
    last_remote_gens: BTreeMap<UserId, u64>,
    last_local_screen_gen: u64,
    last_remote_screen_gens: BTreeMap<UserId, u64>,
    pending_drops: Vec<Arc<RenderImage>>,
}

impl GpuiVideoTextureCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconcile cached camera textures against the latest generation numbers.
    pub fn sync<FLocal, FRemote>(
        &mut self,
        local_gen: u64,
        remote_gens: &BTreeMap<UserId, u64>,
        fetch_local: FLocal,
        fetch_remote: FRemote,
    ) -> bool
    where
        FLocal: FnOnce() -> Option<VideoFrame>,
        FRemote: Fn(&UserId) -> Option<VideoFrame>,
    {
        sync_texture_set(
            local_gen,
            remote_gens,
            &mut self.last_local_gen,
            &mut self.last_remote_gens,
            &mut self.local_image,
            &mut self.remote_images,
            &mut self.pending_drops,
            fetch_local,
            fetch_remote,
        )
    }

    /// Reconcile cached screen-share textures against the latest screen generation numbers.
    pub fn sync_screens<FLocal, FRemote>(
        &mut self,
        local_screen_gen: u64,
        remote_screen_gens: &BTreeMap<UserId, u64>,
        fetch_local_screen: FLocal,
        fetch_remote_screen: FRemote,
    ) -> bool
    where
        FLocal: FnOnce() -> Option<VideoFrame>,
        FRemote: Fn(&UserId) -> Option<VideoFrame>,
    {
        sync_texture_set(
            local_screen_gen,
            remote_screen_gens,
            &mut self.last_local_screen_gen,
            &mut self.last_remote_screen_gens,
            &mut self.local_screen_image,
            &mut self.remote_screen_images,
            &mut self.pending_drops,
            fetch_local_screen,
            fetch_remote_screen,
        )
    }

    /// Clear all cached camera & screen-share textures and enqueue them for GPU release.
    pub fn clear(&mut self) {
        if let Some(old) = self.local_image.take() {
            self.pending_drops.push(old);
        }
        self.last_local_gen = 0;
        for (_, old) in std::mem::take(&mut self.remote_images) {
            self.pending_drops.push(old);
        }
        self.last_remote_gens.clear();
        self.clear_screens();
    }

    /// Clear only cached screen-share textures and enqueue them for GPU release.
    pub fn clear_screens(&mut self) {
        if let Some(old) = self.local_screen_image.take() {
            self.pending_drops.push(old);
        }
        self.last_local_screen_gen = 0;
        for (_, old) in std::mem::take(&mut self.remote_screen_images) {
            self.pending_drops.push(old);
        }
        self.last_remote_screen_gens.clear();
    }

    /// Release all superseded GPU textures on `window` during `render()`.
    pub fn flush_drops(&mut self, window: &mut Window) {
        for old in self.pending_drops.drain(..) {
            let _ = window.drop_image(old);
        }
    }

    /// Drain superseded textures into an external drop list (useful when sharing a drop queue).
    pub fn drain_drops_into(&mut self, out: &mut Vec<Arc<RenderImage>>) {
        out.append(&mut self.pending_drops);
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_texture_set<FLocal, FRemote>(
    local_gen: u64,
    remote_gens: &BTreeMap<UserId, u64>,
    last_local_gen: &mut u64,
    last_remote_gens: &mut BTreeMap<UserId, u64>,
    local_image: &mut Option<Arc<RenderImage>>,
    remote_images: &mut BTreeMap<UserId, Arc<RenderImage>>,
    pending_drops: &mut Vec<Arc<RenderImage>>,
    fetch_local: FLocal,
    fetch_remote: FRemote,
) -> bool
where
    FLocal: FnOnce() -> Option<VideoFrame>,
    FRemote: Fn(&UserId) -> Option<VideoFrame>,
{
    let mut changed = false;

    if local_gen != *last_local_gen {
        *last_local_gen = local_gen;
        if let Some(frame) = fetch_local() {
            if let Some(img_arc) = video_frame_to_render_image(&frame) {
                if let Some(old) = local_image.replace(img_arc) {
                    pending_drops.push(old);
                }
                changed = true;
            }
        } else if let Some(old) = local_image.take() {
            pending_drops.push(old);
            changed = true;
        }
    }

    let stale: Vec<UserId> = remote_images
        .keys()
        .filter(|uid| !remote_gens.contains_key(*uid))
        .cloned()
        .collect();
    for uid in stale {
        if let Some(old) = remote_images.remove(&uid) {
            pending_drops.push(old);
        }
        last_remote_gens.remove(&uid);
        changed = true;
    }

    for (uid, &gen_id) in remote_gens {
        if last_remote_gens.get(uid).copied() != Some(gen_id) {
            last_remote_gens.insert(uid.clone(), gen_id);
            if let Some(frame) = fetch_remote(uid)
                && let Some(img_arc) = video_frame_to_render_image(&frame)
            {
                if let Some(old) = remote_images.insert(uid.clone(), img_arc) {
                    pending_drops.push(old);
                }
                changed = true;
            }
        }
    }

    changed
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
