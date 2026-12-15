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
