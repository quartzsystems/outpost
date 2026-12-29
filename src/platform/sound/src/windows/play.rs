// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Playing on the default output, whichever that is by now.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
        IAudioRenderClient,
    },
    System::Threading::{
        CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        WaitForSingleObject,
    },
};

use super::{Com, Outputs, client, failed, format};
use crate::{CHANNELS, Error, Queue, RATE, now_us};

/// No more than this is given to Windows ahead, in 100 ns.
const BUFFER: i64 = 200_000;
const AGAIN: Duration = Duration::from_millis(500);
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// An output that asks for nothing for so long is gone.
const PATIENCE_MS: u32 = 500;

/// Plays what is in a queue, for as long as it is there.
pub struct Player {
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Fails if there is no output now. One that goes later is waited for.
    pub fn open(queue: Arc<Mutex<Queue>>) -> Result<Self, Error> {
        let over = Arc::new(AtomicBool::new(false));
        let (say, said) = mpsc::channel();
        let ends = over.clone();
        let thread = thread::spawn(move || run(&queue, &ends, &say));
        let mut this = Self {
            over,
            thread: Some(thread),
        };
        match said.recv() {
            Ok(Ok(())) => Ok(this),
            Ok(Err(e)) => {
                this.end();
                Err(e)
            }
            Err(e) => Err(Error(e.to_string())),
        }
    }

    fn end(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.end();
    }
}

fn run(queue: &Mutex<Queue>, over: &AtomicBool, say: &mpsc::Sender<Result<(), Error>>) {
    let _com = Com::enter();
    // SAFETY: this thread's own handle, which needs no closing.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    while !over.load(Ordering::Relaxed) {
        // Only the first time somebody waits for it.
        let done = Output::open().and_then(|output| {
            let _ = say.send(Ok(()));
            output.play(queue, over)
        });
        if let Err(e) = done {
            let _ = say.send(Err(e));
            thread::sleep(AGAIN);
        }
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: ours, and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Output {
    render: IAudioRenderClient,
    client: IAudioClient,
    /// Set whenever there is room.
    room: Event,
    frames: u32,
    /// From the buffer to the ear, as far as Windows says, in microseconds.
    latency_us: i64,
    outputs: Outputs,
    id: String,
}

impl Output {
    fn open() -> Result<Self, Error> {
        let outputs = Outputs::new()?;
        let (device, id) = outputs.default()?;
        let client = client(&device)?;
        let what = failed("playing sound");
        // SAFETY: live interfaces; the format is a live structure that is read
        // during the call; the event stays for as long as the client.
        unsafe {
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER,
                    0,
                    &format(),
                    None,
                )
                .map_err(&what)?;
            let room = Event(CreateEventW(None, false, false, None).map_err(&what)?);
            client.SetEventHandle(room.0).map_err(&what)?;
            let frames = client.GetBufferSize().map_err(&what)?;
            let latency_us = client.GetStreamLatency().map_or(0, |l| l / 10);
            let render = client.GetService().map_err(&what)?;
            Ok(Self {
                render,
                client,
                room,
                frames,
                latency_us,
                outputs,
                id,
            })
        }
    }

    /// Until it is over, or the output is gone.
    fn play(&self, queue: &Mutex<Queue>, over: &AtomicBool) -> Result<(), Error> {
        let what = failed("playing sound");
        self.fill(queue)?;
        // SAFETY: a live interface.
        unsafe { self.client.Start() }.map_err(&what)?;
        let mut checked = Instant::now();
        while !over.load(Ordering::Relaxed) {
            // SAFETY: a live event of ours.
            if unsafe { WaitForSingleObject(self.room.0, PATIENCE_MS) } != WAIT_OBJECT_0 {
                return Err(Error("the sound output has stopped".into()));
            }
            self.fill(queue)?;
            if checked.elapsed() > CHECK_EVERY {
                checked = Instant::now();
                if self.outputs.default()?.1 != self.id {
                    return Err(Error("another sound output is used now".into()));
                }
            }
        }
        Ok(())
    }

    fn fill(&self, queue: &Mutex<Queue>) -> Result<(), Error> {
        let what = failed("playing sound");
        // SAFETY: live interfaces. The buffer has room for as many frames as
        // were asked for, in our format, until it is given back.
        unsafe {
            let waiting = self.client.GetCurrentPadding().map_err(&what)?;
            let free = self.frames.saturating_sub(waiting);
            if free == 0 {
                return Ok(());
            }
            let to = self.render.GetBuffer(free).map_err(&what)?;
            let to = std::slice::from_raw_parts_mut(to.cast::<i16>(), free as usize * CHANNELS);
            let ahead = i64::from(waiting) * 1_000_000 / i64::from(RATE) + self.latency_us;
            queue
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pull(to, now_us(), ahead);
            self.render.ReleaseBuffer(free, 0).map_err(&what)
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: a live interface.
        let _ = unsafe { self.client.Stop() };
    }
}
