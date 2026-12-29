// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Graphics adapters, and pictures on them.

use std::sync::Arc;

use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN},
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
                ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
            },
        },
    },
    core::Interface,
};

use super::failed;
use crate::{Bitmap, Error};

/// A graphics adapter, ready to work. Threads may share it.
#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

fn missing() -> Error {
    Error::Failed("Direct3D gave nothing".into())
}

impl Device {
    /// The adapter with this id, or the system's first one.
    pub fn new(luid: Option<[u8; 8]>) -> Result<Self, Error> {
        let Some(luid) = luid else {
            return Self::create(None);
        };
        // SAFETY: plain calls on interfaces that are alive; an error at the
        // end of the list is what ends the loop.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(failed("DXGI"))?;
            let mut adapters = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapters) {
                adapters += 1;
                if id(&adapter.cast().map_err(failed("an adapter"))?) == Some(luid) {
                    return Self::on(&adapter);
                }
            }
        }
        Err(Error::Failed("there is no such graphics adapter".into()))
    }

    pub(super) fn on(adapter: &IDXGIAdapter1) -> Result<Self, Error> {
        Self::create(Some(&adapter.cast().map_err(failed("an adapter"))?))
    }

    fn create(adapter: Option<&IDXGIAdapter>) -> Result<Self, Error> {
        let kind = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };
        let (mut device, mut context) = (None, None);
        let mut create = |flags| {
            // SAFETY: the adapter is alive, and the out-pointers are to live
            // variables of the types the call writes.
            unsafe {
                D3D11CreateDevice(
                    adapter,
                    kind,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&raw mut device),
                    None,
                    Some(&raw mut context),
                )
            }
        };
        create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
            .or_else(|_| create(D3D11_CREATE_DEVICE_BGRA_SUPPORT))
            .map_err(failed("Direct3D"))?;
        let context = context.ok_or_else(missing)?;
        if let Ok(threads) = context.cast::<ID3D11Multithread>() {
            // Encoders use it from threads of their own.
            // SAFETY: a plain call on an interface that is alive.
            let _ = unsafe { threads.SetMultithreadProtected(true) };
        }
        Ok(Self {
            device: device.ok_or_else(missing)?,
            context,
        })
    }

    /// Which adapter this is, as Windows tells them apart until it restarts.
    pub fn luid(&self) -> Option<[u8; 8]> {
        // SAFETY: a plain call on an interface that is alive.
        id(&unsafe { self.device.cast::<IDXGIDevice>().ok()?.GetAdapter() }.ok()?)
    }

    fn picture(width: u32, height: u32) -> D3D11_TEXTURE2D_DESC {
        D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0).cast_unsigned(),
            CPUAccessFlags: 0,
            MiscFlags: 0,
        }
    }

    fn create_texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, Error> {
        let mut texture = None;
        // SAFETY: both pointers are to live variables of the types the call
        // reads and writes.
        unsafe {
            self.device
                .CreateTexture2D(desc, None, Some(&raw mut texture))
        }
        .map_err(failed("a texture"))?;
        texture.ok_or_else(missing)
    }

    /// A texture for a picture, with nothing in it.
    pub fn empty(&self, width: u32, height: u32) -> Result<ID3D11Texture2D, Error> {
        self.create_texture(&Self::picture(width, height))
    }

    /// Puts a picture on the adapter.
    pub fn upload(&self, bitmap: &Bitmap) -> Result<ID3D11Texture2D, Error> {
        let texture = self.empty(bitmap.width, bitmap.height)?;
        self.write(&texture, bitmap)?;
        Ok(texture)
    }

    /// Writes a picture into a texture of its size.
    pub fn write(&self, texture: &ID3D11Texture2D, bitmap: &Bitmap) -> Result<(), Error> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { texture.GetDesc(&raw mut desc) };
        let row = bitmap.row();
        if (desc.Width, desc.Height) != (bitmap.width, bitmap.height)
            || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || bitmap.data.len() < row * bitmap.height as usize
        {
            return Err(Error::Failed("a picture of another size".into()));
        }
        let row = u32::try_from(row).unwrap_or(0);
        // SAFETY: the texture is of this device, and the picture has as many
        // rows of that length as the texture, which was just looked at.
        unsafe {
            self.context
                .UpdateSubresource(texture, 0, None, bitmap.data.as_ptr().cast(), row, 0);
        }
        Ok(())
    }

    /// Copies a texture into memory and passes on its rows: for each of its
    /// planes how many rows there are, and what copies one of them.
    pub(super) fn read(
        &self,
        texture: &ID3D11Texture2D,
        rows: usize,
        row: usize,
        mut each: impl FnMut(usize, &[u8]),
    ) -> Result<(), Error> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { texture.GetDesc(&raw mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0.cast_unsigned();
        let staging = self.create_texture(&desc)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are of this device and alike but for their
        // use, and the pointer is to a live structure.
        unsafe {
            self.context.CopyResource(&staging, texture);
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
                .map_err(failed("reading a picture"))?;
        }
        for y in 0..rows {
            // SAFETY: the texture is mapped, and the callers here ask for no
            // more rows, and no longer ones, than its format has. Those are
            // `RowPitch` apart.
            each(y, unsafe {
                std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    row,
                )
            });
        }
        // SAFETY: it is mapped, and nothing of it is used after this.
        unsafe { self.context.Unmap(&staging, 0) };
        Ok(())
    }

    /// Copies an NV12 texture into memory, without gaps.
    pub fn read_nv12(&self, texture: &ID3D11Texture2D, to: &mut [u8]) -> Result<(), Error> {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { texture.GetDesc(&raw mut desc) };
        let (row, rows) = (desc.Width as usize, desc.Height as usize * 3 / 2);
        if desc.Format != DXGI_FORMAT_NV12 || to.len() != row * rows {
            return Err(Error::Failed("a picture of another size".into()));
        }
        self.read(texture, rows, row, |y, line| {
            to[y * row..][..row].copy_from_slice(line);
        })
    }
}

fn id(adapter: &IDXGIAdapter) -> Option<[u8; 8]> {
    // SAFETY: a plain call on an interface that is alive.
    let luid = unsafe { adapter.GetDesc() }.ok()?.AdapterLuid;
    let mut id = [0; 8];
    id[..4].copy_from_slice(&luid.LowPart.to_ne_bytes());
    id[4..].copy_from_slice(&luid.HighPart.to_ne_bytes());
    Some(id)
}

/// A picture on the graphics adapter: blue, green, red and a byte that means
/// nothing. What is done with it is done with this device.
#[derive(Clone)]
pub struct Texture {
    pub texture: ID3D11Texture2D,
    pub device: Device,
    /// Whoever writes pictures leaves this one alone for as long as somebody
    /// has it.
    pub held: Arc<()>,
}

impl Texture {
    /// Copies the picture into memory.
    pub fn read(&self) -> Result<Bitmap, Error> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { self.texture.GetDesc(&raw mut desc) };
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(Error::Failed("a picture of another kind".into()));
        }
        let mut bitmap = Bitmap::new(desc.Width, desc.Height);
        let (row, rows) = (bitmap.row(), desc.Height as usize);
        self.device.read(&self.texture, rows, row, |y, line| {
            bitmap.data[y * row..][..row].copy_from_slice(line);
        })?;
        Ok(bitmap)
    }
}
