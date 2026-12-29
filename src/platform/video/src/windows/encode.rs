// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Encoding: the graphics adapters' encoders, and Microsoft's own.

use std::{
    mem::ManuallyDrop,
    sync::mpsc,
    time::{Duration, Instant},
};

use capture::{Device, Picture, Pixels};
use windows::{
    Win32::{
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
            CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
            CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
            ICodecAPI, IMFActivate, IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult,
            IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator,
            IMFMediaType, IMFSample, IMFShutdown, IMFTransform, METransformHaveOutput,
            METransformNeedInput, MF_E_NOTACCEPTING, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
            MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
            MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
            MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX,
            MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFCreateAttributes,
            MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
            MFMediaType_Video, MFNominalRange_16_235, MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE,
            MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
            MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFTEnum2,
            MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
            MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High,
            eAVEncH264VProfile_Main,
        },
        System::Variant::VARIANT,
    },
    core::{GUID, Interface, Ref, implement},
};

use windows_core::IUnknownImpl as _;

use super::{
    H264, NV12,
    convert::{Converter, To},
    failed, name, nothing, pair, set, share, start, take,
};
use crate::{
    Codec, Encoder, Error, Packet, Settings,
    color::{even, nv12_size, to_nv12},
};

/// How long an encoder has for one picture. One that needs more, or wants to
/// see others first, is none for us.
const PATIENCE: Duration = Duration::from_millis(1500);
/// So few pictures without another key frame that it never matters.
const NO_KEY_FRAMES: u32 = 1 << 20;

fn enumerate(flags: MFT_ENUM_FLAG) -> Vec<IMFActivate> {
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    // SAFETY: all pointers are to live variables; the list is taken over at
    // once and only once.
    unsafe {
        let found = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            Some(&NV12),
            Some(&H264),
            &raw mut list,
            &raw mut count,
        );
        if found.is_err() {
            return Vec::new();
        }
        take(list, count)
    }
}

/// The hardware encoders of one adapter.
fn enumerate_on(device: &Device) -> Option<Vec<IMFActivate>> {
    let luid = device.luid()?;
    let mut attributes: Option<IMFAttributes> = None;
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    // SAFETY: as above; the adapter's id is eight plain bytes.
    unsafe {
        MFCreateAttributes(&raw mut attributes, 1).ok()?;
        let attributes = attributes?;
        attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid).ok()?;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&NV12),
            Some(&H264),
            &attributes,
            &raw mut list,
            &raw mut count,
        )
        .ok()?;
        Some(take(list, count))
    }
}

const HARDWARE: MFT_ENUM_FLAG =
    MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
const SOFTWARE: MFT_ENUM_FLAG =
    MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);

/// The names of all encoders this system has, and whether each is hardware.
pub fn encoders() -> Vec<(String, bool)> {
    if start().is_err() {
        return Vec::new();
    }
    let named = |flags, hardware| {
        let list = enumerate(flags).into_iter();
        list.map(move |a| (name(&a), hardware))
    };
    named(HARDWARE, true)
        .chain(named(SOFTWARE, false))
        .collect()
}

/// The first encoder that works: those of the adapter that has the pictures,
/// which then never leave it, the other adapters' in the system's order, and
/// Microsoft's own.
pub fn encoder(
    settings: Settings,
    device: Option<&Device>,
    software: bool,
    not: &[String],
) -> Result<Box<dyn Encoder>, Error> {
    start()?;
    let mut last = Error("this system has no encoder for H.264".into());
    let mut attempt = |activate: &IMFActivate, hardware, device: Option<&Device>| {
        let name = name(activate);
        if not.contains(&name) {
            return None;
        }
        match H264Encoder::open(activate, name.clone(), hardware, settings, device) {
            Ok(encoder) => Some(Box::new(encoder) as Box<dyn Encoder>),
            Err(e) => {
                last = Error(format!("{name}: {e}"));
                None
            }
        }
    };
    if !software {
        // Pictures from memory: any adapter will do, the first one first.
        let own = if device.is_none() {
            Device::new(None).ok()
        } else {
            None
        };
        let device = device.or(own.as_ref());
        let here = device.and_then(enumerate_on).unwrap_or_default();
        let names: Vec<String> = here.iter().map(name).collect();
        let there = enumerate(HARDWARE);
        let found = here
            .iter()
            .find_map(|a| attempt(a, true, device))
            .or_else(|| {
                there
                    .iter()
                    .filter(|a| !names.contains(&name(a)))
                    .find_map(|a| attempt(a, true, None))
            });
        if let Some(encoder) = found {
            return Ok(encoder);
        }
    }
    let found = enumerate(SOFTWARE)
        .iter()
        .find_map(|a| attempt(a, false, None));
    found.ok_or(last)
}

/// What an encoder that works on its own time says.
#[implement(IMFAsyncCallback)]
struct Listener {
    events: IMFMediaEventGenerator,
    tell: mpsc::Sender<i32>,
}

impl IMFAsyncCallback_Impl for Listener_Impl {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> windows::core::Result<()> {
        // The usual will do.
        Err(windows::Win32::Foundation::E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        // SAFETY: plain calls on interfaces that are alive. After the encoder
        // was shut down the first fails, which ends this.
        unsafe {
            let event = self.events.EndGetEvent(result.as_ref())?;
            let heard = self.tell.send(event.GetType()?.cast_signed()).is_ok();
            if heard {
                let this: IMFAsyncCallback = self.to_object().to_interface();
                self.events.BeginGetEvent(&this, None)?;
            }
        }
        Ok(())
    }
}

/// How pictures get to the encoder.
enum Way {
    /// On the graphics adapter all the way.
    Adapter {
        converter: Converter,
        device: Device,
        /// Pictures from memory are put here first.
        upload: Option<ID3D11Texture2D>,
        _manager: IMFDXGIDeviceManager,
    },
    /// Through memory. The adapter may still do the colors.
    Memory {
        converter: Option<(Converter, Device)>,
    },
}

struct H264Encoder {
    transform: IMFTransform,
    codec: Option<ICodecAPI>,
    /// Of one that works on its own time.
    events: Option<mpsc::Receiver<i32>>,
    /// It has asked for so many pictures.
    wanted: usize,
    name: String,
    hardware: bool,
    settings: Settings,
    way: Way,
    /// How large a buffer it needs from us, if it has none itself.
    needs: Option<u32>,
    began: Instant,
    last_time: i64,
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
            // SAFETY: a plain call on an interface that is alive.
            let _ = unsafe { shutdown.Shutdown() };
        }
    }
}

fn media_type(subtype: GUID, s: &Settings) -> Result<IMFMediaType, Error> {
    let what = failed("a media type");
    // SAFETY: plain calls on an interface that is alive, with keys and values
    // that are.
    unsafe {
        let t = MFCreateMediaType().map_err(failed("a media type"))?;
        let done = (|| {
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &raw const subtype)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(even(s.width), even(s.height)))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(s.frames_per_second, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(
                &MF_MT_INTERLACE_MODE,
                MFVideoInterlace_Progressive.0.cast_unsigned(),
            )?;
            t.SetUINT32(
                &MF_MT_YUV_MATRIX,
                MFVideoTransferMatrix_BT709.0.cast_unsigned(),
            )?;
            t.SetUINT32(
                &MF_MT_VIDEO_NOMINAL_RANGE,
                MFNominalRange_16_235.0.cast_unsigned(),
            )
        })();
        done.map_err(what)?;
        Ok(t)
    }
}

impl H264Encoder {
    fn open(
        activate: &IMFActivate,
        name: String,
        hardware: bool,
        settings: Settings,
        device: Option<&Device>,
    ) -> Result<Self, Error> {
        // SAFETY: plain calls on interfaces that are alive.
        let (transform, attributes) = unsafe {
            let transform: IMFTransform = activate
                .ActivateObject()
                .map_err(failed("starting the encoder"))?;
            let attributes = transform.GetAttributes().ok();
            (transform, attributes)
        };
        let mut works_alone = false;
        if let Some(a) = &attributes {
            // SAFETY: as above.
            works_alone = unsafe { a.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) == 1;
            if works_alone {
                set(a, &MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            let _ = set(a, &MF_LOW_LATENCY, 1);
        }
        let size = (settings.width, settings.height);
        let way = match device {
            Some(device) if hardware => Way::Adapter {
                _manager: share(&transform, device)?,
                converter: Converter::new(device, size, To::Video)?,
                device: device.clone(),
                upload: None,
            },
            _ => Way::Memory { converter: None },
        };
        let codec = transform.cast::<ICodecAPI>().ok();
        let mut encoder = Self {
            transform,
            codec,
            events: None,
            wanted: 0,
            name,
            hardware,
            settings,
            way,
            needs: None,
            began: Instant::now(),
            last_time: -1,
        };
        encoder.configure()?;
        if works_alone {
            encoder.listen()?;
        }
        // SAFETY: as above.
        unsafe {
            for message in [
                MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
                MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            ] {
                encoder
                    .transform
                    .ProcessMessage(message, 0)
                    .map_err(failed("starting the encoder"))?;
            }
        }
        Ok(encoder)
    }

    /// Sets one of the encoder's own switches. Not every encoder has each.
    fn tune(&self, key: &GUID, value: impl Into<VARIANT>) -> bool {
        let value = value.into();
        // SAFETY: a plain call with a key and a value that are alive.
        self.codec
            .as_ref()
            .is_some_and(|c| unsafe { c.SetValue(key, &raw const value) }.is_ok())
    }

    fn configure(&mut self) -> Result<(), Error> {
        let s = self.settings;
        self.tune(
            &CODECAPI_AVEncCommonRateControlMode,
            eAVEncCommonRateControlMode_CBR.0.cast_unsigned(),
        );
        self.tune(&CODECAPI_AVEncCommonMeanBitRate, s.bits_per_second);
        self.tune(&CODECAPI_AVLowLatencyMode, true);
        self.tune(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
        self.tune(&CODECAPI_AVEncMPVGOPSize, NO_KEY_FRAMES);
        if !self.hardware {
            // The processor has other things to do.
            self.tune(&CODECAPI_AVEncCommonQualityVsSpeed, 15u32);
        }
        let mut result = Err(nothing());
        for profile in [eAVEncH264VProfile_High, eAVEncH264VProfile_Main] {
            let output = media_type(MFVideoFormat_H264, &s)?;
            set(&output, &MF_MT_AVG_BITRATE, s.bits_per_second)?;
            set(&output, &MF_MT_MPEG2_PROFILE, profile.0.cast_unsigned())?;
            // SAFETY: plain calls on interfaces that are alive.
            result = unsafe { self.transform.SetOutputType(0, &output, 0) }
                .map_err(failed("the encoder's output"));
            if result.is_ok() {
                break;
            }
        }
        result?;
        let input = media_type(MFVideoFormat_NV12, &s)?;
        // SAFETY: as above.
        unsafe { self.transform.SetInputType(0, &input, 0) }
            .map_err(failed("the encoder's input"))?;
        // Some take these only now.
        self.tune(&CODECAPI_AVLowLatencyMode, true);
        self.tune(&CODECAPI_AVEncMPVGOPSize, NO_KEY_FRAMES);
        self.look_at_output()
    }

    fn look_at_output(&mut self) -> Result<(), Error> {
        // SAFETY: a plain call on an interface that is alive.
        let info = unsafe { self.transform.GetOutputStreamInfo(0) }
            .map_err(failed("the encoder's output"))?;
        let own = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let has_own = info.dwFlags & own.cast_unsigned() != 0;
        let least = self.settings.width * self.settings.height;
        self.needs = (!has_own).then(|| info.cbSize.max(least));
        Ok(())
    }

    fn listen(&mut self) -> Result<(), Error> {
        let what = "hearing from the encoder";
        let events: IMFMediaEventGenerator = self.transform.cast().map_err(failed(what))?;
        let (tell, told) = mpsc::channel();
        let listener: IMFAsyncCallback = Listener {
            events: events.clone(),
            tell,
        }
        .into();
        // SAFETY: a plain call; the encoder holds on to the listener.
        unsafe { events.BeginGetEvent(&listener, None) }.map_err(failed(what))?;
        self.events = Some(told);
        Ok(())
    }

    /// Waits until the encoder has said this.
    fn wait_for(&mut self, what: i32, until: Instant) -> Result<(), Error> {
        let Some(events) = &self.events else {
            return Ok(());
        };
        loop {
            if what == METransformNeedInput.0 && self.wanted > 0 {
                self.wanted -= 1;
                return Ok(());
            }
            let left = until.saturating_duration_since(Instant::now());
            match events.recv_timeout(left) {
                Ok(event) if event == METransformNeedInput.0 => self.wanted += 1,
                Ok(event) if event == what => return Ok(()),
                Ok(_) => {}
                Err(_) => return Err(Error("the encoder does not answer".into())),
            }
        }
    }

    fn sample(&mut self, picture: &Picture) -> Result<IMFSample, Error> {
        let buffer = match &mut self.way {
            Way::Adapter {
                converter,
                device,
                upload,
                ..
            } => {
                let from = match &picture.pixels {
                    Pixels::Texture(t) if t.device == *device => t.texture.clone(),
                    pixels => {
                        let bitmap = pixels.to_memory().map_err(|e| Error(e.to_string()))?;
                        let texture = match upload.take() {
                            Some(texture) => device.write(&texture, &bitmap).map(|()| texture),
                            None => device.upload(&bitmap),
                        }
                        .map_err(|e| Error(e.to_string()))?;
                        upload.insert(texture).clone()
                    }
                };
                surface(converter.convert(&from, 0)?)?
            }
            Way::Memory { converter } => {
                let (w, h) = (even(self.settings.width), even(self.settings.height));
                match &picture.pixels {
                    Pixels::Texture(t) => {
                        // The adapter does the colors, and hands over less.
                        if converter.as_ref().is_none_or(|(_, d)| *d != t.device) {
                            let size = (self.settings.width, self.settings.height);
                            let made = Converter::new(&t.device, size, To::Video);
                            *converter = made.ok().map(|c| (c, t.device.clone()));
                        }
                        let converted = match converter {
                            Some((c, device)) => {
                                let nv12 = c.convert(&t.texture, 0)?;
                                memory(w, h, |to| {
                                    device.read_nv12(nv12, to).map_err(|e| Error(e.to_string()))
                                })
                            }
                            None => Err(nothing()),
                        };
                        converted.or_else(|_| from_memory(picture, w, h))?
                    }
                    Pixels::Memory(_) => from_memory(picture, w, h)?,
                }
            }
        };
        // Its times only go up, and say when pictures were made: that is how
        // the encoder knows how many there are.
        let time = i64::try_from(self.began.elapsed().as_nanos() / 100).unwrap_or(0);
        self.last_time = time.max(self.last_time + 1);
        let duration = 10_000_000 / i64::from(self.settings.frames_per_second.max(1));
        // SAFETY: plain calls on interfaces that are alive.
        unsafe {
            let sample = MFCreateSample().map_err(failed("a sample"))?;
            sample.AddBuffer(&buffer).map_err(failed("a sample"))?;
            sample
                .SetSampleTime(self.last_time)
                .map_err(failed("a sample"))?;
            sample
                .SetSampleDuration(duration)
                .map_err(failed("a sample"))?;
            Ok(sample)
        }
    }

    /// What the encoder made, if it has anything.
    fn output(&mut self) -> Result<Option<Vec<u8>>, Error> {
        for _ in 0..4 {
            let sample = match self.needs {
                None => None,
                // SAFETY: plain calls on interfaces that are alive.
                Some(size) => Some(unsafe {
                    let sample = MFCreateSample().map_err(failed("a sample"))?;
                    let buffer = MFCreateMemoryBuffer(size).map_err(failed("a buffer"))?;
                    sample.AddBuffer(&buffer).map_err(failed("a sample"))?;
                    sample
                }),
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..MFT_OUTPUT_DATA_BUFFER::default()
            }];
            let mut status = 0;
            // SAFETY: one live buffer, as is said, whose two interfaces are
            // given back here, whoever put them there.
            let (done, sample) = unsafe {
                let done = self
                    .transform
                    .ProcessOutput(0, &mut buffers, &raw mut status);
                let [buffer] = &mut buffers;
                ManuallyDrop::drop(&mut buffer.pEvents);
                (done, ManuallyDrop::take(&mut buffer.pSample))
            };
            match done {
                Ok(()) => {
                    let sample = sample.ok_or_else(nothing)?;
                    return bytes(&sample).map(Some);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // SAFETY: as above.
                    unsafe {
                        let t = self
                            .transform
                            .GetOutputAvailableType(0, 0)
                            .map_err(failed("the encoder's output"))?;
                        self.transform
                            .SetOutputType(0, &t, 0)
                            .map_err(failed("the encoder's output"))?;
                    }
                    self.look_at_output()?;
                    if self.events.is_some() {
                        return Ok(None);
                    }
                }
                Err(e)
                    if e.code()
                        == windows::Win32::Media::MediaFoundation::MF_E_TRANSFORM_NEED_MORE_INPUT =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(failed("encoding")(e)),
            }
        }
        Err(Error("the encoder keeps changing its mind".into()))
    }

    /// What a decoder must know first, as some encoders say it only beside
    /// their output.
    fn header(&self) -> Option<Vec<u8>> {
        let mut size = 0;
        // SAFETY: plain calls on interfaces that are alive; the buffer is as
        // large as was asked for.
        unsafe {
            let t = self.transform.GetOutputCurrentType(0).ok()?;
            let length = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
            let mut header = vec![0; length as usize];
            t.GetBlob(
                &MF_MT_MPEG_SEQUENCE_HEADER,
                &mut header,
                Some(&raw mut size),
            )
            .ok()?;
            Some(header)
        }
    }
}

fn surface(texture: &ID3D11Texture2D) -> Result<IMFMediaBuffer, Error> {
    // SAFETY: plain calls on interfaces that are alive.
    unsafe {
        let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)
            .map_err(failed("a surface"))?;
        // Some encoders look at how much there is.
        if let Ok(length) = buffer.GetMaxLength() {
            let _ = buffer.SetCurrentLength(length);
        }
        Ok(buffer)
    }
}

/// A buffer of memory for an NV12 picture, filled by `fill`.
fn memory(
    width: u32,
    height: u32,
    fill: impl FnOnce(&mut [u8]) -> Result<(), Error>,
) -> Result<IMFMediaBuffer, Error> {
    let size = nv12_size(width as usize, height);
    let length = u32::try_from(size).unwrap_or(u32::MAX);
    let mut start = std::ptr::null_mut();
    // SAFETY: the buffer has `size` bytes, which nobody else uses between
    // locking and unlocking it.
    unsafe {
        let buffer = MFCreateMemoryBuffer(length).map_err(failed("a buffer"))?;
        buffer
            .Lock(&raw mut start, None, None)
            .map_err(failed("a buffer"))?;
        let filled = fill(std::slice::from_raw_parts_mut(start, size));
        buffer.Unlock().map_err(failed("a buffer"))?;
        filled?;
        buffer
            .SetCurrentLength(length)
            .map_err(failed("a buffer"))?;
        Ok(buffer)
    }
}

fn from_memory(picture: &Picture, w: u32, h: u32) -> Result<IMFMediaBuffer, Error> {
    let bitmap = picture
        .pixels
        .to_memory()
        .map_err(|e| Error(e.to_string()))?;
    memory(w, h, |to| {
        to_nv12(&bitmap, to);
        Ok(())
    })
}

/// Copies what a sample holds.
pub fn bytes(sample: &IMFSample) -> Result<Vec<u8>, Error> {
    let (mut start, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: the buffer has `length` bytes, which stay as they are between
    // locking and unlocking it.
    unsafe {
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(failed("a sample"))?;
        buffer
            .Lock(&raw mut start, None, Some(&raw mut length))
            .map_err(failed("a sample"))?;
        let bytes = std::slice::from_raw_parts(start, length as usize).to_vec();
        buffer.Unlock().map_err(failed("a sample"))?;
        Ok(bytes)
    }
}

/// The kinds of units an H.264 stream begins with, up to the first that is
/// part of a picture.
fn units(data: &[u8]) -> Vec<u8> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(i) = data[at..].windows(3).position(|w| w == [0, 0, 1]) {
        at += i + 3;
        let Some(first) = data.get(at) else { break };
        let kind = first & 0x1f;
        found.push(kind);
        if (1..=5).contains(&kind) {
            break;
        }
    }
    found
}

impl Encoder for H264Encoder {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn hardware(&self) -> bool {
        self.hardware
    }

    fn set_rate(&mut self, bits_per_second: u32, _: u32) {
        // How often pictures come they say themselves, with their times.
        self.settings.bits_per_second = bits_per_second;
        self.tune(&CODECAPI_AVEncCommonMeanBitRate, bits_per_second);
    }

    fn encode(&mut self, picture: &Picture, key: bool) -> Result<Packet, Error> {
        let until = Instant::now() + PATIENCE;
        if key {
            self.tune(&CODECAPI_AVEncVideoForceKeyFrame, 1u32);
        }
        let sample = self.sample(picture)?;
        self.wait_for(METransformNeedInput.0, until)?;
        // SAFETY: a plain call on interfaces that are alive.
        match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            Err(e) if e.code() == MF_E_NOTACCEPTING => {
                return Err(Error("the encoder holds pictures back".into()));
            }
            done => done.map_err(failed("encoding"))?,
        }
        let mut data = loop {
            self.wait_for(METransformHaveOutput.0, until)?;
            match self.output()? {
                Some(data) => break data,
                None if self.events.is_some() => {}
                None => return Err(Error("the encoder holds pictures back".into())),
            }
        };
        let units = units(&data);
        let key = units.contains(&5);
        if key && !units.contains(&7) {
            let mut whole = self.header().ok_or_else(nothing)?;
            whole.append(&mut data);
            data = whole;
        }
        Ok(Packet { data, key })
    }
}

#[cfg(test)]
mod tests {
    use super::units;

    #[test]
    fn units_are_found() {
        let key = [
            0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 0, 0, 1, 0x41,
        ];
        assert_eq!(units(&key), [7, 8, 5]);
        assert_eq!(units(&[0, 0, 0, 1, 0x41, 1]), [1]);
        assert!(units(&[0, 0, 1]).is_empty() && units(&[]).is_empty());
    }
}
