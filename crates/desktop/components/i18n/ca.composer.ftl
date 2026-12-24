## Editor
composer-placeholder = Escriu un missatge
composer-placeholder-conversation = Missatge a { $conversation }
composer-typing =
    { $count ->
        [1] { $first } està escrivint
        [2] { $first } i { $second } estan escrivint
       *[other] Diverses persones estan escrivint
    }
# The strip above the composer when a plugin's pre-send check found
# something in the draft. $count is how many issues.
composer-presend-chip =
    { $count ->
        [one] Revisió abans d'enviar: 1 problema
       *[other] Revisió abans d'enviar: { $count } problemes
    }
# After the issue's own text: "… · from Spellguard plugin".
composer-presend-from = del connector { $plugin }
composer-presend-fix = Corregeix
composer-presend-send-anyway = Envia igualment
composer-presend-edit = Edita
composer-edit-placeholder = Edita el missatge
composer-reply-placeholder = Respon…
composer-reply-in-thread-placeholder = Respon al fil
composer-attach = Adjunta fitxers
composer-emoji = Afegeix un emoji
composer-gif = GIF
composer-mention = Menciona algú
composer-commands = Ordres de barra
composer-record = Grava un clip
composer-send = Envia
composer-key-hint = { $send } envia { $dot } { $newline } nova línia
composer-key-enter = intro
composer-edit-key-hint = esc per cancel·lar · { $save } per desar
composer-key-cmd-enter-mac = ⌘⏎
composer-key-cmd-enter = Ctrl+⏎
composer-broadcast = Envia també a la conversa
composer-broadcast-prefix = Envia també a
composer-broadcast-to = Envia també a { $conversation }
composer-mention-group =
    Grup · { $count ->
        [one] 1 persona
       *[other] { $count } persones
    }
composer-paste-failed = No s'ha pogut llegir la imatge enganxada: { $error }
composer-paste-unsupported = Enganxar imatges encara no està disponible aquí
composer-open-in-editor = Obre a l'editor
composer-editing-in = S'està editant a { $editor }
composer-editing-in-default = S'està editant al teu editor de text
composer-editing-done = Fet
composer-editing-cancel = Cancel·la
composer-edit-banner = Editant el missatge
composer-save = Desa
composer-editor-failed = No s'ha pogut obrir l'editor: { $error }
composer-link-placeholder = Adreça web
composer-link-invalid = Escriu una adreça web (http, https o mailto)
composer-link-empty = Escriu un enllaç
composer-link-title-add = Afegeix un enllaç
composer-link-title-edit = Edita l'enllaç
composer-link-text-label = Text
composer-link-url-label = URL
composer-link-text-placeholder = Text que es mostra
composer-link-save = Desa
composer-link-cancel = Cancel·la
composer-link-card-label = Enllaç { $url }
composer-link-card-edit = Edita l'enllaç
composer-link-card-copy = Copia l'enllaç
composer-link-card-remove = Treu l'enllaç
composer-link-card-open = Obre l'enllaç
composer-staged-ready = Llest · { $size }
composer-staged-uploading = Pujant · { $size }
composer-staged-uploading-pct = { $done } de { $size } · { $percent }%
composer-staged-failed = La pujada ha fallat · { $reason }
composer-staged-cancelled = Pujada cancel·lada
composer-staged-retry = Torna-ho a provar
composer-staged-remove = Treu { $name }
composer-staged-cancel = Cancel·la la pujada de { $name }
composer-staged-hint-ready =
    { $count ->
        [one] S'envia amb 1 fitxer
       *[other] S'envia amb { $count } fitxers
    }
composer-staged-hint-uploading =
    { $count ->
        [one] Cal esperar 1 pujada per enviar
       *[other] Cal esperar { $count } pujades per enviar
    }
composer-staged-bar = Pujant { $name }
composer-staged-hint-failed =
    { $count ->
        [one] 1 fitxer no s'ha enviat
       *[other] { $count } fitxers no s'han enviat
    }
format-bold = Negreta
format-italic = Cursiva
format-underline = Subratllat
format-strike = Ratllat
format-code = Codi
format-code-block = Bloc de codi
format-quote = Cita
format-bullet-list = Llista amb pics
format-numbered-list = Llista numerada
format-link = Enllaç
slash-usage-remind = /remind <me|@persona|#conversa> <què> <quan>
slash-usage-dnd = /dnd [<minuts>m|<hores>h|off]
slash-usage-status = /status [:emoji:] [text], o /status clear
slash-usage-away = /away
slash-usage-active = /active
slash-usage-invite = /invite @persona [@persona ...] [#canal]
slash-usage-topic = /topic <text>
slash-usage-leave = /leave
slash-usage-mute = /mute
slash-usage-msg = /msg <@persona|#canal> [text]
slash-usage-me = /me <text>
slash-usage-collapse = /collapse
slash-usage-expand = /expand
slash-usage-shrug = /shrug [text]
slash-usage-gif = /gif [cerca]
slash-desc-remind = Crea un recordatori per a tu o per a una altra persona
slash-desc-dnd = Atura les notificacions una estona
slash-desc-status = Posa o treu el teu estat
slash-desc-away = Marca't com a absent
slash-desc-active = Marca't com a actiu
slash-desc-invite = Convida persones a un canal
slash-desc-topic = Canvia el tema del canal
slash-desc-leave = Surt del canal
slash-desc-mute = Silencia o reactiva aquesta conversa
slash-desc-msg = Escriu a una persona o a un canal
slash-desc-me = Envia una línia d'acció, com "/me saluda"
slash-desc-collapse = Amaga les imatges i les previsualitzacions d'enllaços d'aquesta conversa fins que les obris
slash-desc-expand = Torna a mostrar les imatges i les previsualitzacions d'enllaços d'aquesta conversa
slash-desc-shrug = Afegeix un arronsament d'espatlles al teu missatge
slash-desc-gif = Cerca GIF i n'envia un
slash-header-matching = Coincideix amb “/{ $query }”
slash-header-all = Ordres
slash-source-builtin = Integrada
slash-source-workspace = Espai de treball
slash-source-plugin = Connector · { $plugin }
slash-hint-move = moure
slash-hint-complete = completar
slash-hint-run = executar
slash-hint-close = tancar
completion-hint-insert = inserir
completion-people = Persones
completion-channels = Canals
completion-emoji = Emojis
completion-matching = Coincidències amb «{ $query }»
slash-unsupported = /{ $name } no és compatible amb Parla
slash-unknown-name = No hi ha cap persona ni conversa anomenada { $name }
slash-not-here = /{ $name } només funciona en un canal
slash-not-in-thread = /{ $name } no funciona en un fil
slash-app-no-answer = /{ $name } no ha respost. Torna-ho a provar.
slash-app-failed = /{ $name } ha fallat: { $error }
slash-remind-repeat-unsupported = Aquest proveïdor no pot guardar recordatoris que es repeteixen
slash-remind-others-unsupported = Aquest proveïdor no pot recordar a altres persones ni converses
composer-send-later-files = Enviar més tard no està disponible amb fitxers adjunts
slash-plugin-failed = { $plugin } no ha pogut executar /{ $name }: { $error }
slash-plugin-args-too-long = /{ $name } admet com a màxim { $max } bytes d'arguments
slash-note-label = { $plugin }, només ho veus tu
slash-note-dismiss = Descarta
composer-code-language = Llenguatge d'aquest bloc de codi: { $language }
composer-code-language-search = Cerca llenguatges
composer-code-language-none = Cap llenguatge coincideix
