// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The small window of a viewer that was started without a session: it is
//! ready, or says what is wrong.

use std::{process::ExitCode, rc::Rc, sync::Arc};

use egui::ViewportId;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

use crate::{
    draw::{Canvas, Gpu},
    home::{self, Ready},
    pane::PACE,
    ui::{overlay, theme},
};

/// Where a link comes as a message to a program that was started for it, it is
/// here by then: such a viewer has nothing to say.
#[cfg(target_os = "macos")]
const LINK_COMES_WITHIN: std::time::Duration = std::time::Duration::from_millis(700);

struct Small {
    title: String,
    more: String,
    open: Option<(Arc<Window>, Canvas, egui::Context, egui_winit::State)>,
}

/// Shows it until it is closed.
pub fn show(ready: Result<Ready, String>) -> Result<ExitCode, String> {
    let (title, more, code) = match ready {
        Ok(ready) => (
            "The viewer is ready".to_owned(),
            format!(
                "Go back to Outpost and choose Remote Desktop again: links open here from now on.{}",
                if ready.moved {
                    format!(
                        " The viewer is stored at {}; the file you downloaded is not needed any more.",
                        ready.place.display()
                    )
                } else {
                    String::new()
                }
            ),
            ExitCode::SUCCESS,
        ),
        Err(reason) => ("This does not work".to_owned(), reason, ExitCode::FAILURE),
    };
    // Without a window, those who started it are told in the terminal.
    let told = format!("{title}. {more}");
    let mut small = Small {
        title,
        more,
        open: None,
    };
    EventLoop::new()
        .and_then(|event_loop| {
            event_loop.set_control_flow(ControlFlow::Wait);
            event_loop.run_app(&mut small)
        })
        .map_err(|_| told)?;
    Ok(code)
}

impl Small {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attributes = home::window("Outpost Viewer")
            .with_inner_size(LogicalSize::new(460.0, 300.0))
            .with_resizable(false);
        let window = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|e| e.to_string())?;
        let (gpu, surface) = Gpu::new(&window, &event_loop.owned_display_handle())?;
        let size = window.inner_size();
        let canvas = Canvas::new(Rc::new(gpu), surface, size.width, size.height);
        let context = egui::Context::default();
        theme::apply(&context)?;
        let input =
            egui_winit::State::new(context.clone(), ViewportId::ROOT, &window, None, None, None);
        window.request_redraw();
        self.open = Some((window, canvas, context, input));
        Ok(())
    }
}

impl ApplicationHandler for Small {
    #[cfg(target_os = "macos")]
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let until = std::time::Instant::now() + LINK_COMES_WITHIN;
        event_loop.set_control_flow(ControlFlow::WaitUntil(until));
    }

    #[cfg(target_os = "macos")]
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if home::has_opened() {
            return event_loop.exit();
        }
        let is_due = match event_loop.control_flow() {
            ControlFlow::WaitUntil(until) => until <= std::time::Instant::now(),
            _ => false,
        };
        if is_due {
            event_loop.set_control_flow(ControlFlow::Wait);
            if self.open(event_loop).is_err() {
                event_loop.exit();
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.open.is_none() && self.open(event_loop).is_err() {
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some((window, canvas, context, input)) = &mut self.open else {
            return;
        };
        if matches!(event, WindowEvent::CloseRequested) {
            return event_loop.exit();
        }
        if !matches!(event, WindowEvent::RedrawRequested) {
            if input.on_window_event(window, &event).repaint {
                window.request_redraw();
            }
            return;
        }
        let size = window.inner_size();
        canvas.resize(size.width, size.height);
        let raw = input.take_egui_input(window);
        let mut closed = false;
        let output = context.run_ui(raw, |ui| {
            let all = ui.ctx().content_rect();
            ui.painter().rect_filled(all, 0.0, theme::PAGE);
            let choices = &["Close"];
            closed |= overlay::state(ui.ctx(), &self.title, &self.more, false, choices).is_some();
        });
        input.handle_platform_output(window, output.platform_output);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        canvas.draw(&jobs, output.textures_delta, output.pixels_per_point);
        if closed {
            event_loop.exit();
        } else if output
            .viewport_output
            .values()
            .any(|v| v.repaint_delay.is_zero())
        {
            std::thread::sleep(PACE);
            window.request_redraw();
        }
    }
}
