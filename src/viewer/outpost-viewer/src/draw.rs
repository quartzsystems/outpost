// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Drawing a window: the picture, and the interface over it.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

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
use winit::{event_loop::OwnedDisplayHandle, window::Window};

use crate::decode::{Bench, Decoded, Memory};

/// The colors are what they are: no format here changes them.
const FORMAT: TextureFormat = TextureFormat::Bgra8Unorm;
/// So many textures and buffers may be in use at once. Room for all of them is
/// set aside at the start: the default of a million took 175 MB, for the few
/// dozen a viewer has.
const BINDINGS: u32 = 4096;
/// So many times a window may have been drawn without the adapter being done
/// with it. One that is slow, as Windows' own in place of a real one, would
/// otherwise be further and further behind, and each time holds a picture.
const UNFINISHED: u32 = 3;

/// The graphics adapter, for all windows: the driver sets memory aside for each
/// that uses it.
pub struct Gpu {
    instance: Instance,
    adapter: wgpu::Adapter,
    device: Device,
    queue: Queue,
    /// Where decoders leave their pictures, and where they are taken up.
    #[cfg(windows)]
    shared: Option<(
        Arc<std::sync::Mutex<window::Writer>>,
        RefCell<window::Opener>,
    )>,
    /// For pictures from memory, by their display, and which one it is.
    copies: RefCell<HashMap<u32, (u64, wgpu::Texture)>>,
    /// The adapter, for people.
    pub name: String,
}

/// Pictures go from the decoder to the window on the graphics adapter.
#[cfg(windows)]
struct Shared {
    device: capture::Device,
    writer: Arc<std::sync::Mutex<window::Writer>>,
}

#[cfg(windows)]
impl Bench for Shared {
    fn device(&self) -> Option<&capture::Device> {
        Some(&self.device)
    }

    fn done(&mut self) -> Result<u64, String> {
        let mut writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        writer.done().map_err(|e| e.to_string())
    }
}

/// Runs what is ready at once: nothing here waits for the network or a disk.
fn now<T>(future: impl Future<Output = T>) -> T {
    pollster::block_on(future)
}

impl Gpu {
    /// The adapter for this window, and those after it. `display` is what the
    /// windows are on.
    pub fn new(
        window: &Arc<Window>,
        display: &OwnedDisplayHandle,
    ) -> Result<(Self, Surface<'static>), String> {
        // The second is for older adapters, where it is built in.
        let (instance, surface, adapter) = Self::with(Backends::PRIMARY, window, display)
            .or_else(|e| Self::with(Backends::GL, window, display).map_err(|_| e))?;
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
        #[cfg(windows)]
        let shared = match window::share(&device, &queue) {
            Ok((writer, opener)) => Some((
                Arc::new(std::sync::Mutex::new(writer)),
                RefCell::new(opener),
            )),
            Err(e) => {
                tracing::warn!(error = %e, "pictures go through memory");
                None
            }
        };
        let gpu = Self {
            name: adapter.get_info().name,
            instance,
            adapter,
            device,
            queue,
            #[cfg(windows)]
            shared,
            copies: RefCell::default(),
        };
        Ok((gpu, surface))
    }

    fn with(
        backends: Backends,
        window: &Arc<Window>,
        display: &OwnedDisplayHandle,
    ) -> Result<(Instance, Surface<'static>, wgpu::Adapter), String> {
        let mut about = InstanceDescriptor {
            backends,
            // No checks by Direct3D, nor extra shaders of wgpu's: they take
            // 50 MB, and only what is built for debugging would have them.
            flags: InstanceFlags::empty(),
            ..InstanceDescriptor::new_with_display_handle(Box::new(display.clone()))
        };
        // A picture is drawn when it is there, not when the display has shown
        // the one before: that alone would cost two of its refreshes.
        about.backend_options.dx12.latency_waitable_object =
            wgpu::Dx12UseFrameLatencyWaitableObject::None;
        let instance = Instance::new(about);
        let surface = surface(&instance, window)?;
        let adapter = now(instance.request_adapter(&RequestAdapterOptions {
            // The one that has the screen, as a rule: what is decoded there
            // is shown there.
            power_preference: PowerPreference::None,
            compatible_surface: Some(&surface),
            ..RequestAdapterOptions::default()
        }))
        .map_err(|e| format!("This computer has no graphics adapter for it: {e}."))?;
        Ok((instance, surface, adapter))
    }

    /// For another window.
    pub fn surface(&self, window: &Arc<Window>) -> Result<Surface<'static>, String> {
        surface(&self.instance, window)
    }

    /// What a display's pictures are decoded on.
    pub fn bench(&self) -> Box<dyn Bench> {
        #[cfg(windows)]
        if let Some((writer, _)) = &self.shared {
            let device = writer
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .device
                .clone();
            return Box::new(Shared {
                device,
                writer: writer.clone(),
            });
        }
        Box::new(Memory)
    }

    /// A stream is over; none of its pictures comes again.
    pub fn forget(&self, display: u32) {
        self.copies.borrow_mut().remove(&display);
        // Those of other displays are opened again when they come.
        #[cfg(windows)]
        if let Some((_, opener)) = &self.shared {
            opener.borrow_mut().clear();
        }
    }

    /// A picture as every window can draw it, for as long as the picture is
    /// kept. One in memory is brought to the adapter only when it is drawn:
    /// what is brought there and not drawn, as while the window is minimized,
    /// would pile up.
    pub fn texture(&self, decoded: &Decoded) -> Result<Option<wgpu::Texture>, String> {
        match &decoded.pixels {
            Pixels::Memory(_) => Ok(None),
            #[cfg(windows)]
            Pixels::Texture(texture) => {
                let (_, opener) = self
                    .shared
                    .as_ref()
                    .ok_or("a picture from another adapter")?;
                let opened = opener.borrow_mut().open(texture, decoded.done);
                opened
                    .map(|t| Some((*t).clone()))
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Brings a display's picture there, once for all windows.
    fn write(&self, display: u32, count: u64, bitmap: &Bitmap) -> wgpu::Texture {
        let mut copies = self.copies.borrow_mut();
        let texture = match copies.remove(&display) {
            Some((is, texture)) if is == count => texture,
            before => self.write_to(before.map(|(_, t)| t), bitmap),
        };
        copies.insert(display, (count, texture.clone()));
        texture
    }

    /// Puts a picture on the adapter: into this texture if it has its size.
    pub fn write_to(&self, texture: Option<wgpu::Texture>, bitmap: &Bitmap) -> wgpu::Texture {
        let size = Extent3d {
            width: bitmap.width,
            height: bitmap.height,
            depth_or_array_layers: 1,
        };
        let texture = texture.filter(|t| t.size() == size).unwrap_or_else(|| {
            self.device.create_texture(&TextureDescriptor {
                label: Some("picture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            })
        });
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
        texture
    }
}

fn surface(instance: &Instance, window: &Arc<Window>) -> Result<Surface<'static>, String> {
    instance
        .create_surface(window.clone())
        .map_err(|e| format!("The window cannot be drawn: {e}."))
}

/// What a window draws with.
pub struct Canvas {
    gpu: Rc<Gpu>,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    renderer: Renderer,
    /// The pictures it has, by their display: which one it is, and the picture
    /// itself, which must stay for as long as it is shown.
    shown: HashMap<u32, (TextureId, u64, Pixels)>,
    /// How often it was drawn and the adapter is not done with that.
    unfinished: Arc<AtomicU32>,
}

impl Canvas {
    pub fn new(gpu: Rc<Gpu>, surface: Surface<'static>, width: u32, height: u32) -> Self {
        let can = surface.get_capabilities(&gpu.adapter);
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
            width: width.max(1),
            height: height.max(1),
            present_mode,
            desired_maximum_frame_latency: in_flight,
            alpha_mode: CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        };
        surface.configure(&gpu.device, &config);
        let renderer = Renderer::new(
            &gpu.device,
            FORMAT,
            RendererOptions {
                dithering: false,
                ..RendererOptions::default()
            },
        );
        Self {
            gpu,
            surface,
            config,
            renderer,
            shown: HashMap::new(),
            unfinished: Arc::default(),
        }
    }

    /// Whether the adapter has enough to do for this window, so that it is
    /// better drawn a little later, with what is newest then.
    pub fn is_behind(&self) -> bool {
        // An adapter that is lost has nothing more to do.
        let _ = self.gpu.device.poll(wgpu::PollType::Poll);
        self.unfinished.load(Ordering::Relaxed) >= UNFINISHED
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.config.width, self.config.height) {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(&self.gpu.device, &self.config);
    }

    /// Keeps only the pictures of these displays.
    pub fn keep(&mut self, which: impl Fn(u32) -> bool) {
        let gone = self.shown.extract_if(|display, _| !which(*display));
        for (_, (id, ..)) in gone {
            self.renderer.free_texture(&id);
        }
    }

    /// Takes a display's picture, to be drawn from now on; `count` tells its
    /// pictures apart.
    pub fn picture(
        &mut self,
        display: u32,
        count: u64,
        texture: Option<&wgpu::Texture>,
        pixels: &Pixels,
    ) {
        let before = self.shown.get(&display).map(|(id, count, _)| (*id, *count));
        if before.is_some_and(|(_, c)| c == count) {
            return;
        }
        let texture = match (texture, pixels) {
            (Some(texture), _) => texture.clone(),
            (None, Pixels::Memory(bitmap)) => self.gpu.write(display, count, bitmap),
            #[cfg(windows)]
            (None, Pixels::Texture(_)) => return,
        };
        let view = texture.create_view(&TextureViewDescriptor::default());
        let device = &self.gpu.device;
        let id = if let Some((id, _)) = before {
            self.renderer.update_egui_texture_from_wgpu_texture(
                device,
                &view,
                FilterMode::Linear,
                id,
            );
            id
        } else {
            self.renderer
                .register_native_texture(device, &view, FilterMode::Linear)
        };
        self.shown.insert(display, (id, count, pixels.clone()));
    }

    /// What to draw a display's picture with, once there is one.
    pub fn picture_id(&self, display: u32) -> Option<TextureId> {
        self.shown.get(&display).map(|(id, ..)| *id)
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
                .update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
        }
        let drawn = self.frame(jobs, pixels_per_point);
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
        drawn
    }

    fn frame(&mut self, jobs: &[ClippedPrimitive], pixels_per_point: f32) -> bool {
        let mut next = self.surface.get_current_texture();
        if matches!(
            next,
            CurrentSurfaceTexture::Suboptimal(_)
                | CurrentSurfaceTexture::Outdated
                | CurrentSurfaceTexture::Lost
        ) {
            // It has to be given back before that.
            drop(next);
            self.surface.configure(&self.gpu.device, &self.config);
            next = self.surface.get_current_texture();
        }
        let (CurrentSurfaceTexture::Success(target) | CurrentSurfaceTexture::Suboptimal(target)) =
            next
        else {
            return false;
        };
        let view = target
            .texture
            .create_view(&TextureViewDescriptor::default());
        let screen = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: None });
        let mut buffers = self.renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            jobs,
            &screen,
        );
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
        self.gpu.queue.submit(buffers);
        self.unfinished.fetch_add(1, Ordering::Relaxed);
        let unfinished = self.unfinished.clone();
        self.gpu.queue.on_submitted_work_done(move || {
            unfinished.fetch_sub(1, Ordering::Relaxed);
        });
        self.gpu.queue.present(target);
        true
    }
}
