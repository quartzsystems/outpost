// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Drawing a window: the picture, and the interface over it.

use std::sync::Arc;

use capture::{Bitmap, Pixels};
use egui::{ClippedPrimitive, TextureId, TexturesDelta};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use wgpu::{
    Backends, Color, CommandEncoderDescriptor, CompositeAlphaMode, CurrentSurfaceTexture, Device,
    DeviceDescriptor, Extent3d, FilterMode, Instance, InstanceDescriptor, InstanceFlags, LoadOp,
    Operations, PowerPreference, PresentMode, Queue, RenderPassColorAttachment,
    RenderPassDescriptor, RequestAdapterOptions, StoreOp, Surface, SurfaceColorSpace,
    SurfaceConfiguration, TexelCopyBufferLayout, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureViewDescriptor,
};
use winit::window::Window;

use crate::decode::{Bench, Decoded, Memory};

/// The colors are what they are: no format here changes them.
const FORMAT: TextureFormat = TextureFormat::Bgra8Unorm;
/// So many textures and buffers may be in use at once. Room for all of them is
/// set aside at the start: the default of a million took 175 MB, for the few
/// dozen a viewer has.
const BINDINGS: u32 = 4096;

pub struct Canvas {
    surface: Surface<'static>,
    device: Device,
    queue: Queue,
    config: SurfaceConfiguration,
    renderer: Renderer,
    #[cfg(windows)]
    opener: Option<window::Opener>,
    /// The picture that is shown, which must stay for as long as it is.
    shown: Option<(TextureId, Pixels)>,
    /// For pictures from memory, and its size.
    copy: Option<(wgpu::Texture, (u32, u32))>,
    /// The adapter, for people.
    pub adapter: String,
}

/// Pictures go from the decoder to the window on the graphics adapter.
#[cfg(windows)]
struct Shared(window::Writer);

#[cfg(windows)]
impl Bench for Shared {
    fn device(&self) -> Option<&capture::Device> {
        Some(&self.0.device)
    }

    fn done(&mut self) -> Result<u64, String> {
        self.0.done().map_err(|e| e.to_string())
    }
}

/// Runs what is ready at once: nothing here waits for the network or a disk.
fn now<T>(future: impl Future<Output = T>) -> T {
    pollster::block_on(future)
}

impl Canvas {
    /// For this window, with the bench its pictures are decoded on.
    pub fn new(window: Arc<Window>) -> Result<(Self, Box<dyn Bench>), String> {
        let size = window.inner_size();
        let mut about = InstanceDescriptor {
            backends: Backends::PRIMARY,
            // No checks by Direct3D, nor extra shaders of wgpu's: they take
            // 50 MB, and only what is built for debugging would have them.
            flags: InstanceFlags::empty(),
            ..InstanceDescriptor::new_without_display_handle()
        };
        // A picture is drawn when it is there, not when the display has shown
        // the one before: that alone would cost two of its refreshes.
        about.backend_options.dx12.latency_waitable_object =
            wgpu::Dx12UseFrameLatencyWaitableObject::None;
        let instance = Instance::new(about);
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("The window cannot be drawn: {e}."))?;
        let adapter = now(instance.request_adapter(&RequestAdapterOptions {
            // The one that has the screen, as a rule: what is decoded there
            // is shown there.
            power_preference: PowerPreference::None,
            compatible_surface: Some(&surface),
            ..RequestAdapterOptions::default()
        }))
        .map_err(|e| format!("This computer has no graphics adapter for it: {e}."))?;
        let (device, queue) = now(adapter.request_device(&DeviceDescriptor {
            label: Some("viewer"),
            // There is little to draw: no large reserves for it.
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            required_limits: wgpu::Limits {
                max_non_sampler_bindings: BINDINGS,
                ..wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits())
            },
            ..DeviceDescriptor::default()
        }))
        .map_err(|e| format!("The graphics adapter cannot be used: {e}."))?;
        let can = surface.get_capabilities(&adapter);
        let (present_mode, in_flight) = if can.present_modes.contains(&PresentMode::Mailbox) {
            // The newest picture at the next refresh, and never half of one.
            // With fewer in flight they wait for each other, for which the
            // driver sets memory aside: 20 MB more with two, and with one
            // without end.
            (PresentMode::Mailbox, 3)
        } else {
            // Here each is shown, so each more is a refresh later.
            (PresentMode::Fifo, 2)
        };
        let config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format: FORMAT,
            color_space: SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: in_flight,
            alpha_mode: CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);
        let renderer = Renderer::new(
            &device,
            FORMAT,
            RendererOptions {
                dithering: false,
                ..RendererOptions::default()
            },
        );
        #[cfg(windows)]
        let (bench, opener): (Box<dyn Bench>, _) = match window::share(&device, &queue) {
            Ok((writer, opener)) => (Box::new(Shared(writer)), Some(opener)),
            Err(e) => {
                tracing::warn!(error = %e, "pictures go through memory");
                (Box::new(Memory), None)
            }
        };
        #[cfg(not(windows))]
        let bench = Box::new(Memory);
        Ok((
            Self {
                surface,
                device,
                queue,
                config,
                renderer,
                #[cfg(windows)]
                opener,
                shown: None,
                copy: None,
                adapter: adapter.get_info().name,
            },
            bench,
        ))
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.config.width, self.config.height) {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(&self.device, &self.config);
    }

    /// A stream is over; none of its pictures comes again.
    pub fn forget(&mut self) {
        if let Some((id, _)) = self.shown.take() {
            self.renderer.free_texture(&id);
        }
        #[cfg(windows)]
        if let Some(opener) = &mut self.opener {
            opener.clear();
        }
    }

    /// Takes a picture, to be drawn from now on.
    pub fn picture(&mut self, decoded: &Decoded) -> Result<(), String> {
        match &decoded.pixels {
            Pixels::Memory(bitmap) => {
                let texture = self.write(bitmap);
                self.show(&texture, decoded);
            }
            #[cfg(windows)]
            Pixels::Texture(texture) => {
                let opener = self
                    .opener
                    .as_mut()
                    .ok_or("a picture from another adapter")?;
                let opened = opener
                    .open(texture, decoded.done)
                    .map_err(|e| e.to_string())?;
                self.show(&opened, decoded);
            }
        }
        Ok(())
    }

    fn show(&mut self, texture: &wgpu::Texture, decoded: &Decoded) {
        let view = texture.create_view(&TextureViewDescriptor::default());
        let id = if let Some((id, _)) = &self.shown {
            let id = *id;
            self.renderer.update_egui_texture_from_wgpu_texture(
                &self.device,
                &view,
                FilterMode::Linear,
                id,
            );
            id
        } else {
            self.renderer
                .register_native_texture(&self.device, &view, FilterMode::Linear)
        };
        self.shown = Some((id, decoded.pixels.clone()));
    }

    fn write(&mut self, bitmap: &Bitmap) -> wgpu::Texture {
        let size = Extent3d {
            width: bitmap.width,
            height: bitmap.height,
            depth_or_array_layers: 1,
        };
        let texture = match self.copy.take() {
            Some((texture, of)) if of == (bitmap.width, bitmap.height) => texture,
            _ => self.device.create_texture(&TextureDescriptor {
                label: Some("picture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            }),
        };
        self.queue.write_texture(
            texture.as_image_copy(),
            &bitmap.data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bitmap.width * 4),
                rows_per_image: None,
            },
            size,
        );
        self.copy = Some((texture.clone(), (bitmap.width, bitmap.height)));
        texture
    }

    /// What to draw the picture with, once there is one.
    pub fn picture_id(&self) -> Option<TextureId> {
        self.shown.as_ref().map(|(id, _)| *id)
    }

    /// Draws everything; whether it can be seen.
    pub fn draw(
        &mut self,
        jobs: &[ClippedPrimitive],
        mut textures: TexturesDelta,
        pixels_per_point: f32,
    ) -> bool {
        for (id, delta) in textures
            .set
            .iter()
            .flat_map(|(id, all)| all.iter().map(move |delta| (id, delta)))
        {
            self.renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let drawn = self.frame(jobs, pixels_per_point);
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
        drawn
    }

    fn frame(&mut self, jobs: &[ClippedPrimitive], pixels_per_point: f32) -> bool {
        let target = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(t) => t,
            CurrentSurfaceTexture::Suboptimal(_)
            | CurrentSurfaceTexture::Outdated
            | CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    CurrentSurfaceTexture::Success(t) | CurrentSurfaceTexture::Suboptimal(t) => t,
                    _ => return false,
                }
            }
            _ => return false,
        };
        let view = target
            .texture
            .create_view(&TextureViewDescriptor::default());
        let screen = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: None });
        let mut buffers =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                ..RenderPassDescriptor::default()
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), jobs, &screen);
        }
        buffers.push(encoder.finish());
        self.queue.submit(buffers);
        self.queue.present(target);
        true
    }
}
