## People directory
sidebar-people = Persones
sidebar-connected = Connectat
sidebar-connecting = Connectant…
sidebar-offline = Sense connexió
people-title = Persones
people-count = { $count } a { $workspace }
people-count-plain =
    { $count ->
        [one] { $count } persona
       *[other] { $count } persones
    }
people-search = Cerca per nom o càrrec
people-filter-zone = La meva zona horària
people-filter-bots = Bots
people-message = Missatge
people-view-profile = Mostra el perfil
people-bot = Bot
people-local-time = { $time } · { $place }
people-empty-title = Ningú hi coincideix
people-empty = Revisa l'ortografia o desactiva un filtre.
people-none-title = Encara no hi ha persones
people-none = Les persones apareixen aquí a mesura que l'espai de treball les carrega.
people-partial = Mostra les persones que Parla ha carregat. Un espai de treball molt gran en pot tenir més.

## Primer inici (benvinguda, selector de proveïdor, primera sincronització) i la visita guiada

onboarding-step = Pas { $step } de { $total }
onboarding-step-manual = Pas { $step }b de { $total }
onboarding-manual-label = Entrada manual
onboarding-step-welcome = Benvinguda
onboarding-step-provider = Tria el proveïdor
onboarding-step-sign-in = Inicia la sessió
onboarding-step-pick = Tria espais de treball
onboarding-step-sync = Primera sincronització
onboarding-step-tour = Visita guiada
onboarding-language = Idioma
onboarding-language-system = Predeterminat del sistema
onboarding-welcome-title-line-1 = El xat del teu equip,
onboarding-welcome-title-line-2 = lleuger al teu ordinador.
onboarding-welcome-body = Un client d'escriptori independent i de codi obert per als serveis de xat que ja fas servir. Ara tria el teu servei i inicia la sessió amb la sessió del navegador.
onboarding-get-started = Comença
onboarding-welcome-next = Següent: tria el teu servei de xat. En pots afegir més després.
onboarding-value-light-title = Poca memòria i bateria
onboarding-value-light-body = Renderització nativa per GPU, sense motor de navegador a la finestra principal i sense temporitzadors mentre estàs inactiu.
onboarding-value-encrypted-title = Xifrat, al teu dispositiu
onboarding-value-encrypted-body = Els missatges es guarden en un magatzem local xifrat. Les claus són al clauer del sistema.
onboarding-value-workspaces-title = Tots els teus espais de treball
onboarding-value-workspaces-body = Canvia amb un clic, amb insígnies de no llegits per a cadascun i una safata combinada.
onboarding-value-yours-title = Fes-lo teu
onboarding-value-yours-body = Temes, accents, densitat i dreceres són JSON senzill que pots compartir.
onboarding-footer = Parla és independent i no està afiliat a cap servei de xat. La teva contrasenya mai arriba a Parla.
onboarding-footer-privacy = Privacitat
onboarding-footer-licence = Llicència MPL-2.0
onboarding-provider-title = Tria on xateges
onboarding-provider-body = Parla funciona amb més d'un servei de xat. Tria'n un per iniciar la sessió primer.
onboarding-provider-available = Disponible
onboarding-capability-messages = Missatges
onboarding-capability-threads = Fils
onboarding-capability-live-calls = Trucades en directe
onboarding-capability-calls = Trucades
onboarding-capability-files = Fitxers
onboarding-provider-later = Pots afegir més comptes de qualsevol proveïdor més endavant.
onboarding-provider-move = moure
onboarding-provider-continue = continuar
onboarding-continue = Continua amb { $provider }
onboarding-provider-footer = Parla no està afiliat a aquests serveis. Els noms són marques dels seus propietaris.
onboarding-back = Enrere
onboarding-sync-title = Preparant { $workspace }
onboarding-sync-body = Només es baixa el que cal per començar. L'historial es carrega en desplaçar-te.
onboarding-sync-percent = { $percent } %
onboarding-sync-store = Xifra el magatzem local
onboarding-sync-store-opening = Obrint
onboarding-sync-channels = Canals i seccions
onboarding-sync-channels-count =
    { $count ->
        [one] 1 canal
       *[other] { $count } canals
    }
onboarding-sync-people = Persones i emoji personalitzat
onboarding-sync-people-count =
    { $count ->
        [one] 1 persona
       *[other] { $count } persones
    }
onboarding-sync-encrypt-detail = SQLCipher, clau al clauer
onboarding-sync-messages = Missatges recents
onboarding-sync-messages-count = { $done } de { $total } converses
onboarding-sync-waiting = En espera
onboarding-sync-next = A CONTINUACIÓ
onboarding-sync-done = Fet
onboarding-sync-failed = { $workspace } no ha acabat de preparar-se. Obre Parla per tornar-ho a provar des de la finestra principal.
onboarding-sync-note = La memòria cau té un límit per espai de treball. Canvia'n la mida a Paràmetres, Privadesa i emmagatzematge.
onboarding-open = Obre Parla
# The word the tour passes when a shortcut is not bound; the [cap] variants below match it.
tour-keys-unbound = cap
tour-tip = Consell { $tip } de { $total }
tour-close = Tanca la visita guiada
tour-skip = Salta la visita
tour-back = Enrere
tour-next = Següent
tour-done = Fet
tour-sidebar-title = Les teves converses
tour-sidebar-body = Canals, missatges directes i les teves seccions. Les no llegides surten en negreta; plega una secció per endreçar-la.
tour-rail-title = Aquí viuen els teus espais de treball
tour-rail-body =
    { $first ->
        [cap] Canvia amb un clic o afegeix-ne un altre amb el botó de més.
       *[other] Canvia amb { $first } a { $last } o afegeix-ne un altre amb el botó de més.
    }
tour-jump-title = Salta a qualsevol lloc
tour-jump-body =
    { $keys ->
        [cap] Obre el selector ràpid per trobar qualsevol conversa o persona pel nom.
       *[other] Prem { $keys } per trobar qualsevol conversa o persona pel nom.
    }
tour-keys-title = Tot té una drecera
tour-keys-body =
    { $keys ->
        [cap] Obre el full de dreceres per veure totes les tecles. Canvia-les a Paràmetres, Tecles.
       *[other] Prem { $keys } per veure totes les tecles. Canvia-les a Paràmetres, Tecles.
    }
