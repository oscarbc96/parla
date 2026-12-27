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
code-viewer-view = Vista
code-viewer-view-preview = Vista previa
code-viewer-view-code = Código
code-viewer-preview-limits = Sin scripts ni contenido web.
code-viewer-remote = Cargar contenido remoto
code-viewer-remote-warning = Si lo cargas, el remitente podrá ver tu dirección IP y que has abierto este archivo.
code-viewer-remote-load = Cargar
code-viewer-remote-cancel = Cancelar
code-viewer-remote-on = Sin scripts. Con imágenes, estilos y fuentes remotos.
code-viewer-preview-failed = No se pudo mostrar esta página. Se muestra su código.
code-viewer-preview-unavailable = La vista previa de HTML necesita macOS 15.4 o posterior. Se muestra el código.
code-viewer-wrap = Ajustar
code-viewer-line-numbers = Números de línea
code-viewer-copy = Copiar
code-viewer-download = Descargar
code-viewer-open-in-editor = Abrir en el editor
code-viewer-open-in-editor-tip = Abre una copia en tu editor. Los cambios que hagas allí no vuelven a la conversación.
code-viewer-open-in-editor-failed = No se pudo abrir el archivo en un editor.
code-viewer-open-in-editor-failed-command = No se pudo ejecutar composer.external_editor.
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
settings-plugins-auto-update = Actualizar los complementos automáticamente
settings-plugins-auto-update-help = Instala una versión más reciente de un complemento oficial al iniciar Parla, si no pide permisos nuevos.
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
settings-plugin-channel = Canal
settings-plugin-channel-stable = Estable
settings-plugin-channel-beta = Beta
settings-plugin-version = Versión
settings-plugin-version-marked = { $version } ({ $marks })
settings-plugin-mark-latest = última
settings-plugin-mark-beta = beta
settings-plugin-mark-installed = instalada
settings-plugin-version-offline = Las demás versiones no están disponibles sin conexión.
settings-plugin-unpin = Desfijar
settings-plugin-unpin-label = Desfijar { $title } de la versión { $version }
settings-plugin-save-failed = No se pudo guardar el ajuste
plugin-browser-channel-stable = Canal estable
plugin-browser-channel-beta = Canal beta
plugin-browser-version-line = Versión { $version } · { $channel }
plugin-browser-version-line-pinned = Versión { $version } (fijada) · { $channel }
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
settings-plugin-renderer-desc = Complementos que añaden vistas previas debajo de los mensajes. Algunos se conectan a servicios en línea; cada uno indica sus accesos al instalarlo.
settings-plugin-enabled = Activar este complemento
settings-plugin-install = Instalar
settings-plugin-uninstall = Desinstalar
settings-plugin-install-failed = No se ha podido instalar el complemento. Inténtalo de nuevo; el registro tiene los detalles.
settings-plugin-uninstall-failed = No se ha podido desinstalar el complemento. Inténtalo de nuevo.
settings-plugins-browse = Explorar complementos
settings-plugins-install-file = Instalar desde archivo…
settings-plugins-local-heading = Instalados desde archivos
settings-plugins-local-desc = Complementos que instalaste desde un archivo .parlaclientplugin. No tienen la suma de comprobación verificada y nunca se actualizan solos.
settings-plugins-local-source = Archivo local
settings-plugins-local-version = v{ $version }
settings-plugins-file-not-package = Ese archivo no es un paquete de complemento de Parla (.parlaclientplugin).
settings-plugins-file-too-large = Ese paquete de complemento supera el límite de tamaño.
settings-plugins-file-invalid = Ese paquete de complemento está dañado o no es válido.
settings-plugins-file-official = Ese paquete usa el id de un complemento oficial. Instala los complementos oficiales desde Explorar complementos.
settings-plugins-file-installed = Ya hay un complemento instalado con ese id. Desinstálalo primero.
settings-plugins-file-runs-programs = Ese complemento pide ejecutar programas en tu ordenador, algo que solo pueden hacer los complementos oficiales.
settings-plugins-file-newer-app = Ese complemento necesita una versión más reciente de Parla.
settings-plugins-file-failed = No se ha podido instalar el complemento desde ese archivo. Inténtalo de nuevo.
plugin-browser-back = Volver a Complementos
plugin-browser-title = Complementos
plugin-browser-tab-discover = Descubrir
plugin-browser-tab-installed = Instalados
plugin-browser-tab-updates = Actualizaciones
plugin-browser-categories = Categorías
plugin-browser-category-media = Búsqueda de GIF
plugin-browser-category-renderer = Vistas previas de enlaces
plugin-browser-source = Catálogo oficial de esta versión · compilado desde el código fuente con sumas de verificación
plugin-browser-search = Buscar complementos
plugin-browser-official = Oficial
plugin-browser-byline = { $author } · Oficial
plugin-browser-install = Instalar
plugin-browser-installed = Instalado
plugin-browser-update = Actualizar a { $version }
plugin-browser-unavailable = No incluido en esta versión
plugin-browser-program-missing = No se ha encontrado { $program }. Instálalo o indica su ruta en la página Complementos.
plugin-browser-install-failed = No se ha podido instalar el complemento. Inténtalo de nuevo; el registro tiene los detalles.
plugin-browser-loading = Cargando complementos
plugin-install-working = Instalando
settings-plugin-install-program-missing = No se ha encontrado { $program }. Instálalo o indica su ruta abajo.
plugin-install-error-not-in-build = Este complemento no está disponible en esta versión de Parla.
plugin-install-error-index-unavailable = No se ha podido cargar de GitHub la lista de complementos oficiales. Comprueba la conexión e inténtalo de nuevo.
plugin-install-error-index-expired = La lista de complementos está desactualizada, así que Parla no puede instalar ni actualizar complementos. Comprueba la conexión y la fecha y hora del dispositivo, e inténtalo de nuevo más tarde.
plugin-install-error-offline = No se ha podido conectar con GitHub para descargar el complemento. Comprueba la conexión e inténtalo de nuevo.
plugin-install-error-not-published = No se ha encontrado en GitHub el paquete del complemento para esta versión de Parla.
plugin-install-error-download = La descarga del complemento ha fallado. Inténtalo más tarde.
plugin-install-error-verification = El complemento descargado no ha superado la verificación, así que no se ha instalado.
plugin-install-error-newer-app = Este complemento necesita una versión más reciente de Parla.
plugin-install-error-grant-changed = Los permisos del complemento o la ubicación de su programa han cambiado antes de Instalar. Inténtalo de nuevo.
plugin-install-error-blocked = Este complemento está bloqueado y no se puede instalar.
plugin-install-error-version-unavailable = Esa versión no está disponible.
plugin-install-error-already-installed = Este complemento ya está instalado.
plugin-browser-empty-title = Ningún complemento coincide
plugin-browser-empty-hint = Prueba con otra palabra o categoría.
plugin-browser-updates-empty-title = Todo está al día
plugin-browser-updates-empty-hint = Tus complementos instalados coinciden con las versiones de esta versión de la app.
plugin-browser-installed-empty-title = No hay complementos instalados
plugin-browser-installed-empty-hint = Instala uno desde Descubrir.
plugin-browser-chip-network = { $count ->
    [one] red · 1 host
   *[other] red · { $count } hosts
}
plugin-browser-chip-network-wildcard = { $count ->
    [one] red · cualquier sitio bajo 1 dominio
   *[other] red · cualquier sitio bajo { $count } dominios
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
settings-plugin-path-regrant-failed = Guardado, pero el complemento no ha podido usar esa ruta.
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
plugin-pin-dropped = { $name } { $pinned } ya no está disponible; se instaló { $installed }.
plugin-auto-updated = { $name } se actualizó a { $version }.
plugin-update-needs-consent = { $name } { $version } pide permisos nuevos.
plugin-blocked = { $name } se desactivó. Motivo: { $reason }
plugin-blocked-no-reason = { $name } se desactivó porque ya no se considera seguro.
plugin-blocked-malicious = { $name } se desactivó porque se marcó como malicioso.
plugin-blocked-learn-more = Más información
plugin-blocked-card-title = { $name } se desactivó
plugin-blocked-card-no-reason = Ya no se considera seguro.
plugin-blocked-card-malicious = Marcado como malicioso.
plugin-blocked-card-advisory = Más información
plugin-blocked-card-advisory-label = Más información sobre por qué se desactivó { $name }
plugin-window-title = { $title } - { $plugin }

# Plugin install dialog: one row per capability (client_plugin_host card rows)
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
plugin-cap-network-wildcard = { $count ->
    [one] Conectarse a cualquier sitio bajo { $name }
   *[other] Conectarse a cualquier sitio bajo { $count } dominios
}
plugin-cap-web = { $count ->
    [one] Mostrar páginas web de un sitio en su propio panel o ventana
   *[other] Mostrar páginas web de { $count } sitios en su propio panel o ventana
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
