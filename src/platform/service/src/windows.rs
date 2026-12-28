// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The Windows service manager.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    thread::sleep,
    time::{Duration, Instant},
};

use tokio::sync::watch;
use windows_service::{
    define_windows_service,
    service::{
        ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
        ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

use crate::{Error, Places, Service, State};

const NO_SUCH_SERVICE: i32 = 1060;
const NOT_ACTIVE: i32 = 1062;
const NOT_STARTED_BY_THE_MANAGER: i32 = 1063;
const MARKED_FOR_DELETE: i32 = 1072;

const PATIENCE: Duration = Duration::from_secs(40);

pub fn places() -> Places {
    let dir = |variable: &str, usual: &str| {
        std::env::var_os(variable).map_or_else(|| PathBuf::from(usual), PathBuf::from)
    };
    let data = dir("ProgramData", r"C:\ProgramData").join("Outpost");
    Places {
        programs: dir("ProgramFiles", r"C:\Program Files").join("Outpost"),
        config: data.clone(),
        state: data,
    }
}

/// The service manager lets only administrators create services.
pub fn is_administrator() -> bool {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CREATE_SERVICE).is_ok()
}

fn code(e: &windows_service::Error) -> Option<i32> {
    match e {
        windows_service::Error::Winapi(e) => e.raw_os_error(),
        _ => None,
    }
}

fn failed(what: &str, e: windows_service::Error) -> Error {
    match e {
        windows_service::Error::Winapi(e) => Error::Failed(format!("{what}: {e}")),
        e => Error::Failed(format!("{what}: {e}")),
    }
}

fn manager() -> Result<ServiceManager, Error> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| failed("the service manager", e))
}

/// The service, if it is registered.
fn open(
    service: &Service,
    access: ServiceAccess,
) -> Result<Option<windows_service::service::Service>, Error> {
    open_named(&manager()?, service.windows_name, access)
}

fn open_named(
    manager: &ServiceManager,
    name: &str,
    access: ServiceAccess,
) -> Result<Option<windows_service::service::Service>, Error> {
    match manager.open_service(name, access) {
        Ok(s) => Ok(Some(s)),
        Err(e) if code(&e) == Some(NO_SUCH_SERVICE) => Ok(None),
        Err(e) => Err(failed(name, e)),
    }
}

pub fn install(service: &Service, program: &Path) -> Result<(), Error> {
    let info = ServiceInfo {
        name: service.windows_name.into(),
        display_name: service.title.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program.to_owned(),
        launch_arguments: Vec::new(),
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    };
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
    let fail = |e| failed(service.windows_name, e);
    let registered = match open(service, access)? {
        Some(s) => {
            s.change_config(&info).map_err(fail)?;
            s
        }
        None => {
            let manager = ServiceManager::local_computer(
                None::<&str>,
                ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
            )
            .map_err(|e| failed("the service manager", e))?;
            // One removed a moment ago is gone once nothing looks at it.
            let began = Instant::now();
            loop {
                match manager.create_service(&info, access) {
                    Err(e) if code(&e) == Some(MARKED_FOR_DELETE) && began.elapsed() < PATIENCE => {
                        sleep(Duration::from_millis(500));
                    }
                    result => break result.map_err(fail)?,
                }
            }
        }
    };
    registered
        .set_description(service.description)
        .map_err(fail)?;
    let again = |seconds| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(seconds),
    };
    registered
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(3600)),
            reboot_msg: None,
            command: None,
            // The last one stands for every further failure.
            actions: Some(vec![again(1), again(5), again(30)]),
        })
        .map_err(fail)?;
    // Also when it ends by itself with an error, not only when it crashes.
    registered
        .set_failure_actions_on_non_crash_failures(true)
        .map_err(fail)
}

pub fn start(service: &Service) -> Result<(), Error> {
    let s = open(service, ServiceAccess::START)?
        .ok_or_else(|| Error::Failed(format!("there is no service {}", service.windows_name)))?;
    s.start::<OsString>(&[])
        .map_err(|e| failed(service.windows_name, e))
}

pub fn stop(service: &Service) -> Result<(), Error> {
    let Some(s) = open(service, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)? else {
        return Ok(());
    };
    let fail = |e| failed(service.windows_name, e);
    let began = Instant::now();
    loop {
        let state = s.query_status().map_err(fail)?.current_state;
        match state {
            ServiceState::Stopped => return Ok(()),
            _ if began.elapsed() > PATIENCE => {
                return Err(Error::Failed(format!(
                    "{} does not stop",
                    service.windows_name
                )));
            }
            ServiceState::StopPending => {}
            // While it is still starting it cannot be stopped yet.
            _ => match s.stop() {
                Err(e) if code(&e) == Some(NOT_ACTIVE) => return Ok(()),
                _ => {}
            },
        }
        sleep(Duration::from_millis(200));
    }
}

pub fn remove(service: &Service) -> Result<(), Error> {
    let Some(s) = open(service, ServiceAccess::DELETE)? else {
        return Ok(());
    };
    match s.delete() {
        Err(e) if code(&e) != Some(MARKED_FOR_DELETE) => Err(failed(service.windows_name, e)),
        _ => Ok(()),
    }
}

pub fn state(service: &Service) -> Result<State, Error> {
    let manager = manager()?;
    named_state(&manager, service.windows_name)
}

pub fn states(names: &[String]) -> Result<Vec<State>, Error> {
    let manager = manager()?;
    names.iter().map(|n| named_state(&manager, n)).collect()
}

fn named_state(manager: &ServiceManager, name: &str) -> Result<State, Error> {
    let Some(s) = open_named(manager, name, ServiceAccess::QUERY_STATUS)? else {
        return Ok(State::Missing);
    };
    let status = s.query_status().map_err(|e| failed(name, e))?;
    Ok(if status.current_state == ServiceState::Running {
        State::Running
    } else {
        State::Stopped
    })
}

type Work = Box<dyn FnOnce(watch::Receiver<bool>) -> Result<u8, Error> + Send>;

/// What the service does. The service manager calls a plain function, so it
/// has to be found from there.
static WORK: Mutex<Option<(Service, Work)>> = Mutex::new(None);
static RESULT: OnceLock<Result<u8, Error>> = OnceLock::new();

#[allow(unsafe_code)]
mod entry {
    use super::{define_windows_service, service_dispatcher, service_main};

    // SAFETY: the macro's one unsafe block reads the arguments the service
    // manager passes to the function it generates, which only the service
    // manager calls.
    define_windows_service!(service_entry, service_main);

    pub fn start(name: &str) -> windows_service::Result<()> {
        service_dispatcher::start(name, service_entry)
    }
}

pub fn run<F>(
    service: Service,
    work: impl FnOnce(watch::Receiver<bool>) -> F + Send + 'static,
) -> Result<u8, Error>
where
    F: Future<Output = u8>,
{
    let work: Work = Box::new(|stopped| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let code = runtime.block_on(work(stopped));
        runtime.shutdown_background();
        Ok(code)
    });
    *WORK.lock().unwrap_or_else(|p| p.into_inner()) = Some((service, work));
    // Returns once the service has stopped.
    match entry::start(service.windows_name) {
        Err(e) if code(&e) == Some(NOT_STARTED_BY_THE_MANAGER) => Err(Error::NotAService),
        Err(e) => Err(failed(service.windows_name, e)),
        Ok(()) => match RESULT.get() {
            Some(Ok(code)) => Ok(*code),
            Some(Err(e)) => Err(Error::Failed(e.to_string())),
            None => Err(Error::Failed("the service never ran".into())),
        },
    }
}

fn service_main(_: Vec<OsString>) {
    let work = WORK.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some((service, work)) = work {
        let _ = RESULT.set(serve(&service, work));
    }
}

fn serve(service: &Service, work: Work) -> Result<u8, Error> {
    let fail = |e| failed(service.windows_name, e);
    let (stop, stopped) = watch::channel(false);
    let handle =
        service_control_handler::register(service.windows_name, move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop.send_replace(true);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        })
        .map_err(fail)?;
    let status = |current_state, exit_code| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted: if current_state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::ServiceSpecific(exit_code),
        checkpoint: 0,
        wait_hint: Duration::from_secs(30),
        process_id: None,
    };
    let running = ServiceStatus {
        exit_code: ServiceExitCode::Win32(0),
        ..status(ServiceState::Running, 0)
    };
    handle.set_service_status(running).map_err(fail)?;
    let result = work(stopped);
    let code = result.as_ref().map_or(1, |c| *c);
    let ended = if code == 0 {
        ServiceStatus {
            exit_code: ServiceExitCode::Win32(0),
            ..status(ServiceState::Stopped, 0)
        }
    } else {
        status(ServiceState::Stopped, code.into())
    };
    handle.set_service_status(ended).map_err(fail)?;
    result
}
