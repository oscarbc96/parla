## Notification controls
notify-pause-title = Pausar notificaciones
notify-pause-30m = 30 minutos
notify-pause-1h = 1 hora
notify-pause-2h = 2 horas
notify-pause-tomorrow = Hasta mañana a las { $time }
notify-pause-custom = Personalizado...
notify-pause-custom-placeholder = 45m
notify-pause-custom-hint = Minutos, o como 1h30m
notify-paused-today = Notificaciones en pausa hasta las { $time }
notify-paused-tomorrow = Notificaciones en pausa hasta mañana a las { $time }
notify-paused-date = Notificaciones en pausa hasta el { $when }
notify-resume = Reanudar notificaciones
notify-menu-notifications = Notificaciones
notify-level-title = Notificar sobre
notify-level-default = Predeterminado
notify-level-all = Todos los mensajes nuevos
notify-level-mentions = Menciones y palabras clave
notify-level-nothing = Nada
notify-mute = Silenciar conversación
notify-unmute = Dejar de silenciar la conversación
notify-mute-channel = Silenciar canal
notify-unmute-channel = Dejar de silenciar el canal
notify-threads = Respuestas en hilos que sigo
notify-threads-hint = Siempre activas en los hilos que iniciaste
notify-sound = Sonido
notify-sound-on = Suave
notify-sound-off = Desactivado
notify-mute-hour = Silenciar durante 1 hora
header-notify = Notificaciones

reminders-title = Recordatorios
reminders-loading = Cargando recordatorios...
reminders-empty = No hay recordatorios.
reminders-overdue = Vencidos
reminders-empty-hint = Añade uno arriba: di qué y cuándo.
reminders-upcoming = Próximos
reminders-recurring = Recurrentes
reminders-completed = Completados
reminders-mark-complete = Marcar como completado
reminders-delete = Eliminar
reminders-add = Añadir recordatorio
reminders-add-error = Escribe qué recordar y después cuándo, por ejemplo "Estirar in 20 minutes" o "Enviar las notas tomorrow at 09:00".
reminders-local-note = Este espacio de trabajo no guarda recordatorios, así que Parla los guarda en este equipo. Todavía no te avisa cuando toca uno.
reminders-when = { $date }, { $time }
reminders-snooze = Posponer
reminders-edit = Editar recordatorio
reminders-preset-in-20-minutes = En 20 minutos
reminders-preset-in-1-hour = En 1 hora
reminders-preset-in-3-hours = En 3 horas
reminders-preset-tomorrow = Mañana { $time }
reminders-preset-next-week = El lunes que viene { $time }
reminders-edit-what = Recuérdame
reminders-edit-when = Cuándo
reminders-edit-when-keep = Déjalo en blanco para mantener { $when }
reminders-edit-repeat = Repetir
reminders-repeat-never = Nunca
reminders-repeat-daily = Cada día
reminders-repeat-weekly = Cada semana
reminders-edit-cancel = Cancelar
reminders-edit-save = Guardar
reminders-edit-error = Escribe qué recordar y una hora como "tomorrow at 09:00", o déjala en blanco.
reminders-edit-repeat-hint = Elige cómo se repite en Repetir; escribe solo cuándo toca la próxima vez.
reminders-about-message = Hacer seguimiento de este mensaje
reminders-linked-message = Mensaje enlazado · { $place }
reminders-open-message = Abrir el mensaje
reminders-add-placeholder = Enviar las notas tomorrow at 09:00
reminders-add-hint = Escríbelo como lo dirías y termina con cuándo: “in 2 hours”, “tomorrow at 09:00”, “on monday”, “every monday”. Parla lee la hora en este equipo.
reminders-done = Hecho
reminders-filter-label = Mostrar
reminders-filter-open = Abiertos · { $count }
reminders-completed-empty = Aún no has completado ninguno.
reminders-completed-empty-hint = Marca un recordatorio para completarlo.
reminders-clear-completed = Borrar completados
reminders-context-rest = en { $place }: «{ $excerpt }»
sidebar-reminders = Recordatorios

## Profile panel
profile-title = Perfil
profile-loading = Cargando perfil...
profile-load-error-title = No se pudo cargar este perfil
profile-load-error-hint = Inténtalo de nuevo en un momento.
profile-local-time-label = Hora local
profile-local-time = { $time } · { $place } ({ $offset })
profile-offset-same = misma hora
profile-offset-ahead = { $amount } por delante
profile-offset-behind = { $amount } por detrás
profile-amount-min = { $m } min
profile-amount-h =
    { $h ->
        [one] 1 hora
       *[other] { $h } horas
    }
profile-amount-hm = { $h } h { $m } min
profile-presence-active = Activo
profile-presence-away = Ausente
profile-dnd = Notificaciones
profile-live-call-label = Llamada
profile-live-call = En una llamada
profile-email = Correo
profile-phone = Teléfono
profile-copy = Copiar
profile-bot = App
profile-deactivated = Esta cuenta está desactivada
profile-message = Mensaje
profile-live-call-start = Llamada
profile-edit-status = Editar estado
profile-set-away = Ponerte como ausente
profile-set-active = Ponerte como activo

## Status dialog
status-title = Establecer tu estado
status-text-placeholder = ¿Cuál es tu estado?
status-clear-after = Borrar después de
status-pause-label = Pausar notificaciones
status-pause-off = No
status-pause-until-clears = Hasta que se borre el estado
status-pause-needs-expiry = Elige cuándo se borra
status-pause-custom = Personalizado…
status-pause-minutes = Minutos
status-expiry-never = No borrar
status-expiry-30m = 30 minutos
status-expiry-1h = 1 hora
status-expiry-4h = 4 horas
status-expiry-today = Hoy
status-expiry-week = Esta semana
status-expiry-custom = Personalizado...
status-custom-placeholder = 45m
status-custom-hint = Minutos, o como 1h30m
status-save = Guardar estado
status-cancel = Cancelar
status-close = Cerrar
status-field-clear = Borrar
status-emoji-pick = Elegir un emoji
status-custom-label = Duración
status-footer-hint = Tus compañeros lo ven junto a tu nombre.
status-preset-focusing = Concentración
status-preset-meeting = En una reunión
status-preset-commuting = De camino
status-preset-sick = De baja
status-preset-holiday = De vacaciones
status-presets-for = Para { $workspace }

## Acciones de mensaje, fijados, marcadores, Más tarde y Hilos
message-action-reply = Responder en el hilo
message-action-react = Añadir reacción
message-action-save = Guardar para más tarde
message-action-unsave = Quitar de guardados
message-action-pin = Fijar en la conversación
message-action-unpin = Desfijar
message-action-copy-link = Copiar enlace
message-action-mark-unread = Marcar como no leído
message-action-open-window = Abrir en una ventana nueva
message-action-preview-links = Mostrar las vistas previas de los enlaces
# Heading of the message menu's group of entries that plugins add.
message-actions-plugins = Complementos
message-action-create-issue = Crear una incidencia a partir del mensaje
message-action-edit = Editar mensaje
message-action-delete = Eliminar mensaje
message-action-remind = Recordármelo
message-actions = Acciones del mensaje
message-actions-more = Más acciones
collections-loading = Cargando...
collections-loading-message = Cargando mensaje...
collections-more = Mostrar más
header-read-only = Solo lectura
header-pins = Fijados
header-pins-count = Fijados ({ $count })
pins-title = Mensajes fijados
pins-title-in = Fijados en { $name }
pins-empty = Aún no hay nada fijado aquí.
pins-unpin = Desfijar
bookmarks-add = Añadir marcador
bookmarks-add-title = Título
bookmarks-add-link = Enlace (https://...)
bookmarks-save = Añadir
bookmarks-invalid = Necesita un título y un enlace http, https o mailto.
saved-title = Más tarde
saved-empty = Nada guardado para más tarde.
saved-remove = Quitar
saved-due = Vence el { $date }
saved-overdue = Vencido · { $when }
later-aside-label = Guardado para más tarde
later-aside-in-progress = En curso
later-aside-done = Hecho
later-aside-none-done = Nada marcado como hecho.
threads-title = Hilos
threads-empty = No sigues ningún hilo.
threads-unread =
    { $count ->
        [one] 1 respuesta sin leer
       *[other] { $count } respuestas sin leer
    }
sidebar-threads = Hilos
sidebar-later = Más tarde
action-timeline-toggle-pin = Fijar o desfijar mensaje
action-timeline-toggle-saved = Guardar o quitar de guardados
action-timeline-copy-link = Copiar enlace al mensaje
live-call-bar-title = Llamada
live-call-bar-started-now = Empezó ahora mismo
live-call-bar-started-minutes = Empezó hace { $minutes } min
live-call-bar-started-hours = Empezó hace { $hours } h
live-call-bar-more = +{ $count }
live-call-bar-join = Unirse
live-call-bar-start = Iniciar llamada
live-call-bar-self-in = Estás en esta llamada desde otro dispositivo
call-bar-connecting = Conectando...
call-bar-leaving = Saliendo...
call-bar-participants =
    { $count ->
        [one] 1 persona en la llamada
       *[other] { $count } personas en la llamada
    }
call-bar-mute = Silenciar
call-bar-unmute = Activar micrófono
call-bar-mute-in-window = Silencia desde la ventana de la llamada
call-bar-camera-on = Cámara activada
call-bar-camera-off = Cámara desactivada
call-bar-camera-start = Activar vídeo
call-bar-camera-cancel = Cancelar la activación del vídeo
call-bar-camera-stop = Desactivar vídeo
call-bar-screen-start = Compartir pantalla
call-bar-screen-cancel = Cancelar el inicio de compartir
call-bar-screen-stop = Dejar de compartir
call-bar-show-window = Mostrar ventana de la llamada
call-bar-leave = Salir
call-bar-open-in-browser = Abrir en el navegador
call-bar-speaking = { $name } está hablando
call-bar-speaking-more =
    { $count ->
        [one] { $name } y 1 persona más están hablando
       *[other] { $name } y { $count } personas más están hablando
    }
call-bar-more = +{ $count }
call-bar-devices = Dispositivos
call-bar-device-default = Predeterminado del sistema
call-bar-device-input = Micrófono
call-bar-device-output = Altavoz
call-bar-person-muted = { $name }, silenciado
call-bar-title-channel = Llamada en #{ $name }
call-bar-title = Llamada con { $name }
call-bar-title-empty = Llamada
call-video-speaking = { $name }, hablando
call-video-screen-of = Pantalla de { $name }
call-video-more = +{ $count } más
call-window-keep-on-top = Mantener en primer plano
call-window-mini = Ventana mini
call-bar-chat = Abrir la conversación de la llamada
call-shortcut-mute = silenciar
call-shortcut-leave = salir
call-mini-expand = Volver a la ventana de la llamada
call-screen-fit = Ajustar
call-screen-actual = Tamaño real
call-screen-full-screen = Pantalla completa
call-screen-exit-full-screen = Salir de pantalla completa
share-title = Compartir tu pantalla
share-tab-screen = Pantalla entera
share-tab-window = Ventana
share-display = Pantalla { $number }
share-display-size = { $width } × { $height }
share-display-main-size = Principal · { $width } × { $height }
share-window-name = { $app } · { $title }
share-loading = Buscando pantallas y ventanas...
share-failed = Parla no puede ver tus pantallas. Permite la grabación de pantalla para Parla en Ajustes del Sistema y vuelve a intentarlo.
share-no-displays = No hay ninguna pantalla para compartir.
share-no-windows = No hay ninguna ventana para compartir.
share-hide-own = Ocultar las ventanas de Parla al compartir
share-hide-own-hint = Tus mensajes y notificaciones siguen siendo privados
share-cursor = Mostrar el cursor
share-permission = macOS pide permiso de grabación de pantalla una vez
share-cancel = Cancelar
share-start = Compartir { $name }
share-start-none = Compartir
share-pill = Estás compartiendo { $name }
share-stop = Detener
live-call-card-heading = Llamada
live-call-card-live = En directo
live-call-card-heading-in = Llamada en #{ $name }
live-call-card-heading-ended = Llamada terminada
live-call-card-lasted = Duró { $minutes } min
live-call-card-here = { $count } aquí
live-call-card-joined =
    { $count ->
        [one] Se unió 1 persona
       *[other] Se unieron { $count } personas
    }
live-call-card-more = +{ $count }
live-call-live-pill = Llamada en directo
header-join-live-call = Unirse a la llamada
live-call-card-started-by = Lo empezó { $name }
call-card-join = Unirse
ring-banner-text = { $caller } te está llamando
ring-banner-detail = Llamada · sonando
ring-banner-join = Unirse
ring-banner-decline = Rechazar
