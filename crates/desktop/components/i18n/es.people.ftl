## People directory
sidebar-people = Personas
sidebar-connected = Conectado
sidebar-connecting = Conectando…
sidebar-offline = Sin conexión
people-title = Personas
people-count = { $count } en { $workspace }
people-count-plain =
    { $count ->
        [one] { $count } persona
       *[other] { $count } personas
    }
people-search = Busca por nombre o cargo
people-filter-zone = Mi zona horaria
people-filter-bots = Bots
people-message = Mensaje
people-view-profile = Ver perfil
people-bot = Bot
people-local-time = { $time } · { $place }
people-empty-title = Nadie coincide
people-empty = Revisa la ortografía o desactiva un filtro.
people-none-title = Aún no hay personas
people-none = Las personas aparecen aquí a medida que el espacio de trabajo las carga.
people-partial = Muestra las personas que Parla ha cargado. Un espacio de trabajo muy grande puede tener más.

## Primer inicio (bienvenida, selector de proveedor, primera sincronización) y la visita guiada

onboarding-step = Paso { $step } de { $total }
onboarding-step-manual = Paso { $step }b de { $total }
onboarding-manual-label = Entrada manual
onboarding-step-welcome = Bienvenida
onboarding-step-provider = Elegir proveedor
onboarding-step-sign-in = Iniciar sesión
onboarding-step-pick = Elegir espacios de trabajo
onboarding-step-sync = Primera sincronización
onboarding-step-tour = Visita guiada
onboarding-language = Idioma
onboarding-language-system = Predeterminado del sistema
onboarding-welcome-title-line-1 = Tu chat de equipo,
onboarding-welcome-title-line-2 = ligero en tu equipo.
onboarding-welcome-body = Un cliente de escritorio independiente y de código abierto para los servicios de chat que ya usas. A continuación, elige tu servicio e inicia sesión con la sesión de tu navegador.
onboarding-get-started = Empezar
onboarding-welcome-next = Siguiente: elige tu servicio de chat. Puedes añadir más después.
onboarding-value-light-title = Poca memoria y batería
onboarding-value-light-body = Renderizado nativo por GPU, sin motor de navegador en la ventana principal y sin temporizadores mientras estás inactivo.
onboarding-value-encrypted-title = Cifrado, en tu dispositivo
onboarding-value-encrypted-body = Los mensajes se guardan en un almacén local cifrado. Las claves están en el llavero del sistema.
onboarding-value-workspaces-title = Todos tus espacios de trabajo
onboarding-value-workspaces-body = Cambia con un clic, con insignias de no leídos para cada uno y una bandeja combinada.
onboarding-value-yours-title = Hazlo tuyo
onboarding-value-yours-body = Temas, acentos, densidad y atajos son JSON sencillo que puedes compartir.
onboarding-footer = Parla es independiente y no está afiliado a ningún servicio de chat. Tu contraseña nunca llega a Parla.
onboarding-footer-privacy = Privacidad
onboarding-footer-licence = Licencia MPL-2.0
onboarding-provider-title = Elige dónde chateas
onboarding-provider-body = Parla funciona con más de un servicio de chat. Elige uno para iniciar sesión primero.
onboarding-provider-available = Disponible
onboarding-capability-messages = Mensajes
onboarding-capability-threads = Hilos
onboarding-capability-live-calls = Llamadas en directo
onboarding-capability-calls = Llamadas
onboarding-capability-files = Archivos
onboarding-provider-later = Puedes añadir más cuentas de cualquier proveedor más adelante.
onboarding-provider-move = mover
onboarding-provider-continue = continuar
onboarding-continue = Continuar con { $provider }
onboarding-provider-footer = Parla no está afiliado a estos servicios. Los nombres son marcas de sus propietarios.
onboarding-back = Atrás
onboarding-sync-title = Preparando { $workspace }
onboarding-sync-body = Solo se descarga lo necesario para empezar. El historial se carga al desplazarte.
onboarding-sync-percent = { $percent } %
onboarding-sync-store = Cifrar el almacén local
onboarding-sync-store-opening = Abriendo
onboarding-sync-channels = Canales y secciones
onboarding-sync-channels-count =
    { $count ->
        [one] 1 canal
       *[other] { $count } canales
    }
onboarding-sync-people = Personas y emoji personalizado
onboarding-sync-people-count =
    { $count ->
        [one] 1 persona
       *[other] { $count } personas
    }
onboarding-sync-encrypt-detail = SQLCipher, clave en el llavero
onboarding-sync-messages = Mensajes recientes
onboarding-sync-messages-count = { $done } de { $total } conversaciones
onboarding-sync-waiting = En espera
onboarding-sync-next = A CONTINUACIÓN
onboarding-sync-done = Hecho
onboarding-sync-failed = { $workspace } no terminó de prepararse. Abre Parla para reintentarlo desde la ventana principal.
onboarding-sync-note = La caché tiene un límite por espacio de trabajo. Cambia su tamaño en Ajustes, Privacidad y almacenamiento.
onboarding-open = Abrir Parla
# The word the tour passes when a shortcut is not bound; the [ninguno] variants below match it.
tour-keys-unbound = ninguno
tour-tip = Consejo { $tip } de { $total }
tour-close = Cerrar la visita guiada
tour-skip = Saltar la visita
tour-back = Atrás
tour-next = Siguiente
tour-done = Hecho
tour-sidebar-title = Tus conversaciones
tour-sidebar-body = Canales, mensajes directos y tus secciones. Las no leídas aparecen en negrita; contrae una sección para ordenarla.
tour-rail-title = Aquí viven tus espacios de trabajo
tour-rail-body =
    { $first ->
        [ninguno] Cambia con un clic o añade otro con el botón de más.
       *[other] Cambia con { $first } a { $last } o añade otro con el botón de más.
    }
tour-jump-title = Salta a cualquier sitio
tour-jump-body =
    { $keys ->
        [ninguno] Abre el selector rápido para encontrar cualquier conversación o persona por su nombre.
       *[other] Pulsa { $keys } para encontrar cualquier conversación o persona por su nombre.
    }
tour-keys-title = Todo tiene un atajo
tour-keys-body =
    { $keys ->
        [ninguno] Abre la hoja de atajos para ver todas las teclas. Cambia cualquiera en Ajustes, Teclas.
       *[other] Pulsa { $keys } para ver todas las teclas. Cambia cualquiera en Ajustes, Teclas.
    }
