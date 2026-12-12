//! The xdg-desktop-portal ScreenCast session: the system's share dialog and
//! the PipeWire remote it grants. Runs on the open thread (blocking on the
//! D-Bus calls, no timers); the session then moves to the PipeWire thread,
//! which closes it when the share ends.

use std::os::fd::OwnedFd;
use std::sync::Mutex;

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use ashpd::enumflags2::BitFlags;
use ashpd::{Error, PortalError};

use super::super::portal::{RestoreSlot, cursor_mode};
use super::super::{ScreenRequest, ScreenTarget, SystemPick};
use crate::video::VideoError;

/// The one restore token kept for the process: the next region share on the
/// same display skips the dialog where the portal supports it. In memory
/// only.
static RESTORE: Mutex<RestoreSlot> = Mutex::new(RestoreSlot::new());

/// What the dialog granted.
pub struct Granted {
    pub fd: OwnedFd,
    pub node: u32,
    /// The stream's top left in the compositor's space, when it says.
    pub position: Option<(i32, i32)>,
    /// The stream's size in the compositor's logical units, when it says.
    pub logical: Option<(u32, u32)>,
    pub session: Session<Screencast>,
}

fn map_error(error: Error) -> VideoError {
    match error {
        Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)) => {
            VideoError::Cancelled
        }
        Error::PortalNotFound(_) => VideoError::Unsupported(
            "no screen share portal is running (install xdg-desktop-portal and a backend for \
             your desktop)"
                .into(),
        ),
        other => VideoError::Source(format!("screen share portal: {other}")),
    }
}

/// The display a region share keeps its restore token for.
fn region_display(request: &ScreenRequest) -> Option<u32> {
    match request.target {
        ScreenTarget::Region { display, .. } => Some(display),
        _ => None,
    }
}

/// Shows the dialog and opens the PipeWire remote.
pub fn open(request: &ScreenRequest, pick: SystemPick) -> Result<Granted, VideoError> {
    futures::executor::block_on(run(request, pick))
}

async fn run(request: &ScreenRequest, pick: SystemPick) -> Result<Granted, VideoError> {
    let screencast = Screencast::new().await.map_err(map_error)?;
    let session = screencast
        .create_session(CreateSessionOptions::default())
        .await
        .map_err(map_error)?;
    match start(&screencast, &session, request, pick).await {
        Ok((fd, node, position, logical)) => Ok(Granted {
            fd,
            node,
            position,
            logical,
            session,
        }),
        Err(e) => {
            let _ = session.close().await;
            Err(e)
        }
    }
}

type Started = (OwnedFd, u32, Option<(i32, i32)>, Option<(u32, u32)>);

async fn start(
    screencast: &Screencast,
    session: &Session<Screencast>,
    request: &ScreenRequest,
    pick: SystemPick,
) -> Result<Started, VideoError> {
    let available = screencast
        .available_cursor_modes()
        .await
        .map(|modes| modes.bits())
        .unwrap_or(0);
    let cursor = match cursor_mode(request.show_cursor, available) {
        2 => CursorMode::Embedded,
        _ => CursorMode::Hidden,
    };
    let source: BitFlags<SourceType> = match (pick, request.target) {
        (SystemPick::Window, _) => SourceType::Window.into(),
        _ => SourceType::Monitor.into(),
    };
    let display = region_display(request);
    let token = display.and_then(|d| RESTORE.lock().ok().and_then(|mut slot| slot.take_for(d)));
    let options = SelectSourcesOptions::default()
        .set_sources(source)
        .set_cursor_mode(cursor)
        .set_multiple(false)
        .set_persist_mode(PersistMode::Application)
        .set_restore_token(token.as_deref());
    screencast
        .select_sources(session, options)
        .await
        .map_err(map_error)?
        .response()
        .map_err(map_error)?;
    let streams = screencast
        .start(session, None, StartCastOptions::default())
        .await
        .map_err(map_error)?
        .response()
        .map_err(map_error)?;
    if let (Some(display), Some(token)) = (display, streams.restore_token())
        && let Ok(mut slot) = RESTORE.lock()
    {
        slot.put(display, token.to_owned());
    }
    let stream = streams
        .streams()
        .first()
        .ok_or_else(|| VideoError::Source("the share dialog returned no stream".into()))?;
    let fd = screencast
        .open_pipe_wire_remote(session, OpenPipeWireRemoteOptions::default())
        .await
        .map_err(map_error)?;
    let logical = stream
        .size()
        .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)));
    Ok((fd, stream.pipe_wire_node_id(), stream.position(), logical))
}

/// Closes the session (which stops the portal's share indicator).
pub fn close(session: Session<Screencast>) {
    let _ = futures::executor::block_on(session.close());
}
