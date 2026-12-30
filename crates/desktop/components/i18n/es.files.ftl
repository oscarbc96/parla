## Archivos y subidas
file-deleted = Archivo eliminado
file-click-to-show = Haz clic para mostrar
file-download = Descargar
file-play-inline = Reproducir aquí
file-attachments =
    { $count ->
        [one] 1 adjunto
       *[other] { $count } adjuntos
    }
file-attachments-hide = Ocultar adjuntos
file-attachments-show = Mostrar adjuntos
file-download-all = Descargar todo
file-scroll-previous = Ver adjuntos anteriores
file-scroll-next = Ver adjuntos siguientes
file-saved = { $name } guardado
file-show-in-folder = Mostrar en la carpeta
toast-dismiss = Cerrar notificación
toast-link-copied = Enlace copiado
toast-email-copied = Dirección de correo copiada
toast-text-copied = Texto copiado
size-bytes = { $value } B
size-kb = { NUMBER($value, minimumFractionDigits: 1) } KB
size-mb = { NUMBER($value, minimumFractionDigits: 1) } MB
size-gb = { NUMBER($value, minimumFractionDigits: 1) } GB
upload-not-a-file = { $name } no es un archivo
upload-too-large = { $name } supera 1 GB y no se subió
upload-unreadable = No se puede leer { $name }: { $error }

## Clips
clip-play = Reproducir
clip-downloading = Descargando...
clip-opening = Abriendo...
clip-pause = Pausar
clip-resume = Reanudar
clip-open-in-browser = Abrir en el navegador
clip-error-no-source = No hay ninguna fuente reproducible.
clip-error-download = Falló la descarga: { $detail }
clip-error-unsupported = La reproducción aún no es compatible con este sistema.
clip-error-file-missing = Falta el archivo.
clip-error-path = No se puede abrir la ruta del archivo.
clip-error-thread = El reproductor debe abrirse en el hilo principal.
clip-error-no-item = El archivo no contiene nada reproducible.
clip-error-decoder = Falló el decodificador.
clip-error-decoder-detail = Falló el decodificador: { $detail }
clip-mute = Silenciar
clip-unmute = Activar sonido
clip-captions = Subtítulos
clip-captions-chip = CC
clip-speed-label = Velocidad de reproducción, { $speed }
clip-speed-value = { $fraction ->
    [whole] { $whole }x
   *[other] { $whole },{ $fraction }x
}
clip-seek-value = { $position } de { $total }
clip-volume-value = { $percent } %
clip-captions-error = No se pudieron cargar los subtítulos.
clip-transcript = Transcripción
clip-seek = Posición
clip-volume = Volumen
clip-open-in-viewer = Abrir en el visor
clip-full-screen = Pantalla completa
clip-exit-full-screen = Salir de pantalla completa

## Texto enriquecido
rich-open-in = Abrir en { $provider }
rich-actions-disabled = Los controles interactivos de la app se abren en el navegador
rich-unsupported = Bloque no compatible
rich-unsupported-text = Bloque no compatible: { $text }
rich-image = [imagen]
rich-image-alt = [imagen: { $alt }]

## Inicio de sesión
sign-in-back = Atrás
sign-in-pick = Elige un espacio de trabajo
sign-in-wordmark = Parla
sign-in-independent = Parla es independiente y no está afiliado a ningún servicio de chat.
sign-in-consent = Lo entiendo y lo acepto
sign-in-private = Ventana privada
sign-in-browser-note = Esta es la página de inicio de sesión de tu espacio de trabajo, mostrada en una vista web aislada que se destruye después.
sign-in-keychain = Solo se guarda en tu llavero
sign-in-other-host = Has escrito { $typed }. La página de inicio de sesión de este servidor está en otro host:
sign-in-other-host-label = Has escrito { $typed }. La página de inicio de sesión de este servidor está en otro host: { $host }
sign-in-other-host-hint = Continúa solo si confías en este host. Hasta entonces no se abre nada.
sign-in-other-host-continue = Continuar
sign-in-manual-title = Pega tu sesión
sign-in-show-secret = Mostrar
sign-in-hide-secret = Ocultar
sign-in-paste-secret = Pegar
sign-in-where = Dónde encontrarlos
sign-in-aside-title = Inicia sesión como siempre
sign-in-aside-body = Usa la página de la derecha igual que tu navegador. Cuando llegues a tu espacio de trabajo, Parla recogerá la sesión y cerrará esta ventana.
sign-in-aside-step-address = Dirección del espacio de trabajo
sign-in-aside-step-signin = Inicia sesión en la página
sign-in-aside-step-signin-detail = El correo, el SSO o el enlace mágico funcionan
sign-in-aside-step-pick = Elige espacios de trabajo
sign-in-aside-keeps = Lo que guarda Parla
sign-in-aside-keeps-session = Token de sesión y cookie
sign-in-aside-keeps-list = Tu lista de espacios de trabajo
sign-in-aside-keeps-password = Tu contraseña, nunca
sign-in-aside-info = La contraseña se queda dentro de esta página. Las credenciales van directamente al llavero de tu sistema, nunca a un servidor nuestro.
sign-in-aside-manual = Entrar manualmente
file-list = Lista
list-loading = Cargando la lista
list-load-error-title = No se pudo cargar la lista
list-load-error-hint = Comprueba tu conexión e inténtalo de nuevo.
list-untitled = Lista sin título
list-open-browser = Abrir en el navegador
list-viewer-title = Lista
list-too-large-title = Esta lista es demasiado grande para mostrarla aquí
list-too-large-hint = Usa la aplicación del propio servicio para verla.
list-filter-placeholder = Filtrar filas
list-rows =
    { $count ->
        [one] 1 fila
       *[other] { $count } filas
    }
list-rows-filtered = { $shown } de { $total }
list-truncated = Solo se muestran las primeras { $count } filas
list-no-match-title = Ninguna fila coincide
list-no-match-hint = Prueba con otro filtro.
list-no-rows-title = Esta lista no tiene filas
list-sort-none = sin ordenar
list-sort-asc = orden ascendente
list-sort-desc = orden descendente
list-column-label = { $column }, { $state }
list-check-on = Marcado
list-check-off = Sin marcar
list-link-open = Abrir { $url }
list-date-today = Hoy
list-date-tomorrow = Mañana
list-date-yesterday = Ayer
list-date-overdue = Vencida: { $date }
list-in-channel = en #{ $channel }
file-canvas = Canvas
app-form-submit = Enviar
app-form-cancel = Cancelar
app-form-choose = Elegir
app-form-required = Obligatorio
app-form-text-placeholder = Escribe tu respuesta
app-form-email-placeholder = nombre@example.com
app-form-link-placeholder = https://example.com
app-form-number-placeholder = Escribe un número
app-form-time-placeholder = HH:MM
app-form-missing = Rellena este campo.
app-form-time-invalid = Escribe la hora como HH:MM.
app-form-unsupported = Parla no puede mostrar este campo.
app-form-blocked = Este formulario tiene un campo obligatorio que Parla no puede mostrar. Rellénalo en la aplicación propia del servicio.
app-form-remove = Quitar { $item }
app-date-previous-month = Mes anterior
app-date-next-month = Mes siguiente
app-control-more = Más acciones
app-control-confirm-title = ¿Seguro?
app-control-confirm-ok = Aceptar

## Files page
sidebar-files = Archivos
files-page-title = Archivos
files-page-close = Cerrar archivos
files-filter-type-label = Filtrar por tipo: { $kind }
files-filter-person-label = Filtrar por persona: { $person }
files-type-all = Todos los tipos
files-type-image = Imágenes
files-type-video = Vídeos
files-type-audio = Audio
files-type-pdf = PDF
files-type-snippet = Fragmentos
files-type-other = Otros
files-person-anyone = Cualquiera
files-person-me = Tú
files-person-search = Buscar personas
files-person-search-label = Buscar personas por las que filtrar los archivos
files-workspace-empty-title = Ningún archivo coincide
files-workspace-empty-hint = Prueba con otro tipo u otra persona.
files-workspace-none-title = Aún no hay archivos
files-workspace-none-hint = Los archivos compartidos en este espacio de trabajo aparecen aquí.
files-load-older = Buscar más atrás
