// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

//! Pictures that a Wayland desktop sends through PipeWire, once somebody has
//! allowed it. The library is the desktop's own, found when it is needed: a
//! device without one has no use for it.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    os::fd::{IntoRawFd, OwnedFd},
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use libloading::Library;

use super::pod;
use crate::{Bitmap, Error, now_us};

const LIBRARY: &str = "libpipewire-0.3.so.0";

/// Something of the library's, only ever pointed at.
type Thing = *mut c_void;

/// The library's functions, as its headers have them.
struct Api {
    loop_new: unsafe extern "C" fn(*const c_char, *const c_void) -> Thing,
    loop_get: unsafe extern "C" fn(Thing) -> Thing,
    loop_start: unsafe extern "C" fn(Thing) -> c_int,
    loop_stop: unsafe extern "C" fn(Thing),
    loop_lock: unsafe extern "C" fn(Thing),
    loop_unlock: unsafe extern "C" fn(Thing),
    loop_destroy: unsafe extern "C" fn(Thing),
    context_new: unsafe extern "C" fn(Thing, Thing, usize) -> Thing,
    context_connect: unsafe extern "C" fn(Thing, c_int, Thing, usize) -> Thing,
    context_destroy: unsafe extern "C" fn(Thing),
    core_disconnect: unsafe extern "C" fn(Thing) -> c_int,
    properties: unsafe extern "C" fn(*const c_char) -> Thing,
    stream_new: unsafe extern "C" fn(Thing, *const c_char, Thing) -> Thing,
    stream_listen: unsafe extern "C" fn(Thing, *mut Hook, *const Events, *mut c_void),
    stream_connect:
        unsafe extern "C" fn(Thing, c_int, u32, c_int, *mut *const c_void, u32) -> c_int,
    stream_update: unsafe extern "C" fn(Thing, *mut *const c_void, u32) -> c_int,
    stream_active: unsafe extern "C" fn(Thing, bool) -> c_int,
    stream_take: unsafe extern "C" fn(Thing) -> *mut Held,
    stream_give: unsafe extern "C" fn(Thing, *mut Held) -> c_int,
    stream_destroy: unsafe extern "C" fn(Thing),
    /// Stays loaded for as long as this program runs.
    _library: Library,
}

/// `struct spa_hook`: the library links it into a list.
#[repr(C)]
struct Hook([*mut c_void; 6]);

/// `struct pw_stream_events`; those that nobody needs stay empty.
#[repr(C)]
struct Events {
    version: u32,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    state: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control: Option<unsafe extern "C" fn()>,
    io: Option<unsafe extern "C" fn()>,
    param: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    add: Option<unsafe extern "C" fn()>,
    remove: Option<unsafe extern "C" fn()>,
    process: Option<unsafe extern "C" fn(*mut c_void)>,
    drained: Option<unsafe extern "C" fn()>,
    command: Option<unsafe extern "C" fn()>,
    triggered: Option<unsafe extern "C" fn()>,
}

/// `struct pw_buffer`, as far as it is read.
#[repr(C)]
struct Held {
    buffer: *mut Buffer,
}

/// `struct spa_buffer`.
#[repr(C)]
struct Buffer {
    metas_count: u32,
    datas_count: u32,
    metas: *mut Meta,
    datas: *mut Data,
}

/// `struct spa_meta`.
#[repr(C)]
struct Meta {
    kind: u32,
    size: u32,
    data: *mut c_void,
}

/// `struct spa_data`.
#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    most: u32,
    data: *mut c_void,
    chunk: *mut Chunk,
}

/// `struct spa_chunk`.
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

/// What is in it is not whole.
const CORRUPTED: i32 = 1;
/// It connects by itself, and pictures are at addresses of ours.
const FLAGS: c_int = 1 | 1 << 2;
/// Pictures come in.
const IN: c_int = 0;
const FAILED: c_int = -1;
const UNCONNECTED: c_int = 0;

fn load() -> Result<Api, String> {
    let why = |e: libloading::Error| format!("this device has no PipeWire: {e}");
    // SAFETY: what the library does when it is loaded is only for itself. Each
    // function has the type that the library's headers have had since the first
    // version of this name, which may change none of them. They are used while
    // `_library` keeps it loaded.
    unsafe {
        let library = Library::new(LIBRARY).map_err(why)?;
        macro_rules! find {
            ($name:literal) => {
                *library.get(concat!($name, "\0").as_bytes()).map_err(why)?
            };
        }
        let begin: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) = find!("pw_init");
        begin(ptr::null_mut(), ptr::null_mut());
        Ok(Api {
            loop_new: find!("pw_thread_loop_new"),
            loop_get: find!("pw_thread_loop_get_loop"),
            loop_start: find!("pw_thread_loop_start"),
            loop_stop: find!("pw_thread_loop_stop"),
            loop_lock: find!("pw_thread_loop_lock"),
            loop_unlock: find!("pw_thread_loop_unlock"),
            loop_destroy: find!("pw_thread_loop_destroy"),
            context_new: find!("pw_context_new"),
            context_connect: find!("pw_context_connect_fd"),
            context_destroy: find!("pw_context_destroy"),
            core_disconnect: find!("pw_core_disconnect"),
            properties: find!("pw_properties_new_string"),
            stream_new: find!("pw_stream_new"),
            stream_listen: find!("pw_stream_add_listener"),
            stream_connect: find!("pw_stream_connect"),
            stream_update: find!("pw_stream_update_params"),
            stream_active: find!("pw_stream_set_active"),
            stream_take: find!("pw_stream_dequeue_buffer"),
            stream_give: find!("pw_stream_queue_buffer"),
            stream_destroy: find!("pw_stream_destroy"),
            _library: library,
        })
    }
}

fn api() -> Result<&'static Api, Error> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load)
        .as_ref()
        .map_err(|e| Error::Failed(e.clone()))
}

/// Whether the desktop's library is there.
pub fn is_there() -> Result<(), Error> {
    api().map(|_| ())
}

/// The cursor, as it came.
#[derive(Clone, Default)]
pub struct Pointer {
    pub x: i32,
    pub y: i32,
    pub visible: bool,
}

/// A picture of the cursor, its colors multiplied with their opacity.
pub struct Look {
    pub width: u32,
    pub height: u32,
    pub hot: (i32, i32),
    /// Red, green, blue, opacity.
    pub rgba: Vec<u8>,
}

/// What of a stream is there, and has not been taken yet.
#[derive(Default)]
pub struct News {
    /// How its pixels are ordered, and its size, once the desktop has said.
    order: u32,
    pub size: Option<(u32, u32)>,
    /// The latest picture, and when it came.
    pub picture: Option<(Arc<Bitmap>, i64)>,
    pub pointer: Option<Pointer>,
    pub look: Option<Look>,
    /// Memory of a picture that nobody has any more.
    spare: Option<Arc<Bitmap>>,
    pub broken: Option<String>,
}

#[derive(Default)]
struct Shared {
    news: Mutex<News>,
    came: Condvar,
}

impl Shared {
    fn news(&self) -> MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the library calls us with: one for each stream, at an address that
/// stays.
struct Told {
    api: &'static Api,
    stream: Thing,
    shared: Arc<Shared>,
    hook: Hook,
}

static EVENTS: Events = Events {
    version: 2,
    destroy: None,
    state: Some(state),
    control: None,
    io: None,
    param: Some(param),
    add: None,
    remove: None,
    process: Some(process),
    drained: None,
    command: None,
    triggered: None,
};

unsafe extern "C" fn state(told: *mut c_void, _: c_int, now: c_int, error: *const c_char) {
    // SAFETY: the library hands back the address that `Stream::new` gave it,
    // which is good until the stream is destroyed; its own text is one.
    let (told, error) = unsafe {
        let error = (!error.is_null()).then(|| CStr::from_ptr(error));
        (&*told.cast::<Told>(), error)
    };
    let why = match now {
        FAILED => error.map_or("it failed".into(), |e| e.to_string_lossy().into_owned()),
        UNCONNECTED => "the desktop has ended it".into(),
        _ => return,
    };
    told.shared.news().broken = Some(why);
    told.shared.came.notify_all();
}

unsafe extern "C" fn param(told: *mut c_void, id: u32, param: *const c_void) {
    if id != pod::PARAM_FORMAT || param.is_null() {
        return;
    }
    // SAFETY: as for `state`; and a value begins with the size of what follows
    // its first eight bytes.
    let (told, bytes) = unsafe {
        let size = param.cast::<u32>().read_unaligned() as usize;
        let bytes = slice::from_raw_parts(param.cast::<u8>(), size + 8);
        (&*told.cast::<Told>(), bytes)
    };
    let Some((order, width, height)) = pod::format(bytes) else {
        return;
    };
    {
        let mut news = told.shared.news();
        news.order = order;
        news.size = Some((width, height));
        (news.picture, news.spare) = (None, None);
    }
    told.shared.came.notify_all();
    let wanted = [pod::buffers(), pod::header(), pod::cursor()];
    let mut params = wanted.each_ref().map(|p| p.as_ptr().cast::<c_void>());
    // SAFETY: the stream is there while it calls us, and it copies the values.
    unsafe { (told.api.stream_update)(told.stream, params.as_mut_ptr(), 3) };
}

unsafe extern "C" fn process(told: *mut c_void) {
    // SAFETY: as for `state`.
    let told = unsafe { &*told.cast::<Told>() };
    let mut last: Option<NonNull<Held>> = None;
    loop {
        // SAFETY: the stream is there while it calls us. What it gives is ours
        // until it is given back, which each is once.
        let next = NonNull::new(unsafe { (told.api.stream_take)(told.stream) });
        let Some(next) = next else { break };
        // SAFETY: it is ours until then, and so is all it points to.
        let has_picture = unsafe { look(told, next.as_ref()) };
        // Only the latest picture is copied.
        let old = if has_picture {
            last.replace(next)
        } else {
            Some(next)
        };
        if let Some(old) = old {
            // SAFETY: taken above, and not used again.
            unsafe { (told.api.stream_give)(told.stream, old.as_ptr()) };
        }
    }
    if let Some(last) = last {
        // SAFETY: still ours, and given back once.
        unsafe {
            copy(told, last.as_ref());
            (told.api.stream_give)(told.stream, last.as_ptr());
        }
    }
    told.shared.came.notify_all();
}

/// The picture's memory in a buffer; `None`: only the cursor has changed.
///
/// # Safety
///
/// The buffer is one that a stream has given and that is not given back.
unsafe fn data(held: &Held) -> Option<(&[u8], &Chunk)> {
    // SAFETY: each address is the library's, for as long as the buffer is ours,
    // and with as many behind it as it says.
    unsafe {
        let buffer = held.buffer.as_ref()?;
        if buffer.datas_count == 0 {
            return None;
        }
        let data = buffer.datas.as_ref()?;
        let chunk = data.chunk.as_ref()?;
        if data.data.is_null() || chunk.size == 0 || chunk.flags & CORRUPTED != 0 {
            return None;
        }
        let bytes = slice::from_raw_parts(data.data.cast::<u8>(), data.most as usize);
        Some((bytes, chunk))
    }
}

/// Takes down what is said of the cursor. Whether there is a picture as well.
///
/// # Safety
///
/// As for [`data`].
unsafe fn look(told: &Told, held: &Held) -> bool {
    // SAFETY: as for `data`.
    let metas = unsafe {
        let Some(buffer) = held.buffer.as_ref() else {
            return false;
        };
        if buffer.metas.is_null() {
            &[]
        } else {
            slice::from_raw_parts(buffer.metas, buffer.metas_count as usize)
        }
    };
    for meta in metas {
        if meta.kind == pod::META_CURSOR && !meta.data.is_null() {
            // SAFETY: it has as many bytes as it says.
            let bytes =
                unsafe { slice::from_raw_parts(meta.data.cast::<u8>(), meta.size as usize) };
            let (pointer, look) = cursor(bytes);
            let mut news = told.shared.news();
            news.pointer = Some(pointer);
            if look.is_some() {
                news.look = look;
            }
        }
    }
    // SAFETY: as for this function.
    unsafe { data(held) }.is_some()
}

/// `struct spa_meta_cursor`, and the picture behind it if that is new.
fn cursor(bytes: &[u8]) -> (Pointer, Option<Look>) {
    let word = |at: usize| {
        let four = bytes.get(at..at + 4).and_then(|b| b.try_into().ok());
        four.map_or(0, i32::from_ne_bytes)
    };
    let pointer = Pointer {
        x: word(8),
        y: word(12),
        visible: word(0) != 0,
    };
    let hot = (word(16), word(20));
    let look = || {
        let at = usize::try_from(word(24)).ok().filter(|at| *at > 0)?;
        let side = |v: i32| u32::try_from(v).ok().filter(|v| (1..=1024).contains(v));
        let order = word(at).cast_unsigned();
        let (width, height) = (side(word(at + 4))?, side(word(at + 8))?);
        let (stride, from) = (word(at + 12), usize::try_from(word(at + 16)).ok()?);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        rows(bytes.get(at + from..)?, stride, width, height, |row| {
            rgba.extend_from_slice(row);
        })?;
        if order == pod::BGRA || order == pod::BGRX {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Some(Look {
            width,
            height,
            hot,
            rgba,
        })
    };
    (pointer, look())
}

/// Each row of a picture. `None`, before any, if it is not all there.
fn rows(
    bytes: &[u8],
    stride: i32,
    width: u32,
    height: u32,
    mut each: impl FnMut(&[u8]),
) -> Option<()> {
    let row = width as usize * 4;
    let stride = usize::try_from(stride).ok().filter(|s| *s >= row)?;
    let whole = stride * (height as usize).checked_sub(1)? + row;
    let bytes = bytes.get(..whole)?;
    for from in bytes.chunks(stride) {
        each(&from[..row]);
    }
    Some(())
}

/// Copies the picture to where whoever looks takes it from.
///
/// # Safety
///
/// As for [`data`].
unsafe fn copy(told: &Told, held: &Held) {
    // SAFETY: as for this function.
    let Some((bytes, chunk)) = (unsafe { data(held) }) else {
        return;
    };
    let mut news = told.shared.news();
    let (Some((width, height)), order) = (news.size, news.order) else {
        return;
    };
    // One that nobody took makes way.
    let old = news.picture.take().map(|(bitmap, _)| bitmap);
    let old = old.or_else(|| news.spare.take());
    let old = old.filter(|b| (b.width, b.height) == (width, height));
    let mut bitmap = old
        .and_then(Arc::into_inner)
        .unwrap_or_else(|| Bitmap::new(width, height));
    let swaps = order == pod::RGBX || order == pod::RGBA;
    let mut at = 0;
    let done = rows(
        bytes.get(chunk.offset as usize..).unwrap_or_default(),
        chunk.stride,
        width,
        height,
        |row| {
            let to = &mut bitmap.data[at..at + row.len()];
            to.copy_from_slice(row);
            if swaps {
                for pixel in to.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
            }
            at += row.len();
        },
    );
    if done.is_some() {
        news.picture = Some((Arc::new(bitmap), now_us()));
    }
}

/// The connection, and the thread that the library calls us on.
struct Line {
    api: &'static Api,
    run: Thing,
    context: Thing,
    core: Thing,
}

// SAFETY: the library may be used from any thread while its loop is locked,
// which every use below does.
unsafe impl Send for Line {}
// SAFETY: as above.
unsafe impl Sync for Line {}

impl Line {
    fn new(fd: OwnedFd) -> Result<Self, Error> {
        let api = api()?;
        let failed = |what: &str| Error::Failed(format!("PipeWire did not answer: {what}"));
        // SAFETY: each is made from what was made before it and is there; `Drop`
        // takes back in the other order what there is. The connection owns the
        // file from then on.
        unsafe {
            let run = (api.loop_new)(c"outpost-pictures".as_ptr(), ptr::null());
            if run.is_null() {
                return Err(failed("no loop"));
            }
            let mut line = Self {
                api,
                run,
                context: ptr::null_mut(),
                core: ptr::null_mut(),
            };
            line.context = (api.context_new)((api.loop_get)(run), ptr::null_mut(), 0);
            if line.context.is_null() || (api.loop_start)(run) < 0 {
                return Err(failed("no context"));
            }
            let core = line.locked(|| {
                (api.context_connect)(line.context, fd.into_raw_fd(), ptr::null_mut(), 0)
            });
            if core.is_null() {
                return Err(failed("no connection"));
            }
            line.core = core;
            Ok(line)
        }
    }

    fn locked<T>(&self, act: impl FnOnce() -> T) -> T {
        // SAFETY: the loop is there as long as `self`, and is unlocked again by
        // the thread that locked it.
        unsafe {
            (self.api.loop_lock)(self.run);
            let done = act();
            (self.api.loop_unlock)(self.run);
            done
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        // SAFETY: nothing calls us once the loop has stopped, and no stream is
        // left, as each keeps this. What was made is taken back once.
        unsafe {
            (self.api.loop_stop)(self.run);
            if !self.core.is_null() {
                (self.api.core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (self.api.context_destroy)(self.context);
            }
            (self.api.loop_destroy)(self.run);
        }
    }
}

/// One screen's pictures.
pub struct Stream {
    line: Arc<Line>,
    /// Made by `Box::into_raw`, and the library's to call us with.
    told: *mut Told,
    shared: Arc<Shared>,
}

// SAFETY: `told` is used by the loop's thread only, but for making it and
// taking it back while the loop is locked.
unsafe impl Send for Stream {}
// SAFETY: as above.
unsafe impl Sync for Stream {}

impl Stream {
    fn new(line: Arc<Line>, node: u32) -> Result<Self, Error> {
        let api = line.api;
        let shared = Arc::new(Shared::default());
        let failed = || Error::Failed("PipeWire has no stream".into());
        let made = line.locked(|| {
            // SAFETY: the loop is locked and the connection there. The stream
            // has the properties from now on, the events are there for good, and
            // `told` until the stream is destroyed.
            unsafe {
                let about = c"media.type=Video media.category=Capture media.role=Screen";
                let stream = (api.stream_new)(
                    line.core,
                    c"Outpost".as_ptr(),
                    (api.properties)(about.as_ptr()),
                );
                if stream.is_null() {
                    return None;
                }
                let told = Box::into_raw(Box::new(Told {
                    api,
                    stream,
                    shared: Arc::clone(&shared),
                    hook: Hook([ptr::null_mut(); 6]),
                }));
                (api.stream_listen)(
                    stream,
                    &raw mut (*told).hook,
                    &raw const EVENTS,
                    told.cast(),
                );
                let format = pod::formats();
                let mut params = [format.as_ptr().cast::<c_void>()];
                let done = (api.stream_connect)(stream, IN, node, FLAGS, params.as_mut_ptr(), 1);
                Some((told, done))
            }
        });
        let (told, done) = made.ok_or_else(failed)?;
        let this = Self { line, told, shared };
        if done < 0 { Err(failed()) } else { Ok(this) }
    }

    /// Whether pictures are wanted. Those of one that was off begin with a whole
    /// one.
    pub fn runs(&self, on: bool) {
        self.line.locked(|| {
            // SAFETY: the loop is locked and the stream there until `Drop`.
            unsafe { (self.line.api.stream_active)((*self.told).stream, on) }
        });
    }

    /// Waits up to `wait` until `is` says that there is what is wanted, and
    /// takes it.
    pub fn news<T>(&self, wait: Duration, mut is: impl FnMut(&mut News) -> Option<T>) -> Option<T> {
        let until = Instant::now() + wait;
        let mut news = self.shared.news();
        loop {
            if let Some(found) = is(&mut news) {
                return Some(found);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let waited = self.shared.came.wait_timeout(news, left);
            news = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Nobody uses this picture any more, unless somebody else still does.
    pub fn gives_back(&self, picture: Arc<Bitmap>) {
        self.shared.news().spare = Some(picture);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.line.locked(|| {
            // SAFETY: the loop is locked, so nothing calls us now, nor again once
            // the stream is destroyed; only then `told` is taken back, once.
            unsafe {
                (self.line.api.stream_destroy)((*self.told).stream);
                drop(Box::from_raw(self.told));
            }
        });
    }
}

/// Connects to these streams.
pub fn connect(fd: OwnedFd, nodes: &[u32]) -> Result<Vec<Stream>, Error> {
    let line = Arc::new(Line::new(fd)?);
    let streams = nodes.iter().map(|node| Stream::new(line.clone(), *node));
    streams.collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn bytes(words: &[i32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    #[test]
    fn a_cursor_is_read_with_its_picture_and_without() {
        let order = pod::BGRA.cast_signed();
        // One by two pixels, each row with four bytes too many.
        let mut all = bytes(&[1, 0, 30, 40, 2, 3, 28, order, 1, 2, 8, 20]);
        all.extend([1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8]);
        let (pointer, look) = cursor(&all);
        assert_eq!((pointer.x, pointer.y, pointer.visible), (30, 40, true));
        let look = look.unwrap();
        assert_eq!((look.width, look.height, look.hot), (1, 2, (2, 3)));
        assert_eq!(look.rgba, [3, 2, 1, 4, 7, 6, 5, 8]);
        // Cut short there is no picture, but the place is good.
        let (pointer, look) = cursor(&all[..all.len() - 1]);
        assert!(pointer.x == 30 && look.is_none());
        let (pointer, look) = cursor(&bytes(&[0; 7]));
        assert!(!pointer.visible && look.is_none());
        assert!(cursor(&[]).1.is_none());
    }

    #[test]
    fn rows_that_are_not_all_there_are_none() {
        let mut seen = 0;
        assert!(rows(&[0; 28], 12, 1, 3, |r| seen += r.len()).is_some());
        assert_eq!(seen, 12);
        for (length, stride, height) in [(27, 12, 3), (28, 3, 1), (28, -12, 1), (0, 4, 0)] {
            assert!(rows(&vec![0; length], stride, 1, height, |_| panic!()).is_none());
        }
    }
}
