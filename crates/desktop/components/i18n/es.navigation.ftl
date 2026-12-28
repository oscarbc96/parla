## Workspace rail
rail-add-workspace = Añadir espacio de trabajo
rail-settings = Ajustes
rail-live-call = Llamada en curso en { $place }
rail-self = Tu perfil: { $name }

## Sidebar handle and toggle
sidebar-resize-label = Cambiar el ancho de la barra lateral
panel-resize-label = Cambiar el ancho del panel lateral
sidebar-show = Mostrar la barra lateral
sidebar-hide = Ocultar la barra lateral
sidebar-announce-hidden = Barra lateral oculta
sidebar-announce-shown = Barra lateral visible

## Quick switcher
switcher-not-joined = No te has unido
switcher-placeholder = Ir a una conversación
switcher-empty = No hay conversaciones que coincidan.
switcher-group-channels = Canales
switcher-group-people = Personas
switcher-group-recent = Recientes
switcher-group-screens = Pantallas
switcher-group-settings = Ajustes
switcher-group-threads = Hilos
switcher-group-saved = Guardados
switcher-group-plugins = Plugins
switcher-group-workspaces = Espacios de trabajo
switcher-search-messages = Buscar “{ $query }” en los mensajes
switcher-hint-people = personas
switcher-hint-commands = comandos
switcher-unread = Sin leer
switcher-unread-count = { $count } sin leer
switcher-thread = Hilo en { $place }: { $snippet }
switcher-thread-bare = Hilo en { $place }
switcher-file-image = Imagen
switcher-file-video = Vídeo
switcher-file-audio = Audio
switcher-file-pdf = PDF
switcher-file-snippet = Fragmento
switcher-file-list = Lista
switcher-file-canvas = Canvas
switcher-file-other = Archivo

## Command palette
command-palette-placeholder = Buscar una acción
command-palette-empty = No hay acciones que coincidan.

## Enviar más tarde y Programados
send-later-button = Enviar más tarde
send-later-title = Enviar más tarde
send-later-custom = Personalizado…
send-later-today = Hoy a las { $time }
send-later-tomorrow = Mañana a las { $time }
send-later-weekday =
    { $day ->
        [mon] Lunes
        [tue] Martes
        [wed] Miércoles
        [thu] Jueves
        [fri] Viernes
        [sat] Sábado
       *[sun] Domingo
    } a las { $time }
send-later-in-minutes =
    { $count ->
        [one] En 1 minuto
       *[other] En { $count } minutos
    }
send-later-in-hours =
    { $count ->
        [one] En 1 hora
       *[other] En { $count } horas
    }
send-later-in-days =
    { $count ->
        [one] En 1 día
       *[other] En { $count } días
    }
send-later-local = Programar en local (Parla debe estar abierto)
send-later-past = Esa hora ya ha pasado.
send-later-too-far = Las programaciones pueden ser como máximo a { $days } días.
send-later-invalid = Usa una fecha como 2026-12-01 y una hora de 24 horas como 09:30.
send-later-date-placeholder = AAAA-MM-DD
send-later-time-placeholder = HH:MM
send-later-schedule = Programar
send-later-summary = { $when } · { $zone }
send-later-month = { $month } { $year }
send-later-prev-month = Mes anterior
send-later-next-month = Mes siguiente
calendar-month-1 = enero
calendar-month-2 = febrero
calendar-month-3 = marzo
calendar-month-4 = abril
calendar-month-5 = mayo
calendar-month-6 = junio
calendar-month-7 = julio
calendar-month-8 = agosto
calendar-month-9 = septiembre
calendar-month-10 = octubre
calendar-month-11 = noviembre
calendar-month-12 = diciembre
calendar-weekday-mon = lun
calendar-weekday-tue = mar
calendar-weekday-wed = mié
calendar-weekday-thu = jue
calendar-weekday-fri = vie
calendar-weekday-sat = sáb
calendar-weekday-sun = dom
scheduled-title = Mensajes programados
scheduled-empty = No hay nada programado.
scheduled-empty-hint = Usa Enviar más tarde en el compositor para programar un mensaje.
scheduled-explainer = { $server }: el espacio de trabajo guarda estos envíos y salen aunque Parla esté cerrado. { $local }: estos envíos (hilos, archivos) salen solo mientras Parla está abierto.
scheduled-server-tag = Servidor
scheduled-local-tag = local, requiere la app abierta
scheduled-sending = enviando ahora
scheduled-failed = falló: { $reason }
scheduled-to = Para { $conversation }
scheduled-edit = Editar
scheduled-delete = Eliminar
scheduled-send-now = Enviar ahora
scheduled-retry = Reintentar
scheduled-discard = Descartar
scheduled-save = Guardar
scheduled-cancel = Cancelar
scheduled-edit-error = Revisa antes la fecha y la hora.
scheduled-edit-change-time = Cambiar la hora de envío
scheduled-edit-quick = Opciones rápidas
scheduled-edit-time-label = Fecha y hora
scheduled-edit-save-time = Guardar hora
scheduled-local-label = Local
scheduled-in-thread = en un hilo
scheduled-in-minutes = en { $count } min
scheduled-in-hours = en { $count } h
scheduled-day-today = Hoy · { $date }
scheduled-day-tomorrow = Mañana · { $date }
scheduled-filter-label = Mostrar
scheduled-filter-all = Todos · { $count }
scheduled-filter-failed = Fallidos · { $count }
scheduled-failed-empty = No ha fallado nada.
scheduled-failed-empty-hint = Aquí aparecen los mensajes locales que no se pudieron enviar.
scheduled-edit-toolbar = Formato
scheduled-edit-hint = Programado en el servidor · los cambios se sincronizan
sidebar-scheduled = Programados

timeline-jump-to-latest = Viendo mensajes antiguos. Ir al último
timeline-jump-date = Ir a una fecha
timeline-jump-yesterday = Ayer
timeline-jump-last-week = La semana pasada
timeline-jump-last-month = El mes pasado

search-scope-messages = Mensajes
search-scope-files = Archivos
search-scope-people = Personas
search-scope-conversations = Canales
search-from-provider = De { $provider }
search-sort = Ordenar
search-sort-label = Ordenar: { $sort }
search-sort-relevant = Más relevantes
search-sort-newest = Más recientes
search-sort-oldest = Más antiguos
search-sort-within-loaded = Ordenado dentro de los resultados cargados
search-offline-note = Sin conexión: solo se muestran los mensajes guardados en el dispositivo.
search-offline-note-server = Sin conexión: la búsqueda necesita conexión.
search-warning-unknown = Sin coincidencias para { $names }, así que se ignoró.
search-remote-error = La búsqueda en el servidor falló; se muestran los resultados guardados en el dispositivo.
search-remote-error-server = La búsqueda en el servidor falló.
search-more-error = No se pudieron cargar más resultados. Se muestran los ya cargados; usa «Mostrar más resultados» para reintentar.
search-more = Mostrar más resultados
search-more-loading = Cargando más resultados…
search-clear = Borrar la búsqueda
search-pill = Filtro { $filter } { $value }
search-pill-remove = Quitar el filtro { $filter } { $value }
search-recent = Búsquedas recientes
search-recent-clear = Borrar
search-recent-row = Buscar de nuevo: { $query }
search-copy-link = Copiar enlace
search-filter-in = Filtrar por conversación
search-filter-from = Filtrar por autor
search-filter-before = Filtrar por fecha de fin
search-filter-after = Filtrar por fecha de inicio
search-filter-has = Filtrar por contenido
search-date-today = Hoy
search-date-week = Últimos 7 días
search-date-month = Últimos 30 días
search-date-year = Este año
search-date-before-today = Antes de hoy
search-date-before-week = Hace más de 7 días
search-date-before-month = Hace más de 30 días
search-date-before-year = Antes de este año
search-has-file = Un archivo
search-has-link = Un enlace
search-has-reaction = Una reacción
search-has-pin = Un fijado
search-results-sources =
    { $count ->
        [one] 1 resultado
       *[other] { $count } resultados
    } · { $server } del servidor, { $local } de la caché local
rail-all-unreads = Todos los no leídos
rail-all-mentions = Todas las menciones
rail-all-scheduled = Todos los programados
rail-open-elsewhere = { $workspace }, abierto en otra ventana
aggregate-activity-title = Actividad
aggregate-tab-unreads = No leídos
aggregate-tab-threads = Hilos
aggregate-tab-mentions = Menciones
aggregate-tab-later = Más tarde
aggregate-all-workspaces = Todos los espacios de trabajo
aggregate-mentions-only = Solo menciones
aggregate-open-channel = Abrir canal
aggregate-fold = Contraer
aggregate-unfold = Expandir
aggregate-collapsed-plain = Contraído
aggregate-collapsed =
    { $others ->
        [0] Contraído · { $names }
        [one] Contraído · { $names } y 1 más
       *[other] Contraído · { $names } y { $others } más
    }
aggregate-show-more-messages =
    { $count ->
        [one] Mostrar 1 mensaje más
       *[other] Mostrar { $count } mensajes más
    }
aggregate-scheduled-title = Todos los programados
aggregate-unreads-empty = No hay nada sin leer en ningún espacio de trabajo.
aggregate-mentions-empty = No hay menciones en ningún espacio de trabajo.
aggregate-tab-all = Todo
aggregate-activity-empty = Nada nuevo. Aquí aparecen las reacciones, menciones e invitaciones.
aggregate-activity-reaction = Reaccionó { $emoji } a tu mensaje
aggregate-activity-reaction-plain = Reaccionó a tu mensaje
aggregate-activity-mention = Te mencionó
aggregate-activity-invite = Te añadió a { $conversation }
aggregate-activity-thread =
    { $count ->
        [0] Respuestas nuevas
        [one] 1 respuesta nueva
       *[other] { $count } respuestas nuevas
    }
aggregate-activity-direct =
    { $count ->
        [0] Mensaje nuevo
        [one] 1 mensaje nuevo
       *[other] { $count } mensajes nuevos
    }
aggregate-activity-channel =
    { $count ->
        [0] Mensajes nuevos
        [one] 1 mensaje nuevo
       *[other] { $count } mensajes nuevos
    }
aggregate-activity-app = Notificación de una aplicación
aggregate-activity-reminder = Recordatorio
aggregate-activity-other = Actividad
aggregate-activity-place = { $conversation } · { $date } { $time }
aggregate-activity-label = { $heading }. { $summary }. { $place }. { $workspace }
aggregate-activity-label-unread = No leído. { $heading }. { $summary }. { $place }. { $workspace }
aggregate-open-to-load = abre para cargar
aggregate-mark-all-read = Marcar todo como leído
aggregate-mark-read = Marcar como leído
aggregate-confirm-mark =
    { $count ->
        [one] ¿Marcar esta conversación como leída?
       *[other] ¿Marcar las { $count } conversaciones como leídas?
    }
aggregate-show-more = Mostrar más (quedan { $count })
aggregate-confirm = Marcar como leído
