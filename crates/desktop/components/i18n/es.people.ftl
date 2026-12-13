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
