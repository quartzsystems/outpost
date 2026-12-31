// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Colors and sizes, by the graphics adapter.

use std::sync::Arc;

use capture::Device;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
                D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_TEX2D_VPIV,
                D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11DeviceContext, ID3D11Texture2D,
                ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator,
            },
            Dxgi::Common::{
                DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL,
                DXGI_SAMPLE_DESC,
            },
        },
    },
    core::Interface,
};

use super::{failed, nothing};
use crate::{Error, color::even};

/// The bits of the structure Windows describes colors with: 0 to 255, and
/// BT.709 with 16 to 235.
const SCREEN: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x20 };
const VIDEO: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x14 };

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum To {
    Video,
    /// Shared: another device of this process may open it.
    Screen,
}

/// So many pictures are kept at once. One that somebody still has is not
/// written over; if they have them all, the oldest is.
const RING: usize = 6;

pub struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    ring: Vec<ID3D11Texture2D>,
    /// Who still has which of them.
    held: [Arc<()>; RING],
    next: usize,
    odd: Option<Odd>,
}

/// Pictures whose size video cannot have: the adapter would scale them to one
/// it can. They are made larger before, or cut off after.
struct Odd {
    to: To,
    size: (u32, u32),
    context: ID3D11DeviceContext,
    /// One of the next even size to convert from, or as many of the size
    /// itself as there are in the ring.
    copies: Vec<ID3D11Texture2D>,
}

impl Odd {
    /// Copies `width` by `height` pixels at a place to another.
    fn copy(
        &self,
        (from, x, y): (&ID3D11Texture2D, u32, u32),
        (to, to_x, to_y): (&ID3D11Texture2D, u32, u32),
        (width, height): (u32, u32),
    ) {
        let part = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + width,
            bottom: y + height,
            back: 1,
        };
        // SAFETY: both textures are of this device and of the same format,
        // and Windows leaves out what is not within them.
        unsafe {
            self.context.CopySubresourceRegion(
                to,
                0,
                to_x,
                to_y,
                0,
                from,
                0,
                Some(&raw const part),
            );
        }
    }

    /// Repeats the last column and row, as we do in memory.
    fn enlarge(&self, from: &ID3D11Texture2D) -> &ID3D11Texture2D {
        let (to, (width, height)) = (&self.copies[0], self.size);
        self.copy((from, 0, 0), (to, 0, 0), (width, height));
        if width % 2 != 0 {
            self.copy((from, width - 1, 0), (to, width, 0), (1, height));
        }
        if height % 2 != 0 {
            self.copy((from, 0, height - 1), (to, 0, height), (width, 1));
            self.copy((from, width - 1, height - 1), (to, width, height), (1, 1));
        }
        to
    }
}

fn texture(
    device: &Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    misc: i32,
) -> Result<ID3D11Texture2D, Error> {
    let mut bind = D3D11_BIND_RENDER_TARGET.0;
    if format != DXGI_FORMAT_NV12 {
        bind |= D3D11_BIND_SHADER_RESOURCE.0;
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: misc.cast_unsigned(),
    };
    let mut texture = None;
    // SAFETY: both pointers are to live variables of the types the call reads
    // and writes.
    unsafe {
        device
            .device
            .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
    }
    .map_err(failed("a texture"))?;
    texture.ok_or_else(nothing)
}

impl Converter {
    /// Of pictures of this size. Those of video are of the next even one, or
    /// larger when they are what is converted.
    pub fn new(device: &Device, size: (u32, u32), to: To) -> Result<Self, Error> {
        let (width, height) = (even(size.0), even(size.1));
        let what = "the adapter's video processor";
        let video_device: ID3D11VideoDevice = device.device.cast().map_err(failed(what))?;
        let video_context: ID3D11VideoContext = device.context.cast().map_err(failed(what))?;
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: rate,
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let counts = RECT {
            left: 0,
            top: 0,
            right: width.cast_signed(),
            bottom: height.cast_signed(),
        };
        let (from_colors, to_colors) = match to {
            To::Video => (SCREEN, VIDEO),
            To::Screen => (VIDEO, SCREEN),
        };
        // SAFETY: plain calls on interfaces that are alive, with pointers to
        // live structures.
        let (enumerator, processor) = unsafe {
            let enumerator = video_device
                .CreateVideoProcessorEnumerator(&raw const desc)
                .map_err(failed(what))?;
            let processor = video_device
                .CreateVideoProcessor(&enumerator, 0)
                .map_err(failed(what))?;
            let c = &video_context;
            c.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&raw const counts));
            c.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&raw const counts));
            c.VideoProcessorSetStreamColorSpace(&processor, 0, &raw const from_colors);
            c.VideoProcessorSetOutputColorSpace(&processor, &raw const to_colors);
            // What makes films prettier only makes text worse.
            c.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            (enumerator, processor)
        };
        let (format, misc) = match to {
            To::Video => (DXGI_FORMAT_NV12, 0),
            To::Screen => (
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0,
            ),
        };
        let several = |count: usize, (width, height), misc| {
            (0..count)
                .map(|_| texture(device, width, height, format, misc))
                .collect::<Result<Vec<_>, _>>()
        };
        let odd = match to {
            _ if size == (width, height) => None,
            To::Video => Some(vec![
                device
                    .empty(width, height)
                    .map_err(|e| Error(e.to_string()))?,
            ]),
            To::Screen => Some(several(RING, size, misc)?),
        };
        let odd = odd.map(|copies| Odd {
            to,
            size,
            context: device.context.clone(),
            copies,
        });
        Ok(Self {
            // What is cut off later is not what is shared.
            ring: several(RING, (width, height), if odd.is_some() { 0 } else { misc })?,
            odd,
            video_device,
            video_context,
            enumerator,
            processor,
            held: std::array::from_fn(|_| Arc::default()),
            next: 0,
        })
    }

    /// Keeps the last picture as it is.
    pub fn hold(&self) -> Arc<()> {
        self.held[self.next].clone()
    }

    /// Converts a picture, the one at `slice` if it is one of several in a
    /// texture. The result is good for as long as [`Converter::hold`] is held,
    /// or until the next.
    pub fn convert(
        &mut self,
        from: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<&ID3D11Texture2D, Error> {
        let after = |by: usize| (self.next + by) % RING;
        self.next = (1..=RING)
            .map(after)
            .find(|i| Arc::strong_count(&self.held[*i]) == 1)
            .unwrap_or(after(1));
        let to = &self.ring[self.next];
        let from = match &self.odd {
            Some(odd) if odd.to == To::Video => odd.enlarge(from),
            _ => from,
        };
        let from_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: slice,
                },
            },
        };
        let to_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let (mut input, mut output) = (None, None);
        // SAFETY: the interfaces are alive and of one device, the structures
        // live, and the views are given back after they were used.
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    from,
                    &self.enumerator,
                    &raw const from_desc,
                    Some(&raw mut input),
                )
                .map_err(failed("a picture to convert"))?;
            self.video_device
                .CreateVideoProcessorOutputView(
                    to,
                    &self.enumerator,
                    &raw const to_desc,
                    Some(&raw mut output),
                )
                .map_err(failed("a picture to convert to"))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(input),
                ..D3D11_VIDEO_PROCESSOR_STREAM::default()
            };
            let done = self.video_context.VideoProcessorBlt(
                &self.processor,
                output.as_ref(),
                0,
                std::slice::from_ref(&stream),
            );
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            done.map_err(failed("converting a picture"))?;
        }
        if let Some(odd) = &self.odd
            && odd.to == To::Screen
        {
            let cut = &odd.copies[self.next];
            odd.copy((to, 0, 0), (cut, 0, 0), odd.size);
            return Ok(cut);
        }
        Ok(to)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::print_stderr)]

    use capture::{Bitmap, Pixels, Texture};

    use super::*;
    use crate::color::{from_nv12, nv12_size, to_nv12};

    #[test]
    fn the_adapter_converts_as_we_do() {
        let Ok(device) = Device::new(None) else {
            eprintln!("this system has no graphics adapter");
            return;
        };
        let colors: [[u8; 3]; 9] = [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [30, 30, 30],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [146, 217, 0],
            [40, 90, 200],
        ];
        let (width, height) = (9 * 32, 64);
        let mut bitmap = Bitmap::new(width, height);
        for (i, p) in bitmap.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[..3].copy_from_slice(&colors[i % width as usize / 32]);
            p[3] = 255;
        }
        let size = (width, height);
        let row = width as usize;
        let from = device.upload(&bitmap).unwrap();
        let Ok(mut to) = Converter::new(&device, size, To::Video) else {
            eprintln!("this system's graphics adapter has no video processor");
            return;
        };
        let mut back = Converter::new(&device, size, To::Screen).unwrap();
        let nv12 = to.convert(&from, 0).unwrap().clone();
        let mut theirs = vec![0; nv12_size(row, height)];
        device.read_nv12(&nv12, &mut theirs).unwrap();
        let mut ours = vec![0; theirs.len()];
        to_nv12(&bitmap, &mut ours);
        let screen = Texture {
            texture: back.convert(&nv12, 0).unwrap().clone(),
            device: device.clone(),
            held: back.hold(),
        };
        let theirs_back = Pixels::Texture(screen).to_memory().unwrap();
        let ours_back = from_nv12(
            [&theirs, &theirs[row * height as usize..]],
            [row; 2],
            width,
            height,
        );
        for (i, color) in colors.iter().enumerate() {
            let x = i * 32 + 16;
            let (y, uv) = (32 * row + x, (height as usize + 16) * row + x);
            let at = (32 * row + x) * 4;
            eprintln!(
                "{color:?}: {:?} {:?}, back {:?} {:?}",
                [theirs[y], theirs[uv], theirs[uv + 1]],
                [ours[y], ours[uv], ours[uv + 1]],
                &theirs_back.data[at..at + 3],
                &ours_back.data[at..at + 3],
            );
        }
        for (i, color) in colors.iter().enumerate() {
            let at = (32 * row + i * 32 + 16) * 4;
            for c in 0..3 {
                assert!(theirs_back.data[at + c].abs_diff(color[c]) <= 4);
                assert!(ours_back.data[at + c].abs_diff(color[c]) <= 4);
            }
        }
    }
}
