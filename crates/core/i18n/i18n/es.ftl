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

# Workspace picker (several workspaces found after a sign-in), shared by the desktop and the phone apps.
signin-picker-title = Elige espacios de trabajo
signin-picker-add =
    { $count ->
        [one] Añadir un espacio de trabajo
       *[other] Añadir { $count } espacios de trabajo
    }
signin-picker-cancel = Cancelar
signin-picker-added = Ya añadido
signin-picker-sso = SSO
signin-picker-2fa = 2FA
signin-picker-signed-out = sesión cerrada
signin-picker-state-waiting = En espera
signin-picker-state-signing-in = Iniciando sesión
signin-picker-state-done = Añadido
signin-picker-state-needs-user = Te necesita
signin-picker-state-failed = Falló
signin-picker-skip = Omitir
signin-picker-close = Cerrar
signin-picker-state-skipped = Omitido
signin-picker-updated = Actualizado
signin-picker-updating = Actualizando...
signin-picker-nothing-added = No se pudo añadir ningún espacio de trabajo.

first-sync-title = Preparando { $workspace }
first-sync-body = Solo se descarga lo necesario para empezar. El historial se carga al desplazarte.
first-sync-percent = { $percent } %
first-sync-store = Cifrar el almacén local
first-sync-store-opening = Abriendo
first-sync-channels = Canales y secciones
first-sync-channels-count =
    { $count ->
        [one] 1 canal
       *[other] { $count } canales
    }
first-sync-people = Personas y emoji personalizado
first-sync-people-count =
    { $count ->
        [one] 1 persona
       *[other] { $count } personas
    }
first-sync-encrypt-detail = SQLCipher, clave en el llavero
first-sync-messages = Mensajes recientes
first-sync-messages-count = { $done } de { $total } conversaciones
first-sync-waiting = En espera
first-sync-now = En curso
first-sync-next = A CONTINUACIÓN
first-sync-done = Hecho
first-sync-failed = { $workspace } no terminó de prepararse. Abre Parla para reintentarlo desde la ventana principal.
first-sync-note = La caché tiene un límite por espacio de trabajo. Cambia su tamaño en Ajustes, Privacidad y almacenamiento.

provider-error-session-expired = la sesión ha caducado
provider-error-not-allowed = no permitido: { $detail }
provider-error-rate-limited = demasiadas peticiones
provider-error-bootstrap-timeout = el servidor no ha respondido a tiempo
provider-error-network = error de red: { $detail }
provider-error-detail = { $detail }
provider-error-unsupported = no disponible aquí
provider-error-too-large = demasiado grande

# Secciones de la barra lateral, compartidas por el escritorio y las apps móviles.
sidebar-unreads = Sin leer
sidebar-starred = Destacados
sidebar-channels = Canales
sidebar-direct-messages = Mensajes directos
sidebar-show-more = Mostrar más ({ $count })
sidebar-show-fewer = Mostrar menos
name-unknown = Desconocido

# Lo que lee un lector de pantalla de una fila de la barra lateral, unido con comas.
sidebar-a11y-channel = canal
sidebar-a11y-private-channel = canal privado
sidebar-a11y-direct = mensaje directo
sidebar-a11y-group = { $count ->
    [one] grupo, 1 miembro
   *[other] grupo, { $count } miembros
}
sidebar-a11y-unread = sin leer
sidebar-a11y-mentions = { $count ->
    [one] 1 mención
   *[other] { $count } menciones
}
sidebar-a11y-muted = silenciado
sidebar-a11y-active = activo
sidebar-a11y-away = ausente
sidebar-a11y-live-call = { $count ->
    [one] llamada en curso, 1 persona
   *[other] llamada en curso, { $count } personas
}
sidebar-a11y-external = compartido con otras organizaciones
sidebar-a11y-status = estado: { $status }

## Timeline
timeline-empty = Aún no hay mensajes
timeline-channel-intro = Este es el principio de { $name }
timeline-channel-intro-detail = Aquí tienes algunas formas de empezar.
timeline-intro-add-people = Añadir personas
timeline-intro-set-topic = Definir un tema
timeline-intro = Este es el principio de tu conversación con { $name }. Los mensajes de aquí son solo entre vosotros dos.
timeline-intro-group = Este es el principio de tu conversación con { $name }.
timeline-intro-group-count = { $count ->
    [one] 1 persona y tú
   *[other] { $count } personas y tú
}
timeline-intro-self = Este es tu espacio. Guarda notas, borradores y enlaces; solo tú puedes verlos.
timeline-intro-profile = Ver perfil
timeline-intro-share = Compartir un archivo
timeline-loading = Cargando el historial de la caché y luego del servidor
timeline-load-error-title = No se pudieron cargar los mensajes
timeline-load-error-hint = Comprueba tu conexión e inténtalo de nuevo.
timeline-retry = Reintentar
message-edited = (editado)
message-ephemeral = Solo visible para ti
message-not-sent = No enviado.
message-failed-maybe-sent = Puede que se haya enviado. Compruébalo antes de reintentar.
# Línea tenue sobre una respuesta de hilo enviada también al canal; abre el hilo.
timeline-broadcast-context = Respondió en un hilo: { $snippet }
timeline-broadcast-context-bare = Respondió en un hilo
reactions-and-others =
    { $names } y { $count ->
        [one] 1 más
       *[other] { $count } más
    }
timeline-day-today = Hoy
timeline-day-yesterday = Ayer
timeline-new-divider = Nuevo
thread-replies =
    { $count ->
        [one] 1 respuesta
       *[other] { $count } respuestas
    }
offline-queued = { $count ->
    [0] Estás sin conexión. Los mensajes que envíes saldrán cuando vuelvas a estar en línea.
    [one] Estás sin conexión. 1 mensaje se enviará cuando vuelvas a estar en línea.
   *[other] Estás sin conexión. { $count } mensajes se enviarán cuando vuelvas a estar en línea.
}

# A person's local time on their profile (read through domain::local_time_line), shared by the desktop and the phone apps.
profile-local-time = { $time } · { $place } ({ $offset })
profile-offset-same = misma hora
profile-offset-ahead = { $amount } por delante
profile-offset-behind = { $amount } por detrás
profile-amount-min = { $m } min
profile-amount-h =
    { $h ->
        [one] 1 hora
       *[other] { $h } horas
    }
profile-amount-hm = { $h } h { $m } min
