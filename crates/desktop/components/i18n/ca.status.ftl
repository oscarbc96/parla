## Notification controls
notify-pause-title = Posa en pausa les notificacions
notify-pause-30m = 30 minuts
notify-pause-1h = 1 hora
notify-pause-2h = 2 hores
notify-pause-tomorrow = Fins demà a les { $time }
notify-pause-custom = Personalitzat...
notify-pause-custom-placeholder = 45m
notify-pause-custom-hint = Minuts, o com 1h30m
notify-paused-today = Notificacions en pausa fins a les { $time }
notify-paused-tomorrow = Notificacions en pausa fins demà a les { $time }
notify-paused-date = Notificacions en pausa fins al { $when }
notify-resume = Reprèn les notificacions
notify-menu-notifications = Notificacions
notify-level-title = Notifica sobre
notify-level-default = Per defecte
notify-level-all = Tots els missatges nous
notify-level-mentions = Mencions i paraules clau
notify-level-nothing = Res
notify-mute = Silencia la conversa
notify-unmute = Deixa de silenciar la conversa
notify-mute-channel = Silencia el canal
notify-unmute-channel = Deixa de silenciar el canal
notify-threads = Respostes als fils que segueixo
notify-threads-hint = Sempre actives als fils que has iniciat
notify-sound = So
notify-sound-on = Subtil
notify-sound-off = Desactivat
notify-mute-hour = Silencia durant 1 hora
header-notify = Notificacions

reminders-title = Recordatoris
reminders-loading = Carregant recordatoris...
reminders-empty = No hi ha recordatoris.
reminders-overdue = Vençuts
reminders-empty-hint = Afegeix-ne un a dalt: digues què i quan.
reminders-upcoming = Propers
reminders-recurring = Recurrents
reminders-completed = Completats
reminders-mark-complete = Marca com a completat
reminders-delete = Elimina
reminders-add = Afegeix un recordatori
reminders-add-error = Escriu què recordar i després quan, per exemple "Estirar-se in 20 minutes" o "Enviar les notes tomorrow at 09:00".
reminders-local-note = Aquest espai de treball no desa recordatoris, així que Parla els desa en aquest equip. Encara no t'avisa quan en toca un.
reminders-when = { $date }, { $time }
reminders-snooze = Posposa
reminders-edit = Edita el recordatori
reminders-preset-in-20-minutes = D'aquí a 20 minuts
reminders-preset-in-1-hour = D'aquí a 1 hora
reminders-preset-in-3-hours = D'aquí a 3 hores
reminders-preset-tomorrow = Demà { $time }
reminders-preset-next-week = Dilluns que ve { $time }
reminders-edit-what = Recorda'm
reminders-edit-when = Quan
reminders-edit-when-keep = Deixa-ho en blanc per mantenir { $when }
reminders-edit-repeat = Repeteix
reminders-repeat-never = Mai
reminders-repeat-daily = Cada dia
reminders-repeat-weekly = Cada setmana
reminders-edit-cancel = Cancel·la
reminders-edit-save = Desa
reminders-edit-error = Escriu què recordar i una hora com "tomorrow at 09:00", o deixa-la en blanc.
reminders-edit-repeat-hint = Tria com es repeteix a Repeteix; escriu només quan toca la propera vegada.
reminders-about-message = Fes el seguiment d'aquest missatge
reminders-linked-message = Missatge enllaçat · { $place }
reminders-open-message = Obre el missatge
reminders-add-placeholder = Enviar les notes tomorrow at 09:00
reminders-add-hint = Escriu-ho com ho diries i acaba amb quan: “in 2 hours”, “tomorrow at 09:00”, “on monday”, “every monday”. Parla llegeix l'hora en aquest equip.
reminders-done = Fet
reminders-filter-label = Mostra
reminders-filter-open = Oberts · { $count }
reminders-completed-empty = Encara no n'has completat cap.
reminders-completed-empty-hint = Marca un recordatori per completar-lo.
reminders-clear-completed = Esborra els completats
reminders-context-rest = a { $place }: «{ $excerpt }»
sidebar-reminders = Recordatoris

## Profile panel
profile-title = Perfil
profile-loading = Carregant el perfil...
profile-load-error-title = No s'ha pogut carregar aquest perfil
profile-load-error-hint = Torna-ho a provar d'aquí a un moment.
profile-local-time-label = Hora local
profile-local-time = { $time } · { $place } ({ $offset })
profile-offset-same = mateixa hora
profile-offset-ahead = { $amount } per davant
profile-offset-behind = { $amount } per darrere
profile-amount-min = { $m } min
profile-amount-h =
    { $h ->
        [one] 1 hora
       *[other] { $h } hores
    }
profile-amount-hm = { $h } h { $m } min
profile-presence-active = Actiu
profile-presence-away = Absent
profile-dnd = Notificacions
profile-live-call-label = Trucada
profile-live-call = En una trucada
profile-email = Correu
profile-phone = Telèfon
profile-copy = Copia
profile-bot = App
profile-deactivated = Aquest compte està desactivat
profile-message = Missatge
profile-live-call-start = Trucada
profile-edit-status = Edita l'estat
profile-set-away = Posa't com a absent
profile-set-active = Posa't com a actiu

## Status dialog
status-title = Estableix el teu estat
status-text-placeholder = Quin és el teu estat?
status-clear-after = Esborra després de
status-pause-label = Posa en pausa les notificacions
status-pause-off = No
status-pause-until-clears = Fins que s'esborri l'estat
status-pause-needs-expiry = Tria quan s'esborra
status-pause-custom = Personalitzat…
status-pause-minutes = Minuts
status-expiry-never = No esborris
status-expiry-30m = 30 minuts
status-expiry-1h = 1 hora
status-expiry-4h = 4 hores
status-expiry-today = Avui
status-expiry-week = Aquesta setmana
status-expiry-custom = Personalitzat...
status-custom-placeholder = 45m
status-custom-hint = Minuts, o com 1h30m
status-save = Desa l'estat
status-cancel = Cancel·la
status-close = Tanca
status-field-clear = Esborra
status-emoji-pick = Tria un emoji
status-custom-label = Durada
status-footer-hint = Els companys ho veuen al costat del teu nom.
status-preset-focusing = Concentració
status-preset-meeting = En una reunió
status-preset-commuting = De camí
status-preset-sick = De baixa
status-preset-holiday = De vacances
status-presets-for = Per a { $workspace }

## Accions de missatge, fixats, marcadors, Més tard i Fils
message-action-reply = Respon al fil
message-action-react = Afegeix una reacció
message-action-save = Desa per a més tard
message-action-unsave = Treu dels desats
message-action-pin = Fixa a la conversa
message-action-unpin = Deixa de fixar
message-action-copy-link = Copia l'enllaç
message-action-mark-unread = Marca com a no llegit
message-action-open-window = Obre en una finestra nova
message-action-preview-links = Mostra les previsualitzacions dels enllaços
# Heading of the message menu's group of entries that plugins add.
message-actions-plugins = Connectors
message-action-create-issue = Crea una incidència a partir del missatge
message-action-edit = Edita el missatge
message-action-delete = Elimina el missatge
message-action-remind = Recorda-m'ho
message-actions = Accions del missatge
message-actions-more = Més accions
collections-loading = Carregant...
collections-loading-message = Carregant el missatge...
collections-more = Mostra'n més
header-read-only = Només lectura
header-pins = Fixats
header-pins-count = Fixats ({ $count })
pins-title = Missatges fixats
pins-title-in = Fixats a { $name }
pins-empty = Encara no hi ha res fixat aquí.
pins-unpin = Deixa de fixar
bookmarks-add = Afegeix un marcador
bookmarks-add-title = Títol
bookmarks-add-link = Enllaç (https://...)
bookmarks-save = Afegeix
bookmarks-invalid = Cal un títol i un enllaç http, https o mailto.
saved-title = Més tard
saved-empty = Res desat per a més tard.
saved-remove = Treu
saved-due = Venç el { $date }
saved-overdue = Vençut · { $when }
later-aside-label = Desat per a més tard
later-aside-in-progress = En curs
later-aside-done = Fet
later-aside-none-done = No hi ha res marcat com a fet.
threads-title = Fils
threads-empty = No segueixes cap fil.
threads-unread =
    { $count ->
        [one] 1 resposta sense llegir
       *[other] { $count } respostes sense llegir
    }
sidebar-threads = Fils
sidebar-later = Més tard
action-timeline-toggle-pin = Fixa o deixa de fixar el missatge
action-timeline-toggle-saved = Desa o treu dels desats
action-timeline-copy-link = Copia l'enllaç al missatge
live-call-bar-title = Trucada
live-call-bar-started-now = Ha començat ara mateix
live-call-bar-started-minutes = Ha començat fa { $minutes } min
live-call-bar-started-hours = Ha començat fa { $hours } h
live-call-bar-more = +{ $count }
live-call-bar-join = Uneix-te
live-call-bar-start = Inicia una trucada
live-call-bar-self-in = Ets en aquesta trucada des d'un altre dispositiu
call-bar-connecting = S'està connectant...
call-bar-leaving = S'està sortint...
call-bar-participants =
    { $count ->
        [one] 1 persona a la trucada
       *[other] { $count } persones a la trucada
    }
call-bar-mute = Silencia
call-bar-unmute = Activa el micròfon
call-bar-mute-in-window = Silencia des de la finestra de la trucada
call-bar-camera-on = Càmera activada
call-bar-camera-off = Càmera desactivada
call-bar-camera-start = Activa el vídeo
call-bar-camera-cancel = Cancel·la l'activació del vídeo
call-bar-camera-stop = Desactiva el vídeo
call-bar-screen-start = Comparteix la pantalla
call-bar-screen-cancel = Cancel·la l'inici de compartir
call-bar-screen-stop = Deixa de compartir
call-bar-show-window = Mostra la finestra de la trucada
call-bar-leave = Surt
call-bar-open-in-browser = Obre al navegador
call-bar-speaking = { $name } està parlant
call-bar-speaking-more =
    { $count ->
        [one] { $name } i 1 persona més estan parlant
       *[other] { $name } i { $count } persones més estan parlant
    }
call-bar-more = +{ $count }
call-bar-devices = Dispositius
call-bar-device-default = Predeterminat del sistema
call-bar-device-input = Micròfon
call-bar-device-output = Altaveu
call-bar-person-muted = { $name }, silenciat
call-bar-title-channel = Trucada a #{ $name }
call-bar-title = Trucada amb { $name }
call-bar-title-empty = Trucada
call-video-speaking = { $name }, parlant
call-video-screen-of = Pantalla de { $name }
call-video-more = +{ $count } més
call-window-keep-on-top = Mantén en primer pla
call-window-mini = Finestra mini
call-bar-chat = Obre la conversa de la trucada
call-shortcut-mute = silencia
call-shortcut-leave = surt
call-mini-expand = Torna a la finestra de la trucada
call-screen-fit = Ajusta
call-screen-actual = Mida real
call-screen-full-screen = Pantalla completa
call-screen-exit-full-screen = Surt de la pantalla completa
share-title = Comparteix la pantalla
share-tab-screen = Pantalla sencera
share-tab-window = Finestra
share-display = Pantalla { $number }
share-display-size = { $width } × { $height }
share-display-main-size = Principal · { $width } × { $height }
share-window-name = { $app } · { $title }
share-loading = Cercant pantalles i finestres...
share-failed = Parla no pot veure les teves pantalles. Permet la gravació de pantalla per a Parla a la Configuració del Sistema i torna-ho a provar.
share-no-displays = No hi ha cap pantalla per compartir.
share-no-windows = No hi ha cap finestra per compartir.
share-hide-own = Amaga les finestres de Parla en compartir
share-hide-own-hint = Els teus missatges i avisos continuen sent privats
share-cursor = Mostra el cursor
share-permission = El macOS demana permís de gravació de pantalla una vegada
share-cancel = Cancel·la
share-start = Comparteix { $name }
share-start-none = Comparteix
share-pill = Estàs compartint { $name }
share-stop = Atura
live-call-card-heading = Trucada
live-call-card-live = En directe
live-call-card-heading-in = Trucada a #{ $name }
live-call-card-heading-ended = Trucada acabada
live-call-card-lasted = Ha durat { $minutes } min
live-call-card-here = { $count } aquí
live-call-card-joined =
    { $count ->
        [one] S'hi ha unit 1 persona
       *[other] S'hi han unit { $count } persones
    }
live-call-card-more = +{ $count }
live-call-live-pill = Trucada en directe
header-join-live-call = Uneix-te a la trucada
live-call-card-started-by = L'ha començat { $name }
call-card-join = Uneix-te
ring-banner-text = { $caller } et truca
ring-banner-detail = Trucada · sonant
ring-banner-join = Uneix-te
ring-banner-decline = Rebutja
