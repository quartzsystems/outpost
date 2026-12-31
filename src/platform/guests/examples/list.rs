// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Prints the virtual machines on this device, and how long it took to look:
//! `cargo run -p guests --example list`, with an administrator's rights. With
//! `watch` it goes on for a minute and says what changes.

#![allow(clippy::print_stdout)]

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

fn main() -> Result<(), String> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let mut guests = guests::Guests::default();
    let begun = Instant::now();
    let list = guests.look(true)?;
    println!("{:?}: {list:#?}", facts::hypervisor());
    println!("the whole list took {:?}", begun.elapsed());
    let begun = Instant::now();
    for _ in 0..10 {
        guests.look(false)?;
    }
    println!("ten looks for changes took {:?}", begun.elapsed());
    if std::env::args().nth(1).as_deref() == Some("watch") {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(60) {
            sleep(Duration::from_secs(2));
            for guest in guests.look(false)?.unwrap_or_default() {
                let (at, state) = (begun.elapsed().as_secs(), guest.state());
                println!("after {at} s: {} is {state:?}", guest.name);
            }
        }
    }
    Ok(())
}
