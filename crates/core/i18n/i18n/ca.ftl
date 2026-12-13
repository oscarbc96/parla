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
onboarding-provider-later = Pots afegir més comptes de qualsevol proveïdor més endavant.
onboarding-provider-move = moure
onboarding-provider-continue = continuar
onboarding-continue = Continua amb { $provider }
onboarding-provider-footer = Parla no està afiliat a aquests serveis. Els noms són marques dels seus propietaris.
onboarding-back = Enrere
