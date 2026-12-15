## Workspace picker (several workspaces found after a sign-in)
workspace-picker-title = Elige espacios de trabajo
workspace-picker-subtitle = Esta sesión puede abrir { $total } espacios de trabajo. Cada uno se sincroniza por separado y puedes añadirlos o quitarlos más tarde en Ajustes.
workspace-picker-add =
    { $count ->
        [one] Añadir un espacio de trabajo
       *[other] Añadir { $count } espacios de trabajo
    }
workspace-picker-back = Atrás
workspace-picker-another-account = Usar otra cuenta
workspace-picker-selected =
    { $count ->
        [one] Uno seleccionado
       *[other] { $count } seleccionados
    }
workspace-picker-cancel = Cancelar
workspace-picker-added = Ya añadido
workspace-picker-sso = SSO
workspace-picker-2fa = 2FA
workspace-picker-signed-out = sesión cerrada
workspace-picker-state-waiting = En espera
workspace-picker-state-signing-in = Iniciando sesión
workspace-picker-state-done = Añadido
workspace-picker-state-needs-user = Te necesita
workspace-picker-state-failed = Falló
workspace-picker-needs-you = Inicia sesión en { $name } para continuar
workspace-picker-skip = Omitir
workspace-picker-close = Cerrar
workspace-picker-state-skipped = Omitido
workspace-picker-updated = Actualizado
workspace-picker-updating = Actualizando...
workspace-picker-nothing-added = No se pudo añadir ningún espacio de trabajo.

# The label of an icon-only close button.
close-label = Cerrar
picker-hint-navigate = navegar
picker-hint-select = abrir
picker-hint-close = cerrar
sidebar-jump = Ir a o buscar
message-queued = En cola
composer-read-only = Inicia sesión de nuevo para enviar mensajes
composer-join-prompt = Todavía no estás en este canal. Únete para enviar mensajes.
composer-join = Únete al canal
composer-joining = Uniéndote…

header-star = Destacar canal
header-unstar = Quitar destacado
header-details = Detalles del canal
header-live-call = Llamada
header-dm-local-time = { $time } hora local
header-dm-local-time-city = { $time } hora local ({ $city })
header-profile = Ver perfil
header-more = Más
header-title-menu = Opciones de { $name }
header-tab-messages = Mensajes
header-tab-files = Archivos
files-loading = Cargando los archivos
files-load-error-title = No se pudieron cargar los archivos
files-load-error-hint = Comprueba tu conexión e inténtalo de nuevo.
files-empty-title = Aún no hay archivos
files-empty-hint = Aquí aparecen los archivos compartidos en esta conversación, primero los más recientes.
files-row-meta = { $size } · { $sharer } · { $date }
files-loading-more = Cargando más archivos
files-load-more-error = No se pudieron cargar más archivos.
files-end-cap = Se muestran los { $count } archivos más recientes.
details-title = Detalles del canal
details-close = Cerrar detalles
details-none = Abre una conversación para ver sus detalles.
details-tab-about = Información
details-tab-members = Miembros
details-tab-settings = Ajustes
details-topic = Tema
details-no-topic = Sin tema
details-purpose = Descripción
details-no-purpose = Sin descripción
details-edit = Editar
details-add-people = Añadir personas
details-leave = Salir del canal
details-archive = Archivar canal
details-channel-name = Nombre del canal
details-rename = Renombrar
details-pins = Mensajes fijados
details-pop-out = Abrir en una ventana nueva
details-quick-star = Destacar
details-quick-starred = Destacado
details-quick-all = Todo
details-quick-mentions = Menciones
details-quick-nothing = Nada
details-quick-live-call = Llamada
details-files = Archivos
details-copy-channel-link = Copiar enlace del canal
details-copy-link = Copiar enlace
details-you = { $name } (tú)
details-bot = App
details-member-options = Opciones del miembro
details-member-message = Mensaje
details-member-profile = Ver perfil
details-member-remove = Quitar del canal
details-members-search = Buscar miembros
details-members-recent = Se muestran las personas que han escrito aquí hace poco. La lista completa de miembros no está disponible.
details-members-none = Aún no hay miembros que mostrar.
details-members-no-match = Nadie coincide con esa búsqueda.
details-members-more = { $count } más. Busca para encontrarlos.
details-members-online = En línea · { $count }
details-members-away = Ausentes · { $count }
details-members-show-all = Mostrar todos los miembros
details-members-show-all-count = Mostrar los { $count } miembros
header-members-recent = { $members }. Los avatares muestran a quienes han escrito aquí hace poco.

## Snippets
snippet-lines =
    { $count ->
        [one] 1 línea
       *[other] { $count } líneas
    }
snippet-language-text = Texto sin formato
snippet-copy = Copiar
snippet-download = Descargar
snippet-open = Abrir en el visor
snippet-expand =
    { $count ->
        [one] Mostrar 1 línea más
       *[other] Mostrar { $count } líneas más
    }
snippet-collapse = Contraer
snippet-copy-preview = Copiar vista previa
snippet-partial = Se muestran { $shown } de { $total } líneas. Copiar vista previa copia solo estas; descarga el archivo para el resto.
snippet-partial-unknown = Se muestra la primera parte. Copiar vista previa copia solo esta; descarga el archivo para el resto.
snippet-offer-filter = Filtrar lenguajes
snippet-offer-no-language = Ningún lenguaje coincide.
snippet-too-large = Lo pegado supera { $size }, demasiado grande para un fragmento.
snippet-attach-as-file = Adjuntar como archivo
snippet-offer-heading =
    { $count ->
        [one] Pegado largo: 1 línea
       *[other] Pegado largo: { $count } líneas
    }
snippet-offer-title = Título (opcional)
snippet-offer-language = Lenguaje
snippet-offer-auto = detectado automáticamente
snippet-offer-share = Crear fragmento
snippet-offer-paste = Pegar como texto
snippet-offer-dismiss = Descartar lo pegado
snippet-offer-dialog-title = Crear un fragmento de código
snippet-offer-wrap = Ajustar líneas
snippet-offer-numbers = Números de línea
snippet-offer-as-file = Enviar como archivo
composer-staged-snippet = { $language } · { $lines }
sidebar-drafts = Borradores
sidebar-new-message = Mensaje nuevo
sidebar-find-channel = Busca un canal
sidebar-message-someone = Escribir a alguien
switcher-placeholder-compose = Escribe a un canal o a una persona
switcher-placeholder-channels = Busca un canal
switcher-placeholder-people = Busca una persona
switcher-empty-channels = Ningún canal coincide.
switcher-empty-people = Ninguna persona coincide.
drafts-title = Borradores
drafts-empty-title = No hay borradores
drafts-empty = El texto que dejas en un editor espera aquí.
drafts-note = Los borradores se quedan en este dispositivo, cifrados en el almacén local. La barra lateral muestra Borradores mientras haya alguno.
drafts-thread-in = Hilo en { $conversation }
drafts-edited = Editado { $when }
drafts-delete = Eliminar borrador
timeline-remind-close = Cerrar las horas del recordatorio
header-tab-canvas = Canvas
canvas-loading = Cargando el canvas
canvas-load-error-title = No se pudo cargar el canvas
canvas-load-error-hint = Comprueba tu conexión y vuelve a intentarlo.
canvas-untitled = Canvas sin título
canvas-open-browser = Abrir en el navegador
canvas-viewer-title = Canvas
canvas-check-read-only = Solo lectura
canvas-too-large-title = Este canvas es demasiado grande para mostrarlo aquí
canvas-too-large-hint = Ábrelo en el navegador.
