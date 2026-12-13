//! The xdg-desktop-portal Camera interface: access (a prompt in a sandbox,
//! none for an unsandboxed app) and the PipeWire remote that shows the
//! cameras. Blocks on D-Bus calls on the caller's thread, no timers. Without
//! a portal the default PipeWire socket is used instead.

use std::os::fd::OwnedFd;

use ashpd::desktop::ResponseError;
use ashpd::desktop::camera::{Camera, CameraAccessOptions, OpenPipeWireRemoteOptions};
use ashpd::zbus::{self, fdo};
use ashpd::{Error, PortalError};
use futures::channel::oneshot;
use futures::future::{Either, select};

use super::super::Permission;
use super::super::portal::session_bus_present;
use crate::video::VideoError;

/// How to reach the PipeWire server that lists the cameras.
pub enum Remote {
    /// The fd the camera portal granted.
    Portal(OwnedFd),
    /// No portal: the user's own PipeWire socket.
    Default,
}

/// Whether to show the portal's access prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Ask (a sandboxed install shows its dialog the first time).
    Ask,
    /// Never prompt: a camera list for a settings page. Access not given yet
    /// shows as no cameras.
    Quiet,
}

fn session_bus() -> bool {
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime_bus = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| std::path::Path::new(&dir).join("bus").exists())
        .unwrap_or(false);
    session_bus_present(address.as_deref(), runtime_bus)
}

fn pipewire_socket() -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| std::path::Path::new(&dir).join("pipewire-0").exists())
        .unwrap_or(false)
}

/// What the system can say about camera permission without asking: a
/// portal (or the PipeWire socket) is there, so the answer is not known
/// until it is asked.
pub fn permission_now() -> Permission {
    if session_bus() || pipewire_socket() {
        Permission::NotDetermined
    } else {
        Permission::Unsupported
    }
}

/// What an error from the portal means for camera access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// There is no portal service: the default PipeWire socket is the way in.
    NoPortal,
    /// The person (or a policy) said no.
    Denied,
    /// Anything else: the portal is there but the call failed.
    Other,
}

fn service_missing(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::FDO(inner) => matches!(
            **inner,
            fdo::Error::ServiceUnknown(_) | fdo::Error::NameHasNoOwner(_)
        ),
        zbus::Error::MethodError(name, _, _) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
        ),
        _ => false,
    }
}

/// Sorts a portal error. A portal that is not running (no service on the
/// bus, or a frontend without the camera interface) is `NoPortal`.
pub fn classify(error: &Error) -> Failure {
    match error {
        Error::PortalNotFound(_) => Failure::NoPortal,
        Error::Zbus(e) | Error::Portal(PortalError::ZBus(e)) if service_missing(e) => {
            Failure::NoPortal
        }
        Error::Response(ResponseError::Cancelled)
        | Error::Portal(PortalError::NotAllowed(_) | PortalError::Cancelled(_)) => Failure::Denied,
        _ => Failure::Other,
    }
}

fn map_error(error: Error) -> VideoError {
    match classify(&error) {
        Failure::Denied => VideoError::PermissionDenied("camera access was not given".into()),
        _ => VideoError::Source(format!("camera portal: {error}")),
    }
}

/// The permission answer for an error of the access request. `socket`: the
/// default PipeWire socket exists.
fn permission_after(error: &Error, socket: bool) -> Permission {
    match classify(error) {
        Failure::Denied => Permission::Denied,
        Failure::NoPortal if socket => Permission::Granted,
        Failure::NoPortal => Permission::Unsupported,
        Failure::Other => Permission::NotDetermined,
    }
}

/// Opens the way to the cameras. `None`: the portal says no camera is
/// attached. `cancel` ends the wait for the access prompt.
pub fn open_remote(
    access: Access,
    cancel: Option<oneshot::Receiver<()>>,
) -> Result<Option<Remote>, VideoError> {
    if !session_bus() {
        return default_socket().map(Some);
    }
    futures::executor::block_on(portal_remote(access, cancel))
}

fn default_socket() -> Result<Remote, VideoError> {
    if pipewire_socket() {
        Ok(Remote::Default)
    } else {
        Err(VideoError::Unsupported(
            "no camera portal and no PipeWire socket".into(),
        ))
    }
}

/// Resolves when the owner cancels; never when the sender is just dropped.
async fn cancelled(cancel: oneshot::Receiver<()>) {
    if cancel.await.is_err() {
        futures::future::pending::<()>().await;
    }
}

async fn portal_remote(
    access: Access,
    cancel: Option<oneshot::Receiver<()>>,
) -> Result<Option<Remote>, VideoError> {
    let camera = match Camera::new().await {
        Ok(camera) => camera,
        Err(e) if classify(&e) == Failure::NoPortal => return default_socket().map(Some),
        Err(e) => return Err(map_error(e)),
    };
    // A portal that cannot even say whether a camera is there is not running.
    match camera.is_present().await {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(_) => return default_socket().map(Some),
    }
    if access == Access::Ask {
        let request = camera.request_access(CameraAccessOptions::default());
        futures::pin_mut!(request);
        let request = match cancel {
            Some(cancel) => match select(request, Box::pin(cancelled(cancel))).await {
                Either::Left((request, _)) => request,
                Either::Right(_) => return Err(VideoError::Cancelled),
            },
            None => request.await,
        };
        request.map_err(map_error)?.response().map_err(map_error)?;
    }
    match camera
        .open_pipe_wire_remote(OpenPipeWireRemoteOptions::default())
        .await
    {
        Ok(fd) => Ok(Some(Remote::Portal(fd))),
        // Access not given yet: nothing to list, and no prompt for a list.
        Err(_) if access == Access::Quiet => Ok(None),
        Err(e) => Err(map_error(e)),
    }
}

/// Asks for camera access (the portal's prompt the first time in a sandbox)
/// and resolves with the answer. Never blocks the caller.
pub async fn request_access() -> Permission {
    let socket = pipewire_socket();
    let fallback = || {
        if socket {
            Permission::Granted
        } else {
            Permission::Unsupported
        }
    };
    if !session_bus() {
        return fallback();
    }
    let camera = match Camera::new().await {
        Ok(camera) => camera,
        Err(e) => return permission_after(&e, socket),
    };
    match camera.is_present().await {
        Ok(true) => {}
        // Nothing to give access to: the answer is not "no".
        Ok(false) => return Permission::Granted,
        Err(_) => return fallback(),
    }
    match camera.request_access(CameraAccessOptions::default()).await {
        Ok(request) => match request.response() {
            Ok(()) => Permission::Granted,
            Err(e) => permission_after(&e, socket),
        },
        Err(e) => permission_after(&e, socket),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fdo_error(error: fdo::Error) -> Error {
        Error::Zbus(zbus::Error::FDO(Box::new(error)))
    }

    #[test]
    fn a_missing_service_or_frontend_is_no_portal() {
        let frontend =
            ashpd::zbus::names::OwnedInterfaceName::try_from("org.freedesktop.portal.Camera")
                .unwrap();
        assert_eq!(
            classify(&Error::PortalNotFound(frontend)),
            Failure::NoPortal
        );
        for error in [
            fdo::Error::ServiceUnknown("x".into()),
            fdo::Error::NameHasNoOwner("x".into()),
        ] {
            assert_eq!(classify(&fdo_error(error)), Failure::NoPortal);
        }
        let wrapped = Error::Portal(PortalError::ZBus(zbus::Error::FDO(Box::new(
            fdo::Error::ServiceUnknown("x".into()),
        ))));
        assert_eq!(classify(&wrapped), Failure::NoPortal);
    }

    #[test]
    fn only_a_no_or_a_cancel_is_a_denial() {
        for error in [
            Error::Response(ResponseError::Cancelled),
            Error::Portal(PortalError::NotAllowed("x".into())),
            Error::Portal(PortalError::Cancelled("x".into())),
        ] {
            assert_eq!(classify(&error), Failure::Denied);
            assert!(matches!(map_error(error), VideoError::PermissionDenied(_)));
        }
        for error in [
            Error::Response(ResponseError::Other),
            Error::NoResponse,
            Error::Portal(PortalError::Failed("x".into())),
            fdo_error(fdo::Error::NoReply("x".into())),
        ] {
            assert_eq!(classify(&error), Failure::Other);
            assert!(matches!(map_error(error), VideoError::Source(_)));
        }
    }

    #[test]
    fn the_permission_answer_follows_the_failure() {
        let no = Error::Response(ResponseError::Cancelled);
        let other = Error::Response(ResponseError::Other);
        let gone = fdo_error(fdo::Error::ServiceUnknown("x".into()));
        assert_eq!(permission_after(&no, true), Permission::Denied);
        assert_eq!(permission_after(&other, true), Permission::NotDetermined);
        assert_eq!(permission_after(&gone, true), Permission::Granted);
        assert_eq!(permission_after(&gone, false), Permission::Unsupported);
    }
}
