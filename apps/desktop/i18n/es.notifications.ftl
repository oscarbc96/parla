## Notificaciones
notification-action-reply = Responder
notification-action-mark-read = Marcar como leído
notification-title-channel = { $author } en #{ $channel }
notification-unknown-author = Desconocido
notification-body-file = Envió un archivo: { $name }
notification-body-files = Envió { $count } archivos
notification-reminder-title = Recordatorio
reminder-about-message = Hacer seguimiento de este mensaje
session-expired-title = Inicia sesión en { $workspace } de nuevo
session-expired-body = Tu sesión terminó. Haz clic para iniciar sesión.
notifications-permission-denied = Las notificaciones de Parla están desactivadas en los Ajustes del Sistema. Actívalas en Notificaciones > Parla.

## Mensajes programados
schedule-late-title =
    { $count ->
        [one] ¿Enviar el mensaje programado que ha vencido?
       *[other] ¿Enviar los { $count } mensajes programados que han vencido?
    }
schedule-late-detail =
    { $count ->
        [one] Este mensaje se programó para una hora en la que Parla no estaba abierto.
       *[other] Estos mensajes se programaron para una hora en la que Parla no estaba abierto.
    }
schedule-late-keep = Mantener programado para más tarde
schedule-late-send = Enviar ahora
schedule-late-line = { $label }: { $text }
action-workspace-pause-notifications = Pausar notificaciones
action-workspace-set-status = Establecer un estado
action-workspace-pop-out-conversation = Abrir conversación en una ventana nueva
action-workspace-pop-out-thread = Abrir hilo en una ventana nueva
action-workspace-new-window = Ventana nueva
message-edit-failed = No se pudo editar el mensaje. Se dejó como estaba.
message-delete-failed = No se pudo eliminar el mensaje. Sigue ahí.
file-delete-failed = No se pudo eliminar el archivo. Sigue ahí.
live-call-open-in = Abre esta llamada en { $provider }
live-call-start-failed = No se ha podido iniciar una llamada aquí.
call-fallback-browser = No se pudo abrir la ventana de la llamada; se abrió en tu navegador
call-fallback-app = No se pudo abrir la ventana de la llamada; se abrió en la app del proveedor
call-native-fallback-browser = No se pudo unir con audio nativo; se abrió en tu navegador
call-native-fallback-app = No se pudo unir con audio nativo; se abrió en la app del proveedor
call-native-no-mic = El micrófono no está disponible; puedes escuchar pero no hablar
call-native-mic-denied = El micrófono está bloqueado; puedes escuchar pero no hablar. Permítelo en Ajustes del Sistema, Privacidad y seguridad, Micrófono, y vuelve a unirte.
call-native-no-speaker = El altavoz no está disponible; revisa la salida de audio
call-person-unknown = Alguien
call-native-failed = La llamada terminó inesperadamente
call-helper-crashed = La ventana de la llamada se cerró inesperadamente
call-switch-title = ¿Salir de la llamada actual y unirte a esta?
call-switch-leave = Salir y unirme
call-switch-stay = Quedarme
call-window-title = Llamada en { $name }
call-window-title-empty = Llamada
call-window-empty = Nadie tiene la cámara activada
call-invite-title = Añadir personas a la llamada
call-declined-toast = { $name } ha rechazado la llamada
call-video-you = Tú
call-video-unavailable = No se ha podido activar la cámara
call-screen-unavailable = No se ha podido compartir la pantalla
call-video-permission = Parla no puede usar la cámara: permítelo en Ajustes del Sistema, Privacidad y seguridad, Cámara
call-screen-permission = Parla no puede grabar la pantalla: permítelo en Ajustes del Sistema, Privacidad y seguridad, Grabación de pantalla, y reinicia Parla
action-call-toggle-mute = Silenciar o activar el micrófono
action-call-leave = Salir de la llamada
action-call-show-window = Mostrar la ventana de la llamada
action-call-toggle-video-window = Mostrar u ocultar la ventana de la llamada
action-call-toggle-keep-on-top = Mantener o no la ventana de la llamada en primer plano
action-call-toggle-stage-layout = Cambiar la ventana de la llamada entre la vista de orador y la cuadrícula
action-call-show-mini-window = Mostrar la ventana mini de la llamada

## Llamadas
ring-title = { $caller } te está llamando
ring-body = Llamada entrante
ring-join = Unirse
ring-decline = Rechazar
ring-missed-title = Llamada perdida de { $caller }

## Icono de la barra de menús
tray-open = Abrir Parla
tray-quit = Salir de Parla
tray-exit = Salir
tray-pause = Pausar notificaciones
tray-resume = Reanudar notificaciones
tray-header =
    { $mentions ->
        [one] { $unread } sin leer, { $mentions } mención
       *[other] { $unread } sin leer, { $mentions } menciones
    }
tray-set-status = Cambiar estado…
tray-settings = Ajustes…
tray-workspace-expired = { $name } (inicia sesión de nuevo)
tray-tooltip = Parla
tray-tooltip-mentions =
    { $count ->
        [one] Parla, { $count } mención
       *[other] Parla, { $count } menciones
    }
action-mcp-open-audit-log = Abrir el registro de auditoría de MCP
action-ai-ask = Preguntar sobre tus conversaciones…

## MCP status
mcp-status-off = MCP: desactivado
mcp-status-on =
    { $count ->
        [0] MCP: activado, sin clientes
        [one] MCP: activado, { $count } cliente
       *[other] MCP: activado, { $count } clientes
    }
call-share-region-stopped = Se detuvo la pantalla compartida: la pantalla ya no está disponible
