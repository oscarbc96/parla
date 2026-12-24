## Redactor
composer-placeholder = Escribe un mensaje
composer-placeholder-conversation = Mensaje para { $conversation }
composer-typing =
    { $count ->
        [1] { $first } está escribiendo
        [2] { $first } y { $second } están escribiendo
       *[other] Varias personas están escribiendo
    }
# The strip above the composer when a plugin's pre-send check found
# something in the draft. $count is how many issues.
composer-presend-chip =
    { $count ->
        [one] Revisión antes de enviar: 1 problema
       *[other] Revisión antes de enviar: { $count } problemas
    }
# After the issue's own text: "… · from Spellguard plugin".
composer-presend-from = del complemento { $plugin }
composer-presend-fix = Corregir
composer-presend-send-anyway = Enviar igualmente
composer-presend-edit = Editar
composer-edit-placeholder = Editar mensaje
composer-reply-placeholder = Responder…
composer-reply-in-thread-placeholder = Responder en el hilo
composer-attach = Adjuntar archivos
composer-emoji = Añadir emoji
composer-gif = GIF
composer-mention = Mencionar a alguien
composer-commands = Comandos de barra
composer-record = Grabar un clip
composer-send = Enviar
composer-key-hint = { $send } enviar { $dot } { $newline } nueva línea
composer-key-enter = intro
composer-edit-key-hint = esc para cancelar · { $save } para guardar
composer-key-cmd-enter-mac = ⌘⏎
composer-key-cmd-enter = Ctrl+⏎
composer-broadcast = Enviar también a la conversación
composer-broadcast-prefix = Enviar también a
composer-broadcast-to = Enviar también a { $conversation }
composer-mention-group =
    Grupo · { $count ->
        [one] 1 persona
       *[other] { $count } personas
    }
composer-paste-failed = No se pudo leer la imagen pegada: { $error }
composer-paste-unsupported = Pegar imágenes todavía no está disponible aquí
composer-open-in-editor = Abrir en el editor
composer-editing-in = Editando en { $editor }
composer-editing-in-default = Editando en tu editor de texto
composer-editing-done = Listo
composer-editing-cancel = Cancelar
composer-edit-banner = Editando el mensaje
composer-save = Guardar
composer-editor-failed = No se pudo abrir el editor: { $error }
composer-link-placeholder = Dirección web
composer-link-invalid = Escribe una dirección web (http, https o mailto)
composer-link-empty = Escribe un enlace
composer-link-title-add = Añadir enlace
composer-link-title-edit = Editar enlace
composer-link-text-label = Texto
composer-link-url-label = URL
composer-link-text-placeholder = Texto que se muestra
composer-link-save = Guardar
composer-link-cancel = Cancelar
composer-link-card-label = Enlace { $url }
composer-link-card-edit = Editar enlace
composer-link-card-copy = Copiar enlace
composer-link-card-remove = Quitar enlace
composer-link-card-open = Abrir enlace
composer-staged-ready = Listo · { $size }
composer-staged-uploading = Subiendo · { $size }
composer-staged-uploading-pct = { $done } de { $size } · { $percent }%
composer-staged-failed = Ha fallado la subida · { $reason }
composer-staged-cancelled = Subida cancelada
composer-staged-retry = Reintentar
composer-staged-remove = Quitar { $name }
composer-staged-cancel = Cancelar la subida de { $name }
composer-staged-hint-ready =
    { $count ->
        [one] Se envía con 1 archivo
       *[other] Se envía con { $count } archivos
    }
composer-staged-hint-uploading =
    { $count ->
        [one] Enviar espera a 1 subida
       *[other] Enviar espera a { $count } subidas
    }
composer-staged-bar = Subiendo { $name }
composer-staged-hint-failed =
    { $count ->
        [one] 1 archivo no se envió
       *[other] { $count } archivos no se enviaron
    }
format-bold = Negrita
format-italic = Cursiva
format-underline = Subrayado
format-strike = Tachado
format-code = Código
format-code-block = Bloque de código
format-quote = Cita
format-bullet-list = Lista con viñetas
format-numbered-list = Lista numerada
format-link = Enlace
slash-usage-remind = /remind <me|@persona|#conversación> <qué> <cuándo>
slash-usage-dnd = /dnd [<minutos>m|<horas>h|off]
slash-usage-status = /status [:emoji:] [texto], o /status clear
slash-usage-away = /away
slash-usage-active = /active
slash-usage-invite = /invite @persona [@persona ...] [#canal]
slash-usage-topic = /topic <texto>
slash-usage-leave = /leave
slash-usage-mute = /mute
slash-usage-msg = /msg <@persona|#canal> [texto]
slash-usage-me = /me <texto>
slash-usage-collapse = /collapse
slash-usage-expand = /expand
slash-usage-shrug = /shrug [texto]
slash-usage-gif = /gif [búsqueda]
slash-desc-remind = Crea un recordatorio para ti o para otra persona
slash-desc-dnd = Pausa las notificaciones un rato
slash-desc-status = Pon o quita tu estado
slash-desc-away = Márcate como ausente
slash-desc-active = Márcate como activo
slash-desc-invite = Invita a personas a un canal
slash-desc-topic = Cambia el tema del canal
slash-desc-leave = Sal del canal
slash-desc-mute = Silencia o reactiva esta conversación
slash-desc-msg = Escribe a una persona o a un canal
slash-desc-me = Envía una línea de acción, como "/me saluda"
slash-desc-collapse = Oculta las imágenes y vistas previas de enlaces de esta conversación hasta que las abras
slash-desc-expand = Vuelve a mostrar las imágenes y vistas previas de enlaces de esta conversación
slash-desc-shrug = Añade un encogimiento de hombros a tu mensaje
slash-desc-gif = Busca GIF y envía uno
slash-header-matching = Coincide con “/{ $query }”
slash-header-all = Comandos
slash-source-builtin = Integrado
slash-source-workspace = Espacio de trabajo
slash-source-plugin = Plugin · { $plugin }
slash-hint-move = mover
slash-hint-complete = completar
slash-hint-run = ejecutar
slash-hint-close = cerrar
completion-hint-insert = insertar
completion-people = Personas
completion-channels = Canales
completion-emoji = Emojis
completion-matching = Coincidencias con «{ $query }»
slash-unsupported = /{ $name } no es compatible con Parla
slash-unknown-name = No hay ninguna persona ni conversación llamada { $name }
slash-not-here = /{ $name } solo funciona en un canal
slash-not-in-thread = /{ $name } no funciona en un hilo
slash-app-no-answer = /{ $name } no ha respondido. Inténtalo de nuevo.
slash-app-failed = /{ $name } ha fallado: { $error }
slash-remind-repeat-unsupported = Este proveedor no puede guardar recordatorios que se repiten
slash-remind-others-unsupported = Este proveedor no puede recordar a otras personas ni conversaciones
composer-send-later-files = Enviar más tarde no está disponible con archivos adjuntos
slash-plugin-failed = { $plugin } no pudo ejecutar /{ $name }: { $error }
slash-plugin-args-too-long = /{ $name } admite como máximo { $max } bytes de argumentos
slash-note-label = { $plugin }, solo tú ves esto
slash-note-dismiss = Descartar
composer-code-language = Lenguaje de este bloque de código: { $language }
composer-code-language-search = Buscar lenguajes
composer-code-language-none = Ningún lenguaje coincide
