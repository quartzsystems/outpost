// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Reading H.264 without any help of the system's: Cisco's OpenH264, built
//! into the program. Only its decoder: nothing here is written with it.

use std::sync::Arc;

use capture::Pixels;
use openh264::{OpenH264API, decoder::DecoderConfig, formats::YUVSource};

use crate::{Decoder, Error, color, units::Flat};

pub struct Software {
    decoder: openh264::decoder::Decoder,
    order: Flat,
    /// Of the stream, which may be less than the video has.
    width: u32,
    height: u32,
}

impl Software {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        let api = OpenH264API::from_source();
        openh264::decoder::Decoder::with_api_config(api, DecoderConfig::new())
            .map(|decoder| Self {
                decoder,
                order: Flat::default(),
                width,
                height,
            })
            .map_err(|e| Error(format!("decoding H.264: {e}")))
    }
}

impl Decoder for Software {
    fn name(&self) -> String {
        "OpenH264".into()
    }

    fn hardware(&self) -> bool {
        false
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        let decoded = self
            .decoder
            .decode(&self.order.read(data))
            .map_err(|e| Error(format!("decoding H.264: {e}")))?;
        let Some(decoded) = decoded else {
            return Ok(None);
        };
        let (width, height) = decoded.dimensions();
        if width < self.width as usize || height < self.height as usize {
            return Err(Error("a picture of another size".into()));
        }
        let planes = [decoded.y(), decoded.u(), decoded.v()];
        let (light, u, v) = decoded.strides();
        let bitmap = color::from_i420(planes, [light, u, v], self.width, self.height);
        Ok(Some(Pixels::Memory(Arc::new(bitmap))))
    }
}
