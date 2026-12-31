// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Outpost's viewer: a window that shows a device and passes on what is typed
//! and pointed at there.

// No terminal opens beside it.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod args;
mod choice;
mod decode;
mod draw;
mod hearing;
mod home;
mod kept;
mod keys;
mod pane;
mod place;
mod prints;
mod ready;
mod sharing;
mod shots;
mod transfers;
mod typing;
mod ui;

use std::{
    fs::File,
    io::{BufWriter, Write},
    process::{Child, Command, ExitCode},
    time::Duration,
};

use app::{App, NARROWEST, Plan};
use args::What;
use client::{headless, link::Link, stats::Record};
use winit::event_loop::{DeviceEvents, EventLoop};
use wire::remote::StartStream;

/// How long the headless viewer looks, unless it is told.
const LOOK_FOR: Duration = Duration::from_secs(60);

fn say(text: &str) {
    // There may be no terminal to say it to.
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments == ["--version"] {
        say(release::VERSION);
        return ExitCode::SUCCESS;
    }
    #[cfg(windows)]
    window::use_terminal();
    begin_log();
    if let Ok(program) = std::env::current_exe() {
        home::tidy(&program);
    }
    // Those that come later go to whichever viewer runs.
    #[cfg(target_os = "macos")]
    home::open_links();
    let done = match args::parse(&arguments) {
        Ok(What::Help) => {
            say(args::HELP);
            Ok(ExitCode::SUCCESS)
        }
        Ok(What::Ready) => has_libraries().and_then(|()| ready::show(home::settle())),
        Ok(What::Session(link, options)) => session(&link, options, &arguments),
        // A link that is none was clicked, not typed: that needs a window.
        Err(reason) if arguments.first().is_some_and(|a| a == "--link") => {
            has_libraries().and_then(|()| ready::show(Err(reason)))
        }
        Err(reason) => Err(reason),
    };
    done.unwrap_or_else(|reason| {
        let _ = writeln!(std::io::stderr(), "{reason}");
        ExitCode::FAILURE
    })
}

/// `OUTPOST_LOG` says how much is written down, and `OUTPOST_LOG_FILE` where to:
/// a viewer that a link has opened has no terminal.
fn begin_log() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("OUTPOST_LOG");
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter.unwrap_or_else(|_| "error".into()))
        .with_ansi(false);
    let file = std::env::var_os("OUTPOST_LOG_FILE");
    let file = file.and_then(|path| File::options().create(true).append(true).open(path).ok());
    match file {
        Some(file) => log.with_writer(std::sync::Mutex::new(file)).init(),
        None => log.with_writer(std::io::stderr).init(),
    }
}

/// Desktops have these libraries. A computer without one gets to know which,
/// where the window's own code would only end.
fn has_libraries() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let missing = if xkbcommon_dl::xkbcommon_option().is_none() {
            "libxkbcommon"
        } else if !on_wayland && xkbcommon_dl::x11::xkbcommon_x11_option().is_none() {
            "libxkbcommon-x11"
        } else {
            return Ok(());
        };
        Err(format!(
            "There can be no window: this computer lacks the library {missing}. \
             Your distribution has it as a package."
        ))
    }
    #[cfg(not(target_os = "linux"))]
    Ok(())
}

fn session(link: &Link, options: args::Options, arguments: &[String]) -> Result<ExitCode, String> {
    let (width, height) = options.pattern.unwrap_or_default();
    if options.pattern.is_some() && (width < NARROWEST || height < 120) {
        return Err(format!("The pattern needs {NARROWEST}x120 at least."));
    }
    let theirs = client::Options {
        server_url: link.server_url(),
        ticket: link.ticket.clone(),
        version: release::VERSION.into(),
        start: StartStream {
            software: options.software,
            codecs: decode::codecs(options.no_h264),
            pattern: options.pattern.is_some(),
            pattern_width: width,
            pattern_height: height,
            all: true,
            ..StartStream::default()
        },
        state: home::state(),
    };
    let record = options
        .record
        .as_ref()
        .map(|path| {
            File::create(path)
                .and_then(|f| Record::new(BufWriter::new(f)))
                .map_err(|e| format!("{} cannot be written: {e}.", path.display()))
        })
        .transpose()?;
    if options.headless
        && let Some(file) = options.drop.clone()
    {
        let limit = options.seconds.map_or(LOOK_FOR, Duration::from_secs);
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        let came = runtime.block_on(headless::drop_on_middle(theirs, file, limit));
        say(&format!("Dropped onto {came}"));
        return Ok(ExitCode::SUCCESS);
    }
    if options.headless {
        return look(theirs, &options, record, arguments);
    }
    has_libraries()?;
    let wants_report = record.is_some();
    let event_loop = EventLoop::with_user_event()
        .build()
        .map_err(|e| format!("There can be no window: {e}."))?;
    // Otherwise it asks Windows for raw input, and then Windows does not ask our
    // hook about any key while one of our windows is in front: nothing that is
    // typed would reach the device.
    event_loop.listen_device_events(DeviceEvents::Never);
    let plan = Plan {
        options: theirs,
        record,
        statistics: options.statistics,
        full_screen: options.full_screen,
        pop_out: options.pop_out,
        drop: options.drop.clone(),
        until: options
            .seconds
            .map(|s| std::time::Instant::now() + Duration::from_secs(s)),
        link: arguments.to_vec(),
    };
    let mut app = App::new(plan, event_loop.create_proxy());
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("The window failed: {e}."))?;
    if app.start_again {
        // The ticket was not used yet, and the new viewer presents it.
        app.forget();
        start_again(app.link())?;
        return Ok(ExitCode::SUCCESS);
    }
    app.finish();
    if let Some(trouble) = app.trouble.take() {
        return ready::show(Err(trouble));
    }
    if wants_report {
        say(&app.report.to_string());
    }
    Ok(ExitCode::SUCCESS)
}

/// The viewer that has taken this one's place, with the same arguments.
fn start_again(arguments: &[String]) -> Result<Child, String> {
    std::env::current_exe()
        .and_then(|program| Command::new(program).args(arguments).spawn())
        .map_err(|e| format!("The new viewer does not start: {e}."))
}

/// Without a window: every picture of the pattern is checked. Nobody is there
/// to be asked, so a newer viewer takes over at once.
fn look(
    session: client::Options,
    options: &args::Options,
    record: Option<Record<BufWriter<File>>>,
    arguments: &[String],
) -> Result<ExitCode, String> {
    let limit = options.seconds.map_or(LOOK_FOR, Duration::from_secs);
    let server = session.server_url.clone();
    let pictures = options.pictures.unwrap_or(u64::MAX);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let report = runtime.block_on(headless::view(session, pictures, limit));
    if let Some(version) = &report.newer {
        say(&format!("Updating from {} to {version}", release::VERSION));
        drop(runtime);
        drop(record);
        home::update(&server)?;
        let ended = start_again(arguments)?.wait().map_err(|e| e.to_string())?;
        return Ok(if ended.success() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    if let Some(mut record) = record {
        report
            .shown
            .iter()
            .try_for_each(|s| record.add(s))
            .and_then(|()| record.finish())
            .map_err(|e| format!("The record cannot be written: {e}."))?;
    }
    say(&report.to_string());
    let good = report.pictures > 0 && (options.pattern.is_none() || report.wrong == 0);
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
