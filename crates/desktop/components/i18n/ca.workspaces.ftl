## Workspace picker (several workspaces found after a sign-in)
workspace-picker-title = Tria espais de treball
workspace-picker-subtitle = Aquesta sessió pot obrir { $total } espais de treball. Cadascun se sincronitza per separat i pots afegir-los o treure'ls més tard a Configuració.
workspace-picker-add =
    { $count ->
        [one] Afegir un espai de treball
       *[other] Afegir { $count } espais de treball
    }
workspace-picker-back = Enrere
workspace-picker-another-account = Usa un altre compte
workspace-picker-selected =
    { $count ->
        [one] Un seleccionat
       *[other] { $count } seleccionats
    }
workspace-picker-cancel = Cancel·la
workspace-picker-added = Ja afegit
workspace-picker-sso = SSO
workspace-picker-2fa = 2FA
workspace-picker-signed-out = sessió tancada
workspace-picker-state-waiting = En espera
workspace-picker-state-signing-in = Iniciant la sessió
workspace-picker-state-done = Afegit
workspace-picker-state-needs-user = Et necessita
workspace-picker-state-failed = Ha fallat
workspace-picker-needs-you = Inicia la sessió a { $name } per continuar
workspace-picker-skip = Omet
workspace-picker-close = Tanca
workspace-picker-state-skipped = Omès
workspace-picker-updated = Actualitzat
workspace-picker-updating = Actualitzant...
workspace-picker-nothing-added = No s'ha pogut afegir cap espai de treball.

# The label of an icon-only close button.
close-label = Tanca
picker-hint-navigate = navegar
picker-hint-select = obre
picker-hint-close = tancar
sidebar-jump = Vés a o cerca
message-queued = En cua
composer-read-only = Inicia la sessió de nou per enviar missatges
composer-join-prompt = Encara no ets en aquest canal. Uneix-t'hi per enviar missatges.
composer-join = Uneix-te al canal
composer-joining = T'hi estàs unint…

header-star = Destaca el canal
header-unstar = Treu el destacat
header-details = Detalls del canal
header-live-call = Trucada
header-dm-local-time = { $time } hora local
header-dm-local-time-city = { $time } hora local ({ $city })
header-profile = Mostra el perfil
header-more = Més
header-title-menu = Opcions de { $name }
header-tab-messages = Missatges
header-tab-files = Fitxers
files-loading = Carregant els fitxers
files-load-error-title = No s'han pogut carregar els fitxers
files-load-error-hint = Comprova la connexió i torna-ho a provar.
files-empty-title = Encara no hi ha fitxers
files-empty-hint = Aquí apareixen els fitxers compartits en aquesta conversa, primer els més recents.
files-row-meta = { $size } · { $sharer } · { $date }
files-loading-more = Carregant més fitxers
files-load-more-error = No s'han pogut carregar més fitxers.
files-end-cap = Es mostren els { $count } fitxers més recents.
details-title = Detalls del canal
details-close = Tanca els detalls
details-none = Obre una conversa per veure'n els detalls.
details-tab-about = Informació
details-tab-members = Membres
details-tab-settings = Ajustos
details-topic = Tema
details-no-topic = Sense tema
details-purpose = Descripció
details-no-purpose = Sense descripció
details-edit = Edita
details-add-people = Afegeix persones
details-leave = Surt del canal
details-archive = Arxiva el canal
details-channel-name = Nom del canal
details-rename = Canvia el nom
details-pins = Missatges fixats
details-pop-out = Obre en una finestra nova
details-quick-star = Destaca
details-quick-starred = Destacat
details-quick-all = Tot
details-quick-mentions = Mencions
details-quick-nothing = Res
details-quick-live-call = Trucada
details-files = Fitxers
details-copy-channel-link = Copia l'enllaç del canal
details-copy-link = Copia l'enllaç
details-you = { $name } (tu)
details-bot = App
details-member-options = Opcions del membre
details-member-message = Missatge
details-member-profile = Mostra el perfil
details-member-remove = Treu del canal
details-members-search = Cerca membres
details-members-recent = Es mostren les persones que han escrit aquí fa poc. La llista completa de membres no està disponible.
details-members-none = Encara no hi ha membres per mostrar.
details-members-no-match = Ningú coincideix amb aquesta cerca.
details-members-more = { $count } més. Cerca per trobar-los.
details-members-online = En línia · { $count }
details-members-away = Absents · { $count }
details-members-show-all = Mostra tots els membres
details-members-show-all-count = Mostra els { $count } membres
header-members-recent = { $members }. Els avatars mostren qui ha escrit aquí fa poc.

## Snippets
snippet-lines =
    { $count ->
        [one] 1 línia
       *[other] { $count } línies
    }
snippet-language-text = Text sense format
snippet-copy = Copia
snippet-download = Baixa
snippet-open = Obre al visor
snippet-expand =
    { $count ->
        [one] Mostra 1 línia més
       *[other] Mostra { $count } línies més
    }
snippet-collapse = Replega
snippet-copy-preview = Copia la previsualització
snippet-partial = Es mostren { $shown } de { $total } línies. Copia la previsualització només copia aquestes; baixa el fitxer per a la resta.
snippet-partial-unknown = Es mostra la primera part. Copia la previsualització només copia aquesta; baixa el fitxer per a la resta.
snippet-offer-filter = Filtra els llenguatges
snippet-offer-no-language = Cap llenguatge no coincideix.
snippet-too-large = L'enganxat supera { $size }, massa gran per a un fragment.
snippet-attach-as-file = Adjunta com a fitxer
snippet-offer-heading =
    { $count ->
        [one] Enganxat llarg: 1 línia
       *[other] Enganxat llarg: { $count } línies
    }
snippet-offer-title = Títol (opcional)
snippet-offer-language = Llenguatge
snippet-offer-auto = detectat automàticament
snippet-offer-share = Crea el fragment
snippet-offer-paste = Enganxa com a text
snippet-offer-dismiss = Descarta l'enganxat
snippet-offer-dialog-title = Crea un fragment de codi
snippet-offer-wrap = Ajusta les línies
snippet-offer-numbers = Números de línia
snippet-offer-as-file = Envia-ho com a fitxer
composer-staged-snippet = { $language } · { $lines }
sidebar-drafts = Esborranys
sidebar-new-message = Missatge nou
sidebar-find-channel = Cerca un canal
sidebar-message-someone = Escriu a algú
switcher-placeholder-compose = Escriu a un canal o a una persona
switcher-placeholder-channels = Cerca un canal
switcher-placeholder-people = Cerca una persona
switcher-empty-channels = Cap canal coincideix.
switcher-empty-people = Cap persona coincideix.
drafts-title = Esborranys
drafts-empty-title = No hi ha esborranys
drafts-empty = El text que deixes en un editor espera aquí.
drafts-note = Els esborranys es queden en aquest dispositiu, xifrats al magatzem local. La barra lateral mostra Esborranys mentre n'hi hagi.
drafts-thread-in = Fil a { $conversation }
drafts-edited = Editat { $when }
drafts-delete = Suprimeix l'esborrany
timeline-remind-close = Tanca les hores del recordatori
header-tab-canvas = Canvas
canvas-loading = Carregant el canvas
canvas-load-error-title = No s'ha pogut carregar el canvas
canvas-load-error-hint = Comprova la teva connexió i torna-ho a provar.
canvas-untitled = Canvas sense títol
canvas-open-browser = Obre al navegador
canvas-viewer-title = Canvas
canvas-check-read-only = Només lectura
canvas-too-large-title = Aquest canvas és massa gran per mostrar-lo aquí
canvas-too-large-hint = Obre'l al navegador.
