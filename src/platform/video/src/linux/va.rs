// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

//! VA-API: a Linux graphics adapter's encoders and decoders, through whichever
//! driver its system has. The library is found when it is needed, as not every
//! system has it.

use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    fs::File,
    marker::PhantomData,
    mem,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    ptr,
    rc::Rc,
    slice,
    sync::{Mutex, OnceLock, PoisonError},
};

use libloading::Library;

use crate::Error;

pub const LOW: usize = 4;
pub const MEDIUM: usize = 8;

pub const NONE: u32 = u32::MAX;
const NV12: u32 = 0x3231_564E;
const YUV420: u32 = 1;
const PROGRESSIVE: c_int = 1;
/// "Such an attribute there is not."
const UNKNOWN: u32 = 0x8000_0000;

/// `VAProfile`, the best ones first.
pub const HIGH: c_int = 7;
pub const MAIN: c_int = 6;
pub const BASELINE: c_int = 13;

/// `VAEntrypoint`.
pub const DECODE: c_int = 1;
pub const ENCODE: c_int = 6;
pub const ENCODE_LOW_POWER: c_int = 8;

/// `VAConfigAttribType`.
const RT_FORMAT: c_int = 0;
pub const RATE_CONTROL: c_int = 5;
pub const PACKED_HEADERS: c_int = 10;
const MAX_WIDTH: c_int = 18;
const MAX_HEIGHT: c_int = 19;

/// `VABufferType`.
pub mod kind {
    use std::ffi::c_int;

    pub const PICTURE: c_int = 0;
    pub const MATRIX: c_int = 1;
    pub const SLICE: c_int = 4;
    pub const SLICE_DATA: c_int = 5;
    pub const CODED: c_int = 21;
    pub const ENC_SEQUENCE: c_int = 22;
    pub const ENC_PICTURE: c_int = 23;
    pub const ENC_SLICE: c_int = 24;
    pub const PACKED_ABOUT: c_int = 25;
    pub const PACKED: c_int = 26;
    pub const ENC_MISC: c_int = 27;
}

type Raw = *mut c_void;
type Status = c_int;

#[repr(C)]
#[derive(Clone, Copy)]
struct Attribute {
    kind: c_int,
    value: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Format {
    fourcc: u32,
    byte_order: u32,
    bits_per_pixel: u32,
    depth: u32,
    masks: [u32; 4],
    reserved: [u32; LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Image {
    id: u32,
    format: Format,
    buffer: u32,
    width: u16,
    height: u16,
    size: u32,
    planes: u32,
    pitches: [u32; 3],
    offsets: [u32; 3],
    palette_entries: i32,
    entry_bytes: i32,
    component_order: [i8; 4],
    reserved: [u32; LOW],
}

impl Image {
    /// Whether it is one of NV12 with room for so many pixels, as it says.
    fn is_nv12(&self, size: (u32, u32)) -> bool {
        let rows = size.1 as usize;
        let ends = [(0, rows), (1, rows.div_ceil(2))].map(|(plane, rows)| {
            self.offsets[plane] as usize + self.pitches[plane] as usize * rows
        });
        self.format.fourcc == NV12
            && self.planes == 2
            && self.pitches[..2].iter().all(|p| *p >= size.0)
            && ends.iter().all(|end| *end <= self.size as usize)
    }
}

/// `VACodedBufferSegment`.
#[repr(C)]
struct Segment {
    size: u32,
    bit_offset: u32,
    status: u32,
    reserved: u32,
    data: *const u8,
    next: *const Segment,
    more: [u32; LOW],
}

/// The library's functions, as its headers have them.
struct Api {
    display: unsafe extern "C" fn(c_int) -> Raw,
    initialize: unsafe extern "C" fn(Raw, *mut c_int, *mut c_int) -> Status,
    terminate: unsafe extern "C" fn(Raw) -> Status,
    quiet: [unsafe extern "C" fn(Raw, Option<unsafe extern "C" fn()>, Raw) -> Raw; 2],
    error: unsafe extern "C" fn(Status) -> *const c_char,
    vendor: unsafe extern "C" fn(Raw) -> *const c_char,
    max_entrypoints: unsafe extern "C" fn(Raw) -> c_int,
    entrypoints: unsafe extern "C" fn(Raw, c_int, *mut c_int, *mut c_int) -> Status,
    attributes: unsafe extern "C" fn(Raw, c_int, c_int, *mut Attribute, c_int) -> Status,
    create_config:
        unsafe extern "C" fn(Raw, c_int, c_int, *mut Attribute, c_int, *mut u32) -> Status,
    destroy_config: unsafe extern "C" fn(Raw, u32) -> Status,
    create_surfaces: unsafe extern "C" fn(
        Raw,
        c_uint,
        c_uint,
        c_uint,
        *mut u32,
        c_uint,
        *mut c_void,
        c_uint,
    ) -> Status,
    destroy_surfaces: unsafe extern "C" fn(Raw, *mut u32, c_int) -> Status,
    create_context:
        unsafe extern "C" fn(Raw, u32, c_int, c_int, c_int, *mut u32, c_int, *mut u32) -> Status,
    destroy_context: unsafe extern "C" fn(Raw, u32) -> Status,
    create_buffer:
        unsafe extern "C" fn(Raw, u32, c_int, c_uint, c_uint, *const c_void, *mut u32) -> Status,
    destroy_buffer: unsafe extern "C" fn(Raw, u32) -> Status,
    map: unsafe extern "C" fn(Raw, u32, *mut *mut c_void) -> Status,
    unmap: unsafe extern "C" fn(Raw, u32) -> Status,
    begin: unsafe extern "C" fn(Raw, u32, u32) -> Status,
    render: unsafe extern "C" fn(Raw, u32, *mut u32, c_int) -> Status,
    end: unsafe extern "C" fn(Raw, u32) -> Status,
    sync: unsafe extern "C" fn(Raw, u32) -> Status,
    create_image: unsafe extern "C" fn(Raw, *mut Format, c_int, c_int, *mut Image) -> Status,
    derive_image: unsafe extern "C" fn(Raw, u32, *mut Image) -> Status,
    destroy_image: unsafe extern "C" fn(Raw, u32) -> Status,
    get_image: unsafe extern "C" fn(Raw, u32, c_int, c_int, c_uint, c_uint, u32) -> Status,
    #[allow(clippy::type_complexity)]
    put_image: unsafe extern "C" fn(
        Raw,
        u32,
        u32,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_int,
        c_int,
        c_uint,
        c_uint,
    ) -> Status,
    /// Stay loaded for as long as this program runs.
    _libraries: [Library; 2],
}

fn load() -> Result<Api, libloading::Error> {
    // SAFETY: the system's own library and its part for adapters without a
    // window, whose functions have been as they are written above since
    // version 2 of either, which is in the names.
    unsafe {
        let va = Library::new("libva.so.2")?;
        let drm = Library::new("libva-drm.so.2")?;
        Ok(Api {
            display: *drm.get(b"vaGetDisplayDRM\0")?,
            initialize: *va.get(b"vaInitialize\0")?,
            terminate: *va.get(b"vaTerminate\0")?,
            quiet: [
                *va.get(b"vaSetInfoCallback\0")?,
                *va.get(b"vaSetErrorCallback\0")?,
            ],
            error: *va.get(b"vaErrorStr\0")?,
            vendor: *va.get(b"vaQueryVendorString\0")?,
            max_entrypoints: *va.get(b"vaMaxNumEntrypoints\0")?,
            entrypoints: *va.get(b"vaQueryConfigEntrypoints\0")?,
            attributes: *va.get(b"vaGetConfigAttributes\0")?,
            create_config: *va.get(b"vaCreateConfig\0")?,
            destroy_config: *va.get(b"vaDestroyConfig\0")?,
            create_surfaces: *va.get(b"vaCreateSurfaces\0")?,
            destroy_surfaces: *va.get(b"vaDestroySurfaces\0")?,
            create_context: *va.get(b"vaCreateContext\0")?,
            destroy_context: *va.get(b"vaDestroyContext\0")?,
            create_buffer: *va.get(b"vaCreateBuffer\0")?,
            destroy_buffer: *va.get(b"vaDestroyBuffer\0")?,
            map: *va.get(b"vaMapBuffer\0")?,
            unmap: *va.get(b"vaUnmapBuffer\0")?,
            begin: *va.get(b"vaBeginPicture\0")?,
            render: *va.get(b"vaRenderPicture\0")?,
            end: *va.get(b"vaEndPicture\0")?,
            sync: *va.get(b"vaSyncSurface\0")?,
            create_image: *va.get(b"vaCreateImage\0")?,
            derive_image: *va.get(b"vaDeriveImage\0")?,
            destroy_image: *va.get(b"vaDestroyImage\0")?,
            get_image: *va.get(b"vaGetImage\0")?,
            put_image: *va.get(b"vaPutImage\0")?,
            _libraries: [va, drm],
        })
    }
}

fn api() -> Result<&'static Api, Error> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    let api = API.get_or_init(|| load().map_err(|e| e.to_string()));
    api.as_ref().map_err(|e| Error(format!("VA-API: {e}")))
}

/// The adapters of this system.
pub fn nodes() -> Vec<PathBuf> {
    let all = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten();
    let is_one = |p: &PathBuf| {
        let name = p.file_name().map(|n| n.to_string_lossy());
        name.is_some_and(|n| n.starts_with("renderD"))
    };
    let mut nodes: Vec<_> = all.map(|e| e.path()).filter(is_one).collect();
    nodes.sort();
    nodes
}

struct Opened {
    api: &'static Api,
    raw: Raw,
    /// The driver talks to the adapter through it.
    _node: File,
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: made by `Display::open`; everything that was made with it
        // holds it, and so is gone.
        unsafe { (self.api.terminate)(self.raw) };
    }
}

/// Has a driver stay loaded for as long as this program runs, once it is: Mesa's
/// brings a compiler with it that ends the program when it is loaded again.
/// The first display of each adapter is never closed for that.
fn stays(node: &Path, first: &Display) {
    static LOADED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if !loaded.iter().any(|n| n == node) {
        loaded.push(node.to_owned());
        mem::forget(first.clone());
    }
}

/// An adapter with its driver.
#[derive(Clone)]
pub struct Display(Rc<Opened>);

impl Display {
    pub fn open(node: &Path) -> Result<Self, Error> {
        let api = api()?;
        let file = File::options().read(true).write(true).open(node);
        let file = file.map_err(|e| Error(format!("{}: {e}", node.display())))?;
        // SAFETY: the file stays open for as long as the display is used. The
        // library writes to the standard error unless it is told not to, which
        // these functions do with an empty one.
        let raw = unsafe {
            let raw = (api.display)(file.as_raw_fd());
            if raw.is_null() {
                return Err(Error("VA-API has no display".into()));
            }
            for quiet in api.quiet {
                quiet(raw, None, ptr::null_mut());
            }
            raw
        };
        let this = Self(Rc::new(Opened {
            api,
            raw,
            _node: file,
        }));
        let (mut major, mut minor) = (0, 0);
        // SAFETY: a display that is alive, and two places for numbers.
        this.did("the driver", unsafe {
            (api.initialize)(raw, &raw mut major, &raw mut minor)
        })?;
        stays(node, &this);
        Ok(this)
    }

    fn did(&self, what: &str, status: Status) -> Result<(), Error> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: the library has a text for every number, for good.
        let said = unsafe { CStr::from_ptr((self.0.api.error)(status)) };
        Err(Error(format!("VA-API, {what}: {}", said.to_string_lossy())))
    }

    /// What the driver calls itself.
    pub fn vendor(&self) -> String {
        // SAFETY: a text of the driver's, there for as long as it is.
        let said = unsafe {
            let said = (self.0.api.vendor)(self.0.raw);
            if said.is_null() {
                return "unknown driver".into();
            }
            CStr::from_ptr(said).to_string_lossy()
        };
        said.trim_end_matches("()").trim().to_owned()
    }

    /// Whether it has this for this profile.
    pub fn has(&self, profile: c_int, entry: c_int) -> bool {
        // SAFETY: a display that is alive.
        let most = unsafe { (self.0.api.max_entrypoints)(self.0.raw) };
        let mut all = vec![0; usize::try_from(most).unwrap_or(0)];
        let mut count = 0;
        // SAFETY: there is room for as many as there can be.
        let status = unsafe {
            (self.0.api.entrypoints)(self.0.raw, profile, all.as_mut_ptr(), &raw mut count)
        };
        let count = usize::try_from(count).unwrap_or(0).min(all.len());
        status == 0 && all[..count].contains(&entry)
    }

    /// `None` where the driver does not know of it.
    pub fn attribute(&self, profile: c_int, entry: c_int, kind: c_int) -> Option<u32> {
        let mut one = Attribute { kind, value: 0 };
        // SAFETY: one attribute that is written to.
        let status =
            unsafe { (self.0.api.attributes)(self.0.raw, profile, entry, &raw mut one, 1) };
        (status == 0 && one.value != UNKNOWN).then_some(one.value)
    }

    /// Whether pictures of this size are not too large for it.
    pub fn takes(&self, profile: c_int, entry: c_int, (width, height): (u32, u32)) -> bool {
        let most = |kind| self.attribute(profile, entry, kind).unwrap_or(u32::MAX);
        width <= most(MAX_WIDTH) && height <= most(MAX_HEIGHT)
    }
}

/// Encoding or decoding, with its pictures. Numbers of pictures are the
/// places in `pictures`.
pub struct Context {
    display: Display,
    config: u32,
    context: u32,
    pictures: Vec<u32>,
    size: (u32, u32),
    /// Between the adapter and memory.
    image: Image,
}

impl Context {
    /// `with`: attributes and what they are to be.
    pub fn new(
        display: Display,
        (profile, entry): (c_int, c_int),
        with: &[(c_int, u32)],
        size: (u32, u32),
        pictures: usize,
    ) -> Result<Self, Error> {
        let formats = display.attribute(profile, entry, RT_FORMAT).unwrap_or(0);
        if formats & YUV420 == 0 {
            return Err(Error("VA-API has no NV12 here".into()));
        }
        let mut this = Self {
            display,
            config: NONE,
            context: NONE,
            pictures: Vec::new(),
            size,
            image: Image {
                id: NONE,
                ..Image::default()
            },
        };
        let (api, raw) = (this.display.0.api, this.display.0.raw);
        let mut attributes: Vec<Attribute> = [(RT_FORMAT, YUV420)]
            .iter()
            .chain(with)
            .map(|&(kind, value)| Attribute { kind, value })
            .collect();
        let int = |n: usize| c_int::try_from(n).map_err(|_| Error("too many".into()));
        let side = |n: u32| c_int::try_from(n).map_err(|_| Error("too large".into()));
        let count = int(attributes.len())?;
        // SAFETY: as many attributes as is said, and a place for the number.
        this.display.did("a configuration", unsafe {
            (api.create_config)(
                raw,
                profile,
                entry,
                attributes.as_mut_ptr(),
                count,
                &raw mut this.config,
            )
        })?;
        let mut surfaces = vec![NONE; pictures];
        let count = c_uint::try_from(pictures).map_err(|_| Error("too many".into()))?;
        // SAFETY: room for as many numbers as pictures are asked for, and no
        // attributes.
        this.display.did("pictures", unsafe {
            (api.create_surfaces)(
                raw,
                YUV420,
                size.0,
                size.1,
                surfaces.as_mut_ptr(),
                count,
                ptr::null_mut(),
                0,
            )
        })?;
        this.pictures = surfaces;
        let (width, height) = (side(size.0)?, side(size.1)?);
        // SAFETY: a configuration and pictures of this very display.
        this.display.did("a context", unsafe {
            (api.create_context)(
                raw,
                this.config,
                width,
                height,
                PROGRESSIVE,
                this.pictures.as_mut_ptr(),
                int(pictures)?,
                &raw mut this.context,
            )
        })?;
        let mut format = Format {
            fourcc: NV12,
            // The lowest byte first.
            byte_order: 1,
            bits_per_pixel: 12,
            ..Format::default()
        };
        let mut image = this.image;
        // SAFETY: a format and a place for what is made.
        this.display.did("an image", unsafe {
            (api.create_image)(raw, &raw mut format, width, height, &raw mut image)
        })?;
        this.image = image;
        if !image.is_nv12(size) {
            return Err(Error("VA-API gives another image than NV12".into()));
        }
        Ok(this)
    }

    /// How many pictures there are.
    pub fn count(&self) -> usize {
        self.pictures.len()
    }

    /// `VASurfaceID` of a picture.
    pub fn surface(&self, picture: usize) -> u32 {
        self.pictures.get(picture).copied().unwrap_or(NONE)
    }

    /// Has the driver read `data`, which is what this kind of buffer is made of.
    pub fn buffer<T: Copy>(&self, kind: c_int, data: &[T]) -> Result<Buffer<'_>, Error> {
        self.make(kind, size_of_val(data), data.as_ptr().cast())
    }

    /// Room for an encoded picture.
    pub fn room(&self, bytes: usize) -> Result<Buffer<'_>, Error> {
        self.make(kind::CODED, bytes, ptr::null())
    }

    fn make(&self, kind: c_int, bytes: usize, from: *const c_void) -> Result<Buffer<'_>, Error> {
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        let size = c_uint::try_from(bytes).map_err(|_| Error("too much at once".into()))?;
        let mut id = NONE;
        // SAFETY: the driver copies as many bytes as are said to be there, or
        // makes room for them where there are none.
        self.display.did("a buffer", unsafe {
            (api.create_buffer)(raw, self.context, kind, size, 1, from, &raw mut id)
        })?;
        Ok(Buffer {
            id,
            of: self,
            _of: PhantomData,
        })
    }

    /// Has the adapter do what the buffers say with a picture, and waits for
    /// it.
    pub fn run(&self, picture: usize, buffers: &[Buffer<'_>]) -> Result<(), Error> {
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        let surface = self.surface(picture);
        let mut ids: Vec<u32> = buffers.iter().map(|b| b.id).collect();
        let count = c_int::try_from(ids.len()).map_err(|_| Error("too many".into()))?;
        // SAFETY: a picture and buffers of this very context, which are there
        // until this returns. What was begun is ended, whatever happens.
        unsafe {
            let began = (api.begin)(raw, self.context, surface);
            self.display.did("a picture", began)?;
            let rendered = (api.render)(raw, self.context, ids.as_mut_ptr(), count);
            let ended = (api.end)(raw, self.context);
            self.display.did("what to do", rendered)?;
            self.display.did("doing it", ended)?;
            self.display.did("waiting", (api.sync)(raw, surface))
        }
    }

    /// Maps an image for as long as `with` runs.
    fn mapped<T>(&self, image: &Image, with: impl FnOnce(&mut [u8]) -> T) -> Result<T, Error> {
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        let mut at = ptr::null_mut();
        // SAFETY: the image's own buffer, which is as large as the image says
        // and is nobody else's until it is unmapped.
        unsafe {
            let mapped = (api.map)(raw, image.buffer, &raw mut at);
            self.display.did("reading or writing", mapped)?;
            if at.is_null() {
                return Err(Error("VA-API maps nothing".into()));
            }
            let bytes = slice::from_raw_parts_mut(at.cast::<u8>(), image.size as usize);
            let done = with(bytes);
            let unmapped = (api.unmap)(raw, image.buffer);
            self.display.did("reading or writing", unmapped)?;
            Ok(done)
        }
    }

    /// Writes NV12 without gaps, `width` bytes to a row, into a picture; what
    /// it does not cover is filled with its last row and column.
    pub fn write(&self, picture: usize, nv12: &[u8], width: usize) -> Result<(), Error> {
        let (columns, rows) = (self.size.0 as usize, self.size.1 as usize);
        let height = nv12.len() * 2 / 3 / width.max(1);
        if width == 0 || width > columns || height == 0 || height > rows {
            return Err(Error("a picture of another size".into()));
        }
        let (light, color) = nv12.split_at(width * height);
        let fill = |image: &Image, to: &mut [u8]| {
            for (plane, from, count, last) in [(0, light, rows, 1), (1, color, rows / 2, 2)] {
                let start = image.offsets[plane] as usize;
                let pitch = image.pitches[plane] as usize;
                let lines = from.len() / width;
                for y in 0..count {
                    let line = &from[y.min(lines - 1) * width..][..width];
                    let to = &mut to[start + y * pitch..][..columns];
                    to[..width].copy_from_slice(line);
                    for x in (width..columns).step_by(last) {
                        to[x..x + last].copy_from_slice(&line[width - last..]);
                    }
                }
            }
        };
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        let surface = self.surface(picture);
        // Into the picture itself where that can be: some drivers lose half of
        // what is copied for them.
        let mut own = Image::default();
        // SAFETY: a picture of this display, and a place for what is made.
        if unsafe { (api.derive_image)(raw, surface, &raw mut own) } == 0 {
            let done = own
                .is_nv12(self.size)
                .then(|| self.mapped(&own, |to| fill(&own, to)));
            // SAFETY: made above, and used no more.
            unsafe { (api.destroy_image)(raw, own.id) };
            if let Some(Ok(())) = done {
                return Ok(());
            }
        }
        self.mapped(&self.image, |to| fill(&self.image, to))?;
        let (w, h) = self.size;
        // SAFETY: a picture and an image of this display, both of this size.
        self.display.did("a picture from memory", unsafe {
            (api.put_image)(raw, surface, self.image.id, 0, 0, w, h, 0, 0, w, h)
        })
    }

    /// Hands a picture over: its bytes, how many are in a row, and at which row
    /// the colors begin.
    pub fn read<T>(&self, picture: usize, with: impl FnOnce(Planes<'_>) -> T) -> Result<T, Error> {
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        let surface = self.surface(picture);
        // SAFETY: a picture and an image of this display, both of this size.
        self.display.did("a picture to memory", unsafe {
            (api.get_image)(raw, surface, 0, 0, self.size.0, self.size.1, self.image.id)
        })?;
        self.mapped(&self.image, |bytes| {
            let [light, color] = [0, 1].map(|p| self.image.offsets[p] as usize);
            with(Planes {
                light: &bytes[light..],
                color: &bytes[color..],
                rows: [
                    self.image.pitches[0] as usize,
                    self.image.pitches[1] as usize,
                ],
            })
        })
    }
}

/// An NV12 picture in memory.
pub struct Planes<'a> {
    pub light: &'a [u8],
    pub color: &'a [u8],
    /// Bytes to a row of either.
    pub rows: [usize; 2],
}

impl Drop for Context {
    fn drop(&mut self) {
        let (api, raw) = (self.display.0.api, self.display.0.raw);
        // SAFETY: each was made by `new` with this display and is used no more;
        // what was not made is left out.
        unsafe {
            if self.image.id != NONE {
                (api.destroy_image)(raw, self.image.id);
            }
            if self.context != NONE {
                (api.destroy_context)(raw, self.context);
            }
            if let Ok(count) = c_int::try_from(self.pictures.len())
                && count > 0
            {
                (api.destroy_surfaces)(raw, self.pictures.as_mut_ptr(), count);
            }
            if self.config != NONE {
                (api.destroy_config)(raw, self.config);
            }
        }
    }
}

/// Something for the driver, until this is dropped.
pub struct Buffer<'a> {
    pub id: u32,
    of: &'a Context,
    _of: PhantomData<*mut ()>,
}

impl Buffer<'_> {
    /// What the adapter wrote, for one made by [`Context::room`].
    pub fn coded(&self) -> Result<Vec<u8>, Error> {
        let display = &self.of.display;
        let (api, raw) = (display.0.api, display.0.raw);
        let mut at = ptr::null_mut();
        let mut all = Vec::new();
        // SAFETY: a mapped buffer of this kind is a list of segments, each with
        // as many bytes as it says, until it is unmapped.
        unsafe {
            display.did("the encoded picture", (api.map)(raw, self.id, &raw mut at))?;
            let mut segment = at.cast_const().cast::<Segment>();
            while let Some(one) = segment.as_ref() {
                if !one.data.is_null() {
                    all.extend(slice::from_raw_parts(one.data, one.size as usize));
                }
                segment = one.next;
            }
            display.did("the encoded picture", (api.unmap)(raw, self.id))?;
        }
        Ok(all)
    }
}

impl Drop for Buffer<'_> {
    fn drop(&mut self) {
        let display = &self.of.display;
        // SAFETY: made by `Context::make`, and used no more.
        unsafe { (display.0.api.destroy_buffer)(display.0.raw, self.id) };
    }
}

/// `VAPictureH264`: a picture as it is referred to.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Reference {
    pub surface: u32,
    pub frame: u32,
    pub flags: u32,
    pub top: i32,
    pub bottom: i32,
    pub reserved: [u32; LOW],
}

pub const SHORT_TERM: u32 = 8;

impl Reference {
    pub const NO: Self = Self {
        surface: NONE,
        frame: 0,
        flags: 1,
        top: 0,
        bottom: 0,
        reserved: [0; LOW],
    };
}

/// `VAEncSequenceParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EncSequence {
    pub id: u8,
    pub level: u8,
    pub intra_period: u32,
    pub idr_period: u32,
    pub ip_period: u32,
    pub bits_per_second: u32,
    pub references: u32,
    pub width_in_blocks: u16,
    pub height_in_blocks: u16,
    pub fields: u32,
    pub depth_light: u8,
    pub depth_color: u8,
    pub cycle: u8,
    pub offset_other: i32,
    pub offset_bottom: i32,
    pub offsets: [i32; 256],
    pub crops: u8,
    /// Left, right, top, bottom.
    pub crop: [u32; 4],
    pub has_vui: u8,
    pub vui: u32,
    pub aspect: u8,
    pub aspect_size: [u32; 2],
    pub tick: u32,
    pub time_scale: u32,
    pub reserved: [u32; LOW],
}

/// `VAEncPictureParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EncPicture {
    pub now: Reference,
    pub references: [Reference; 16],
    pub coded: u32,
    pub id: u8,
    pub sequence: u8,
    pub last: u8,
    pub frame: u16,
    pub quantizer: u8,
    pub references_less_one: [u8; 2],
    pub color_offsets: [i8; 2],
    pub fields: u32,
    pub reserved: [u32; LOW],
}

/// Of a slice, for both ways: how much each reference counts.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Weights {
    pub light: u8,
    pub light_weight: [i16; 32],
    pub light_offset: [i16; 32],
    pub color: u8,
    pub color_weight: [[i16; 2]; 32],
    pub color_offset: [[i16; 2]; 32],
}

impl Weights {
    pub const NO: Self = Self {
        light: 0,
        light_weight: [0; 32],
        light_offset: [0; 32],
        color: 0,
        color_weight: [[0; 2]; 32],
        color_offset: [[0; 2]; 32],
    };
}

/// `VAEncSliceParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EncSlice {
    pub first: u32,
    pub blocks: u32,
    pub about_blocks: u32,
    pub kind: u8,
    pub picture: u8,
    pub idr: u16,
    pub order: u16,
    pub order_bottom: i32,
    pub order_more: [i32; 2],
    pub direct_spatial: u8,
    pub overrides: u8,
    pub references_less_one: [u8; 2],
    pub lists: [[Reference; 32]; 2],
    pub denominators: [u8; 2],
    pub weights: [Weights; 2],
    pub cabac: u8,
    pub quantizer: i8,
    pub no_deblocking: u8,
    pub alpha: i8,
    pub beta: i8,
    pub reserved: [u32; LOW],
}

/// `VAEncMiscParameterBuffer` with one of its kinds in it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Misc<T> {
    pub kind: c_int,
    pub data: T,
}

/// `VAEncMiscParameterFrameRate`, kind 0.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FrameRate {
    pub frames: u32,
    pub flags: u32,
    pub reserved: [u32; LOW],
}

/// `VAEncMiscParameterRateControl`, kind 1.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RateControl {
    pub bits_per_second: u32,
    pub percentage: u32,
    pub window_ms: u32,
    pub first_quantizer: u32,
    pub least_quantizer: u32,
    pub basic_unit: u32,
    pub flags: u32,
    pub quality: u32,
    pub most_quantizer: u32,
    pub factor: u32,
    pub frame_size: u32,
    pub reserved: [u32; LOW],
}

/// `VAEncMiscParameterHRD`, kind 5.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Reservoir {
    pub fullness: u32,
    pub size: u32,
    pub reserved: [u32; LOW],
}

/// `VAEncPackedHeaderParameterBuffer`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Packed {
    pub kind: u32,
    pub bits: u32,
    pub escaped: u8,
    pub reserved: [u32; LOW],
}

/// `VAPictureParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DecPicture {
    pub now: Reference,
    pub references: [Reference; 16],
    pub width_less_one: u16,
    pub height_less_one: u16,
    pub depth_light: u8,
    pub depth_color: u8,
    pub most_references: u8,
    pub sequence: u32,
    pub groups: [u8; 2],
    pub groups_rate: u16,
    pub quantizer: i8,
    pub quantizer_switch: i8,
    pub color_offsets: [i8; 2],
    pub fields: u32,
    pub frame: u16,
    pub reserved: [u32; MEDIUM],
}

/// `VAIQMatrixBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Matrix {
    pub small: [[u8; 16]; 6],
    pub large: [[u8; 64]; 2],
    pub reserved: [u32; LOW],
}

/// `VASliceParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DecSlice {
    pub size: u32,
    pub offset: u32,
    pub flag: u32,
    pub bit_offset: u16,
    pub first: u16,
    pub kind: u8,
    pub direct_spatial: u8,
    pub references_less_one: [u8; 2],
    pub cabac: u8,
    pub quantizer: i8,
    pub no_deblocking: u8,
    pub alpha: i8,
    pub beta: i8,
    pub lists: [[Reference; 32]; 2],
    pub denominators: [u8; 2],
    pub weights: [Weights; 2],
    pub reserved: [u32; LOW],
}

/// As the C compiler lays them out: the driver reads them by place.
const _: () = {
    use std::mem::{offset_of, size_of};

    assert!(size_of::<Format>() == 48);
    assert!(size_of::<Image>() == 120 && offset_of!(Image, pitches) == 68);
    assert!(size_of::<Segment>() == 48);
    assert!(size_of::<Reference>() == 36);
    assert!(size_of::<EncSequence>() == 1132 && offset_of!(EncSequence, vui) == 1092);
    assert!(size_of::<EncPicture>() == 648 && offset_of!(EncPicture, fields) == 628);
    assert!(size_of::<EncSlice>() == 3140 && offset_of!(EncSlice, cabac) == 3118);
    assert!(size_of::<FrameRate>() == 24 && size_of::<RateControl>() == 60);
    assert!(size_of::<Reservoir>() == 24 && size_of::<Packed>() == 28);
    assert!(size_of::<DecPicture>() == 672 && offset_of!(DecPicture, frame) == 636);
    assert!(size_of::<Matrix>() == 240);
    assert!(size_of::<DecSlice>() == 3128 && offset_of!(DecSlice, lists) == 28);
};

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_to_the_adapter_comes_back() {
        let displays = nodes().into_iter().filter_map(|n| Display::open(&n).ok());
        for display in displays.filter(|d| d.has(HIGH, DECODE)) {
            for (profile, entry) in [(HIGH, DECODE), (HIGH, ENCODE)] {
                let size = (192, 128);
                let context =
                    Context::new(display.clone(), (profile, entry), &[], size, 3).unwrap();
                // Less than the picture has: the rest is like its edges.
                let nv12: Vec<u8> = (0..180 * 100 * 3 / 2)
                    .map(|i| (i * 7 % 251) as u8)
                    .collect();
                context.write(1, &nv12, 180).unwrap();
                context
                    .read(1, |p| {
                        let (light, color) = nv12.split_at(180 * 100);
                        for y in 0..100 {
                            let row = &p.light[y * p.rows[0]..][..192];
                            assert_eq!(row[..180], light[y * 180..][..180], "{entry} row {y}");
                            assert_eq!(row[180..], [row[179]; 12]);
                        }
                        for y in 0..50 {
                            let row = &p.color[y * p.rows[1]..][..192];
                            assert_eq!(row[..180], color[y * 180..][..180], "{entry} colors {y}");
                            assert_eq!(row[190..], row[178..180]);
                        }
                        assert_eq!(p.light[127 * p.rows[0]..][..180], light[99 * 180..]);
                    })
                    .unwrap();
            }
        }
    }
}
