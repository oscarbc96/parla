# Catàleg de l'intèrfície de Parla (català).

## Accions (títols a la paleta d'ordres i a la documentació del mapa de tecles)
action-app-quit = Surt de Parla
action-app-open-settings = Obre els paràmetres
action-app-open-keymap = Obre el mapa de tecles
action-app-command-palette = Paleta d'ordres
action-app-reload-config = Torna a carregar la configuració
action-app-check-for-updates = Cerca actualitzacions
action-app-about = Quant a Parla
action-composer-gif-picker = Selector de GIF
action-theme-toggle-mode = Canvia entre mode clar i fosc
action-store-rebuild-cache = Reconstrueix la memòria cau
action-mcp-rebuild-audit-log = Reconstrueix el registre d'auditoria
action-auth-sign-in-again = Torna a iniciar la sessió
action-auth-sign-out = Tanca la sessió
action-workspace-remove-workspace = Treu aquest espai de treball de Parla
action-app-delete-all-data = Esborra totes les dades de Parla

## Errors del proveïdor que no porten text propi
error-session-expired = la sessió ha caducat
error-not-allowed = no permès: { $detail }
error-rate-limited = massa peticions
error-network = error de xarxa: { $detail }
error-detail = { $detail }
error-unsupported = no disponible aquí
error-too-large = massa gran
error-removal-running = l'espai de treball continua actiu

## Finestra
shell-no-accounts = Encara no hi ha comptes. Inicia la sessió per començar.
shell-connecting = Connectant...
shell-still-connecting = Encara connectant...
shell-retry = Torna-ho a provar
shell-start-failed = No s'ha pogut iniciar l'espai de treball.
shell-load-failed = No s'ha pogut carregar l'espai de treball: { $reason }
shell-unknown-provider = Aquest compte pertany a un proveïdor desconegut ({ $provider }).
shell-bootstrap-timeout = el servidor no ha respost a temps
shell-remove-title = Vols treure { $name } de Parla?
shell-remove-detail = Tanca la teva sessió en aquest espai de treball només en aquest dispositiu. No s'esborra res del servidor.
shell-remove-confirm = Treu l'espai de treball
shell-open-in-new-window = Obre en una finestra nova
shell-remove-item-messages = Els seus missatges i fitxers a la memòria cau
shell-remove-item-drafts = Els seus esborranys i els missatges en cua que no s'han enviat
shell-remove-item-sign-in = El seu inici de sessió desat
shell-set-status = Estableix un estat...
shell-set-away = Posa't com a absent
shell-set-active = Posa't com a actiu
shell-delete-all-title = Vols eliminar totes les dades locals?
shell-delete-all-detail = Fes-ho servir abans de desinstal·lar o per començar de nou.
shell-delete-all-confirm = Elimina i surt
shell-delete-all-export = Exporta la configuració abans
shell-delete-all-export-pick = Exporta
shell-delete-all-exported = Configuració exportada a { $path }
shell-delete-all-export-failed = No s'ha pogut exportar la configuració: { $reason }
shell-delete-all-item-workspaces = Els espais de treball i els seus magatzems xifrats
shell-delete-all-item-credentials = Les credencials i les claus dels magatzems
shell-delete-all-item-plugins = Els connectors i les seves dades
shell-delete-all-item-settings = La configuració, les dreceres i els teus temes
shell-delete-message-title = Vols eliminar el missatge?
shell-delete-message-body = Això l'elimina per a tothom a { $channel }. No es pot desfer.
shell-delete-message-body-conversation = Això l'elimina per a tothom en aquesta conversa. No es pot desfer.
shell-delete-message-confirm = Elimina
shell-removal-failed = No s'ha pogut acabar d'esborrar les dades: { $reason }
menu-view-details = Mostra els detalls
menu-view-channel-details = Mostra els detalls del canal
menu-star = Destaca
menu-move-to = Mou a { $section }
menu-move-to-channels = Mou a Canals
menu-move-to-direct-messages = Mou a Missatges directes
menu-sidebar-settings = Paràmetres de la barra lateral…
menu-organise-sidebar = Organitza la barra lateral
menu-unstar = Treu dels destacats
menu-star-channel = Destaca el canal
menu-unstar-channel = Treu el canal dels destacats
menu-mark-read = Marca-ho tot com a llegit
menu-copy-link = Copia l'enllaç
menu-edit-channel = Edita el canal…
menu-add-people = Afegeix persones…
menu-leave-channel = Surt del canal
menu-archive-channel = Arxiva el canal
shell-pop-out = Obre en una finestra nova
shell-notify-settings = Tots els ajustos de notificacions…
shell-show-details = Mostra els detalls del canal
shell-hide-details = Amaga els detalls del canal
shell-pop-out-title = { $conversation } · { $workspace }
thread-back = Torna a la finestra principal
thread-more = Més
thread-close-window = Tanca el fil

## Avisos
expiry-message = La sessió ({ $workspace }) ha caducat.
expiry-detail = Encara pots llegir els missatges de la memòria cau.
expiry-sign-in-again = Torna a iniciar la sessió
offline-queued = { $count ->
    [0] Estàs sense connexió. Els missatges que enviïs sortiran quan tornis a estar en línia.
    [one] Estàs sense connexió. 1 missatge s'enviarà quan tornis a estar en línia.
   *[other] Estàs sense connexió. { $count } missatges s'enviaran quan tornis a estar en línia.
}
offline-retry-now = Reintenta ara
store-banner-unreadable = No es pot obrir la memòria cau local d'aquest espai de treball. Els missatges tornaran a carregar-se des de { $provider }. Els missatges en cua i els esborranys desats en aquest dispositiu no es poden recuperar.
store-banner-rebuild = Reconstrueix la memòria cau
store-banner-title = Funcionant sense la memòria cau
store-banner-details = Detalls
store-full-message = El magatzem local és gairebé ple
store-full-detail = El disc que el conté té { $free } lliures.
store-full-manage = Gestiona l'emmagatzematge
store-notice-unencrypted = El xifratge de disc complet està desactivat: les memòries cau d'imatges es desen sense xifrar en aquest dispositiu.
mcp-notice-socket-unsafe = MCP: la carpeta { $path } no és privada per al teu usuari, així que MCP no escolta. Fes-la teva amb mode 0700 i reinicia Parla.
mcp-notice-audit = MCP: no es pot obrir el registre d'auditoria. Executa "Reconstrueix el registre d'auditoria" per començar-ne un de nou.
warning-keymap = mapa de tecles: { $detail }
warning-keymap-bad-keystrokes = mapa de tecles: tecles no vàlides { $keystrokes }

## Fitxers
file-error-no-download = Aquest fitxer no es pot baixar
file-error-download-failed = La baixada ha fallat: { $reason }
file-error-needs-connection = Les pujades necessiten connexió: connecta't i torna-ho a provar (les pujades no es posen en cua)
file-error-refused = { $reasons }
gif-upload-failed = No s'ha pogut baixar el GIF, així que no s'ha enviat res.

## Visor de fitxers
media-viewer-meta = { $sender } a { $place } · { $time } · { $size }
media-viewer-meta-direct = { $sender } · { $time } · { $size }
media-viewer-dimensions = { $width } × { $height }
media-viewer-percent = { $value } %
media-viewer-zoom-in = Amplia
media-viewer-zoom-out = Redueix
media-viewer-actual-size = Mida real
media-viewer-fit = Ajusta a la finestra
media-viewer-copy = Copia la imatge
media-viewer-copied = Imatge copiada
media-viewer-download = Baixa
media-viewer-open-external = Obre a l'app predeterminada
media-viewer-close = Tanca el visor
media-viewer-today = Avui { $time }
media-viewer-yesterday = Ahir { $time }
media-viewer-open-in-channel = Obre al canal
media-viewer-prev = Fitxer anterior
media-viewer-next = Fitxer següent
media-viewer-position = { $index } de { $count }
media-viewer-position-in = { $index } de { $count } a { $place }
media-viewer-loading = S'està carregant la imatge
media-viewer-failed = Aquesta imatge no es pot mostrar aquí. Obre-la a l'app predeterminada.
media-viewer-pdf = PDF · { $size }
media-viewer-pdf-page = PDF · es mostra la primera pàgina · { $size }
media-viewer-pdf-note = Parla no dibuixa les pàgines d'un PDF. Obre el fitxer a l'app predeterminada per llegir-lo.

## Quant a
about-version = Parla { $version }
about-licence = Llicència: MPL-2.0
about-privacy = Privadesa
about-terms = Condicions
about-licences = Llicències de tercers
about-source = Codi font
about-security = Informar d'un problema de seguretat
about-name = Parla
about-tagline = Un client de xat d'escriptori petit i ràpid.
about-version-label = Versió
about-licence-label = Llicència
about-copy-version = Copia la informació de versió
about-copied = Copiat
about-build-label = Compilació
about-updates-label = Actualitzacions
about-update-unknown = Encara no s'ha comprovat
about-update-checking = Comprovant...
about-up-to-date = Estàs al dia
about-update-available = La versió { $version } està disponible
about-update-failed = No s'ha pogut comprovar
about-check-updates = Comprova si hi ha actualitzacions
about-made-by = Fet pels col·laboradors de Parla. Documentació CC-BY-4.0.

## Notificacions
notification-action-reply = Respon
notification-action-mark-read = Marca com a llegit
notification-title-channel = { $author } a #{ $channel }
notification-body-files =
    { $count ->
        [one] { $count } fitxer
       *[other] { $count } fitxers
    }
notification-reminder-title = Recordatori
reminder-about-message = Fes el seguiment d'aquest missatge
session-expired-title = Torna a iniciar la sessió a { $workspace }
session-expired-body = La teva sessió ha acabat. Fes clic per iniciar la sessió.
notifications-permission-denied = Les notificacions de Parla estan desactivades als Ajustos del Sistema. Activa-les a Notificacions > Parla.

## Missatges programats
schedule-late-title =
    { $count ->
        [one] Vols enviar el missatge programat que ha vençut?
       *[other] Vols enviar els { $count } missatges programats que han vençut?
    }
schedule-late-detail =
    { $count ->
        [one] Aquest missatge es va programar per a una hora en què Parla no estava obert.
       *[other] Aquests missatges es van programar per a una hora en què Parla no estava obert.
    }
schedule-late-keep = Mantén programat per a més tard
schedule-late-send = Envia ara
schedule-late-line = { $label }: { $text }
action-workspace-pause-notifications = Posa en pausa les notificacions
action-workspace-set-status = Estableix un estat
action-workspace-pop-out-conversation = Obre la conversa en una finestra nova
action-workspace-pop-out-thread = Obre el fil en una finestra nova
action-workspace-new-window = Finestra nova
message-edit-failed = No s'ha pogut editar el missatge. S'ha deixat tal com estava.
message-delete-failed = No s'ha pogut eliminar el missatge. Encara hi és.
huddle-open-in = Obre aquest huddle a { $provider }
call-fallback-browser = No s'ha pogut obrir la finestra de la trucada; s'ha obert al navegador
call-fallback-app = No s'ha pogut obrir la finestra de la trucada; s'ha obert a l'app del proveïdor
call-native-fallback-browser = No s'ha pogut unir amb àudio natiu; s'ha obert al navegador
call-native-fallback-app = No s'ha pogut unir amb àudio natiu; s'ha obert a l'app del proveïdor
call-native-no-mic = El micròfon no està disponible; pots escoltar però no parlar
call-native-no-speaker = L'altaveu no està disponible; revisa la sortida d'àudio
call-person-unknown = Algú
call-native-failed = La trucada ha acabat inesperadament
call-helper-crashed = La finestra de la trucada s'ha tancat inesperadament
call-switch-title = Vols sortir del huddle actual i unir-te a aquest?
call-switch-leave = Surt i uneix-me
call-switch-stay = Queda't
call-window-title = Huddle a { $name }
call-window-title-empty = Huddle
call-window-empty = Ningú no té la càmera activada
call-video-you = Tu
call-video-unavailable = No s'ha pogut activar la càmera
call-screen-unavailable = No s'ha pogut compartir la pantalla
call-video-permission = Parla no pot fer servir la càmera: permet-ho a Configuració del Sistema, Privadesa i seguretat, Càmera
call-screen-permission = Parla no pot gravar la pantalla: permet-ho a Configuració del Sistema, Privadesa i seguretat, Gravació de pantalla, i reinicia Parla
action-call-toggle-mute = Silencia o activa el micròfon
action-call-leave = Surt del huddle
action-call-show-window = Mostra la finestra de la trucada
action-call-toggle-video-window = Mostra o amaga la finestra de la trucada
action-call-toggle-keep-on-top = Mantén o no la finestra de la trucada en primer pla
action-call-show-mini-window = Mostra la finestra mini de la trucada

## Trucades
ring-title = { $caller } et truca a un huddle
ring-body = Huddle entrant
ring-join = Uneix-te
ring-decline = Rebutja
ring-missed-title = Huddle perdut de { $caller }

## Icona de la barra de menús
tray-open = Obre Parla
tray-quit = Surt de Parla
tray-exit = Surt
tray-pause = Posa en pausa les notificacions
tray-resume = Reprèn les notificacions
tray-header =
    { $mentions ->
        [one] { $unread } sense llegir, { $mentions } menció
       *[other] { $unread } sense llegir, { $mentions } mencions
    }
tray-set-status = Canvia l'estat…
tray-settings = Paràmetres…
tray-workspace-expired = { $name } (torna a iniciar la sessió)
tray-tooltip = Parla
tray-tooltip-mentions =
    { $count ->
        [one] Parla, { $count } menció
       *[other] Parla, { $count } mencions
    }
action-mcp-open-audit-log = Obre el registre d'auditoria de MCP
action-ai-ask = Pregunta sobre les teves converses…

## MCP status
mcp-status-off = MCP: desactivat
mcp-status-on =
    { $count ->
        [0] MCP: activat, sense clients
        [one] MCP: activat, { $count } client
       *[other] MCP: activat, { $count } clients
    }

## Informes d'errors
crash-title = Parla s'ha tancat de manera inesperada
crash-detail = S'ha desat en aquest dispositiu un informe del que ha fallat.
crash-privacy = Els informes no surten mai d'aquest dispositiu. Els noms, el text dels missatges i els camins s'eliminen abans de desar.
crash-open-folder = Obre la carpeta d'informes
crash-delete = Esborra l'informe
crash-keep = Conserva
action-app-show-crash-reports = Mostra els informes d'errors

## Actualitzacions
update-available = Parla { $version } està disponible
update-download = Baixa
update-release-notes = Notes de la versió
update-skip = Omet aquesta versió
update-up-to-date = Parla està actualitzat
update-check-failed = No s'ha pogut comprovar si hi ha actualitzacions
update-install = Actualitza
update-retry = Torna-ho a provar
update-downloading = Baixant Parla { $version }… { $percent }%
update-downloading-progress = Baixant { $version } · { $received } de { $total }
update-installing = Instal·lant Parla { $version }…
update-ready = Parla { $version } està a punt. Reinicia per actualitzar.
update-restart = Reinicia per actualitzar
update-ready-title = Actualització a punt
update-ready-detail = Parla { $version } està instal·lat. Reinicia per fer-lo servir; els esborranys es conserven.
update-restart-now = Reinicia ara
update-later = Més tard
update-toast-title = Parla { $version } està a punt
update-toast-detail = Reinicia per actualitzar. Trigarà uns segons.
update-toast-restart = Reinicia
update-dismiss = Tanca aquest avís
update-download-failed = No s'ha pogut baixar Parla { $version }
update-signature-invalid = Parla { $version } no ha superat la comprovació de la signatura i no s'ha instal·lat
update-install-failed = No s'ha pogut instal·lar Parla { $version }

titlebar-back = Enrere
titlebar-forward = Endavant
titlebar-search = Cerca a { $workspace }
titlebar-search-plain = Cerca
titlebar-help = Ajuda

## Finestra de paràmetres
settings-title = Paràmetres
settings-open-file = Obre settings.json
settings-search-placeholder = Cerca als paràmetres
settings-page-general = General
settings-page-appearance = Aparença
settings-page-notifications = Notificacions
settings-page-keymap = Tecles
settings-page-workspaces = Espais de treball
settings-page-privacy = Privadesa i emmagatzematge
settings-page-calls = Trucades
settings-page-ai = IA
settings-page-plugins = Connectors
settings-page-mcp = MCP
settings-page-advanced = Avançat
settings-footer-version = Parla { $version }
settings-footer-file = Fitxer de paràmetres: { $path }
settings-general-title = General
settings-general-subtitle = Idioma, inici i com viu Parla a l'escriptori.
settings-language-title = Idioma
settings-language-desc = L'aplicació segueix l'idioma del sistema tret que en triïs un altre. Les dates i els números també el segueixen.
settings-language-label = Idioma de la interfície
settings-language-system = Predeterminat del sistema
settings-language-system-named = Sistema ({ $language })
settings-startup-title = Inici
settings-startup-desc = Parla no fa servir CPU en repòs, així que és segur deixar-lo obert.
settings-login-label = Obre Parla en iniciar la sessió
settings-login-help = S'inicia ocult a la barra de menús
settings-login-help-tray = S'inicia ocult a la safata del sistema
settings-restore-label = Restaura les finestres de l'última sessió
settings-restore-help = S'aplica la propera vegada que s'iniciï Parla.
settings-dock-title = Dock i barra de menús
settings-dock-desc = On es mostra la icona de Parla a macOS.
settings-dock-always = Dock i barra de menús
settings-dock-always-desc = Sempre visible en tots dos.
settings-dock-window = Dock amb finestra
settings-dock-window-desc = Icona al Dock només mentre hi ha una finestra oberta.
settings-dock-never = Només barra de menús
settings-dock-never-desc = Sense icona al Dock.
settings-tray-title = Icona de la safata
settings-tray-desc = Linux no té Dock: la icona de Parla viu a la safata del sistema.
settings-tray-label = Mostra Parla a la safata del sistema
settings-tray-help = En tancar la finestra, Parla continua funcionant allà.
settings-messages-title = Missatges
settings-messages-desc = Com es mostren l'hora i els fitxers multimèdia a les converses.
settings-clock-label = Rellotge
settings-clock-24 = 24 hores · 16:42
settings-clock-12 = 12 hores · 4:42 PM
settings-images-label = Imatges en línia
settings-images-always = Sempre
settings-images-click = En fer clic
settings-images-never = Mai
settings-updates-title = Actualitzacions
settings-updates-desc = Versions signades del projecte, comprovades un cop al dia.
settings-updates-auto = Cerca actualitzacions automàticament
settings-updates-status = Estàs a la darrera versió, { $version }.
settings-updates-current = Tens la versió { $version }.
settings-updates-checked = Comprovat a les { $time }.
settings-updates-checked-today = Comprovat avui a les { $time }.
settings-updates-status-checked = { $status } { $checked }
settings-updates-check-now = Cerca ara
settings-error-write = No s'ha pogut desar settings.json: { $reason }
settings-error-not-object = settings.json no és un objecte JSON, així que no s'ha desat res. Corregeix el fitxer o esborra'l.
settings-appearance-title = Aparença
settings-appearance-subtitle = Fes Parla teu. Els canvis s'apliquen a l'instant i es desen a settings.json.
settings-theme-title = Tema
settings-theme-desc = Segueix el sistema o fixa'n un. Cada mode té el seu propi tema.
settings-theme-system = Sistema
settings-theme-light = Clar
settings-theme-dark = Fosc
settings-theme-kind-built-in = Integrat
settings-theme-kind-yours = Teu
settings-theme-import = Importa un tema…
settings-theme-import-error = No s'ha pogut importar el tema: { $reason }
settings-theme-edit = Personalitza
theme-editor-fork-name = { $base } (personalitzat)
theme-editor-back = Torna a Aparença
theme-editor-unsaved = Sense desar
theme-editor-meta = Derivat de { $base } · themes/{ $file } · { $count ->
    [one] 1 token canviat
   *[other] { $count } tokens canviats
}
theme-editor-reset = Restableix
theme-editor-save = Desa
theme-editor-save-error = No s'ha pogut desar el tema: { $reason }
theme-editor-groups = Grups de tokens
theme-editor-preview = Previsualització
theme-editor-json = JSON
theme-editor-contrast-base = Base
theme-editor-contrast-pass = AA { $ratio }:1
theme-editor-contrast-fail = Falla { $ratio }:1
theme-editor-invalid = No és un color hexadecimal
theme-editor-changed = Canviat
theme-editor-preview-workspace = Northwind
theme-editor-preview-unreads = No llegits
theme-editor-preview-channel-1 = disseny
theme-editor-preview-channel-2 = escriptori
theme-editor-preview-channel-3 = novetats
theme-editor-preview-message = La barra lateral té colors nous.
theme-editor-preview-mention = @Ada
theme-editor-preview-reply = queda genial
theme-editor-group-surfaces = Superfícies
theme-editor-group-text = Text
theme-editor-group-accent = Accent
theme-editor-group-sidebar = Barra lateral
theme-editor-group-mentions = Mencions
theme-editor-group-presence = Presència
theme-editor-group-status = Estat
theme-editor-group-logo = Logotip
theme-editor-against-text = El contrast es comprova amb el color del text
theme-editor-against-background = El contrast es comprova amb el fons de l'app
theme-editor-against-sidebar = El contrast es comprova amb el fons de la barra lateral
theme-editor-against-mention = El contrast es comprova amb l'etiqueta de menció
theme-editor-against-logo = El contrast es comprova amb el fons del logotip
theme-editor-token-app-background = Fons de l'app
theme-editor-token-surface = Superfície
theme-editor-token-raised = Superfície elevada
theme-editor-token-panel = Tauler
theme-editor-token-sunken = Enfonsat
theme-editor-token-text = Text
theme-editor-token-muted = Atenuat
theme-editor-token-subtle = Subtil
theme-editor-token-link = Enllaç
theme-editor-token-code = Codi
theme-editor-token-accent = Accent
theme-editor-token-on-accent = Text sobre l'accent
theme-editor-token-soft-accent = Accent suau
theme-editor-token-on-soft-accent = Text sobre l'accent suau
theme-editor-token-focus-ring = Anell de focus
theme-editor-token-signal = Senyal
theme-editor-token-background = Fons
theme-editor-token-text-strong = Text, intens
theme-editor-token-active-row = Fila activa
theme-editor-token-rail = Barra d'espais
theme-editor-token-chip = Etiqueta
theme-editor-token-chip-text = Text de l'etiqueta
theme-editor-token-mentioned-row = Fila amb menció
theme-editor-token-active = Actiu
theme-editor-token-away = Absent
theme-editor-token-success = Èxit
theme-editor-token-warning = Avís
theme-editor-token-danger = Perill
theme-editor-token-info = Informació
theme-editor-token-bubble = Bombolla
theme-editor-token-accent-1 = Accent 1
theme-editor-token-accent-2 = Accent 2
theme-editor-token-accent-3 = Accent 3
settings-accent-title = Accent
settings-accent-desc = Botons, focus i selecció. Tots els ajustos compleixen AA en clar i fosc.
settings-accent-brand = Marca
settings-accent-ember = Brasa
settings-accent-amber = Ambre
settings-accent-coral = Coral
settings-accent-ink = Tinta
settings-accent-high-contrast = El contrast alt està activat, així que l'accent no canvia.
settings-composer-title = Editor de missatges
settings-composer-desc = Com envia el quadre de missatge.
settings-send-key-row = Tecla d'enviament
settings-send-key-row-desc = Amb Intro, Maj-Intro fa un salt de línia; amb ⌘⏎, el fa Intro.
settings-send-key-enter = Intro envia
settings-send-key-cmd-enter-mac = ⌘⏎ envia
settings-send-key-cmd-enter = Ctrl+⏎ envia
settings-density-title = Densitat
settings-density-desc = Alçada de les files a la barra lateral i espaiat dels missatges.
settings-density-compact = Compacta
settings-density-cozy = Còmoda
settings-typography-title = Tipografia
settings-typography-desc = Fonts de la interfície i del codi. Qualsevol font instal·lada serveix.
settings-font-interface = Font de la interfície
settings-text-size = Mida del text
settings-font-code = Font del codi
settings-typography-px = { $size } px
settings-sidebar-title = Barra lateral
settings-sidebar-desc = Què mostra la llista de converses.
settings-sidebar-unreads = Mostra la secció Sense llegir
settings-messages-avatars = Mostra avatars als missatges
settings-sidebar-sort = Ordena les converses
settings-sidebar-sort-alpha = A–Z
settings-sidebar-sort-recent = Recents
settings-appearance-footer = Cada elecció s'escriu a settings.json. Els temes són fitxers JSON: comparteix el teu o deixa el d'una altra persona a la carpeta de temes.
settings-appearance-reset = Restableix els valors predeterminats
settings-preview-title = Vista prèvia
settings-preview-unreads = Sense llegir
settings-preview-message = Tokens publicats.
settings-preview-mention = mira això
settings-preview-caption = { $theme } · accent { $accent } · { $density }
settings-notifications-title = Notificacions
settings-notifications-subtitle = Decideix què t'arriba, com sona i quan Parla guarda silenci.
settings-desktop-title = Notificacions d'escriptori
settings-desktop-desc = Notificacions natives del teu sistema.
settings-desktop-all = Tots els missatges
settings-desktop-all-desc = Cada missatge nou
settings-desktop-mentions = Mencions i missatges directes
settings-desktop-mentions-desc = Recomanat
settings-desktop-none = Cap
settings-desktop-none-desc = Només globus d'avís
settings-preview-label = Mostra la vista prèvia dels missatges
settings-preview-help = Desactivat: la notificació només indica qui ha escrit i on.
settings-keywords-title = Paraules clau
settings-keywords-desc = Tracta aquestes paraules com una menció.
settings-keywords-add = Afegeix una paraula clau...
settings-sound-title = So
settings-sound-desc = El so propi de Parla. El volum segueix el sistema.
settings-sound-label = Reprodueix un so a les notificacions
settings-quiet-title = Hores de silenci
settings-quiet-desc = Atura les notificacions segons un horari. Les mencions continuen marcant.
settings-quiet-from = Des de
settings-quiet-to = fins a
settings-quiet-mon = Dl
settings-quiet-mon-name = dilluns
settings-quiet-tue = Dt
settings-quiet-tue-name = dimarts
settings-quiet-wed = Dc
settings-quiet-wed-name = dimecres
settings-quiet-thu = Dj
settings-quiet-thu-name = dijous
settings-quiet-fri = Dv
settings-quiet-fri-name = divendres
settings-quiet-sat = Ds
settings-quiet-sat-name = dissabte
settings-quiet-sun = Dg
settings-quiet-sun-name = diumenge
settings-time-placeholder = HH:MM
settings-time-invalid = Usa una hora de 24 hores, com 08:30
settings-huddles-title = Huddles
settings-huddles-desc = Huddles entrants de missatges directes.
settings-huddles-ring = Sona als huddles directes entrants
settings-unit-mb = MB
settings-unit-days = dies
settings-unit-messages = miss.
settings-unit-minutes = min
settings-applies-on-restart = S'aplica la propera vegada que s'iniciï Parla.
settings-ai-title = IA
settings-ai-subtitle = Resums, posada al dia i Pregunta amb un model en aquest ordinador. Desactivat fins que l'activis.
settings-ai-switch-title = Funcions d'IA
settings-ai-switch-desc = Mentre estigui desactivat, no s'envia res a cap model.
settings-ai-enabled = Fes servir les funcions d'IA
settings-ai-enabled-help = Es comunica amb el servidor de models que triïs a sota.
settings-ai-providers-title = Proveïdor
settings-ai-providers-desc = De moment, només servidors locals. Els proveïdors remots arribaran més endavant.
settings-ai-provider-ollama = Ollama
settings-ai-provider-lmstudio = LM Studio
settings-ai-provider-openai-compatible = Compatible amb OpenAI
settings-ai-provider-anthropic = Anthropic
settings-ai-provider-openai = OpenAI
settings-ai-provider-google = Google
settings-ai-tag-local = Local
settings-ai-tag-custom = Personalitzat
settings-ai-tag-remote = Remot
settings-ai-not-available = Encara no disponible
settings-ai-connection-title = Connexió
settings-ai-connection-desc = On escolta el servidor i quins models fa servir.
settings-ai-endpoint = Endpoint
settings-ai-endpoint-help = L'adreça del servidor. Prem Retorn per desar-la.
settings-ai-endpoint-placeholder = http://localhost:11434
settings-ai-endpoint-save = Desa
settings-ai-key = Clau d'API
settings-ai-key-help = Només si el servidor en demana una. S'envia només a aquest servidor i es desa al clauer del sistema, mai a settings.json.
settings-ai-key-saved-help = Hi ha una clau desada per a aquest servidor. Enganxa'n una altra per substituir-la.
settings-ai-key-placeholder = Enganxa la clau d'API del servidor
settings-ai-key-save = Desa
settings-ai-key-remove = Treu
settings-ai-key-saved = Clau desada
settings-ai-key-failed = No s'ha pogut desar la clau. Torna-ho a provar.
settings-ai-model = Model de xat
settings-ai-model-help = El fan servir la posada al dia, els resums i Pregunta.
settings-ai-model-none = Tria un model
settings-ai-no-models = No hi ha models a la llista. Prem Actualitza.
settings-ai-embeddings = Model d'embeddings
settings-ai-embeddings-help = Es fa servir per a la cerca semàntica a Pregunta.
settings-ai-refresh = Actualitza
settings-ai-test = Prova la connexió
settings-ai-status-off = La IA està desactivada
settings-ai-status-checking = S'està comprovant…
settings-ai-status-connected = { $count ->
    [one] Connectat · 1 model
   *[other] Connectat · { $count } models
}
settings-ai-privacy-title = Privadesa
settings-ai-privacy-desc = Què surt d'aquest ordinador.
settings-ai-local-note = Parla només envia missatges a l'endpoint de dalt, i només quan fas servir una funció d'IA. Un servidor en aquest ordinador ho manté tot en ell.
settings-ai-remote-warning = { $endpoint } no és en aquest ordinador: el text que enviïs a les funcions d'IA en surt.
settings-mcp-title = Servidor MCP local
settings-mcp-subtitle = Deixa que les eines d'IA d'aquest ordinador llegeixin i, si ho permets, actuïn als teus espais de treball. Desactivat per defecte.
settings-mcp-server-title = Servidor MCP local
settings-mcp-server-desc = Els clients només arriben a Parla a través d'ell, en aquest ordinador.
settings-mcp-enabled = Executa el servidor MCP
settings-mcp-running = En execució
settings-mcp-off = Desactivat
settings-mcp-connect-title = Connecta un client
settings-mcp-connect-desc = Com parlen els clients amb Parla.
settings-mcp-config = Configuració del client
settings-mcp-config-help = Copia una configuració que llança aquesta còpia de Parla.
settings-mcp-copy-config = Copia la configuració del client
settings-mcp-copied = Copiat
settings-mcp-workspaces-title = Espais de treball
settings-mcp-workspaces-desc = Els clients només veuen els espais de treball que comparteixes.
settings-mcp-no-workspaces = Encara no has iniciat sessió a cap espai de treball.
settings-mcp-ws-enabled = Comparteix amb clients MCP
settings-mcp-ws-writes = Permet accions d'escriptura
settings-mcp-ws-confirm = Pregunta abans de cada escriptura
settings-mcp-tools-title = Eines · { $count }
settings-mcp-tools-desc = El que pot cridar un client. Les d'escriptura necessiten Permet accions d'escriptura.
settings-mcp-tool-read = LECTURA
settings-mcp-tool-write = ESCRIPTURA
settings-mcp-audit-title = Registre d'auditoria
settings-mcp-audit-desc = Cada crida a una eina, desada en aquest ordinador.
settings-mcp-audit = Activitat d'agents
settings-mcp-audit-help = Crides, decisions i resultats.
settings-mcp-audit-open = Obre el registre
settings-calls-title = Trucades i huddles
settings-calls-subtitle = El timbre, els dispositius i com t'hi uneixes.
settings-calls-ringing-title = Timbre
settings-calls-ringing-desc = Quan algú inicia un huddle amb tu en un missatge directe.
settings-calls-ring = Sona als huddles directes entrants
settings-calls-ringtone = To
settings-calls-ringtone-chime = Campaneta de Parla
settings-calls-ringtone-none = Silenci (només l'avís)
settings-calls-join-title = Uneix-t'hi amb
settings-calls-join-desc = Les trucades d'altres serveis sempre s'obren a la seva pròpia app.
settings-calls-join-native = Àudio de Parla
settings-calls-join-window = Finestra de Parla
settings-calls-join-browser = Navegador
settings-calls-join-provider = App del proveïdor
settings-calls-join-help = L'àudio de Parla s'uneix sense finestra; si no pot connectar, Parla prova la finestra, després el navegador i després l'app del proveïdor.
settings-calls-mute = Silencia el micròfon en unir-t'hi
settings-calls-devices-title = Dispositius
settings-calls-devices-desc = Per a les trucades de Parla. Un micròfon o altaveu nou s'aplica a l'instant a la trucada en curs; una càmera nova, la propera vegada que s'encengui.
settings-calls-input = Micròfon
settings-calls-output = Altaveu
settings-calls-test-sound = So de prova
settings-calls-test-sound-help = Reprodueix un cop l'avís de trucada per la sortida del sistema.
settings-calls-test-sound-play = Reprodueix
settings-calls-device-default = Predeterminat del sistema
settings-calls-camera = Càmera
settings-calls-mic-test = Prova el micròfon
settings-calls-mic-test-help = Mostra el nivell d'entrada mentre està actiu. No es grava res.
settings-calls-mic-test-start = Prova
settings-calls-mic-test-stop = Atura
settings-calls-mic-level = Nivell d'entrada
settings-calls-mic-denied = L'accés al micròfon està desactivat per a Parla.
settings-calls-mic-failed = No s'ha pogut obrir el micròfon.
settings-calls-open-system-settings = Obre la Configuració del Sistema
settings-calls-preview-title = Previsualització de la càmera
settings-calls-preview-off = Càmera apagada. Activa-la per veure-la.
settings-calls-preview-starting = S'està encenent la càmera…
settings-calls-preview-denied = L'accés a la càmera està desactivat per a Parla.
settings-calls-preview-failed = No s'ha pogut encendre la càmera.
settings-calls-preview-start = Activa la previsualització
settings-calls-preview-stop = Atura la previsualització
settings-calls-preview-note = La previsualització només funciona mentre aquesta pàgina és oberta i apaga la càmera quan en surts.
settings-accounts-title = Espais de treball i privadesa
settings-accounts-subtitle = Les teves sessions, el que Parla desa en aquest ordinador i com està protegit.
settings-accounts-list-title = Espais de treball
settings-accounts-list-desc = Cada espai de treball té la seva pròpia sessió.
settings-accounts-meta = { $org } · { $user }
settings-accounts-add = Afegeix un espai de treball
settings-accounts-encrypted = Xifrat
settings-accounts-none = No has iniciat sessió a cap espai de treball.
settings-accounts-connected = Connectat
settings-accounts-expired = Sessió caducada
settings-accounts-stopped = Sense connexió
settings-accounts-sign-in = Torna a iniciar sessió
settings-accounts-sign-out = Tanca la sessió
settings-accounts-sign-out-title = Vols tancar la sessió a { $name }?
settings-accounts-sign-out-detail = Parla esborra l'inici de sessió desat d'aquest espai de treball. Torna a iniciar sessió per fer-lo servir.
settings-accounts-credentials-title = Credencials i diagnòstics
settings-accounts-credentials-banner = Parla inicia la sessió amb la teva pròpia sessió web. Només es comunica amb els teus espais de treball i mai amb un servidor de Parla.
settings-accounts-credentials-in = Credencials desades a
settings-accounts-credentials-macos = Clauer de macOS
settings-accounts-credentials-system = Clauer del sistema
settings-accounts-credentials-dev = Fitxer de credencials de desenvolupament
settings-accounts-export-title = Exporta els diagnòstics
settings-accounts-export-help = Registres i temps. Els testimonis, els noms i els textos dels missatges estan ocults.
settings-accounts-export = Exporta
settings-store-title = Magatzem local
settings-store-desc = Els missatges es desen a la memòria cau en una base de dades xifrada per espai de treball.
settings-store-cache = Límit de la memòria cau
settings-store-retention = Desa els missatges durant
settings-store-clear-label = Buida la memòria cau
settings-store-clear-help = Esborra els missatges de la memòria cau; cada espai de treball torna a carregar.
settings-privacy-title = Privadesa
settings-privacy-desc = Com protegeix Parla el que desa en aquest dispositiu.
settings-lock-idle = Bloqueja el magatzem en inactivitat
settings-lock-idle-help = Després d'aquest temps sense activitat, Parla tanca el magatzem xifrat, en treu les claus de la memòria i cobreix les finestres fins que el desbloquegis. S'aplica de seguida.
settings-lock-off = No
settings-lock-minutes = { $n } min
settings-lock-hour = 1 hora
settings-crash = Informes d'errors
settings-crash-help = Un informe sense dades sensibles es queda en aquest dispositiu i no s'envia mai. Pregunta ofereix mostrar-lo o eliminar-lo en el següent inici.
settings-crash-off = No
settings-crash-ask = Pregunta sempre
settings-crash-local = Desa en local
settings-store-clear = Buida la memòria cau
settings-store-clear-title = Vols buidar la memòria cau de missatges?
settings-store-clear-detail = Cada espai de treball esborra els missatges de la memòria cau i els esborranys i torna a carregar des del servidor.
settings-danger-title = Zona de perill
settings-danger-desc = No es pot desfer.
settings-danger-delete = Esborra les dades locals i tanca totes les sessions
settings-danger-delete-help = Treu els espais de treball, els inicis de sessió, les claus i els connectors. Tu tries si la configuració es manté.
settings-danger-delete-button = Esborra…
settings-danger-reset-label = Restableix tota la configuració
settings-danger-reset-help = Torna als valors per defecte. Els fitxers de temes i de dreceres es queden al disc.
settings-danger-reset = Restableix la configuració
settings-danger-reset-title = Vols restablir tota la configuració?
settings-danger-reset-detail = settings.json torna als valors per defecte comentats. Els teus temes i keymap.json es conserven.
settings-advanced-title = Avançat
settings-advanced-subtitle = Memòria, registres i recuperació. Els valors per defecte mantenen Parla lleuger; canvia'ls només si ho necessites.
settings-memory-title = Memòria
settings-memory-desc = Límits superiors. Parla no creix mai més enllà.
settings-advanced-image-cache = Memòria cau d'imatges
settings-advanced-image-cache-help = S'aplica la propera vegada que s'iniciï Parla.
settings-advanced-message-window = Missatges en memòria per conversa
settings-advanced-lean = Mode lleuger després d'amagar la finestra durant
settings-step-cache-dec = Redueix el límit de la memòria cau
settings-step-cache-inc = Augmenta el límit de la memòria cau
settings-step-retention-dec = Desa els missatges menys temps
settings-step-retention-inc = Desa els missatges més temps
settings-step-image-cache-dec = Redueix la memòria cau d'imatges
settings-step-image-cache-inc = Augmenta la memòria cau d'imatges
settings-step-message-window-dec = Desa menys missatges en memòria
settings-step-message-window-inc = Desa més missatges en memòria
settings-step-lean-dec = Passa abans al mode lleuger
settings-step-lean-inc = Passa més tard al mode lleuger
action-app-open-settings-file = Obre settings.json

## Menu bar
action-app-hide = Amaga Parla
action-app-hide-others = Amaga les altres
action-app-show-all = Mostra-ho tot
action-app-minimize = Minimitza
action-app-zoom = Amplia
action-app-close-window = Tanca la finestra
action-app-bring-all-to-front = Porta-ho tot al davant
action-app-open-docs = Documentació de Parla
action-app-open-keyboard-shortcuts = Dreceres de teclat
action-app-report-issue = Informa d'un problema
menu-settings = Paràmetres…
menu-file = Fitxer
menu-edit = Edita
menu-view = Visualitza
menu-go = Vés
menu-window = Finestra
menu-open-workspace-in-new-window = Obre l'espai de treball en una finestra nova
menu-help = Ajuda
menu-undo = Desfés
menu-redo = Refés
menu-cut = Retalla
menu-copy = Copia
menu-paste = Enganxa
menu-select-all = Selecciona-ho tot
shell-switch-to = Canvia a { $workspace }
shell-dm-unsupported = Encara no es pot escriure a { $person } des d'aquí.
shell-dm-failed = No s'ha pogut obrir una conversa amb { $person }: { $reason }
shell-admin-failed = No ha funcionat: { $reason }
shell-join-failed = No t'has pogut unir al canal
shell-invite-title = Afegeix persones a #{ $channel }
shell-invite-person-failed = { $person }: { $reason }
shell-leave-title = Vols sortir de #{ $channel }?
shell-leave-body = Hi pots tornar a entrar des d'Explora els canals.
shell-leave-body-private = És privat: necessitaràs una invitació per tornar-hi.
shell-leave-ok = Surt
shell-archive-title = Vols arxivar #{ $channel }?
shell-archive-body = Ningú hi podrà publicar. Els missatges es podran continuar llegint i cercant.
shell-archive-ok = Arxiva

## Keyboard shortcuts (the sheet and the Settings Keymap page)
shortcuts-area-navigation = Navegació
shortcuts-area-messages = Missatges
shortcuts-area-composer = Redactor
shortcuts-area-calls = Trucades
shortcuts-area-app = App i finestres
shortcuts-workspace-range = Canvia a l'espai de treball 1–9
shortcuts-area-text = Edició de text
settings-keymap-subtitle-before = Cada acció té una drecera que pots canviar. Les teves dreceres són a{" "}
settings-keymap-subtitle-after = {" "}i s'apliquen sobre les predeterminades.
settings-keymap-open-file = Obre keymap.json
settings-keymap-search = Cerca per acció o tecles
settings-keymap-search-by-keys = Cerca per tecles
settings-keymap-count = { $shown } de { $total } accions
settings-keymap-filter-all = Totes
settings-keymap-filter-changed = Canviades
settings-keymap-filter-conflicts = Conflictes · { $count }
settings-keymap-needs-modifier = Afegeix un modificador com Cmd, Ctrl o Alt: aquí una tecla sola s'activaria mentre escrius.
settings-keymap-shadow = També executa { $action }. Mentre { $context } té el focus, guanya la seva drecera.
settings-keymap-col-action = Acció
settings-keymap-col-shortcut = Drecera
settings-keymap-col-context = Context
settings-keymap-col-source = Origen
settings-keymap-context-any = A tot arreu
settings-keymap-context-composer = Redactor
settings-keymap-context-composer-send = Redactor (drecera d'enviament)
settings-keymap-context-message = Missatge (amb focus)
settings-keymap-context-sidebar = Barra lateral
settings-keymap-context-workspace = Espai de treball
settings-keymap-context-text-input = Camp de text
settings-keymap-context-picker = Selector
settings-keymap-context-confirm-write = Confirma l'escriptura
settings-keymap-source-default = Predeterminada
settings-keymap-source-user = Tu
settings-keymap-source-editing = Editant
settings-keymap-unbound = Sense assignar
settings-keymap-edit-label = Canvia la drecera de { $action }
settings-keymap-press-keys = Prem les tecles…
settings-keymap-save = Desa
settings-keymap-cancel = Cancel·la
settings-keymap-reset = Restableix
settings-keymap-conflict = També executa { $action } aquí. Si deses, la substitueix.
settings-keymap-footer = Retorn desa i Esc cancel·la; Tab no es pot enregistrar. Una segona tecla crea una seqüència com Cmd-K Cmd-S. Els contextos s'imbriquen: les dreceres del redactor guanyen a les globals mentre escrius.
settings-keymap-error-not-array = keymap.json no és un array JSON, així que no s'ha desat res. Corregeix el fitxer o esborra'l.

settings-logs-title = Registres i diagnòstic
settings-logs-desc = Els tokens, les cookies i el text dels missatges no entren al registre ni a l'exportació.
settings-log-level = Nivell de registre
settings-log-level-help = Quant escriu Parla al seu registre. S'aplica a l'instant.
settings-log-error = Error
settings-log-info = Info
settings-log-debug = Depuració
settings-open-logs = Obre la carpeta de registres
settings-open-logs-label = Registres
settings-open-logs-help = Mostra parla.log al teu gestor de fitxers.
settings-export-diagnostics = Exporta…
settings-export-label = Diagnòstic redactat per a un informe d'error
settings-export-help = Desa un fitxer de text amb la versió, els ajustos, les últimes línies del registre, els comptadors i l'últim informe d'errors, i el mostra. Llegeix-lo abans de compartir-lo.
settings-error-export = No s'ha pogut exportar el diagnòstic: { $reason }
lock-title = Parla està bloquejat
lock-detail = Parla ha tancat el magatzem xifrat després d'una estona sense ús. Desbloqueja'l per obrir-lo de nou amb la clau del clauer.
lock-unlock = Desbloqueja
lock-error = No s'ha pogut llegir la clau del magatzem xifrat del clauer. Torna a prémer Desbloqueja.

code-viewer-meta = { $sender } a { $place } · { $time }
code-viewer-meta-direct = { $sender } · { $time }
code-viewer-jump = Ves al missatge
code-viewer-wrap = Ajusta
code-viewer-line-numbers = Números de línia
code-viewer-copy = Copia
code-viewer-copied = Copiat
code-viewer-download = Baixa
code-viewer-encoding = UTF-8
code-viewer-eol-lf = LF
code-viewer-eol-crlf = CRLF
code-viewer-indent-spaces = Espais: { $count }
code-viewer-indent-tabs = Tabulacions
code-viewer-find-placeholder = Cerca al fitxer
code-viewer-find-count = { $index } de { $count }
code-viewer-find-count-capped = { $index } de { $count }+
code-viewer-find-none = Cap resultat
code-viewer-find-count-label = Coincidència { $index } de { $count }
code-viewer-find-count-label-capped = Coincidència { $index } de més de { $count }
code-viewer-region =
    { $count ->
        [one] Codi, 1 línia
       *[other] Codi, { $count } línies
    }
code-viewer-find-prev = Coincidència anterior
code-viewer-find-next = Coincidència següent
code-viewer-find-close = Tanca la cerca
code-viewer-loading = Carregant el fitxer sencer
code-viewer-failed = No s'ha pogut carregar el fitxer sencer; es mostra la previsualització.
code-viewer-failed-empty = No s'ha pogut carregar aquest fitxer. Baixa'l.
code-viewer-too-large = Aquest fitxer és massa gran per mostrar-lo aquí. Baixa'l.
code-viewer-not-text = Aquest fitxer no és text. Baixa'l.
code-viewer-lines =
    { $count ->
        [one] 1 línia
       *[other] { $count } línies
    }

# Cerca de GIF (la pàgina Connectors)
settings-gif-title = Connectors
settings-gif-subtitle = Connectors WebAssembly aïllats per cercar GIF i previsualitzar enllaços. Cadascun rep només els permisos que indica la seva targeta.
settings-open-plugins-folder = Obre la carpeta de connectors
settings-gif-providers-title = Cerca de GIF
settings-gif-providers-desc = Res surt del teu ordinador fins que afegeixis una clau i activis un proveïdor. Les claus es guarden a la clau del sistema, mai a settings.json.
settings-gif-no-providers = Aquesta compilació no inclou cap proveïdor de GIF.
settings-gif-enabled = Utilitza aquest proveïdor
settings-gif-key = Clau d'API
settings-gif-key-saved = Clau desada
settings-gif-key-help = Es guarda a la clau del sistema, mai a settings.json.
settings-gif-key-placeholder = Enganxa la teva clau d'API
settings-gif-save = Desa
settings-gif-remove = Treu
settings-gif-get-key = Obtén una clau d'API
settings-gif-hosts = Es comunica amb { $hosts }
settings-gif-send-title = Enviament
settings-gif-send-desc = Com arriba a la conversa el GIF que tries.
settings-gif-rating = Classificació màxima
settings-gif-rating-help = Els proveïdors que filtren per classificació amaguen el que supera aquest límit.
settings-gif-send-as = Envia els GIF com a
settings-gif-send-help = Pujar baixa el GIF i l'envia com a fitxer; amb enllaç només s'envia l'adreça.
settings-gif-order-title = Ordre de les pestanyes
settings-gif-order-desc = El selector de GIF mostra les pestanyes en aquest ordre.
settings-gif-order-up = Puja { $title }
settings-gif-order-down = Baixa { $title }
settings-gif-folder = Carpeta d'Els meus GIF
settings-gif-folder-help = La pestanya Els meus GIF mostra els GIF més recents d'aquesta carpeta cada cop que s'obre.
settings-gif-folder-none = No has triat cap carpeta
settings-gif-folder-choose = Tria…
settings-gif-folder-clear = Treu
settings-gif-version = v{ $version }
settings-gif-update = Actualitza a { $version }
settings-gif-send-link = Enllaç
settings-gif-send-upload = Pujada
settings-gif-key-failed = No s'ha pogut desar la clau. Torna-ho a provar.
settings-gif-unavailable = La cerca de GIF no està disponible en aquesta compilació.
settings-gif-install = Instal·la
settings-gif-uninstall = Desinstal·la
settings-gif-install-first = Instal·la { $title } per afegir una clau.
settings-gif-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
settings-gif-uninstall-failed = No s'ha pogut desinstal·lar el complement. Torna-ho a provar.

# Previsualitzacions d'enllaços (la pàgina Connectors)
settings-plugin-renderer-heading = Previsualitzacions d'enllaços
settings-plugin-renderer-desc = Connectors que afegeixen previsualitzacions sota els missatges. Llegeixen els enllaços localment mitjançant els programes que autoritzes.
settings-plugin-github-title = Previsualització de GitHub
settings-plugin-github-desc = Mostra pull requests, incidències, commits i fitxers de GitHub com a previsualitzacions sota els missatges. Fa servir la teva comanda local gh i pot publicar una resposta o una revisió quan ho demanes.
settings-plugin-enabled = Activa aquest connector
settings-plugin-install = Instal·la
settings-plugin-uninstall = Desinstal·la
settings-plugin-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
settings-plugin-uninstall-failed = No s'ha pogut desinstal·lar el connector. Torna-ho a provar.
settings-plugins-browse = Explora connectors
settings-plugins-install-file = Instal·la des d'un fitxer…
settings-plugins-local-heading = Instal·lats des de fitxers
settings-plugins-local-desc = Connectors que has instal·lat des d'un fitxer .parlaplugin. No tenen la suma de comprovació verificada i mai s'actualitzen sols.
settings-plugins-local-source = Fitxer local
settings-plugins-local-version = v{ $version }
settings-plugins-file-not-package = Aquest fitxer no és un paquet de connector de Parla (.parlaplugin).
settings-plugins-file-too-large = Aquest paquet de connector supera el límit de mida.
settings-plugins-file-invalid = Aquest paquet de connector està malmès o no és vàlid.
settings-plugins-file-official = Aquest paquet fa servir l'id d'un connector oficial. Instal·la els connectors oficials des d'Explora connectors.
settings-plugins-file-installed = Ja hi ha un connector instal·lat amb aquest id. Desinstal·la'l primer.
settings-plugins-file-runs-programs = Aquest connector demana executar programes al teu ordinador, cosa que només poden fer els connectors oficials.
settings-plugins-file-newer-app = Aquest connector necessita una versió més nova de Parla.
settings-plugins-file-failed = No s'ha pogut instal·lar el connector des d'aquest fitxer. Torna-ho a provar.
plugin-browser-back = Connectors
plugin-browser-title = Explora connectors
plugin-browser-subtitle = Connectors oficials, compilats des del codi font i verificats amb aquesta versió. En instal·lar-ne un, primer se't pregunta i s'indica què pot fer.
plugin-browser-tab-discover = Descobreix
plugin-browser-tab-installed = Instal·lats
plugin-browser-tab-updates = Actualitzacions
plugin-browser-categories = Categories
plugin-browser-category-media = Cerca de GIF
plugin-browser-category-renderer = Previsualitzacions d'enllaços
plugin-browser-source = Catàleg oficial, paquets verificats d'aquesta versió.
plugin-browser-search = Cerca connectors
plugin-browser-official = Oficial
plugin-browser-install = Instal·la
plugin-browser-installed = Instal·lat
plugin-browser-update = Actualitza a { $version }
plugin-browser-unavailable = No inclòs en aquesta versió
plugin-browser-program-missing = No s'ha trobat { $program }. Instal·la'l o indica'n el camí a la pàgina Connectors.
plugin-browser-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
settings-plugin-install-program-missing = No s'ha trobat { $program }. Instal·la'l o indica'n la ruta a continuació.
plugin-install-error-not-in-build = Aquest connector no està disponible en aquesta versió de Parla.
plugin-install-error-offline = No s'ha pogut connectar amb GitHub per baixar el connector. Comprova la connexió i torna-ho a provar.
plugin-install-error-not-published = No s'ha trobat a GitHub el paquet del connector per a aquesta versió de Parla.
plugin-install-error-download = La baixada del connector ha fallat. Torna-ho a provar més tard.
plugin-install-error-verification = El connector baixat no ha superat la verificació, així que no s'ha instal·lat.
plugin-install-error-newer-app = Aquest connector necessita una versió més recent de Parla.
plugin-install-error-grant-changed = Els permisos del connector o la ubicació del seu programa han canviat abans d'Instal·lar. Torna-ho a provar.
plugin-install-error-blocked = Aquest connector està bloquejat i no es pot instal·lar.
plugin-install-error-already-installed = Aquest connector ja està instal·lat.
plugin-browser-empty-title = Cap connector no coincideix
plugin-browser-empty-hint = Prova una altra paraula o categoria.
plugin-browser-updates-empty-title = Tot està al dia
plugin-browser-updates-empty-hint = Els connectors instal·lats coincideixen amb les versions d'aquesta versió de l'app.
plugin-browser-installed-empty-title = No hi ha cap connector instal·lat
plugin-browser-installed-empty-hint = Instal·la'n un des de Descobreix.
plugin-browser-about-giphy = Cerca a GIPHY i envia GIF des de l'editor.
plugin-browser-about-klipy = Cerca a KLIPY i envia GIF des de l'editor.
plugin-browser-about-github-previewer = Mostra previsualitzacions d'enllaços de GitHub amb el teu gh local.
plugin-browser-chip-network = { $count ->
    [one] xarxa · 1 amfitrió
   *[other] xarxa · { $count } amfitrions
}
plugin-browser-chip-reads = { $count ->
    [one] llegeix · 1 àrea
   *[other] llegeix · { $count } àrees
}
plugin-browser-chip-writes = { $count ->
    [one] escriu · 1 àrea
   *[other] escriu · { $count } àrees
}
plugin-browser-chip-exec = exec · { $program }
plugin-browser-chip-panel = panell
plugin-browser-chip-windows = finestres
plugin-browser-chip-storage = emmagatzematge
plugin-browser-chip-notifications = notificacions
plugin-browser-chip-clipboard = porta-retalls
settings-plugin-no-package = No disponible en aquesta compilació
settings-plugin-exec-label = Ruta de gh
settings-plugin-exec-help = La CLI de GitHub que Parla pot executar. Deixa-la buida per fer servir la que es trobi al PATH d'inici de sessió.
settings-plugin-exec-placeholder = /usr/local/bin/gh
settings-plugin-exec-save = Desa la ruta
settings-plugin-exec-clear = Fa servir la ruta detectada
settings-plugin-exec-saved = Ruta desada
settings-plugin-exec-not-absolute = Indica la ruta completa, que comenci per / o ~/ (per exemple ~/.local/share/mise/shims/gh).
settings-plugin-exec-not-found = No hi ha res en aquesta ruta.
settings-plugin-exec-directory = Aquesta ruta és una carpeta. Indica la ruta del programa gh mateix.
settings-plugin-exec-not-executable = Aquest fitxer no és un programa executable.
settings-plugin-gh-status-invalid = No es pot fer servir la ruta de gh
settings-plugin-gh-status-not-found = gh no trobat
settings-plugin-gh-status-found = gh trobat a
settings-plugin-gh-status-missing = No s'ha trobat gh. Instal·la la CLI de GitHub o indica la seva ruta a continuació.
settings-plugin-path-regrant-failed = Desat, però el connector no ha pogut fer servir aquesta ruta.
settings-plugin-gh-permissions-heading = Aquest connector pot executar aquestes comandes com tu
settings-plugin-gh-gh-line = Es comunica amb GitHub mitjançant gh, com tu. Parla mai no veu ni desa un testimó de GitHub.
settings-plugin-gh-writes-line = També pot publicar en nom teu, només quan prems un botó del seu panell o finestra. Parla pregunta abans de cada publicació:
settings-plugin-gh-your-text = el teu text
settings-plugin-gh-patterns-heading = Mostra previsualitzacions de
settings-plugin-gh-panel = Obre un panell lateral
settings-plugin-gh-clipboard = Copia al porta-retalls quan premes un botó de copiar
settings-plugin-auto-expand = Expandir les previsualitzacions automàticament
settings-plugin-show-code = Mostrar el codi dels fitxers enllaçats
settings-plugin-max-lines = Línies màximes
settings-plugin-max-lines-dec = Reduir el nombre de línies
settings-plugin-max-lines-inc = Augmentar el nombre de línies
plugin-toast = { $name }: { $text }
plugin-stopped-title = { $name } s'ha aturat
plugin-stopped-memory = Ha fet servir més del seu límit de memòria de { $mb } MB. Parla ha continuat funcionant.
plugin-stopped-deadline = Ha trigat massa a respondre. Parla ha continuat funcionant.
plugin-stopped-crashed = Ha fallat. Parla ha continuat funcionant.
plugin-stopped-view-log = Mostra el registre
plugin-stopped-disable = Desactiva
plugin-stopped-restart = Reinicia
plugin-denied = { $name } ha intentat fer servir { $capability }: { $detail } (no permès)
plugin-denied-bare = { $name } ha intentat fer servir { $capability } (no permès)
plugin-denied-review = Revisa
plugin-window-title = { $title } - { $plugin }

# Plugin install dialog: one row per capability (plugin_host card rows)
plugin-cap-workspace-read = Veure el nom de l'espai de treball i el teu compte
plugin-cap-conversations-read = Veure els teus canals i converses
plugin-cap-messages-read = Llegir els missatges de les converses que obris
plugin-cap-history-read = Llegir l'historial dels canals
plugin-cap-dms-read = Llegir els teus missatges directes
plugin-cap-people-read = Veure els noms i perfils de les persones
plugin-cap-search-read = Cercar missatges
plugin-cap-files-read = Llegir els fitxers compartits
plugin-cap-reminders-read = Llegir els teus recordatoris
plugin-cap-scheduled-read = Llegir els teus missatges programats
plugin-cap-saved-read = Llegir els teus elements desats
plugin-cap-pins-read = Llegir els missatges fixats
plugin-cap-status-read = Veure el teu estat
plugin-cap-messages-write = Enviar missatges en el teu nom
plugin-cap-messages-edit = Editar i suprimir els teus missatges
plugin-cap-reactions-write = Afegir i treure reaccions
plugin-cap-reminders-write = Crear i completar recordatoris
plugin-cap-scheduled-write = Programar missatges
plugin-cap-files-write = Pujar fitxers
plugin-cap-status-write = Canviar el teu estat
plugin-cap-saved-write = Desar i treure elements desats
plugin-cap-pins-write = Fixar i desfixar missatges
plugin-cap-read-state-write = Marcar converses com a llegides
plugin-cap-writes-detail = Les escriptures actuen en el teu nom. Parla pregunta abans de la primera.
plugin-cap-network = { $count ->
    [one] Connectar-se a un servidor
   *[other] Connectar-se a { $count } servidors
}
plugin-cap-storage = Tenir el seu propi emmagatzematge
plugin-cap-windows = Obrir la seva pròpia finestra
plugin-cap-panel = Mostrar un tauler lateral
plugin-cap-notifications = Mostrar notificacions
plugin-cap-clipboard-write = Copiar text al porta-retalls
plugin-cap-exec = Executar { $program } en aquest ordinador
plugin-cap-exec-detail = Només les ordres que apareixen a plugin.toml.
plugin-cap-composer-check = Llegir el teu esborrany abans d'enviar-lo
plugin-cap-notification-filter = Llegir totes les notificacions
plugin-cap-renderer = { $count ->
    [one] Previsualitzar enllaços d'un tipus
   *[other] Previsualitzar enllaços de { $count } tipus
}
plugin-cap-hooks = Respondre a esdeveniments de Parla
plugin-cap-adds-commands = Afegir ordres
plugin-cap-adds-slash-commands = Afegir ordres de barra
plugin-cap-adds-message-actions = Afegir accions de missatge
plugin-cap-adds-media-providers = Afegir una cerca de GIF al selector multimèdia
plugin-cap-adds-mcp-tools = Afegir eines per a clients MCP
plugin-cap-can-send-what-it-reads = Pot enviar el que llegeix a aquests destins
plugin-cap-memory = Fer servir fins a { $mb } MB de memòria

## Ask window

ask-model-label = { $model } · { $provider }
ask-source-label = { $place } · { $time }
ask-trace-summary = { $count ->
    [one] S'ha fet servir 1 eina · { $seconds } s
   *[other] S'han fet servir { $count } eines · { $seconds } s
}
ask-trace-running = { $count ->
    [one] S'està fent servir 1 eina…
   *[other] S'estan fent servir { $count } eines…
}
ask-trace-size = { $size } KB
ask-trace-failed = Error
ask-trace-waiting = Esperant la teva resposta
ask-trace-confirmed = Confirmat
ask-trace-denied = Denegat
