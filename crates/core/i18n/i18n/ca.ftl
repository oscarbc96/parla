time-just-now = ara mateix
time-minutes-ago =
    { $count ->
        [one] fa { $count } minut
       *[other] fa { $count } minuts
    }
time-hours-ago =
    { $count ->
        [one] fa { $count } hora
       *[other] fa { $count } hores
    }
time-days-ago =
    { $count ->
        [one] fa { $count } dia
       *[other] fa { $count } dies
    }

signin-capability-messages = Missatges
signin-capability-threads = Fils
signin-capability-live-calls = Trucades en directe
signin-capability-calls = Trucades
signin-capability-files = Fitxers
signin-error-interrupted = L'inici de sessió s'ha interromput.
signin-error-expired = La sessió ha caducat.
signin-error-unavailable = Aquesta manera d'iniciar la sessió no està disponible.
signin-error-no-workspace = No s'ha pogut verificar cap espai de treball.
signin-planned-teams-description = Xats i canals del teu compte de feina o d'estudis.
signin-planned-google-chat-description = Espais i missatges directes del teu compte de Google.
signin-planned-mattermost-description = Xat d'equip autoallotjat al teu propi servidor.
signin-planned-matrix-description = Xat obert i descentralitzat a qualsevol servidor domèstic.
signin-planned-discord-description = Servidors i missatges directes del teu compte de Discord.

onboarding-get-started = Comença
onboarding-value-encrypted-title = Xifrat, al teu dispositiu
onboarding-value-workspaces-title = Tots els teus espais de treball
onboarding-footer = Parla és independent i no està afiliat a cap servei de xat. La teva contrasenya mai arriba a Parla.
onboarding-provider-title = Tria on xateges
onboarding-provider-body = Parla funciona amb més d'un servei de xat. Tria'n un per iniciar la sessió primer.
onboarding-provider-available = Disponible
onboarding-provider-later = Pots afegir més comptes de qualsevol proveïdor més endavant.
onboarding-continue = Continua amb { $provider }
onboarding-provider-footer = Parla no està afiliat a aquests serveis. Els noms són marques dels seus propietaris.
onboarding-back = Enrere

# Sign-in screens, shared by the desktop and the phone apps.
sign-in-title = Inicia la sessió a { $provider }
sign-in-waiting = Esperant l'inici de sessió...
sign-in-cancel = Cancel·la
sign-in-copy = Copia
sign-in-submit = Inicia la sessió
sign-in-guide = Guia pas a pas

# Workspace picker (several workspaces found after a sign-in), shared by the desktop and the phone apps.
signin-picker-title = Tria espais de treball
signin-picker-add =
    { $count ->
        [one] Afegir un espai de treball
       *[other] Afegir { $count } espais de treball
    }
signin-picker-cancel = Cancel·la
signin-picker-added = Ja afegit
signin-picker-sso = SSO
signin-picker-2fa = 2FA
signin-picker-signed-out = sessió tancada
signin-picker-state-waiting = En espera
signin-picker-state-signing-in = Iniciant la sessió
signin-picker-state-done = Afegit
signin-picker-state-needs-user = Et necessita
signin-picker-state-failed = Ha fallat
signin-picker-skip = Omet
signin-picker-close = Tanca
signin-picker-state-skipped = Omès
signin-picker-updated = Actualitzat
signin-picker-updating = Actualitzant...
signin-picker-nothing-added = No s'ha pogut afegir cap espai de treball.

first-sync-title = Preparant { $workspace }
first-sync-body = Només es baixa el que cal per començar. L'historial es carrega en desplaçar-te.
first-sync-percent = { $percent } %
first-sync-store = Xifra el magatzem local
first-sync-store-opening = Obrint
first-sync-channels = Canals i seccions
first-sync-channels-count =
    { $count ->
        [one] 1 canal
       *[other] { $count } canals
    }
first-sync-people = Persones i emoji personalitzat
first-sync-people-count =
    { $count ->
        [one] 1 persona
       *[other] { $count } persones
    }
first-sync-encrypt-detail = SQLCipher, clau al clauer
first-sync-messages = Missatges recents
first-sync-messages-count = { $done } de { $total } converses
first-sync-waiting = En espera
first-sync-now = En curs
first-sync-next = A CONTINUACIÓ
first-sync-done = Fet
first-sync-failed = { $workspace } no ha acabat de preparar-se. Obre Parla per tornar-ho a provar des de la finestra principal.
first-sync-note = La memòria cau té un límit per espai de treball. Canvia'n la mida a Paràmetres, Privadesa i emmagatzematge.

provider-error-session-expired = la sessió ha caducat
provider-error-not-allowed = no permès: { $detail }
provider-error-rate-limited = massa peticions
provider-error-bootstrap-timeout = el servidor no ha respost a temps
provider-error-network = error de xarxa: { $detail }
provider-error-detail = { $detail }
provider-error-unsupported = no disponible aquí
provider-error-too-large = massa gran

# Seccions de la barra lateral, compartides per l'escriptori i les apps mòbils.
sidebar-unreads = Sense llegir
sidebar-starred = Destacats
sidebar-channels = Canals
sidebar-direct-messages = Missatges directes
sidebar-show-more = Mostra'n més ({ $count })
sidebar-show-fewer = Mostra'n menys
name-unknown = Desconegut

# El que llegeix un lector de pantalla d'una fila de la barra lateral, unit amb comes.
sidebar-a11y-channel = canal
sidebar-a11y-private-channel = canal privat
sidebar-a11y-direct = missatge directe
sidebar-a11y-group = { $count ->
    [one] grup, 1 membre
   *[other] grup, { $count } membres
}
sidebar-a11y-unread = sense llegir
sidebar-a11y-mentions = { $count ->
    [one] 1 menció
   *[other] { $count } mencions
}
sidebar-a11y-muted = silenciat
sidebar-a11y-active = actiu
sidebar-a11y-away = absent
sidebar-a11y-live-call = { $count ->
    [one] trucada en curs, 1 persona
   *[other] trucada en curs, { $count } persones
}
sidebar-a11y-external = compartit amb altres organitzacions
sidebar-a11y-status = estat: { $status }

## Timeline
timeline-empty = Encara no hi ha missatges
timeline-channel-intro = Aquest és el començament de { $name }
timeline-channel-intro-detail = Aquí tens unes quantes maneres de començar.
timeline-intro-add-people = Afegeix persones
timeline-intro-set-topic = Defineix un tema
timeline-intro = Aquest és el començament de la teva conversa amb { $name }. Els missatges d'aquí són només entre vosaltres dos.
timeline-intro-group = Aquest és el començament de la teva conversa amb { $name }.
timeline-intro-group-count = { $count ->
    [one] 1 persona i tu
   *[other] { $count } persones i tu
}
timeline-intro-self = Aquest és el teu espai. Desa-hi notes, esborranys i enllaços; només tu els pots veure.
timeline-intro-profile = Mostra el perfil
timeline-intro-share = Comparteix un fitxer
timeline-loading = Carregant l'historial de la memòria cau i després del servidor
timeline-load-error-title = No s'han pogut carregar els missatges
timeline-load-error-hint = Comprova la connexió i torna-ho a provar.
timeline-retry = Torna-ho a provar
message-edited = (editat)
message-ephemeral = Només visible per a tu
message-not-sent = No enviat.
message-failed-maybe-sent = Pot ser que s'hagi enviat. Comprova-ho abans de tornar-ho a provar.
# Línia tènue sobre una resposta de fil enviada també al canal; obre el fil.
timeline-broadcast-context = Ha respost en un fil: { $snippet }
timeline-broadcast-context-bare = Ha respost en un fil
reactions-and-others =
    { $names } i { $count ->
        [one] 1 més
       *[other] { $count } més
    }
timeline-day-today = Avui
timeline-day-yesterday = Ahir
timeline-new-divider = Nou
thread-replies =
    { $count ->
        [one] 1 resposta
       *[other] { $count } respostes
    }
offline-queued = { $count ->
    [0] Estàs sense connexió. Els missatges que enviïs sortiran quan tornis a estar en línia.
    [one] Estàs sense connexió. 1 missatge s'enviarà quan tornis a estar en línia.
   *[other] Estàs sense connexió. { $count } missatges s'enviaran quan tornis a estar en línia.
}

# A person's local time on their profile (read through domain::local_time_line), shared by the desktop and the phone apps.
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
