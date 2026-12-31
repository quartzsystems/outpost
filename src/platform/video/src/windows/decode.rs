// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Decoding, by the graphics adapter where it can.

use std::{mem::ManuallyDrop, sync::Arc};

use capture::{Device, Pixels, Texture};
use windows::{
    Win32::{
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::{
            CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFActivate, IMFDXGIBuffer,
            IMFDXGIDeviceManager, IMFMediaBuffer, IMFSample, IMFTransform, MF_E_NOTACCEPTING,
            MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
            MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
            MF_SA_D3D11_AWARE, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
            MFMediaType_Video, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG,
            MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
            MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFTEnumEx,
            MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
        },
        System::Variant::VARIANT,
    },
    core::Interface,
};

use super::{
    H264, NV12,
    convert::{Converter, To},
    failed, name, nothing, pair, set, share, start, take,
};
use crate::{
    Decoder, Error,
    color::{even, from_nv12},
};

/// The first decoder that works, with this graphics adapter if there is one.
pub fn decoder(
    width: u32,
    height: u32,
    device: Option<&Device>,
) -> Result<Box<dyn Decoder>, Error> {
    start()?;
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    // SAFETY: all pointers are to live variables; the list is taken over at
    // once and only once.
    let found = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
            Some(&H264),
            Some(&NV12),
            &raw mut list,
            &raw mut count,
        )
        .map_err(failed("decoders"))?;
        take(list, count)
    };
    let mut last = Error("this system has no decoder for H.264".into());
    for device in [device, None] {
        for activate in &found {
            match H264Decoder::open(activate, width, height, device) {
                Ok(decoder) => return Ok(Box::new(decoder)),
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}

struct H264Decoder {
    transform: IMFTransform,
    name: String,
    width: u32,
    height: u32,
    /// The adapter that decodes, and what makes its pictures ones to show.
    adapter: Option<(Device, IMFDXGIDeviceManager, Converter)>,
    /// How large a buffer it needs from us, if it has none itself.
    needs: Option<u32>,
    time: i64,
}

impl H264Decoder {
    fn open(
        activate: &IMFActivate,
        width: u32,
        height: u32,
        device: Option<&Device>,
    ) -> Result<Self, Error> {
        let what = "the decoder";
        // SAFETY: plain calls on interfaces that are alive.
        let (transform, attributes) = unsafe {
            let transform: IMFTransform = activate.ActivateObject().map_err(failed(what))?;
            let attributes = transform.GetAttributes().ok();
            (transform, attributes)
        };
        // Pictures are to come out as soon as they are in.
        if let Some(a) = &attributes {
            let _ = set(a, &MF_LOW_LATENCY, 1);
        }
        if let Ok(codec) = transform.cast::<ICodecAPI>() {
            let on = VARIANT::from(true);
            // SAFETY: a plain call with a key and a value that are alive.
            let _ = unsafe { codec.SetValue(&CODECAPI_AVLowLatencyMode, &raw const on) };
        }
        let adapter = match device {
            None => None,
            Some(device) => {
                let aware = attributes.as_ref().is_some_and(|a| {
                    // SAFETY: a plain call on an interface that is alive.
                    unsafe { a.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) == 1
                });
                if !aware {
                    return Err(Error("it does not use the graphics adapter".into()));
                }
                // Not every adapter can: those of virtual machines often have
                // no video processor. Better known now than at a picture.
                let converter = Converter::new(device, (width, height), To::Screen)?;
                Some((device.clone(), share(&transform, device)?, converter))
            }
        };
        let mut decoder = Self {
            transform,
            name: name(activate),
            width,
            height,
            adapter,
            needs: None,
            time: 0,
        };
        // SAFETY: plain calls on interfaces that are alive.
        unsafe {
            let input = MFCreateMediaType().map_err(failed(what))?;
            input
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .and_then(|()| input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264))
                .and_then(|()| input.SetUINT64(&MF_MT_FRAME_SIZE, pair(even(width), even(height))))
                .map_err(failed(what))?;
            set(
                &input,
                &MF_MT_INTERLACE_MODE,
                MFVideoInterlace_Progressive.0.cast_unsigned(),
            )?;
            decoder
                .transform
                .SetInputType(0, &input, 0)
                .map_err(failed(what))?;
            decoder.choose_output()?;
            for message in [
                MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
                MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            ] {
                decoder
                    .transform
                    .ProcessMessage(message, 0)
                    .map_err(failed(what))?;
            }
        }
        Ok(decoder)
    }

    /// NV12, in whatever size the stream has.
    fn choose_output(&mut self) -> Result<(), Error> {
        let what = "the decoder's output";
        for index in 0.. {
            // SAFETY: plain calls on interfaces that are alive; an error at
            // the end of the list is what ends the loop.
            unsafe {
                let t = self
                    .transform
                    .GetOutputAvailableType(0, index)
                    .map_err(failed(what))?;
                if t.GetGUID(&MF_MT_SUBTYPE) != Ok(MFVideoFormat_NV12) {
                    continue;
                }
                self.transform
                    .SetOutputType(0, &t, 0)
                    .map_err(failed(what))?;
                let info = self
                    .transform
                    .GetOutputStreamInfo(0)
                    .map_err(failed(what))?;
                let own =
                    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
                let has_own = info.dwFlags & own.cast_unsigned() != 0;
                self.needs = (!has_own).then_some(info.cbSize);
                return Ok(());
            }
        }
        Err(nothing())
    }

    fn output(&mut self) -> Result<Option<IMFSample>, Error> {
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
                Ok(()) => return Ok(sample),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.choose_output()?,
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) => return Err(failed("decoding")(e)),
            }
        }
        Err(Error("the decoder keeps changing its mind".into()))
    }

    fn pixels(&mut self, sample: &IMFSample) -> Result<Pixels, Error> {
        // SAFETY: a plain call on an interface that is alive.
        let buffer = unsafe { sample.GetBufferByIndex(0) }.map_err(failed("a picture"))?;
        if let (Some((device, _, converter)), Ok(surface)) =
            (&mut self.adapter, buffer.cast::<IMFDXGIBuffer>())
        {
            let mut texture: Option<ID3D11Texture2D> = None;
            // SAFETY: the out-pointer is to a live variable that takes what
            // is asked for by its id.
            let slice = unsafe {
                surface
                    .GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())
                    .map_err(failed("a picture"))?;
                surface.GetSubresourceIndex().map_err(failed("a picture"))?
            };
            let texture = texture.ok_or_else(nothing)?;
            return Ok(Pixels::Texture(Texture {
                texture: converter.convert(&texture, slice)?.clone(),
                device: device.clone(),
                held: converter.hold(),
            }));
        }
        self.copied(&buffer)
    }

    fn copied(&self, buffer: &IMFMediaBuffer) -> Result<Pixels, Error> {
        // SAFETY: a plain call on an interface that is alive.
        let size = unsafe {
            self.transform
                .GetOutputCurrentType(0)
                .and_then(|t| t.GetUINT64(&MF_MT_FRAME_SIZE))
        }
        .map_err(failed("a picture"))?;
        // As the decoder has it: larger than what counts.
        let (w, h) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
        if w < self.width as usize || h < self.height as usize {
            return Err(Error("the picture is smaller than it should be".into()));
        }
        let read = |bytes: &[u8], row| {
            Pixels::Memory(Arc::new(from_nv12(
                [bytes, &bytes[row * h..]],
                [row; 2],
                self.width,
                self.height,
            )))
        };
        if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
            let (mut start, mut pitch) = (std::ptr::null_mut(), 0);
            // SAFETY: the buffer has one and a half times `h` rows, `pitch`
            // bytes apart, which stay as they are until it is unlocked.
            unsafe {
                flat.Lock2D(&raw mut start, &raw mut pitch)
                    .map_err(failed("a picture"))?;
                let row = pitch.unsigned_abs() as usize;
                let pixels = read(std::slice::from_raw_parts(start, row * h * 3 / 2), row);
                flat.Unlock2D().map_err(failed("a picture"))?;
                return Ok(pixels);
            }
        }
        let (mut start, mut length) = (std::ptr::null_mut(), 0);
        // SAFETY: the buffer has `length` bytes, which stay as they are until
        // it is unlocked.
        unsafe {
            buffer
                .Lock(&raw mut start, None, Some(&raw mut length))
                .map_err(failed("a picture"))?;
            let bytes = std::slice::from_raw_parts(start, length as usize);
            let pixels = (bytes.len() >= w * h * 3 / 2).then(|| read(bytes, w));
            buffer.Unlock().map_err(failed("a picture"))?;
            pixels.ok_or_else(|| Error("the picture is cut off".into()))
        }
    }
}

impl Decoder for H264Decoder {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn hardware(&self) -> bool {
        self.adapter.is_some()
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        let length = u32::try_from(data.len()).map_err(|_| nothing())?;
        let mut start = std::ptr::null_mut();
        self.time += 1;
        // SAFETY: the buffer has room for `length` bytes, which nobody else
        // uses between locking and unlocking it.
        let sample = unsafe {
            let what = "a sample";
            let buffer = MFCreateMemoryBuffer(length).map_err(failed(what))?;
            buffer
                .Lock(&raw mut start, None, None)
                .map_err(failed(what))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), start, data.len());
            buffer.Unlock().map_err(failed(what))?;
            buffer.SetCurrentLength(length).map_err(failed(what))?;
            let sample = MFCreateSample().map_err(failed(what))?;
            sample.AddBuffer(&buffer).map_err(failed(what))?;
            sample.SetSampleTime(self.time).map_err(failed(what))?;
            sample
        };
        let mut newest = None;
        // SAFETY: a plain call on interfaces that are alive.
        let mut taken = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        if matches!(&taken, Err(e) if e.code() == MF_E_NOTACCEPTING) {
            newest = self.output()?;
            // SAFETY: as above.
            taken = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        }
        taken.map_err(failed("decoding"))?;
        while let Some(sample) = self.output()? {
            newest = Some(sample);
        }
        newest.map(|s| self.pixels(&s)).transpose()
    }
}
