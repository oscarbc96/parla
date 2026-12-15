time-just-now = ahora mismo
time-minutes-ago =
    { $count ->
        [one] hace { $count } minuto
       *[other] hace { $count } minutos
    }
time-hours-ago =
    { $count ->
        [one] hace { $count } hora
       *[other] hace { $count } horas
    }
time-days-ago =
    { $count ->
        [one] hace { $count } día
       *[other] hace { $count } días
    }

signin-capability-messages = Mensajes
signin-capability-threads = Hilos
signin-capability-live-calls = Llamadas en directo
signin-capability-calls = Llamadas
signin-capability-files = Archivos
signin-error-interrupted = El inicio de sesión se ha interrumpido.
signin-error-expired = La sesión ha caducado.
signin-error-unavailable = Esta forma de iniciar sesión no está disponible.
signin-error-no-workspace = No se pudo verificar ningún espacio de trabajo.
signin-planned-teams-description = Chats y canales de tu cuenta de trabajo o de estudios.
signin-planned-google-chat-description = Espacios y mensajes directos de tu cuenta de Google.
signin-planned-mattermost-description = Chat de equipo autoalojado en tu propio servidor.
signin-planned-matrix-description = Chat abierto y descentralizado en cualquier servidor doméstico.
signin-planned-discord-description = Servidores y mensajes directos de tu cuenta de Discord.

onboarding-get-started = Empezar
onboarding-value-encrypted-title = Cifrado, en tu dispositivo
onboarding-value-workspaces-title = Todos tus espacios de trabajo
onboarding-footer = Parla es independiente y no está afiliado a ningún servicio de chat. Tu contraseña nunca llega a Parla.
onboarding-provider-title = Elige dónde chateas
onboarding-provider-body = Parla funciona con más de un servicio de chat. Elige uno para iniciar sesión primero.
onboarding-provider-available = Disponible
onboarding-provider-later = Puedes añadir más cuentas de cualquier proveedor más adelante.
onboarding-continue = Continuar con { $provider }
onboarding-provider-footer = Parla no está afiliado a estos servicios. Los nombres son marcas de sus propietarios.
onboarding-back = Atrás

# Sign-in screens, shared by the desktop and the phone apps.
sign-in-title = Iniciar sesión en { $provider }
sign-in-waiting = Esperando el inicio de sesión...
sign-in-cancel = Cancelar
sign-in-copy = Copiar
sign-in-submit = Iniciar sesión
sign-in-guide = Guía paso a paso
