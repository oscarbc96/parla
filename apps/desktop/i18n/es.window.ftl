## Ventana
shell-no-accounts = Todavía no hay cuentas. Inicia sesión para empezar.
shell-connecting = Conectando...
shell-still-connecting = Todavía conectando...
shell-retry = Reintentar
shell-start-failed = No se ha podido iniciar el espacio de trabajo.
shell-load-failed = No se ha podido cargar el espacio de trabajo: { $reason }
shell-unknown-provider = Esta cuenta pertenece a un proveedor desconocido ({ $provider }).
shell-unknown-sign-in-option = Esta opción de inicio de sesión no está disponible.
shell-remove-title = ¿Quitar { $name } de Parla?
shell-remove-detail = Cierra tu sesión en este espacio de trabajo solo en este dispositivo. No se borra nada del servidor.
shell-remove-confirm = Quitar espacio de trabajo
shell-open-in-new-window = Abrir en una ventana nueva
shell-remove-item-messages = Sus mensajes y archivos en caché
shell-remove-item-drafts = Sus borradores y los mensajes en cola que no se enviaron
shell-remove-item-drafts-counted = { $drafts ->
        [one] 1 borrador
       *[other] { $drafts } borradores
    }, { $scheduled ->
        [one] 1 mensaje programado guardado
       *[other] { $scheduled } mensajes programados guardados
    } en este dispositivo, y los mensajes en cola sin enviar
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
shell-delete-all-item-workspaces = { $count ->
        [one] 1 espacio de trabajo y su almacén cifrado
       *[other] { $count } espacios de trabajo y sus almacenes cifrados
    }
shell-delete-all-item-credentials = Las credenciales y las claves de los almacenes
shell-delete-all-item-ai-index = Índice de búsqueda de IA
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
menu-move-to = Mover a
menu-move-to-channels = Canales
menu-move-to-direct-messages = Mensajes directos
menu-sidebar-settings = Ajustes de la barra lateral…
menu-organise-sidebar = Organizar la barra lateral
menu-unstar = Quitar de destacados
menu-star-channel = Destacar canal
menu-unstar-channel = Quitar el canal de destacados
menu-mark-read = Marcar todo como leído
menu-collapse-previews = Contraer vistas previas
menu-expand-previews = Expandir vistas previas
menu-copy-link = Copiar enlace
menu-edit-channel = Editar canal…
menu-add-people = Añadir personas…
menu-close-conversation = Cerrar conversación
menu-leave-channel = Salir del canal
menu-archive-channel = Archivar canal
shell-pop-out = Abrir en una ventana nueva
menu-open-split = Abrir en un panel aparte
shell-notify-settings = Todos los ajustes de notificaciones…
shell-show-details = Mostrar detalles del canal
shell-hide-details = Ocultar detalles del canal
shell-pop-out-title = { $conversation } · { $workspace }
thread-back = Volver a la ventana principal
thread-more = Más
thread-close-window = Cerrar el hilo
thread-move-back = Mover a la ventana principal

## Avisos
expiry-message = Tu sesión de { $workspace } ha caducado.
expiry-detail = Aún puedes leer los mensajes en caché.
expiry-sign-in-again = Iniciar sesión de nuevo
expiring-message = Tu sesión de { $workspace } termina pronto.
expiring-detail = Inicia sesión de nuevo ahora para no perder tu sitio.
offline-retry-now = Reintentar ahora
store-banner-unreadable = No se puede abrir la caché local de este espacio de trabajo. Los mensajes volverán a cargarse desde { $provider }. Los mensajes en cola y los borradores guardados en este dispositivo no se pueden recuperar.
store-banner-rebuild = Reconstruir la caché
store-banner-title = Funcionando sin la caché
store-banner-details = Detalles
store-banner-unavailable = No se pudo abrir la caché local de este espacio de trabajo en este momento. No se ha borrado nada. Mientras tanto, los mensajes se cargarán desde { $provider }. Elige Reintentar para abrirla de nuevo.
store-banner-retrying = Reintentando…
store-banner-retry = Reintentar
store-full-message = El almacén local está casi lleno
store-full-detail = El disco que lo contiene tiene { $free } libres.
store-full-manage = Gestionar almacenamiento
store-notice-unencrypted = El cifrado de disco completo está desactivado: las cachés de imágenes se guardan sin cifrar en este dispositivo.
mcp-notice-socket-unsafe = MCP: la carpeta { $path } no es privada para tu usuario, así que MCP no escucha. Haz que sea tuya con modo 0700 y reinicia Parla.
mcp-notice-audit = MCP: no se puede abrir el registro de auditoría. Ejecuta "Reconstruir el registro de auditoría" para empezar uno nuevo.
mcp-notice-audit-unavailable = MCP: no se pudo abrir el registro de auditoría en este momento. No se ha modificado. Reinicia Parla para volver a intentarlo.
warning-keymap = mapa de teclas: { $detail }
warning-keymap-bad-keystrokes = mapa de teclas: pulsaciones no válidas { $keystrokes }
warning-keymap-bad-context = mapa de teclas: contexto no válido "{ $context }" para { $keystrokes }, enlace ignorado
shell-photo-remove-title = ¿Quitar tu foto de perfil?
shell-photo-remove-detail = En su lugar se mostrarán tus iniciales.
shell-photo-remove-confirm = Quitar foto

## Split panes
pane-limit = Se ha alcanzado el límite de paneles ({ $count })
pane-replaced = Se alcanzó el límite de paneles: se reemplazó el panel activo
pane-replaced-no-room = No hay espacio para dividir: se reemplazó el panel activo
pane-no-room = No hay espacio para dividir
pane-empty-hint = Pulsa { $keys } para abrir cualquier cosa
pane-label = Panel { $index } de { $count }, { $name }
pane-name-workspace = { $name }, { $workspace }
pane-empty = panel vacío
pane-screen = pantalla
pane-conversation = conversación
pane-thread = Hilo en { $name }
pane-divider-label = Cambiar el tamaño de los paneles
