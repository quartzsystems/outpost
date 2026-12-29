// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Decoded pictures, which Direct3D 11 has, in the window, which Direct3D 12
//! draws: both on one adapter, with a fence that says when a picture is done.

use std::{collections::HashMap, sync::Arc};

use capture::{Device, Texture};
use wgpu::{
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureUses,
    hal::api::Dx12,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, GENERIC_ALL, HANDLE},
        Graphics::{
            Direct3D11::{
                D3D11_FENCE_FLAG_SHARED, D3D11_TEXTURE2D_DESC, ID3D11Device5, ID3D11DeviceContext4,
                ID3D11Fence, ID3D11Texture2D,
            },
            Direct3D12::{ID3D12Fence, ID3D12Resource},
            Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIResource1},
        },
    },
    core::Interface,
};

use crate::Error;

fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error(format!("{what}: {}", e.message()))
}

/// Closed when it is done with.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: it was made for us, and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// On the side that decodes.
pub struct Writer {
    /// To decode with.
    pub device: Device,
    context: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    done: u64,
}

impl Writer {
    /// Says that everything asked of the adapter so far is to be done before
    /// anybody looks at it; the number to pass on with the picture.
    pub fn done(&mut self) -> Result<u64, Error> {
        self.done += 1;
        // SAFETY: plain calls on interfaces that are alive and of one device.
        unsafe {
            self.context
                .Signal(&self.fence, self.done)
                .map_err(failed("a fence"))?;
            self.context.Flush();
        }
        Ok(self.done)
    }
}

/// On the side that draws.
pub struct Opener {
    device: wgpu::Device,
    queue: wgpu::Queue,
    fence: ID3D12Fence,
    /// Those opened before, by their address, with the original: nothing else
    /// can be there for as long as it lives.
    open: HashMap<usize, (ID3D11Texture2D, Arc<wgpu::Texture>)>,
}

/// So many are kept open.
const MOST: usize = 24;

/// Brings the two sides together. An error means that pictures have to go
/// through memory here.
pub fn share(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(Writer, Opener), Error> {
    // SAFETY: nothing is done to the device behind wgpu's back: it is asked
    // which adapter it is on, and opens a fence of its own.
    let theirs = unsafe { device.as_hal::<Dx12>() }
        .ok_or_else(|| Error("the window is not drawn with Direct3D 12".into()))?;
    let raw = theirs.raw_device();
    // SAFETY: a plain call on an interface that is alive.
    let id = unsafe { raw.GetAdapterLuid() };
    let mut luid = [0; 8];
    luid[..4].copy_from_slice(&id.LowPart.to_ne_bytes());
    luid[4..].copy_from_slice(&id.HighPart.to_ne_bytes());
    let ours = Device::new(Some(luid)).map_err(|e| Error(e.to_string()))?;
    let what = "a fence for two devices";
    // SAFETY: plain calls on interfaces that are alive, with out-pointers to
    // live variables of the types the calls write.
    let (context, fence, opened) = unsafe {
        let device: ID3D11Device5 = ours.device.cast().map_err(failed(what))?;
        let context: ID3D11DeviceContext4 = ours.context.cast().map_err(failed(what))?;
        let mut fence: Option<ID3D11Fence> = None;
        device
            .CreateFence(0, D3D11_FENCE_FLAG_SHARED, &raw mut fence)
            .map_err(failed(what))?;
        let fence = fence.ok_or_else(|| Error("Direct3D gave no fence".into()))?;
        let handle = fence
            .CreateSharedHandle(None, GENERIC_ALL.0, None)
            .map(Handle)
            .map_err(failed(what))?;
        let mut opened: Option<ID3D12Fence> = None;
        raw.OpenSharedHandle(handle.0, &raw mut opened)
            .map_err(failed(what))?;
        let opened = opened.ok_or_else(|| Error("Direct3D gave no fence".into()))?;
        (context, fence, opened)
    };
    drop(theirs);
    Ok((
        Writer {
            device: ours,
            context,
            fence,
            done: 0,
        },
        Opener {
            device: device.clone(),
            queue: queue.clone(),
            fence: opened,
            open: HashMap::new(),
        },
    ))
}

impl Opener {
    /// The picture as the window can draw it. What is drawn after this waits
    /// until the picture is `done`.
    pub fn open(&mut self, picture: &Texture, done: u64) -> Result<Arc<wgpu::Texture>, Error> {
        let address = picture.texture.as_raw() as usize;
        let texture = if let Some((_, texture)) = self.open.get(&address) {
            texture.clone()
        } else {
            let texture = Arc::new(self.import(&picture.texture)?);
            if self.open.len() >= MOST {
                self.open.clear();
            }
            self.open
                .insert(address, (picture.texture.clone(), texture.clone()));
            texture
        };
        // SAFETY: the queue only gets a fence to wait for before it goes on;
        // Direct3D 11 was told to signal it before `done` was handed out.
        unsafe {
            let queue = self
                .queue
                .as_hal::<Dx12>()
                .ok_or_else(|| Error("the window has no queue".into()))?;
            queue
                .as_raw()
                .Wait(&self.fence, done)
                .map_err(failed("waiting for a picture"))?;
        }
        Ok(texture)
    }

    /// Forgets the pictures of a stream that is over.
    pub fn clear(&mut self) {
        self.open.clear();
    }

    fn import(&self, picture: &ID3D11Texture2D) -> Result<wgpu::Texture, Error> {
        let what = "a picture for two devices";
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { picture.GetDesc(&raw mut desc) };
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.ArraySize != 1 || desc.MipLevels != 1 {
            return Err(Error("a picture of another kind".into()));
        }
        let size = Extent3d {
            width: desc.Width,
            height: desc.Height,
            depth_or_array_layers: 1,
        };
        let (format, dimension) = (TextureFormat::Bgra8Unorm, TextureDimension::D2);
        // SAFETY: the resource is a texture of just this size and format, as
        // was looked at, and stays alive with the wgpu texture. It is only
        // read there. In between nobody uses it, so that Direct3D 12 has it in
        // the common state, from which it is read without being asked to:
        // that is what wgpu is told.
        unsafe {
            let resource: IDXGIResource1 = picture.cast().map_err(failed(what))?;
            let handle = resource
                .CreateSharedHandle(None, GENERIC_ALL.0, None)
                .map(Handle)
                .map_err(failed(what))?;
            let mut opened: Option<ID3D12Resource> = None;
            {
                let device = self
                    .device
                    .as_hal::<Dx12>()
                    .ok_or_else(|| Error("the window has no device".into()))?;
                device
                    .raw_device()
                    .OpenSharedHandle(handle.0, &raw mut opened)
                    .map_err(failed(what))?;
            }
            let opened = opened.ok_or_else(|| Error("Direct3D gave no picture".into()))?;
            let texture =
                wgpu::hal::dx12::Device::texture_from_raw(opened, format, dimension, size, 1, 1);
            Ok(self.device.create_texture_from_hal::<Dx12>(
                texture,
                &TextureDescriptor {
                    label: Some("picture"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension,
                    format,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
                    view_formats: &[],
                },
                TextureUses::RESOURCE,
            ))
        }
    }
}
