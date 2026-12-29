// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The helper: it shows the viewer the screen, and does what the viewer's
//! mouse and keyboard do.
//!
//! One thread reads what the service says and acts on input at once, one
//! decides which displays are shown, each of them has one that captures and
//! encodes, and one writes, small things before pictures. When the service is
//! gone, so is the helper, and nothing it did stays behind.

use std::{
    io::{Read, Write},
    process::ExitCode,
    sync::{Arc, mpsc},
    thread,
};

use input::{Act, Button, Hands};
use session::timing::now_us;
use wire::remote::{
    InputDone, InputTag, Notice, ViewerMessage, pointer_button, viewer_message::Body,
};

use crate::{
    kit::Kit,
    outgoing::Outgoing,
    pipe,
    show::{Director, Order, Origins},
};

/// `outpost-remote-agent helper SENT DROPPED`, as the service starts it.
pub fn main(arguments: &[String]) -> ExitCode {
    let number = |i: usize| arguments.get(i).and_then(|a| a.parse().ok()).unwrap_or(0);
    #[cfg(windows)]
    {
        let kit = Arc::new(crate::console::Screen::new());
        run(
            kit,
            std::io::stdin(),
            std::io::stdout(),
            number(0),
            number(1),
        );
        ExitCode::SUCCESS
    }
    #[cfg(not(windows))]
    {
        let _: (u64, u64) = (number(0), number(1));
        eprintln!("this system's screen cannot be shown yet");
        ExitCode::FAILURE
    }
}

/// Works until `from` ends.
pub fn run(
    kit: Arc<dyn Kit>,
    mut from: impl Read,
    to: impl Write + Send + 'static,
    sent: u64,
    dropped: u64,
) {
    let out = Arc::new(Outgoing::new(sent, dropped));
    let writer = {
        let out = out.clone();
        thread::spawn(move || out.write_to(to))
    };
    let (order, orders) = mpsc::channel();
    let origins = Arc::new(Origins::default());
    let director = {
        let (kit, out) = (kit.clone(), out.clone());
        let director = Director::new(kit, out, origins.clone(), order.clone());
        thread::spawn(move || director.run(&orders))
    };
    let mut hands = Hands::new(kit.input());
    let mut trouble: Option<String> = None;
    while let Ok(message) = pipe::read::<ViewerMessage>(&mut from) {
        let received_us = now_us();
        let told = match message.body {
            None => {
                hands.release();
                Some(Order::Pause)
            }
            Some(Body::StartStream(s)) => Some(Order::Start(s)),
            Some(Body::KeyFrameWanted(k)) => Some(Order::KeyFrame(k.display)),
            Some(Body::FrameSeen(f)) => {
                out.seen(f.number, received_us);
                None
            }
            Some(Body::ReleaseAll(_)) => {
                hands.release();
                None
            }
            Some(body) => {
                for (act, tag) in acts(&body, &origins) {
                    // Said once, not for every key.
                    match hands.act(act) {
                        Ok(()) => trouble = None,
                        Err(e) if trouble.as_ref() != Some(&e.0) => {
                            out.now(Notice {
                                text: format!("Input does not work: {e}."),
                            });
                            trouble = Some(e.0);
                        }
                        Err(_) => {}
                    }
                    if let Some(tag) = tag {
                        out.now(InputDone {
                            number: tag.number,
                            received_us,
                            done_us: now_us(),
                        });
                    }
                }
                None
            }
        };
        if let Some(told) = told
            && order.send(told).is_err()
        {
            break;
        }
    }
    drop(hands);
    let _ = order.send(Order::End);
    let _ = director.join();
    out.end();
    let _ = writer.join();
}

/// What a message about input has the hands do; the last act has its tag.
fn acts(body: &Body, origins: &Origins) -> Vec<(Act, Option<InputTag>)> {
    let to = |display, x, y| {
        let place = origins.place(display, x, y);
        place.map(|(x, y)| Act::Move { x, y })
    };
    match body {
        Body::PointerMoved(p) => {
            let moved = to(p.display, p.x, p.y);
            moved.map(|act| (act, p.tag)).into_iter().collect()
        }
        Body::PointerButton(p) => {
            let button = match p.button() {
                pointer_button::Button::Left => Button::Left,
                pointer_button::Button::Right => Button::Right,
                pointer_button::Button::Middle => Button::Middle,
                pointer_button::Button::Back => Button::Back,
                pointer_button::Button::Forward => Button::Forward,
                pointer_button::Button::Unspecified => return Vec::new(),
            };
            let act = Act::Button {
                button,
                down: p.down,
            };
            // One let go of is let go of wherever it is.
            let moved = to(p.display, p.x, p.y).map(|act| (act, None));
            if moved.is_none() && p.down {
                return Vec::new();
            }
            moved.into_iter().chain([(act, p.tag)]).collect()
        }
        Body::PointerWheel(w) => vec![(
            Act::Wheel {
                vertical: w.vertical,
                horizontal: w.horizontal,
            },
            w.tag,
        )],
        Body::KeyChanged(k) => match u16::try_from(k.scan_code) {
            Ok(code) if code > 0 => vec![(
                Act::Key {
                    code,
                    extended: k.extended,
                    down: k.down,
                },
                k.tag,
            )],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}
