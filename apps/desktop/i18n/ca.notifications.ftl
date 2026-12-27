## Notificacions
notification-action-reply = Respon
notification-action-mark-read = Marca com a llegit
notification-title-channel = { $author } a #{ $channel }
notification-title-neutral = Missatge nou
notification-body-file = Ha enviat un fitxer: { $name }
notification-body-files = Ha enviat { $count } fitxers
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
file-delete-failed = No s'ha pogut eliminar el fitxer. Encara hi és.
live-call-open-in = Obre aquesta trucada a { $provider }
live-call-start-failed = No s'ha pogut iniciar una trucada aquí.
call-fallback-browser = No s'ha pogut obrir la finestra de la trucada; s'ha obert al navegador
call-fallback-app = No s'ha pogut obrir la finestra de la trucada; s'ha obert a l'app del proveïdor
call-native-fallback-browser = No s'ha pogut unir amb àudio natiu; s'ha obert al navegador
call-native-fallback-app = No s'ha pogut unir amb àudio natiu; s'ha obert a l'app del proveïdor
call-native-no-mic = El micròfon no està disponible; pots escoltar però no parlar
call-native-mic-denied = El micròfon està bloquejat; pots escoltar però no parlar. Permet-lo a Configuració del Sistema, Privadesa i seguretat, Micròfon, i torna a unir-te.
call-native-no-speaker = L'altaveu no està disponible; revisa la sortida d'àudio
call-person-unknown = Algú
call-native-failed = La trucada ha acabat inesperadament
call-helper-crashed = La finestra de la trucada s'ha tancat inesperadament
call-switch-title = Vols sortir de la trucada actual i unir-te a aquesta?
call-switch-leave = Surt i uneix-me
call-switch-stay = Queda't
call-window-title = Trucada a { $name }
call-window-title-empty = Trucada
call-window-empty = Ningú no té la càmera activada
call-invite-title = Afegeix persones a la trucada
call-declined-toast = { $name } ha rebutjat la trucada
call-video-you = Tu
call-video-unavailable = No s'ha pogut activar la càmera
call-screen-unavailable = No s'ha pogut compartir la pantalla
call-video-permission = Parla no pot fer servir la càmera: permet-ho a Configuració del Sistema, Privadesa i seguretat, Càmera
call-screen-permission = Parla no pot gravar la pantalla: permet-ho a Configuració del Sistema, Privadesa i seguretat, Gravació de pantalla, i reinicia Parla
call-screen-own-windows = No es comparteix res: Windows no ha pogut amagar les finestres de Parla. Per compartir igualment, desactiva Amaga les finestres de Parla en compartir
action-call-toggle-mute = Silencia o activa el micròfon
action-call-leave = Surt de la trucada
action-call-show-window = Mostra la finestra de la trucada
action-call-toggle-video-window = Mostra o amaga la finestra de la trucada
action-call-toggle-keep-on-top = Mantén o no la finestra de la trucada en primer pla
action-call-toggle-stage-layout = Canvia la finestra de la trucada entre la vista d'orador i la graella
action-call-show-mini-window = Mostra la finestra mini de la trucada

## Trucades
ring-title = { $caller } et truca
ring-body = Trucada entrant
ring-join = Uneix-te
ring-decline = Rebutja
ring-missed-title = Trucada perduda de { $caller }
ring-missed-title-neutral = Trucada perduda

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

call-share-region-stopped = S'ha aturat la compartició: la pantalla ja no està disponible
