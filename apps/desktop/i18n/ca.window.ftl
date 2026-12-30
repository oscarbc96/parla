## Finestra
shell-no-accounts = Encara no hi ha comptes. Inicia la sessió per començar.
shell-connecting = Connectant...
shell-still-connecting = Encara connectant...
shell-retry = Torna-ho a provar
shell-start-failed = No s'ha pogut iniciar l'espai de treball.
shell-load-failed = No s'ha pogut carregar l'espai de treball: { $reason }
shell-unknown-provider = Aquest compte pertany a un proveïdor desconegut ({ $provider }).
shell-unknown-sign-in-option = Aquesta opció d'inici de sessió no està disponible.
shell-remove-title = Vols treure { $name } de Parla?
shell-remove-detail = Tanca la teva sessió en aquest espai de treball només en aquest dispositiu. No s'esborra res del servidor.
shell-remove-confirm = Treu l'espai de treball
shell-open-in-new-window = Obre en una finestra nova
shell-remove-item-messages = Els seus missatges i fitxers a la memòria cau
shell-remove-item-drafts = Els seus esborranys i els missatges en cua que no s'han enviat
shell-remove-item-drafts-counted = { $drafts ->
        [one] 1 esborrany
       *[other] { $drafts } esborranys
    }, { $scheduled ->
        [one] 1 missatge programat desat
       *[other] { $scheduled } missatges programats desats
    } en aquest dispositiu, i els missatges en cua sense enviar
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
shell-delete-all-item-workspaces = { $count ->
        [one] 1 espai de treball i el seu magatzem xifrat
       *[other] { $count } espais de treball i els seus magatzems xifrats
    }
shell-delete-all-item-credentials = Les credencials i les claus dels magatzems
shell-delete-all-item-ai-index = Índex de cerca d'IA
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
menu-move-to = Mou a
menu-move-to-channels = Canals
menu-move-to-direct-messages = Missatges directes
menu-sidebar-settings = Paràmetres de la barra lateral…
menu-organise-sidebar = Organitza la barra lateral
menu-unstar = Treu dels destacats
menu-star-channel = Destaca el canal
menu-unstar-channel = Treu el canal dels destacats
menu-mark-read = Marca-ho tot com a llegit
menu-collapse-previews = Replega les previsualitzacions
menu-expand-previews = Desplega les previsualitzacions
menu-copy-link = Copia l'enllaç
menu-edit-channel = Edita el canal…
menu-add-people = Afegeix persones…
menu-close-conversation = Tanca la conversa
menu-leave-channel = Surt del canal
menu-archive-channel = Arxiva el canal
shell-pop-out = Obre en una finestra nova
menu-open-split = Obre en un tauler apart
shell-notify-settings = Tots els ajustos de notificacions…
shell-show-details = Mostra els detalls del canal
shell-hide-details = Amaga els detalls del canal
shell-pop-out-title = { $conversation } · { $workspace }
thread-back = Torna a la finestra principal
thread-more = Més
thread-close-window = Tanca el fil
thread-move-back = Mou a la finestra principal

## Avisos
expiry-message = La sessió ({ $workspace }) ha caducat.
expiry-detail = Encara pots llegir els missatges de la memòria cau.
expiry-sign-in-again = Torna a iniciar la sessió
expiring-message = La sessió ({ $workspace }) acabarà aviat.
expiring-detail = Torna a iniciar la sessió ara per no perdre el teu lloc.
offline-retry-now = Reintenta ara
store-banner-unreadable = No es pot obrir la memòria cau local d'aquest espai de treball. Els missatges tornaran a carregar-se des de { $provider }. Els missatges en cua i els esborranys desats en aquest dispositiu no es poden recuperar.
store-banner-rebuild = Reconstrueix la memòria cau
store-banner-title = Funcionant sense la memòria cau
store-banner-details = Detalls
store-banner-unavailable = No s'ha pogut obrir la memòria cau local d'aquest espai de treball ara mateix. No s'ha esborrat res. Mentrestant, els missatges es carregaran des de { $provider }. Tria Torna-ho a provar per obrir-la de nou.
store-banner-retrying = Tornant-ho a provar…
store-banner-retry = Torna-ho a provar
store-full-message = El magatzem local és gairebé ple
store-full-detail = El disc que el conté té { $free } lliures.
store-full-manage = Gestiona l'emmagatzematge
store-notice-unencrypted = El xifratge de disc complet està desactivat: les memòries cau d'imatges es desen sense xifrar en aquest dispositiu.
mcp-notice-socket-unsafe = MCP: la carpeta { $path } no és privada per al teu usuari, així que MCP no escolta. Fes-la teva amb mode 0700 i reinicia Parla.
mcp-notice-audit = MCP: no es pot obrir el registre d'auditoria. Executa "Reconstrueix el registre d'auditoria" per començar-ne un de nou.
mcp-notice-audit-unavailable = MCP: no s'ha pogut obrir el registre d'auditoria ara mateix. No s'ha modificat. Reinicia Parla per tornar-ho a provar.
warning-keymap = mapa de tecles: { $detail }
warning-keymap-bad-keystrokes = mapa de tecles: tecles no vàlides { $keystrokes }
warning-keymap-bad-context = mapa de tecles: context no vàlid "{ $context }" per a { $keystrokes }, enllaç ignorat
shell-photo-remove-title = Vols treure la teva foto de perfil?
shell-photo-remove-detail = Es mostraran les teves inicials en lloc seu.
shell-photo-remove-confirm = Treu la foto

## Split panes
pane-limit = S'ha arribat al límit de taulers ({ $count })
pane-replaced = S’ha arribat al límit de taulers: s’ha substituït el tauler actiu
pane-replaced-no-room = No hi ha prou espai per dividir: s’ha substituït el tauler actiu
pane-no-room = No hi ha prou espai per dividir
pane-empty-hint = Prem { $keys } per obrir qualsevol cosa
pane-label = Tauler { $index } de { $count }, { $name }
pane-name-workspace = { $name }, { $workspace }
pane-empty = tauler buit
pane-screen = pantalla
pane-conversation = conversa
pane-thread = Fil a { $name }
pane-divider-label = Canvia la mida dels taulers
