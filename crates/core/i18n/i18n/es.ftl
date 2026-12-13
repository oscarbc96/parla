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
onboarding-provider-later = Puedes añadir más cuentas de cualquier proveedor más adelante.
onboarding-provider-move = mover
onboarding-provider-continue = continuar
onboarding-continue = Continuar con { $provider }
onboarding-provider-footer = Parla no está afiliado a estos servicios. Los nombres son marcas de sus propietarios.
onboarding-back = Atrás
