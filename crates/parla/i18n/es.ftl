# Catálogo del shell de Parla (español).

## Acciones (títulos en la paleta de comandos y en la documentación del mapa de teclas)
action-app-quit = Salir de Parla
action-app-open-settings = Abrir los ajustes
action-app-open-keymap = Abrir el mapa de teclas
action-app-command-palette = Paleta de comandos
action-app-reload-config = Recargar la configuración
action-app-check-for-updates = Buscar actualizaciones
action-app-about = Acerca de Parla
action-composer-gif-picker = Selector de GIF
action-theme-toggle-mode = Alternar entre modo claro y oscuro
action-store-rebuild-cache = Reconstruir la caché
action-mcp-rebuild-audit-log = Reconstruir el registro de auditoría
action-auth-sign-in-again = Iniciar sesión de nuevo
action-auth-sign-out = Cerrar sesión
action-workspace-remove-workspace = Quitar este espacio de trabajo de Parla
action-app-delete-all-data = Borrar todos los datos de Parla

## Errores del proveedor que no traen texto propio
error-session-expired = la sesión ha caducado
error-not-allowed = no permitido: { $detail }
error-rate-limited = demasiadas peticiones
error-network = error de red: { $detail }
error-detail = { $detail }
error-unsupported = no disponible aquí
error-too-large = demasiado grande
error-removal-running = el espacio de trabajo sigue activo

## Ventana
shell-no-accounts = Todavía no hay cuentas. Inicia sesión para empezar.
shell-connecting = Conectando...
shell-still-connecting = Todavía conectando...
shell-retry = Reintentar
shell-start-failed = No se ha podido iniciar el espacio de trabajo.
shell-load-failed = No se ha podido cargar el espacio de trabajo: { $reason }
shell-unknown-provider = Esta cuenta pertenece a un proveedor desconocido ({ $provider }).
shell-bootstrap-timeout = el servidor no ha respondido a tiempo
shell-remove-title = ¿Quitar { $name } de Parla?
shell-remove-detail = Cierra tu sesión en este espacio de trabajo solo en este dispositivo. No se borra nada del servidor.
shell-remove-confirm = Quitar espacio de trabajo
shell-open-in-new-window = Abrir en una ventana nueva
shell-remove-item-messages = Sus mensajes y archivos en caché
shell-remove-item-drafts = Sus borradores y los mensajes en cola que no se enviaron
shell-remove-item-sign-in = Su inicio de sesión guardado
shell-set-status = Establecer un estado...
shell-set-away = Ponerte como ausente
shell-set-active = Ponerte como activo
shell-delete-all-title = ¿Eliminar todos los datos locales?
shell-delete-all-detail = Úsalo antes de desinstalar o para empezar de cero.
shell-delete-all-confirm = Eliminar y salir
shell-delete-all-export = Exportar ajustes antes
shell-delete-all-export-pick = Exportar
shell-delete-all-exported = Ajustes exportados a { $path }
shell-delete-all-export-failed = No se pudieron exportar los ajustes: { $reason }
shell-delete-all-item-workspaces = Los espacios de trabajo y sus almacenes cifrados
shell-delete-all-item-credentials = Las credenciales y las claves de los almacenes
shell-delete-all-item-plugins = Los complementos y sus datos
shell-delete-all-item-settings = Los ajustes, los atajos y tus temas
shell-delete-message-title = ¿Eliminar mensaje?
shell-delete-message-body = Esto lo elimina para todos en { $channel }. No se puede deshacer.
shell-delete-message-body-conversation = Esto lo elimina para todos en esta conversación. No se puede deshacer.
shell-delete-message-confirm = Eliminar
shell-removal-failed = No se ha podido terminar de borrar los datos: { $reason }
menu-view-details = Ver detalles
menu-view-channel-details = Ver detalles del canal
menu-star = Destacar
menu-move-to = Mover a { $section }
menu-move-to-channels = Mover a Canales
menu-move-to-direct-messages = Mover a Mensajes directos
menu-sidebar-settings = Ajustes de la barra lateral…
menu-organise-sidebar = Organizar la barra lateral
menu-unstar = Quitar de destacados
menu-star-channel = Destacar canal
menu-unstar-channel = Quitar el canal de destacados
menu-mark-read = Marcar todo como leído
menu-copy-link = Copiar enlace
menu-edit-channel = Editar canal…
menu-add-people = Añadir personas…
menu-leave-channel = Salir del canal
menu-archive-channel = Archivar canal
shell-pop-out = Abrir en una ventana nueva
shell-notify-settings = Todos los ajustes de notificaciones…
shell-show-details = Mostrar detalles del canal
shell-hide-details = Ocultar detalles del canal
shell-pop-out-title = { $conversation } · { $workspace }
thread-back = Volver a la ventana principal
thread-more = Más
thread-close-window = Cerrar el hilo

## Avisos
expiry-message = Tu sesión de { $workspace } ha caducado.
expiry-detail = Aún puedes leer los mensajes en caché.
expiry-sign-in-again = Iniciar sesión de nuevo
offline-queued = { $count ->
    [0] Estás sin conexión. Los mensajes que envíes saldrán cuando vuelvas a estar en línea.
    [one] Estás sin conexión. 1 mensaje se enviará cuando vuelvas a estar en línea.
   *[other] Estás sin conexión. { $count } mensajes se enviarán cuando vuelvas a estar en línea.
}
offline-retry-now = Reintentar ahora
store-banner-unreadable = No se puede abrir la caché local de este espacio de trabajo. Los mensajes volverán a cargarse desde { $provider }. Los mensajes en cola y los borradores guardados en este dispositivo no se pueden recuperar.
store-banner-rebuild = Reconstruir la caché
store-banner-title = Funcionando sin la caché
store-banner-details = Detalles
store-full-message = El almacén local está casi lleno
store-full-detail = El disco que lo contiene tiene { $free } libres.
store-full-manage = Gestionar almacenamiento
store-notice-unencrypted = El cifrado de disco completo está desactivado: las cachés de imágenes se guardan sin cifrar en este dispositivo.
mcp-notice-socket-unsafe = MCP: la carpeta { $path } no es privada para tu usuario, así que MCP no escucha. Haz que sea tuya con modo 0700 y reinicia Parla.
mcp-notice-audit = MCP: no se puede abrir el registro de auditoría. Ejecuta "Reconstruir el registro de auditoría" para empezar uno nuevo.
warning-keymap = mapa de teclas: { $detail }
warning-keymap-bad-keystrokes = mapa de teclas: pulsaciones no válidas { $keystrokes }

## Archivos
file-error-no-download = Este archivo no se puede descargar
file-error-download-failed = Ha fallado la descarga: { $reason }
file-error-needs-connection = Las subidas necesitan conexión: conéctate e inténtalo de nuevo (las subidas no se ponen en cola)
file-error-refused = { $reasons }
gif-upload-failed = No se ha podido descargar el GIF, así que no se ha enviado nada.

## Visor de archivos
media-viewer-meta = { $sender } en { $place } · { $time } · { $size }
media-viewer-meta-direct = { $sender } · { $time } · { $size }
media-viewer-dimensions = { $width } × { $height }
media-viewer-percent = { $value } %
media-viewer-zoom-in = Ampliar
media-viewer-zoom-out = Reducir
media-viewer-actual-size = Tamaño real
media-viewer-fit = Ajustar a la ventana
media-viewer-copy = Copiar imagen
media-viewer-copied = Imagen copiada
media-viewer-download = Descargar
media-viewer-open-external = Abrir en la app predeterminada
media-viewer-close = Cerrar el visor
media-viewer-today = Hoy { $time }
media-viewer-yesterday = Ayer { $time }
media-viewer-open-in-channel = Abrir en el canal
media-viewer-prev = Archivo anterior
media-viewer-next = Archivo siguiente
media-viewer-position = { $index } de { $count }
media-viewer-position-in = { $index } de { $count } en { $place }
media-viewer-loading = Cargando la imagen
media-viewer-failed = Esta imagen no se puede mostrar aquí. Ábrela en la app predeterminada.
media-viewer-pdf = PDF · { $size }
media-viewer-pdf-page = PDF · se muestra la primera página · { $size }
media-viewer-pdf-note = Parla no dibuja las páginas de un PDF. Abre el archivo en la app predeterminada para leerlo.

## Acerca de
about-version = Parla { $version }
about-licence = Licencia: MPL-2.0
about-privacy = Privacidad
about-terms = Condiciones
about-licences = Licencias de terceros
about-source = Código fuente
about-security = Informar de un problema de seguridad
about-name = Parla
about-tagline = Un cliente de chat de escritorio pequeño y rápido.
about-version-label = Versión
about-licence-label = Licencia
about-copy-version = Copiar información de versión
about-copied = Copiado
about-build-label = Compilación
about-updates-label = Actualizaciones
about-update-unknown = Aún sin comprobar
about-update-checking = Comprobando...
about-up-to-date = Estás al día
about-update-available = La versión { $version } está disponible
about-update-failed = No se pudo comprobar
about-check-updates = Buscar actualizaciones
about-made-by = Hecho por los colaboradores de Parla. Documentación CC-BY-4.0.

## Notificaciones
notification-action-reply = Responder
notification-action-mark-read = Marcar como leído
notification-title-channel = { $author } en #{ $channel }
notification-body-files =
    { $count ->
        [one] { $count } archivo
       *[other] { $count } archivos
    }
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
huddle-open-in = Abre este huddle en { $provider }
call-fallback-browser = No se pudo abrir la ventana de la llamada; se abrió en tu navegador
call-fallback-app = No se pudo abrir la ventana de la llamada; se abrió en la app del proveedor
call-native-fallback-browser = No se pudo unir con audio nativo; se abrió en tu navegador
call-native-fallback-app = No se pudo unir con audio nativo; se abrió en la app del proveedor
call-native-no-mic = El micrófono no está disponible; puedes escuchar pero no hablar
call-native-no-speaker = El altavoz no está disponible; revisa la salida de audio
call-person-unknown = Alguien
call-native-failed = La llamada terminó inesperadamente
call-helper-crashed = La ventana de la llamada se cerró inesperadamente
call-switch-title = ¿Salir del huddle actual y unirte a este?
call-switch-leave = Salir y unirme
call-switch-stay = Quedarme
call-window-title = Huddle en { $name }
call-window-title-empty = Huddle
call-window-empty = Nadie tiene la cámara activada
call-video-you = Tú
call-video-unavailable = No se ha podido activar la cámara
call-screen-unavailable = No se ha podido compartir la pantalla
call-video-permission = Parla no puede usar la cámara: permítelo en Ajustes del Sistema, Privacidad y seguridad, Cámara
call-screen-permission = Parla no puede grabar la pantalla: permítelo en Ajustes del Sistema, Privacidad y seguridad, Grabación de pantalla, y reinicia Parla
action-call-toggle-mute = Silenciar o activar el micrófono
action-call-leave = Salir del huddle
action-call-show-window = Mostrar la ventana de la llamada
action-call-toggle-video-window = Mostrar u ocultar la ventana de la llamada
action-call-toggle-keep-on-top = Mantener o no la ventana de la llamada en primer plano
action-call-show-mini-window = Mostrar la ventana mini de la llamada

## Llamadas
ring-title = { $caller } te llama a un huddle
ring-body = Huddle entrante
ring-join = Unirse
ring-decline = Rechazar
ring-missed-title = Huddle perdido de { $caller }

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

## Informes de fallos
crash-title = Parla se cerró de forma inesperada
crash-detail = Se guardó en este dispositivo un informe de lo que falló.
crash-privacy = Los informes nunca salen de este dispositivo. Los nombres, el texto de los mensajes y las rutas se quitan antes de guardar.
crash-open-folder = Abrir la carpeta de informes
crash-delete = Borrar el informe
crash-keep = Conservar
action-app-show-crash-reports = Mostrar informes de fallos

## Actualizaciones
update-available = Parla { $version } está disponible
update-download = Descargar
update-release-notes = Notas de la versión
update-skip = Omitir esta versión
update-up-to-date = Parla está actualizado
update-check-failed = No se pudo comprobar si hay actualizaciones
update-install = Actualizar
update-retry = Reintentar
update-downloading = Descargando Parla { $version }… { $percent }%
update-downloading-progress = Descargando { $version } · { $received } de { $total }
update-installing = Instalando Parla { $version }…
update-ready = Parla { $version } está listo. Reinicia para actualizar.
update-restart = Reiniciar para actualizar
update-ready-title = Actualización lista
update-ready-detail = Parla { $version } está instalado. Reinicia para usarlo; los borradores se conservan.
update-restart-now = Reiniciar ahora
update-later = Más tarde
update-toast-title = Parla { $version } está listo
update-toast-detail = Reinicia para actualizar. Tarda unos segundos.
update-toast-restart = Reiniciar
update-dismiss = Cerrar este aviso
update-download-failed = No se pudo descargar Parla { $version }
update-signature-invalid = Parla { $version } no superó la comprobación de la firma y no se instaló
update-install-failed = No se pudo instalar Parla { $version }

titlebar-back = Atrás
titlebar-forward = Adelante
titlebar-search = Buscar en { $workspace }
titlebar-search-plain = Buscar
titlebar-help = Ayuda

## Ventana de ajustes
settings-title = Ajustes
settings-open-file = Abrir settings.json
settings-search-placeholder = Buscar en los ajustes
settings-page-general = General
settings-page-appearance = Apariencia
settings-page-notifications = Notificaciones
settings-page-keymap = Teclas
settings-page-workspaces = Espacios de trabajo
settings-page-privacy = Privacidad y almacenamiento
settings-page-calls = Llamadas
settings-page-ai = IA
settings-page-plugins = Complementos
settings-page-mcp = MCP
settings-page-advanced = Avanzado
settings-footer-version = Parla { $version }
settings-footer-file = Archivo de ajustes: { $path }
settings-general-title = General
settings-general-subtitle = Idioma, inicio y cómo vive Parla en tu escritorio.
settings-language-title = Idioma
settings-language-desc = La aplicación sigue el idioma del sistema salvo que elijas otro. Las fechas y los números también lo siguen.
settings-language-label = Idioma de la interfaz
settings-language-system = Predeterminado del sistema
settings-language-system-named = Sistema ({ $language })
settings-startup-title = Inicio
settings-startup-desc = Parla no usa CPU en reposo, así que es seguro dejarlo abierto.
settings-login-label = Abrir Parla al iniciar sesión
settings-login-help = Se inicia oculto en la barra de menús
settings-login-help-tray = Se inicia oculto en la bandeja del sistema
settings-restore-label = Restaurar las ventanas de la última sesión
settings-restore-help = Se aplica la próxima vez que se inicie Parla.
settings-dock-title = Dock y barra de menús
settings-dock-desc = Dónde se muestra el icono de Parla en macOS.
settings-dock-always = Dock y barra de menús
settings-dock-always-desc = Siempre visible en ambos.
settings-dock-window = Dock con ventana
settings-dock-window-desc = Icono en el Dock solo mientras hay una ventana abierta.
settings-dock-never = Solo barra de menús
settings-dock-never-desc = Sin icono en el Dock.
settings-tray-title = Icono de la bandeja
settings-tray-desc = Linux no tiene Dock: el icono de Parla vive en la bandeja del sistema.
settings-tray-label = Mostrar Parla en la bandeja del sistema
settings-tray-help = Al cerrar la ventana, Parla sigue funcionando ahí.
settings-messages-title = Mensajes
settings-messages-desc = Cómo se muestran la hora y los archivos multimedia en las conversaciones.
settings-clock-label = Reloj
settings-clock-24 = 24 horas · 16:42
settings-clock-12 = 12 horas · 4:42 PM
settings-images-label = Imágenes en línea
settings-images-always = Siempre
settings-images-click = Al hacer clic
settings-images-never = Nunca
settings-updates-title = Actualizaciones
settings-updates-desc = Versiones firmadas del proyecto, comprobadas una vez al día.
settings-updates-auto = Buscar actualizaciones automáticamente
settings-updates-status = Estás en la última versión, { $version }.
settings-updates-current = Tienes la versión { $version }.
settings-updates-checked = Comprobado a las { $time }.
settings-updates-checked-today = Comprobado hoy a las { $time }.
settings-updates-status-checked = { $status } { $checked }
settings-updates-check-now = Buscar ahora
settings-error-write = No se pudo guardar settings.json: { $reason }
settings-error-not-object = settings.json no es un objeto JSON, así que no se guardó nada. Corrige el archivo o bórralo.
settings-appearance-title = Apariencia
settings-appearance-subtitle = Haz Parla tuyo. Los cambios se aplican al instante y se guardan en settings.json.
settings-theme-title = Tema
settings-theme-desc = Sigue el sistema o fija uno. Cada modo tiene su propio tema.
settings-theme-system = Sistema
settings-theme-light = Claro
settings-theme-dark = Oscuro
settings-theme-kind-built-in = Integrado
settings-theme-kind-yours = Tuyo
settings-theme-import = Importar tema…
settings-theme-import-error = No se pudo importar el tema: { $reason }
settings-theme-edit = Personalizar
theme-editor-fork-name = { $base } (personalizado)
theme-editor-back = Volver a Apariencia
theme-editor-unsaved = Sin guardar
theme-editor-meta = Derivado de { $base } · themes/{ $file } · { $count ->
    [one] 1 token cambiado
   *[other] { $count } tokens cambiados
}
theme-editor-reset = Restablecer
theme-editor-save = Guardar
theme-editor-save-error = No se pudo guardar el tema: { $reason }
theme-editor-groups = Grupos de tokens
theme-editor-preview = Vista previa
theme-editor-json = JSON
theme-editor-contrast-base = Base
theme-editor-contrast-pass = AA { $ratio }:1
theme-editor-contrast-fail = Falla { $ratio }:1
theme-editor-invalid = No es un color hexadecimal
theme-editor-changed = Cambiado
theme-editor-preview-workspace = Northwind
theme-editor-preview-unreads = No leídos
theme-editor-preview-channel-1 = diseño
theme-editor-preview-channel-2 = escritorio
theme-editor-preview-channel-3 = novedades
theme-editor-preview-message = La barra lateral tiene colores nuevos.
theme-editor-preview-mention = @Ada
theme-editor-preview-reply = queda genial
theme-editor-group-surfaces = Superficies
theme-editor-group-text = Texto
theme-editor-group-accent = Acento
theme-editor-group-sidebar = Barra lateral
theme-editor-group-mentions = Menciones
theme-editor-group-presence = Presencia
theme-editor-group-status = Estado
theme-editor-group-logo = Logotipo
theme-editor-against-text = El contraste se comprueba contra el color del texto
theme-editor-against-background = El contraste se comprueba contra el fondo de la app
theme-editor-against-sidebar = El contraste se comprueba contra el fondo de la barra lateral
theme-editor-against-mention = El contraste se comprueba contra la etiqueta de mención
theme-editor-against-logo = El contraste se comprueba contra el fondo del logotipo
theme-editor-token-app-background = Fondo de la app
theme-editor-token-surface = Superficie
theme-editor-token-raised = Superficie elevada
theme-editor-token-panel = Panel
theme-editor-token-sunken = Hundido
theme-editor-token-text = Texto
theme-editor-token-muted = Atenuado
theme-editor-token-subtle = Sutil
theme-editor-token-link = Enlace
theme-editor-token-code = Código
theme-editor-token-accent = Acento
theme-editor-token-on-accent = Texto sobre acento
theme-editor-token-soft-accent = Acento suave
theme-editor-token-on-soft-accent = Texto sobre acento suave
theme-editor-token-focus-ring = Anillo de foco
theme-editor-token-signal = Señal
theme-editor-token-background = Fondo
theme-editor-token-text-strong = Texto, intenso
theme-editor-token-active-row = Fila activa
theme-editor-token-rail = Riel
theme-editor-token-chip = Etiqueta
theme-editor-token-chip-text = Texto de la etiqueta
theme-editor-token-mentioned-row = Fila con mención
theme-editor-token-active = Activo
theme-editor-token-away = Ausente
theme-editor-token-success = Éxito
theme-editor-token-warning = Aviso
theme-editor-token-danger = Peligro
theme-editor-token-info = Información
theme-editor-token-bubble = Burbuja
theme-editor-token-accent-1 = Acento 1
theme-editor-token-accent-2 = Acento 2
theme-editor-token-accent-3 = Acento 3
settings-accent-title = Acento
settings-accent-desc = Botones, foco y selección. Todos los ajustes cumplen AA en claro y oscuro.
settings-accent-brand = Marca
settings-accent-ember = Brasa
settings-accent-amber = Ámbar
settings-accent-coral = Coral
settings-accent-ink = Tinta
settings-accent-high-contrast = El alto contraste está activado, así que el acento no cambia.
settings-composer-title = Editor de mensajes
settings-composer-desc = Cómo envía el cuadro de mensaje.
settings-send-key-row = Tecla de envío
settings-send-key-row-desc = Con Intro, Mayús-Intro hace un salto de línea; con ⌘⏎, lo hace Intro.
settings-send-key-enter = Intro envía
settings-send-key-cmd-enter-mac = ⌘⏎ envía
settings-send-key-cmd-enter = Ctrl+⏎ envía
settings-density-title = Densidad
settings-density-desc = Altura de las filas en la barra lateral y espaciado de los mensajes.
settings-density-compact = Compacta
settings-density-cozy = Cómoda
settings-typography-title = Tipografía
settings-typography-desc = Fuentes de la interfaz y del código. Cualquier fuente instalada sirve.
settings-font-interface = Fuente de la interfaz
settings-text-size = Tamaño del texto
settings-font-code = Fuente del código
settings-typography-px = { $size } px
settings-sidebar-title = Barra lateral
settings-sidebar-desc = Qué muestra la lista de conversaciones.
settings-sidebar-unreads = Mostrar la sección Sin leer
settings-messages-avatars = Mostrar avatares en los mensajes
settings-sidebar-sort = Ordenar conversaciones
settings-sidebar-sort-alpha = A–Z
settings-sidebar-sort-recent = Recientes
settings-appearance-footer = Cada elección se escribe en settings.json. Los temas son archivos JSON: comparte el tuyo o suelta el de otra persona en la carpeta de temas.
settings-appearance-reset = Restablecer valores predeterminados
settings-preview-title = Vista previa
settings-preview-unreads = Sin leer
settings-preview-message = Tokens publicados.
settings-preview-mention = mira esto
settings-preview-caption = { $theme } · acento { $accent } · { $density }
settings-notifications-title = Notificaciones
settings-notifications-subtitle = Decide qué te llega, cómo suena y cuándo Parla guarda silencio.
settings-desktop-title = Notificaciones de escritorio
settings-desktop-desc = Notificaciones nativas de tu sistema.
settings-desktop-all = Todos los mensajes
settings-desktop-all-desc = Cada mensaje nuevo
settings-desktop-mentions = Menciones y mensajes directos
settings-desktop-mentions-desc = Recomendado
settings-desktop-none = Ninguna
settings-desktop-none-desc = Solo distintivos
settings-preview-label = Mostrar vista previa de los mensajes
settings-preview-help = Desactivado: la notificación solo indica quién escribió y dónde.
settings-keywords-title = Palabras clave
settings-keywords-desc = Trata estas palabras como una mención.
settings-keywords-add = Añade una palabra clave...
settings-sound-title = Sonido
settings-sound-desc = El sonido propio de Parla. El volumen sigue al sistema.
settings-sound-label = Reproducir un sonido en las notificaciones
settings-quiet-title = Horas de silencio
settings-quiet-desc = Pausa las notificaciones según un horario. Las menciones siguen marcando.
settings-quiet-from = Desde
settings-quiet-to = hasta
settings-quiet-mon = L
settings-quiet-mon-name = lunes
settings-quiet-tue = M
settings-quiet-tue-name = martes
settings-quiet-wed = X
settings-quiet-wed-name = miércoles
settings-quiet-thu = J
settings-quiet-thu-name = jueves
settings-quiet-fri = V
settings-quiet-fri-name = viernes
settings-quiet-sat = S
settings-quiet-sat-name = sábado
settings-quiet-sun = D
settings-quiet-sun-name = domingo
settings-time-placeholder = HH:MM
settings-time-invalid = Usa una hora de 24 horas, como 08:30
settings-huddles-title = Huddles
settings-huddles-desc = Huddles entrantes de mensajes directos.
settings-huddles-ring = Sonar en los huddles directos entrantes
settings-unit-mb = MB
settings-unit-days = días
settings-unit-messages = mens.
settings-unit-minutes = min
settings-applies-on-restart = Se aplica la próxima vez que se inicie Parla.
settings-ai-title = IA
settings-ai-subtitle = Resúmenes, puesta al día y Preguntar con un modelo en este ordenador. Desactivado hasta que lo actives.
settings-ai-switch-title = Funciones de IA
settings-ai-switch-desc = Mientras esté desactivado, no se envía nada a ningún modelo.
settings-ai-enabled = Usar funciones de IA
settings-ai-enabled-help = Se comunica con el servidor de modelos que elijas abajo.
settings-ai-providers-title = Proveedor
settings-ai-providers-desc = Por ahora, solo servidores locales. Los proveedores remotos llegarán más adelante.
settings-ai-provider-ollama = Ollama
settings-ai-provider-lmstudio = LM Studio
settings-ai-provider-openai-compatible = Compatible con OpenAI
settings-ai-provider-anthropic = Anthropic
settings-ai-provider-openai = OpenAI
settings-ai-provider-google = Google
settings-ai-tag-local = Local
settings-ai-tag-custom = Personalizado
settings-ai-tag-remote = Remoto
settings-ai-not-available = Aún no disponible
settings-ai-connection-title = Conexión
settings-ai-connection-desc = Dónde escucha el servidor y qué modelos usa.
settings-ai-endpoint = Endpoint
settings-ai-endpoint-help = La dirección del servidor. Pulsa Intro para guardarla.
settings-ai-endpoint-placeholder = http://localhost:11434
settings-ai-endpoint-save = Guardar
settings-ai-key = Clave de API
settings-ai-key-help = Solo si el servidor la pide. Se envía solo a este servidor y se guarda en el llavero del sistema, nunca en settings.json.
settings-ai-key-saved-help = Hay una clave guardada para este servidor. Pega otra para sustituirla.
settings-ai-key-placeholder = Pega la clave de API del servidor
settings-ai-key-save = Guardar
settings-ai-key-remove = Quitar
settings-ai-key-saved = Clave guardada
settings-ai-key-failed = No se ha podido guardar la clave. Inténtalo de nuevo.
settings-ai-model = Modelo de chat
settings-ai-model-help = Lo usan la puesta al día, los resúmenes y Preguntar.
settings-ai-model-none = Elige un modelo
settings-ai-no-models = No hay modelos en la lista. Pulsa Actualizar.
settings-ai-embeddings = Modelo de embeddings
settings-ai-embeddings-help = Se usa para la búsqueda semántica en Preguntar.
settings-ai-refresh = Actualizar
settings-ai-test = Probar conexión
settings-ai-status-off = La IA está desactivada
settings-ai-status-checking = Comprobando…
settings-ai-status-connected = { $count ->
    [one] Conectado · 1 modelo
   *[other] Conectado · { $count } modelos
}
settings-ai-privacy-title = Privacidad
settings-ai-privacy-desc = Qué sale de este ordenador.
settings-ai-local-note = Parla solo envía mensajes al endpoint de arriba, y solo cuando usas una función de IA. Un servidor en este ordenador lo mantiene todo en él.
settings-ai-remote-warning = { $endpoint } no está en este ordenador: el texto que envíes a las funciones de IA sale de él.
settings-mcp-title = Servidor MCP local
settings-mcp-subtitle = Deja que las herramientas de IA de este ordenador lean y, si lo permites, actúen en tus espacios de trabajo. Desactivado por defecto.
settings-mcp-server-title = Servidor MCP local
settings-mcp-server-desc = Los clientes solo llegan a Parla a través de él, en este ordenador.
settings-mcp-enabled = Ejecutar el servidor MCP
settings-mcp-running = En ejecución
settings-mcp-off = Desactivado
settings-mcp-connect-title = Conectar un cliente
settings-mcp-connect-desc = Cómo hablan los clientes con Parla.
settings-mcp-config = Configuración del cliente
settings-mcp-config-help = Copia una configuración que lanza esta copia de Parla.
settings-mcp-copy-config = Copiar configuración del cliente
settings-mcp-copied = Copiado
settings-mcp-workspaces-title = Espacios de trabajo
settings-mcp-workspaces-desc = Los clientes solo ven los espacios de trabajo que compartes.
settings-mcp-no-workspaces = Aún no has iniciado sesión en ningún espacio de trabajo.
settings-mcp-ws-enabled = Compartir con clientes MCP
settings-mcp-ws-writes = Permitir acciones de escritura
settings-mcp-ws-confirm = Preguntar antes de cada escritura
settings-mcp-tools-title = Herramientas · { $count }
settings-mcp-tools-desc = Lo que puede llamar un cliente. Las de escritura necesitan Permitir acciones de escritura.
settings-mcp-tool-read = LECTURA
settings-mcp-tool-write = ESCRITURA
settings-mcp-audit-title = Registro de auditoría
settings-mcp-audit-desc = Cada llamada a una herramienta, guardada en este ordenador.
settings-mcp-audit = Actividad de agentes
settings-mcp-audit-help = Llamadas, decisiones y resultados.
settings-mcp-audit-open = Abrir el registro
settings-calls-title = Llamadas y huddles
settings-calls-subtitle = El timbre, los dispositivos y cómo te unes.
settings-calls-ringing-title = Timbre
settings-calls-ringing-desc = Cuando alguien inicia un huddle contigo en un mensaje directo.
settings-calls-ring = Sonar en los huddles directos entrantes
settings-calls-ringtone = Tono
settings-calls-ringtone-chime = Campanilla de Parla
settings-calls-ringtone-none = Silencio (solo el aviso)
settings-calls-join-title = Unirse con
settings-calls-join-desc = Las llamadas de otros servicios siempre se abren en su propia app.
settings-calls-join-native = Audio de Parla
settings-calls-join-window = Ventana de Parla
settings-calls-join-browser = Navegador
settings-calls-join-provider = App del proveedor
settings-calls-join-help = El audio de Parla se une sin ventana; si no puede conectar, Parla prueba la ventana, luego el navegador y luego la app del proveedor.
settings-calls-mute = Silenciar el micrófono al unirte
settings-calls-devices-title = Dispositivos
settings-calls-devices-desc = Para las llamadas de Parla. Un micrófono o altavoz nuevo se aplica al momento en la llamada en curso; una cámara nueva, la próxima vez que se encienda.
settings-calls-input = Micrófono
settings-calls-output = Altavoz
settings-calls-test-sound = Sonido de prueba
settings-calls-test-sound-help = Reproduce una vez el aviso de llamada por la salida del sistema.
settings-calls-test-sound-play = Reproducir
settings-calls-device-default = Predeterminado del sistema
settings-calls-camera = Cámara
settings-calls-mic-test = Probar micrófono
settings-calls-mic-test-help = Muestra el nivel de entrada mientras está activo. No se graba nada.
settings-calls-mic-test-start = Probar
settings-calls-mic-test-stop = Detener
settings-calls-mic-level = Nivel de entrada
settings-calls-mic-denied = El acceso al micrófono está desactivado para Parla.
settings-calls-mic-failed = No se pudo abrir el micrófono.
settings-calls-open-system-settings = Abrir Ajustes del Sistema
settings-calls-preview-title = Vista previa de la cámara
settings-calls-preview-off = Cámara apagada. Enciéndela para verla.
settings-calls-preview-starting = Encendiendo la cámara…
settings-calls-preview-denied = El acceso a la cámara está desactivado para Parla.
settings-calls-preview-failed = No se pudo encender la cámara.
settings-calls-preview-start = Activar vista previa
settings-calls-preview-stop = Detener vista previa
settings-calls-preview-note = La vista previa solo funciona mientras esta página está abierta y apaga la cámara al salir de ella.
settings-accounts-title = Espacios de trabajo y privacidad
settings-accounts-subtitle = Tus sesiones, lo que Parla guarda en este ordenador y cómo está protegido.
settings-accounts-list-title = Espacios de trabajo
settings-accounts-list-desc = Cada espacio de trabajo tiene su propia sesión.
settings-accounts-meta = { $org } · { $user }
settings-accounts-add = Añadir espacio de trabajo
settings-accounts-encrypted = Cifrado
settings-accounts-none = No has iniciado sesión en ningún espacio de trabajo.
settings-accounts-connected = Conectado
settings-accounts-expired = Sesión caducada
settings-accounts-stopped = Sin conexión
settings-accounts-sign-in = Volver a iniciar sesión
settings-accounts-sign-out = Cerrar sesión
settings-accounts-sign-out-title = ¿Cerrar sesión en { $name }?
settings-accounts-sign-out-detail = Parla borra el inicio de sesión guardado de este espacio de trabajo. Vuelve a iniciar sesión para usarlo.
settings-accounts-credentials-title = Credenciales y diagnósticos
settings-accounts-credentials-banner = Parla inicia sesión con tu propia sesión web. Solo se comunica con tus espacios de trabajo y nunca con un servidor de Parla.
settings-accounts-credentials-in = Credenciales guardadas en
settings-accounts-credentials-macos = Llavero de macOS
settings-accounts-credentials-system = Llavero del sistema
settings-accounts-credentials-dev = Archivo de credenciales de desarrollo
settings-accounts-export-title = Exportar diagnósticos
settings-accounts-export-help = Registros y tiempos. Los tokens, nombres y textos de mensajes están ocultos.
settings-accounts-export = Exportar
settings-store-title = Almacén local
settings-store-desc = Los mensajes se guardan en caché en una base de datos cifrada por espacio de trabajo.
settings-store-cache = Límite de la caché
settings-store-retention = Guardar los mensajes durante
settings-store-clear-label = Vaciar la caché
settings-store-clear-help = Borra los mensajes en caché; cada espacio de trabajo vuelve a cargar.
settings-privacy-title = Privacidad
settings-privacy-desc = Cómo protege Parla lo que guarda en este dispositivo.
settings-lock-idle = Bloquear el almacén en inactividad
settings-lock-idle-help = Tras este tiempo sin actividad, Parla cierra el almacén cifrado, quita sus claves de la memoria y cubre sus ventanas hasta que lo desbloquees. Se aplica al momento.
settings-lock-off = No
settings-lock-minutes = { $n } min
settings-lock-hour = 1 hora
settings-crash = Informes de fallos
settings-crash-help = Un informe sin datos sensibles se queda en este dispositivo y nunca se envía. Preguntar ofrece mostrarlo o eliminarlo en el siguiente inicio.
settings-crash-off = No
settings-crash-ask = Preguntar siempre
settings-crash-local = Guardar en local
settings-store-clear = Vaciar la caché
settings-store-clear-title = ¿Vaciar la caché de mensajes?
settings-store-clear-detail = Cada espacio de trabajo borra sus mensajes en caché y sus borradores y vuelve a cargar desde el servidor.
settings-danger-title = Zona de peligro
settings-danger-desc = No se puede deshacer.
settings-danger-delete = Borrar los datos locales y cerrar todas las sesiones
settings-danger-delete-help = Quita los espacios de trabajo, los inicios de sesión, las claves y los complementos. Tú eliges si los ajustes se quedan.
settings-danger-delete-button = Borrar…
settings-danger-reset-label = Restablecer todos los ajustes
settings-danger-reset-help = Vuelve a los valores por defecto. Los archivos de temas y de atajos se quedan en el disco.
settings-danger-reset = Restablecer ajustes
settings-danger-reset-title = ¿Restablecer todos los ajustes?
settings-danger-reset-detail = settings.json vuelve a los valores por defecto comentados. Tus temas y keymap.json se conservan.
settings-advanced-title = Avanzado
settings-advanced-subtitle = Memoria, registros y recuperación. Los valores por defecto mantienen Parla ligero; cámbialos solo si lo necesitas.
settings-memory-title = Memoria
settings-memory-desc = Límites superiores. Parla nunca crece más allá.
settings-advanced-image-cache = Caché de imágenes
settings-advanced-image-cache-help = Se aplica la próxima vez que se inicie Parla.
settings-advanced-message-window = Mensajes en memoria por conversación
settings-advanced-lean = Modo ligero tras ocultar la ventana durante
settings-step-cache-dec = Reducir el límite de la caché
settings-step-cache-inc = Aumentar el límite de la caché
settings-step-retention-dec = Guardar los mensajes menos tiempo
settings-step-retention-inc = Guardar los mensajes más tiempo
settings-step-image-cache-dec = Reducir la caché de imágenes
settings-step-image-cache-inc = Aumentar la caché de imágenes
settings-step-message-window-dec = Guardar menos mensajes en memoria
settings-step-message-window-inc = Guardar más mensajes en memoria
settings-step-lean-dec = Pasar antes al modo ligero
settings-step-lean-inc = Pasar más tarde al modo ligero
action-app-open-settings-file = Abrir settings.json

## Menu bar
action-app-hide = Ocultar Parla
action-app-hide-others = Ocultar otras
action-app-show-all = Mostrar todo
action-app-minimize = Minimizar
action-app-zoom = Ampliar
action-app-close-window = Cerrar ventana
action-app-bring-all-to-front = Traer todo al frente
action-app-open-docs = Documentación de Parla
action-app-open-keyboard-shortcuts = Atajos de teclado
action-app-report-issue = Informar de un problema
menu-settings = Ajustes…
menu-file = Archivo
menu-edit = Edición
menu-view = Visualización
menu-go = Ir
menu-window = Ventana
menu-open-workspace-in-new-window = Abrir espacio de trabajo en una ventana nueva
menu-help = Ayuda
menu-undo = Deshacer
menu-redo = Rehacer
menu-cut = Cortar
menu-copy = Copiar
menu-paste = Pegar
menu-select-all = Seleccionar todo
shell-switch-to = Cambiar a { $workspace }
shell-dm-unsupported = Todavía no se puede escribir a { $person } desde aquí.
shell-dm-failed = No se pudo abrir una conversación con { $person }: { $reason }
shell-admin-failed = No ha funcionado: { $reason }
shell-join-failed = No te has podido unir al canal
shell-invite-title = Añadir personas a #{ $channel }
shell-invite-person-failed = { $person }: { $reason }
shell-leave-title = ¿Salir de #{ $channel }?
shell-leave-body = Puedes volver a unirte desde Explorar canales.
shell-leave-body-private = Es privado: necesitarás una invitación para volver.
shell-leave-ok = Salir
shell-archive-title = ¿Archivar #{ $channel }?
shell-archive-body = Nadie podrá publicar en él. Sus mensajes seguirán pudiéndose leer y buscar.
shell-archive-ok = Archivar

## Keyboard shortcuts (the sheet and the Settings Keymap page)
shortcuts-area-navigation = Navegación
shortcuts-area-messages = Mensajes
shortcuts-area-composer = Redactor
shortcuts-area-calls = Llamadas
shortcuts-area-app = App y ventanas
shortcuts-workspace-range = Cambiar al espacio de trabajo 1–9
shortcuts-area-text = Edición de texto
settings-keymap-subtitle-before = Cada acción tiene un atajo que puedes cambiar. Tus atajos están en{" "}
settings-keymap-subtitle-after = {" "}y se aplican sobre los predeterminados.
settings-keymap-open-file = Abrir keymap.json
settings-keymap-search = Buscar por acción o teclas
settings-keymap-search-by-keys = Buscar por teclas
settings-keymap-count = { $shown } de { $total } acciones
settings-keymap-filter-all = Todas
settings-keymap-filter-changed = Cambiadas
settings-keymap-filter-conflicts = Conflictos · { $count }
settings-keymap-needs-modifier = Añade un modificador como Cmd, Ctrl o Alt: aquí una tecla sola se activaría mientras escribes.
settings-keymap-shadow = También ejecuta { $action }. Mientras { $context } tiene el foco, gana su atajo.
settings-keymap-col-action = Acción
settings-keymap-col-shortcut = Atajo
settings-keymap-col-context = Contexto
settings-keymap-col-source = Origen
settings-keymap-context-any = En cualquier lugar
settings-keymap-context-composer = Redactor
settings-keymap-context-composer-send = Redactor (atajo de envío)
settings-keymap-context-message = Mensaje (con foco)
settings-keymap-context-sidebar = Barra lateral
settings-keymap-context-workspace = Espacio de trabajo
settings-keymap-context-text-input = Campo de texto
settings-keymap-context-picker = Selector
settings-keymap-context-confirm-write = Confirmar escritura
settings-keymap-source-default = Predeterminado
settings-keymap-source-user = Tú
settings-keymap-source-editing = Editando
settings-keymap-unbound = Sin asignar
settings-keymap-edit-label = Cambiar el atajo de { $action }
settings-keymap-press-keys = Pulsa las teclas…
settings-keymap-save = Guardar
settings-keymap-cancel = Cancelar
settings-keymap-reset = Restablecer
settings-keymap-conflict = También ejecuta { $action } aquí. Al guardar, lo sustituye.
settings-keymap-footer = Intro guarda y Esc cancela; Tab no se puede grabar. Una segunda tecla crea una secuencia como Cmd-K Cmd-S. Los contextos se anidan: los atajos del redactor ganan a los globales mientras escribes.
settings-keymap-error-not-array = keymap.json no es un array JSON, así que no se guardó nada. Corrige el archivo o bórralo.

settings-logs-title = Registros y diagnóstico
settings-logs-desc = Los tokens, las cookies y el texto de los mensajes no entran en el registro ni en la exportación.
settings-log-level = Nivel de registro
settings-log-level-help = Cuánto escribe Parla en su registro. Se aplica al instante.
settings-log-error = Error
settings-log-info = Info
settings-log-debug = Depuración
settings-open-logs = Abrir la carpeta de registros
settings-open-logs-label = Registros
settings-open-logs-help = Muestra parla.log en tu gestor de archivos.
settings-export-diagnostics = Exportar…
settings-export-label = Diagnóstico redactado para un informe de error
settings-export-help = Guarda un archivo de texto con la versión, los ajustes, las últimas líneas del registro, los contadores y el último informe de fallos, y lo muestra. Léelo antes de compartirlo.
settings-error-export = No se pudo exportar el diagnóstico: { $reason }
lock-title = Parla está bloqueado
lock-detail = Parla cerró el almacén cifrado tras un rato sin uso. Desbloquéalo para abrirlo de nuevo con la clave de tu llavero.
lock-unlock = Desbloquear
lock-error = No se pudo leer la clave del almacén cifrado del llavero. Vuelve a pulsar Desbloquear.

code-viewer-meta = { $sender } en { $place } · { $time }
code-viewer-meta-direct = { $sender } · { $time }
code-viewer-jump = Ir al mensaje
code-viewer-wrap = Ajustar
code-viewer-line-numbers = Números de línea
code-viewer-copy = Copiar
code-viewer-copied = Copiado
code-viewer-download = Descargar
code-viewer-encoding = UTF-8
code-viewer-eol-lf = LF
code-viewer-eol-crlf = CRLF
code-viewer-indent-spaces = Espacios: { $count }
code-viewer-indent-tabs = Tabulaciones
code-viewer-find-placeholder = Buscar en el archivo
code-viewer-find-count = { $index } de { $count }
code-viewer-find-count-capped = { $index } de { $count }+
code-viewer-find-none = Sin resultados
code-viewer-find-count-label = Coincidencia { $index } de { $count }
code-viewer-find-count-label-capped = Coincidencia { $index } de más de { $count }
code-viewer-region =
    { $count ->
        [one] Código, 1 línea
       *[other] Código, { $count } líneas
    }
code-viewer-find-prev = Coincidencia anterior
code-viewer-find-next = Coincidencia siguiente
code-viewer-find-close = Cerrar la búsqueda
code-viewer-loading = Cargando el archivo completo
code-viewer-failed = No se pudo cargar el archivo completo; se muestra la vista previa.
code-viewer-failed-empty = No se pudo cargar este archivo. Descárgalo.
code-viewer-too-large = Este archivo es demasiado grande para mostrarlo aquí. Descárgalo.
code-viewer-not-text = Este archivo no es texto. Descárgalo.
code-viewer-lines =
    { $count ->
        [one] 1 línea
       *[other] { $count } líneas
    }

# Búsqueda de GIF (la página Plugins)
settings-gif-title = Complementos
settings-gif-subtitle = Complementos WebAssembly aislados para buscar GIF y previsualizar enlaces. Cada uno recibe solo los permisos que indica su tarjeta.
settings-open-plugins-folder = Abrir la carpeta de complementos
settings-gif-providers-title = Búsqueda de GIF
settings-gif-providers-desc = Nada sale de tu ordenador hasta que añadas una clave y actives un proveedor. Las claves se guardan en el llavero del sistema, nunca en settings.json.
settings-gif-no-providers = Esta compilación no incluye ningún proveedor de GIF.
settings-gif-enabled = Usar este proveedor
settings-gif-key = Clave de API
settings-gif-key-saved = Clave guardada
settings-gif-key-help = Se guarda en el llavero del sistema, nunca en settings.json.
settings-gif-key-placeholder = Pega tu clave de API
settings-gif-save = Guardar
settings-gif-remove = Quitar
settings-gif-get-key = Obtener una clave de API
settings-gif-hosts = Se comunica con { $hosts }
settings-gif-send-title = Envío
settings-gif-send-desc = Cómo llega a la conversación el GIF que eliges.
settings-gif-rating = Clasificación máxima
settings-gif-rating-help = Los proveedores que filtran por clasificación ocultan lo que supera este límite.
settings-gif-send-as = Enviar GIF como
settings-gif-send-help = Subir descarga el GIF y lo envía como archivo; con enlace solo se envía la dirección.
settings-gif-order-title = Orden de las pestañas
settings-gif-order-desc = El selector de GIF muestra sus pestañas en este orden.
settings-gif-order-up = Subir { $title }
settings-gif-order-down = Bajar { $title }
settings-gif-folder = Carpeta de Mis GIF
settings-gif-folder-help = La pestaña Mis GIF muestra los GIF más recientes de esta carpeta cada vez que se abre.
settings-gif-folder-none = No has elegido ninguna carpeta
settings-gif-folder-choose = Elegir…
settings-gif-folder-clear = Quitar
settings-gif-version = v{ $version }
settings-gif-update = Actualizar a { $version }
settings-gif-send-link = Enlace
settings-gif-send-upload = Subida
settings-gif-key-failed = No se ha podido guardar la clave. Inténtalo de nuevo.
settings-gif-unavailable = La búsqueda de GIF no está disponible en esta compilación.
settings-gif-install = Instalar
settings-gif-uninstall = Desinstalar
settings-gif-install-first = Instala { $title } para añadir una clave.
settings-gif-install-failed = No se ha podido instalar el complemento. Inténtalo de nuevo; el registro tiene los detalles.
settings-gif-uninstall-failed = No se ha podido desinstalar el complemento. Inténtalo de nuevo.

# Vistas previas de enlaces (la página Complementos)
settings-plugin-renderer-heading = Vistas previas de enlaces
settings-plugin-renderer-desc = Complementos que añaden vistas previas debajo de los mensajes. Lean los enlaces localmente mediante los programas que autorizas.
settings-plugin-github-title = Vista previa de GitHub
settings-plugin-github-desc = Muestra pull requests, incidencias, confirmaciones y archivos de GitHub como vistas previas debajo de los mensajes. Usa tu comando local gh y puede publicar una respuesta o una revisión cuando lo pides.
settings-plugin-enabled = Activar este complemento
settings-plugin-install = Instalar
settings-plugin-uninstall = Desinstalar
settings-plugin-install-failed = No se ha podido instalar el complemento. Inténtalo de nuevo; el registro tiene los detalles.
settings-plugin-uninstall-failed = No se ha podido desinstalar el complemento. Inténtalo de nuevo.
settings-plugins-browse = Explorar complementos
settings-plugins-install-file = Instalar desde archivo…
settings-plugins-local-heading = Instalados desde archivos
settings-plugins-local-desc = Complementos que instalaste desde un archivo .parlaplugin. No tienen la suma de comprobación verificada y nunca se actualizan solos.
settings-plugins-local-source = Archivo local
settings-plugins-local-version = v{ $version }
settings-plugins-file-not-package = Ese archivo no es un paquete de complemento de Parla (.parlaplugin).
settings-plugins-file-too-large = Ese paquete de complemento supera el límite de tamaño.
settings-plugins-file-invalid = Ese paquete de complemento está dañado o no es válido.
settings-plugins-file-official = Ese paquete usa el id de un complemento oficial. Instala los complementos oficiales desde Explorar complementos.
settings-plugins-file-installed = Ya hay un complemento instalado con ese id. Desinstálalo primero.
settings-plugins-file-runs-programs = Ese complemento pide ejecutar programas en tu ordenador, algo que solo pueden hacer los complementos oficiales.
settings-plugins-file-newer-app = Ese complemento necesita una versión más reciente de Parla.
settings-plugins-file-failed = No se ha podido instalar el complemento desde ese archivo. Inténtalo de nuevo.
plugin-browser-back = Complementos
plugin-browser-title = Explorar complementos
plugin-browser-subtitle = Complementos oficiales, compilados desde el código fuente y verificados con esta versión. Al instalar uno se te pregunta primero y se indica lo que puede hacer.
plugin-browser-tab-discover = Descubrir
plugin-browser-tab-installed = Instalados
plugin-browser-tab-updates = Actualizaciones
plugin-browser-categories = Categorías
plugin-browser-category-media = Búsqueda de GIF
plugin-browser-category-renderer = Vistas previas de enlaces
plugin-browser-source = Catálogo oficial, paquetes verificados de esta versión.
plugin-browser-search = Buscar complementos
plugin-browser-official = Oficial
plugin-browser-install = Instalar
plugin-browser-installed = Instalado
plugin-browser-update = Actualizar a { $version }
plugin-browser-unavailable = No incluido en esta versión
plugin-browser-program-missing = No se ha encontrado { $program }. Instálalo o indica su ruta en la página Complementos.
plugin-browser-install-failed = No se ha podido instalar el complemento. Inténtalo de nuevo; el registro tiene los detalles.
settings-plugin-install-program-missing = No se ha encontrado { $program }. Instálalo o indica su ruta abajo.
plugin-install-error-not-in-build = Este complemento no está disponible en esta versión de Parla.
plugin-install-error-offline = No se ha podido conectar con GitHub para descargar el complemento. Comprueba la conexión e inténtalo de nuevo.
plugin-install-error-not-published = No se ha encontrado en GitHub el paquete del complemento para esta versión de Parla.
plugin-install-error-download = La descarga del complemento ha fallado. Inténtalo más tarde.
plugin-install-error-verification = El complemento descargado no ha superado la verificación, así que no se ha instalado.
plugin-install-error-newer-app = Este complemento necesita una versión más reciente de Parla.
plugin-install-error-grant-changed = Los permisos del complemento o la ubicación de su programa han cambiado antes de Instalar. Inténtalo de nuevo.
plugin-install-error-blocked = Este complemento está bloqueado y no se puede instalar.
plugin-install-error-already-installed = Este complemento ya está instalado.
plugin-browser-empty-title = Ningún complemento coincide
plugin-browser-empty-hint = Prueba con otra palabra o categoría.
plugin-browser-updates-empty-title = Todo está al día
plugin-browser-updates-empty-hint = Tus complementos instalados coinciden con las versiones de esta versión de la app.
plugin-browser-installed-empty-title = No hay complementos instalados
plugin-browser-installed-empty-hint = Instala uno desde Descubrir.
plugin-browser-about-giphy = Busca en GIPHY y envía GIF desde el editor.
plugin-browser-about-klipy = Busca en KLIPY y envía GIF desde el editor.
plugin-browser-about-github-previewer = Muestra vistas previas de enlaces de GitHub con tu gh local.
plugin-browser-chip-network = { $count ->
    [one] red · 1 host
   *[other] red · { $count } hosts
}
plugin-browser-chip-reads = { $count ->
    [one] lee · 1 área
   *[other] lee · { $count } áreas
}
plugin-browser-chip-writes = { $count ->
    [one] escribe · 1 área
   *[other] escribe · { $count } áreas
}
plugin-browser-chip-exec = exec · { $program }
plugin-browser-chip-panel = panel
plugin-browser-chip-windows = ventanas
plugin-browser-chip-storage = almacenamiento
plugin-browser-chip-notifications = notificaciones
plugin-browser-chip-clipboard = portapapeles
settings-plugin-no-package = No disponible en esta compilación
settings-plugin-exec-label = Ruta de gh
settings-plugin-exec-help = La CLI de GitHub que Parla puede ejecutar. Déjala vacía para usar la que se encuentre en tu PATH de inicio de sesión.
settings-plugin-exec-placeholder = /usr/local/bin/gh
settings-plugin-exec-save = Guardar ruta
settings-plugin-exec-clear = Usar la ruta detectada
settings-plugin-exec-saved = Ruta guardada
settings-plugin-exec-not-absolute = Indica la ruta completa, que empiece por / o ~/ (por ejemplo ~/.local/share/mise/shims/gh).
settings-plugin-exec-not-found = No hay nada en esa ruta.
settings-plugin-exec-directory = Esa ruta es una carpeta. Indica la ruta del propio programa gh.
settings-plugin-exec-not-executable = Ese archivo no es un programa ejecutable.
settings-plugin-gh-status-invalid = No se puede usar la ruta de gh
settings-plugin-gh-status-not-found = gh no encontrado
settings-plugin-gh-status-found = gh encontrado en
settings-plugin-gh-status-missing = No se ha encontrado gh. Instala la CLI de GitHub o indica su ruta abajo.
settings-plugin-path-regrant-failed = Guardado, pero el complemento no ha podido usar esa ruta.
settings-plugin-gh-permissions-heading = Este complemento puede ejecutar estos comandos como tú
settings-plugin-gh-gh-line = Se comunica con GitHub mediante gh, como tú. Parla nunca ve ni guarda un token de GitHub.
settings-plugin-gh-writes-line = También puede publicar en tu nombre, solo cuando pulsas un botón de su panel o ventana. Parla pregunta antes de cada publicación:
settings-plugin-gh-your-text = tu texto
settings-plugin-gh-patterns-heading = Muestra vistas previas de
settings-plugin-gh-panel = Abre un panel lateral
settings-plugin-gh-clipboard = Copia al portapapeles cuando pulsas un botón de copiar
settings-plugin-auto-expand = Expandir vistas previas automáticamente
settings-plugin-show-code = Mostrar código de los archivos enlazados
settings-plugin-max-lines = Líneas máximas
settings-plugin-max-lines-dec = Reducir el número de líneas
settings-plugin-max-lines-inc = Aumentar el número de líneas
plugin-toast = { $name }: { $text }
plugin-stopped-title = { $name } se ha detenido
plugin-stopped-memory = Usó más de su límite de memoria de { $mb } MB. Parla siguió funcionando.
plugin-stopped-deadline = Tardó demasiado en responder. Parla siguió funcionando.
plugin-stopped-crashed = Falló. Parla siguió funcionando.
plugin-stopped-view-log = Ver registro
plugin-stopped-disable = Desactivar
plugin-stopped-restart = Reiniciar
plugin-denied = { $name } intentó usar { $capability }: { $detail } (no permitido)
plugin-denied-bare = { $name } intentó usar { $capability } (no permitido)
plugin-denied-review = Revisar
plugin-window-title = { $title } - { $plugin }

# Plugin install dialog: one row per capability (plugin_host card rows)
plugin-cap-workspace-read = Ver el nombre del espacio de trabajo y tu cuenta
plugin-cap-conversations-read = Ver tus canales y conversaciones
plugin-cap-messages-read = Leer los mensajes de las conversaciones que abras
plugin-cap-history-read = Leer el historial de los canales
plugin-cap-dms-read = Leer tus mensajes directos
plugin-cap-people-read = Ver los nombres y perfiles de las personas
plugin-cap-search-read = Buscar mensajes
plugin-cap-files-read = Leer los archivos compartidos
plugin-cap-reminders-read = Leer tus recordatorios
plugin-cap-scheduled-read = Leer tus mensajes programados
plugin-cap-saved-read = Leer tus elementos guardados
plugin-cap-pins-read = Leer los mensajes fijados
plugin-cap-status-read = Ver tu estado
plugin-cap-messages-write = Enviar mensajes en tu nombre
plugin-cap-messages-edit = Editar y eliminar tus mensajes
plugin-cap-reactions-write = Añadir y quitar reacciones
plugin-cap-reminders-write = Crear y completar recordatorios
plugin-cap-scheduled-write = Programar mensajes
plugin-cap-files-write = Subir archivos
plugin-cap-status-write = Cambiar tu estado
plugin-cap-saved-write = Guardar y quitar elementos guardados
plugin-cap-pins-write = Fijar y desfijar mensajes
plugin-cap-read-state-write = Marcar conversaciones como leídas
plugin-cap-writes-detail = Las escrituras actúan en tu nombre. Parla pregunta antes de la primera.
plugin-cap-network = { $count ->
    [one] Conectarse a un servidor
   *[other] Conectarse a { $count } servidores
}
plugin-cap-storage = Tener su propio almacenamiento
plugin-cap-windows = Abrir su propia ventana
plugin-cap-panel = Mostrar un panel lateral
plugin-cap-notifications = Mostrar notificaciones
plugin-cap-clipboard-write = Copiar texto al portapapeles
plugin-cap-exec = Ejecutar { $program } en este ordenador
plugin-cap-exec-detail = Solo las órdenes que aparecen en plugin.toml.
plugin-cap-composer-check = Leer tu borrador antes de enviarlo
plugin-cap-notification-filter = Leer todas las notificaciones
plugin-cap-renderer = { $count ->
    [one] Mostrar vistas previas de un tipo de enlace
   *[other] Mostrar vistas previas de { $count } tipos de enlace
}
plugin-cap-hooks = Responder a eventos de Parla
plugin-cap-adds-commands = Añadir comandos
plugin-cap-adds-slash-commands = Añadir comandos de barra
plugin-cap-adds-message-actions = Añadir acciones de mensaje
plugin-cap-adds-media-providers = Añadir una búsqueda de GIF al selector multimedia
plugin-cap-adds-mcp-tools = Añadir herramientas para clientes MCP
plugin-cap-can-send-what-it-reads = Puede enviar lo que lee a estos destinos
plugin-cap-memory = Usar hasta { $mb } MB de memoria

## Ask window

ask-model-label = { $model } · { $provider }
ask-source-label = { $place } · { $time }
ask-trace-summary = { $count ->
    [one] Se usó 1 herramienta · { $seconds } s
   *[other] Se usaron { $count } herramientas · { $seconds } s
}
ask-trace-running = { $count ->
    [one] Usando 1 herramienta…
   *[other] Usando { $count } herramientas…
}
ask-trace-size = { $size } KB
ask-trace-failed = Error
ask-trace-waiting = Esperando tu respuesta
ask-trace-confirmed = Confirmado
ask-trace-denied = Denegado
