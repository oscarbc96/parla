## Channel admin dialogs
channel-cancel = Cancelar
confirm-type-name = Escribe { $name } para confirmar
channel-close = Cerrar
channel-field-name = Nombre
channel-field-topic = Tema
channel-field-purpose = Descripción
channel-name-empty = Ponle un nombre al canal.
channel-name-too-long = Los nombres pueden tener como máximo { $max } caracteres.
channel-name-characters = Usa minúsculas, números, guiones y guiones bajos.
channel-create-title = Crear un canal
channel-create-subtitle = Los canales son donde un equipo habla de un tema.
channel-create-step-details = Detalles
channel-create-step-people = Añadir personas
channel-create-purpose = Descripción (opcional)
channel-create-next = Siguiente
channel-create-next-hint = Siguiente: añadir personas u omitirlo por ahora
channel-create-name-placeholder = p. ej., plan-presupuesto
channel-create-as = Se creará como #{ $name }.
channel-create-visibility = Visibilidad
channel-create-public = Público
channel-create-public-hint = Cualquiera del espacio de trabajo puede encontrarlo y unirse.
channel-create-private = Privado
channel-create-private-hint = Solo lo ven las personas invitadas.
channel-browse-title = Explorar canales
channel-browse-placeholder = Busca por nombre de canal
channel-browse-create = Crear canal
channel-browse-join = Unirse
channel-browse-joining = Uniéndote…
channel-browse-open = Abrir
channel-browse-join-label = Unirse a #{ $name }
channel-browse-open-label = Abrir #{ $name }
channel-browse-joined = Te has unido
channel-browse-archived = Archivado
channel-browse-unarchive = Desarchivar
channel-browse-unarchiving = Desarchivando…
channel-browse-unarchive-label = Desarchivar #{ $name }
channel-browse-members = { $count ->
    [one] 1 miembro
   *[other] { $count } miembros
}
channel-browse-results = { $count ->
    [one] 1 resultado para «{ $query }»
   *[other] { $count } resultados para «{ $query }»
}
channel-browse-loading = Cargando canales…
channel-browse-empty = Ningún canal coincide con esa búsqueda.
channel-browse-more = Mostrar más
channel-browse-filter-all = Todos los canales
channel-browse-filter-joined = Te has unido
channel-browse-filter-not-joined = No te has unido
channel-browse-filter-archived = Archivados
channel-browse-sort = Ordenar
channel-browse-sort-label = Ordenar: { $sort }
channel-browse-sort-recommended = Recomendados
channel-browse-sort-name = Nombre
channel-browse-sort-members = Más miembros
channel-browse-within-loaded = Filtrado y ordenado dentro de los canales cargados
channel-browse-filtered-empty = Ningún canal cargado coincide con este filtro.
channel-edit-title = Editar canal
channel-edit-topic-placeholder = De qué se habla ahora
channel-edit-purpose-placeholder = Para qué sirve este canal
channel-edit-save = Guardar
channel-invite-placeholder = Busca por nombre
channel-invite-none = Nadie que añadir coincide con esa búsqueda.
channel-invite-submit = { $count ->
    [0] Añadir
    [one] Añadir a 1 persona
   *[other] Añadir a { $count } personas
}
## Sidebar settings and organise mode
sidebar-settings = Ajustes de la barra lateral
sidebar-settings-unreads = Mostrar la sección Sin leer
sidebar-settings-sort = Orden
sidebar-settings-sort-alpha = A–Z
sidebar-settings-sort-recent = Recientes
sidebar-settings-density = Densidad
sidebar-settings-density-compact = Compacta
sidebar-settings-density-cozy = Cómoda
sidebar-settings-organise = Organizar la barra lateral
sidebar-done = Hecho
sidebar-organise-hint = Arrastra filas y secciones por su asa.
sidebar-new-section-placeholder = Nombre de la nueva sección
sidebar-new-section-hint = intro
sidebar-section-menu-title = Sección: { $name }
sidebar-section-rename = Cambiar el nombre
sidebar-section-move-up = Subir
sidebar-section-move-down = Bajar
sidebar-section-delete = Eliminar la sección

# Spoken names of the key symbols drawn as icons (screen readers).
keycap-command = Comando
keycap-shift = Mayúsculas
keycap-option = Opción
keycap-control = Control
keycap-return = Intro
keycap-backspace = Borrar
keycap-tab = Tabulador
keycap-up = Flecha arriba
keycap-down = Flecha abajo
keycap-left = Flecha izquierda
keycap-right = Flecha derecha
keycap-check = Seleccionado

# Fallback for gpui-pre's missing aria_disabled: appended to a disabled
# control's name, or used alone as its description.
a11y-unavailable-suffix = , no disponible
a11y-unavailable = No disponible

# Plugin views: the host's own strings around and inside a view a plugin
# describes (link preview cards under messages, the plugin panel).
plugin-tag-label = Plugin: { $name }
plugin-preview-loading = Cargando la vista previa
plugin-preview-failed = Esta vista previa no está disponible
plugin-preview-open-code = Abrir en el visor de código
plugin-panel-permissions = Permisos
plugin-panel-refresh = Actualizar
plugin-panel-footer = Dibujado por Parla a partir del árbol de vista del plugin
plugin-panel-slow = { $plugin } tarda en responder…
plugin-panel-cancel = Cancelar
plugin-panel-failed = { $plugin } no ha podido terminar: { $error }
plugin-panel-failed-unknown = { $plugin } no ha podido terminarlo.
plugin-panel-retry = Reintentar
plugin-view-button-busy = { $label }, en curso
plugin-view-loading = Cargando
plugin-view-load-more = Cargar más
plugin-view-progress = Progreso
plugin-view-picker-unsupported = Aún no disponible
confirm-write-plugin-title-command = { $plugin } quiere ejecutar { $program }
confirm-write-subtitle-command = No se ejecuta nada hasta que lo permitas.
confirm-write-label-command = Comando
confirm-write-as-program = Tú, mediante { $program } en este equipo
confirm-write-exact-text = Texto exacto
plugin-panel-pop-out = Abrir en una ventana aparte
plugin-header-more = Más acciones
plugin-tree-filter-clear = Borrar filtro
plugin-pane-resize = Cambiar el tamaño del panel
welcome-all-set = Todo listo
welcome-synced = { $workspace } está sincronizado: { $channels ->
        [one] 1 canal
       *[other] { $channels } canales
    } y { $direct ->
        [one] 1 mensaje directo.
       *[other] { $direct } mensajes directos.
    }
welcome-pick = Elige una conversación en la barra lateral o salta a una con el campo de búsqueda.

# Plugin install consent dialog (board PluginInstall)
plugin-install-title = Instalar { $name }
plugin-install-version = Versión { $version }
plugin-install-version-by = Versión { $version } · de { $authors }
plugin-install-official = Oficial
plugin-install-verified = Suma de comprobación verificada
plugin-install-unverified = Archivo sin verificar
plugin-install-close = Cerrar
plugin-install-heading = Este complemento podrá
plugin-install-no-code = No ejecuta código: solo añade temas o iconos.
plugin-install-risk-low = Bajo
plugin-install-risk-medium = Medio
plugin-install-risk-writes = Escribe
plugin-install-sandbox-title = Nunca ve tu token de sesión.
plugin-install-sandbox = Las llamadas pasan por Parla, que solo permite lo que aparece arriba. Se ejecuta aislado con un límite de memoria de { $mb } MB.
plugin-install-reuses-data = Se conservan sus datos guardados de antes.
plugin-install-cancel = Cancelar
plugin-install-confirm = Instalar
plugin-install-read-only = solo lectura
plugin-install-manifest-note = Los permisos son el límite del propio complemento; el anfitrión los aplica en cada llamada.
plugin-install-view-source = Ver código fuente

## Clip recorder (composer)

clip-recorder-max = máx. { $time }
clip-recorder-level = Nivel de audio
clip-recorder-audio = Audio
clip-recorder-camera = Cámara
clip-recorder-screen = Pantalla
clip-recorder-kind = Grabar
clip-recorder-default-device = Micrófono del sistema
clip-recorder-discard = Descartar
clip-recorder-stop = Detener
clip-recorder-send = Enviar clip
clip-recorder-close = Cerrar
clip-recorder-open-settings = Abrir Ajustes del Sistema
clip-recorder-error-denied = Parla no puede usar el micrófono. Permítelo en Ajustes del Sistema, Privacidad y seguridad, Micrófono, y vuelve a intentarlo.
clip-recorder-error-denied-camera = Parla no puede usar la cámara. Permite el acceso a la cámara en los ajustes de privacidad del sistema y vuelve a intentarlo.
clip-recorder-error-denied-screen = Parla no puede grabar la pantalla. Permítelo en Ajustes del Sistema, Privacidad y seguridad, Grabación de pantalla y audio del sistema, reinicia Parla y vuelve a intentarlo.
clip-recorder-error-device = No se ha podido abrir ningún micrófono, cámara ni pantalla.
clip-recorder-error-write = No se ha podido guardar el clip.
clip-recorder-error-unsupported = Grabar clips no está disponible en este sistema.
clip-review-title = Clip grabado
clip-review-caption = Añade un texto…
clip-review-retake = Repetir
plugin-diff-viewed = Visto
plugin-diff-hidden-lines = { $count ->
    [one] 1 línea oculta
   *[other] { $count } líneas ocultas
}
