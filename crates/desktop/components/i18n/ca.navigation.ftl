## Workspace rail
rail-add-workspace = Afegeix un espai de treball
rail-settings = Paràmetres
rail-live-call = Trucada en curs a { $place }
rail-self = El teu perfil: { $name }

## Sidebar handle and toggle
sidebar-resize-label = Canvia l'amplada de la barra lateral
panel-resize-label = Canvia l'amplada del tauler lateral
sidebar-show = Mostra la barra lateral
sidebar-hide = Amaga la barra lateral
sidebar-announce-hidden = Barra lateral amagada
sidebar-announce-shown = Barra lateral visible

## Quick switcher
switcher-not-joined = No t'hi has unit
switcher-placeholder = Vés a una conversa
switcher-empty = Cap conversa coincideix.
switcher-group-channels = Canals
switcher-group-people = Persones
switcher-group-recent = Recents
switcher-group-screens = Pantalles
switcher-group-settings = Configuració
switcher-group-threads = Fils
switcher-group-saved = Desats
switcher-group-plugins = Connectors
switcher-group-workspaces = Espais de treball
switcher-search-messages = Cerca “{ $query }” als missatges
switcher-hint-people = persones
switcher-hint-commands = ordres
switcher-unread = Sense llegir
switcher-unread-count = { $count } sense llegir
switcher-thread = Fil a { $place }: { $snippet }
switcher-thread-bare = Fil a { $place }
switcher-file-image = Imatge
switcher-file-video = Vídeo
switcher-file-audio = Àudio
switcher-file-pdf = PDF
switcher-file-snippet = Fragment
switcher-file-list = Llista
switcher-file-canvas = Canvas
switcher-file-other = Fitxer

## Command palette
command-palette-placeholder = Cerca una acció
command-palette-empty = Cap acció no coincideix.

## Enviar més tard i Programats
send-later-button = Enviar més tard
send-later-title = Enviar més tard
send-later-custom = Personalitzat…
send-later-today = Avui a les { $time }
send-later-tomorrow = Demà a les { $time }
send-later-weekday =
    { $day ->
        [mon] Dilluns
        [tue] Dimarts
        [wed] Dimecres
        [thu] Dijous
        [fri] Divendres
        [sat] Dissabte
       *[sun] Diumenge
    } a les { $time }
send-later-in-minutes =
    { $count ->
        [one] D'aquí a 1 minut
       *[other] D'aquí a { $count } minuts
    }
send-later-in-hours =
    { $count ->
        [one] D'aquí a 1 hora
       *[other] D'aquí a { $count } hores
    }
send-later-in-days =
    { $count ->
        [one] D'aquí a 1 dia
       *[other] D'aquí a { $count } dies
    }
send-later-local = Programa en local (Parla ha d'estar obert)
send-later-past = Aquesta hora ja ha passat.
send-later-too-far = Les programacions poden ser com a màxim d'aquí a { $days } dies.
send-later-invalid = Fes servir una data com 2026-12-01 i una hora de 24 hores com 09:30.
send-later-date-placeholder = AAAA-MM-DD
send-later-time-placeholder = HH:MM
send-later-schedule = Programa
send-later-summary = { $when } · { $zone }
send-later-month = { $month } { $year }
send-later-prev-month = Mes anterior
send-later-next-month = Mes següent
calendar-month-1 = gener
calendar-month-2 = febrer
calendar-month-3 = març
calendar-month-4 = abril
calendar-month-5 = maig
calendar-month-6 = juny
calendar-month-7 = juliol
calendar-month-8 = agost
calendar-month-9 = setembre
calendar-month-10 = octubre
calendar-month-11 = novembre
calendar-month-12 = desembre
calendar-weekday-mon = dl
calendar-weekday-tue = dt
calendar-weekday-wed = dc
calendar-weekday-thu = dj
calendar-weekday-fri = dv
calendar-weekday-sat = ds
calendar-weekday-sun = dg
scheduled-title = Missatges programats
scheduled-empty = No hi ha res programat.
scheduled-empty-hint = Fes servir Enviar més tard al compositor per programar un missatge.
scheduled-explainer = { $server }: l'espai de treball guarda aquests enviaments i surten encara que Parla estigui tancat. { $local }: aquests enviaments (fils, fitxers) surten només mentre Parla és obert.
scheduled-server-tag = Servidor
scheduled-local-tag = local, cal l'app oberta
scheduled-sending = enviant ara
scheduled-failed = ha fallat: { $reason }
scheduled-to = Per a { $conversation }
scheduled-edit = Edita
scheduled-delete = Elimina
scheduled-send-now = Envia ara
scheduled-retry = Torna-ho a provar
scheduled-discard = Descarta
scheduled-save = Desa
scheduled-cancel = Cancel·la
scheduled-edit-error = Revisa primer la data i l'hora.
scheduled-edit-change-time = Canvia l'hora d'enviament
scheduled-edit-quick = Opcions ràpides
scheduled-edit-time-label = Data i hora
scheduled-edit-save-time = Desa l'hora
scheduled-local-label = Local
scheduled-in-thread = en un fil
scheduled-in-minutes = d'aquí a { $count } min
scheduled-in-hours = d'aquí a { $count } h
scheduled-day-today = Avui · { $date }
scheduled-day-tomorrow = Demà · { $date }
scheduled-filter-label = Mostra
scheduled-filter-all = Tots · { $count }
scheduled-filter-failed = Fallits · { $count }
scheduled-failed-empty = No ha fallat res.
scheduled-failed-empty-hint = Aquí apareixen els missatges locals que no s'han pogut enviar.
scheduled-edit-toolbar = Format
scheduled-edit-hint = Programat al servidor · els canvis se sincronitzen
sidebar-scheduled = Programats

timeline-jump-to-latest = Veient missatges antics. Vés a l'últim
timeline-jump-date = Vés a una data
timeline-jump-yesterday = Ahir
timeline-jump-last-week = La setmana passada
timeline-jump-last-month = El mes passat

search-scope-messages = Missatges
search-scope-files = Fitxers
search-scope-people = Persones
search-scope-conversations = Canals
search-from-provider = De { $provider }
search-sort = Ordena
search-sort-label = Ordena: { $sort }
search-sort-relevant = Més rellevants
search-sort-newest = Més recents
search-sort-oldest = Més antics
search-sort-within-loaded = Ordenat dins dels resultats carregats
search-offline-note = Sense connexió: només es mostren els missatges desats al dispositiu.
search-offline-note-server = Sense connexió: la cerca necessita connexió.
search-warning-unknown = Cap coincidència per a { $names }, així que s'ha ignorat.
search-remote-error = La cerca al servidor ha fallat; es mostren els resultats desats al dispositiu.
search-remote-error-server = La cerca al servidor ha fallat.
search-more-error = No s'han pogut carregar més resultats. Es mostren els ja carregats; fes servir «Mostra més resultats» per tornar-ho a provar.
search-more = Mostra més resultats
search-more-loading = Carregant més resultats…
search-clear = Esborra la cerca
search-pill = Filtre { $filter } { $value }
search-pill-remove = Treu el filtre { $filter } { $value }
search-recent = Cerques recents
search-recent-clear = Esborra
search-recent-row = Torna a cercar: { $query }
search-copy-link = Copia l'enllaç
search-filter-in = Filtra per conversa
search-filter-from = Filtra per autor
search-filter-before = Filtra per data de fi
search-filter-after = Filtra per data d'inici
search-filter-has = Filtra per contingut
search-date-today = Avui
search-date-week = Darrers 7 dies
search-date-month = Darrers 30 dies
search-date-year = Aquest any
search-date-before-today = Abans d’avui
search-date-before-week = Fa més de 7 dies
search-date-before-month = Fa més de 30 dies
search-date-before-year = Abans d’aquest any
search-has-file = Un fitxer
search-has-link = Un enllaç
search-has-reaction = Una reacció
search-has-pin = Un element fixat
search-results-sources =
    { $count ->
        [one] 1 resultat
       *[other] { $count } resultats
    } · { $server } del servidor, { $local } de la memòria cau local
rail-all-unreads = Tots els no llegits
rail-all-mentions = Totes les mencions
rail-all-scheduled = Tots els programats
rail-open-elsewhere = { $workspace }, obert en una altra finestra
aggregate-activity-title = Activitat
aggregate-tab-unreads = No llegits
aggregate-tab-threads = Fils
aggregate-tab-mentions = Mencions
aggregate-tab-later = Més tard
aggregate-all-workspaces = Tots els espais de treball
aggregate-mentions-only = Només mencions
aggregate-open-channel = Obre el canal
aggregate-fold = Redueix
aggregate-unfold = Desplega
aggregate-collapsed-plain = Plegat
aggregate-collapsed =
    { $others ->
        [0] Plegat · { $names }
        [one] Plegat · { $names } i 1 més
       *[other] Plegat · { $names } i { $others } més
    }
aggregate-show-more-messages =
    { $count ->
        [one] Mostra 1 missatge més
       *[other] Mostra { $count } missatges més
    }
aggregate-scheduled-title = Tots els programats
aggregate-unreads-empty = No hi ha res per llegir en cap espai de treball.
aggregate-mentions-empty = No hi ha mencions en cap espai de treball.
aggregate-tab-all = Tot
aggregate-activity-empty = Res de nou. Aquí apareixen les reaccions, mencions i invitacions.
aggregate-activity-reaction = Ha reaccionat { $emoji } al teu missatge
aggregate-activity-reaction-plain = Ha reaccionat al teu missatge
aggregate-activity-mention = T'ha mencionat
aggregate-activity-invite = T'ha afegit a { $conversation }
aggregate-activity-thread =
    { $count ->
        [0] Respostes noves
        [one] 1 resposta nova
       *[other] { $count } respostes noves
    }
aggregate-activity-direct =
    { $count ->
        [0] Missatge nou
        [one] 1 missatge nou
       *[other] { $count } missatges nous
    }
aggregate-activity-channel =
    { $count ->
        [0] Missatges nous
        [one] 1 missatge nou
       *[other] { $count } missatges nous
    }
aggregate-activity-app = Notificació d'una aplicació
aggregate-activity-reminder = Recordatori
aggregate-activity-other = Activitat
aggregate-activity-place = { $conversation } · { $date } { $time }
aggregate-activity-label = { $heading }. { $summary }. { $place }. { $workspace }
aggregate-activity-label-unread = No llegit. { $heading }. { $summary }. { $place }. { $workspace }
aggregate-open-to-load = obre per carregar
aggregate-mark-all-read = Marca-ho tot com a llegit
aggregate-mark-read = Marca com a llegit
aggregate-confirm-mark =
    { $count ->
        [one] Vols marcar aquesta conversa com a llegida?
       *[other] Vols marcar les { $count } converses com a llegides?
    }
aggregate-show-more = Mostra'n més (en queden { $count })
aggregate-confirm = Marca com a llegit
