# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-title mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-other-host mobile-signin-other-host-label mobile-signin-other-host-hint mobile-signin-method mobile-signin-result-body mobile-sidebar-expanded mobile-sidebar-collapsed mobile-session-sign-in-again mobile-session-retry-now mobile-session-offline-cached mobile-home-workspaces mobile-home-loading mobile-home-load-failed mobile-timeline-a11y-head mobile-timeline-a11y-file mobile-timeline-a11y-reaction mobile-timeline-sending mobile-timeline-image mobile-timeline-unsupported mobile-timeline-unsupported-text mobile-timeline-call mobile-timeline-call-titled mobile-timeline-file-image mobile-timeline-file-video mobile-timeline-file-audio mobile-timeline-file-pdf mobile-timeline-file-snippet mobile-timeline-file-list mobile-timeline-file-canvas mobile-timeline-file-other mobile-timeline-file-removed mobile-timeline-load-older mobile-composer-send mobile-composer-retry mobile-composer-discard mobile-composer-send-failed mobile-timeline-action-link mobile-timeline-action-user mobile-timeline-action-conversation mobile-workspaces-add mobile-first-sync-open
mobile-welcome-title = Tu chat de equipo, ligero en el móvil.
mobile-welcome-subtitle = Una aplicación independiente y de código abierto para los servicios de chat que ya usas.
mobile-welcome-battery-title = Ligera con la batería
mobile-welcome-battery-text = Dibujo nativo, sin vista web en la aplicación y sin nada en marcha mientras no la usas.
# PAR-395: phones keep messages in memory only. Restore the encrypted-store claim
# when the persistent store lands, with the first sync store step: that needs
# mobile-first-sync-key and `phone_key_text` back (else the desktop's
# "SQLCipher" detail shows), and a true mobile-first-sync-note if wanted.
mobile-welcome-encrypted-title = Tu inicio de sesión se queda en tu dispositivo
mobile-welcome-encrypted-text = Tu inicio de sesión está protegido por { $keystore }. Los mensajes solo están en memoria y desaparecen al cerrar la app.
mobile-welcome-workspaces-text = Cada espacio de trabajo mantiene la sesión iniciada, con una única bandeja combinada.
mobile-service-planned = Previstos
mobile-signin-method = Método de inicio de sesión
mobile-signin-result-body = Espacios de trabajo encontrados
mobile-keystore-ios = el llavero de iOS
mobile-continue = Continuar
mobile-service-planned-hint = Aún no disponible
mobile-keystore-android = el Keystore de Android
mobile-signin-retry = Reintentar
mobile-signin-done = Sesión iniciada
mobile-signin-copy-label = Copiar el fragmento de configuración
mobile-signin-other-host = Has escrito { $typed }. La página de inicio de sesión de este servidor está en otro host:
mobile-signin-other-host-label = Has escrito { $typed }. La página de inicio de sesión de este servidor está en otro host: { $host }
mobile-signin-other-host-hint = Continúa solo si confías en este host. Hasta entonces no se abre nada.
mobile-sidebar-expanded = Desplegada
mobile-sidebar-collapsed = Plegada
mobile-session-retry-now = Reintentar ahora
mobile-session-offline-cached = Sin conexión, se muestran los mensajes guardados
mobile-session-sign-in-again = Iniciar sesión de nuevo
mobile-home-workspaces = Espacios de trabajo
mobile-home-loading = Cargando tus espacios de trabajo
mobile-home-load-failed = No se pudieron cargar tus espacios de trabajo.
mobile-timeline-a11y-head = { $author }, { $time }
mobile-timeline-a11y-file = { $kind }: { $name }
mobile-timeline-a11y-reaction = { $emoji } { $count }
mobile-timeline-sending = Enviando
mobile-timeline-image = Imagen
mobile-timeline-unsupported = Bloque no compatible
mobile-timeline-unsupported-text = Bloque no compatible: { $text }
mobile-timeline-call = Llamada
mobile-timeline-call-titled = Llamada: { $title }
mobile-timeline-file-image = Imagen
mobile-timeline-file-video = Vídeo
mobile-timeline-file-audio = Audio
mobile-timeline-file-pdf = PDF
mobile-timeline-file-snippet = Fragmento
mobile-timeline-file-list = Lista
mobile-timeline-file-canvas = Lienzo
mobile-timeline-file-other = Archivo
mobile-timeline-file-removed = Archivo eliminado
mobile-timeline-load-older = Cargar mensajes anteriores
mobile-composer-placeholder = Escribe un mensaje
mobile-composer-placeholder-conversation = Mensaje para { $conversation }
mobile-composer-blank = Escribe primero un mensaje
mobile-composer-not-connected = Sin conexión todavía. Inténtalo de nuevo en un momento.
mobile-composer-session-expired = Tu sesión ha caducado. Vuelve a iniciar sesión para enviar.
mobile-composer-slash-unsupported = /{ $name } no es compatible con Parla
mobile-composer-send = Enviar mensaje
mobile-composer-retry = Reintentar el envío
mobile-composer-discard = Descartar mensaje
mobile-composer-send-failed = No se pudo enviar. Inténtalo de nuevo.
mobile-timeline-action-link = Abrir enlace { $name }
mobile-timeline-action-user = Mostrar a { $name }
mobile-timeline-action-conversation = Abrir { $name }
mobile-thread-title = Hilo en { $conversation }
mobile-thread-placeholder = Responder…
mobile-thread-also-send = Enviar también a { $conversation }
mobile-profile-failed = No se pudo cargar este perfil.
mobile-profile-presence-active = Activo
mobile-profile-presence-away = Ausente
mobile-profile-presence-dnd = No molestar
mobile-profile-presence-offline = Desconectado
mobile-profile-in-call = En una llamada
mobile-profile-status-until = Hasta { $when }
mobile-profile-message-not-ready = Aún no hay conexión. Inténtalo de nuevo en un momento.
mobile-profile-message-unavailable = No puedes escribir a esta persona desde aquí.
mobile-profile-message-failed = No se pudo abrir la conversación. Inténtalo de nuevo.
mobile-profile-deactivated = Desactivado
mobile-profile-message = Mensaje
mobile-profile-message-opening = Abriendo la conversación
mobile-profile-retry = Reintentar
mobile-header-members = { $total ->
    [one] 1 miembro
   *[other] { $total } miembros
  }
mobile-channel-intro-line = Los mensajes de este canal aparecen aquí.
mobile-thread-heading = Hilo
mobile-first-sync-body = Solo se descarga lo necesario para empezar. Tu inicio de sesión está protegido por { $keystore }. Los mensajes solo están en memoria y desaparecen al cerrar la app.
mobile-first-sync-failed = { $workspace } no terminó de configurarse. Vuelve a intentarlo.
mobile-first-sync-row-failed = No terminó. Vuelve a intentarlo.
# PAR-395: nothing is stored on the phone. When the persistent store lands, say
# it loads from this phone first, then the server.
mobile-loading-history = Cargando el historial del servidor
mobile-workspaces-add = Añadir un espacio de trabajo
mobile-first-sync-open = Abrir Parla
mobile-appearance = Apariencia
mobile-appearance-follows-system = La aplicación sigue la apariencia clara u oscura del sistema.
mobile-theme-light = Tema claro
mobile-theme-dark = Tema oscuro
mobile-theme-default = Parla (predeterminado)
mobile-theme-import = Importar un archivo de tema
mobile-theme-remove = Eliminar
mobile-theme-error-too-large = El archivo de tema ocupa más de 256 KB.
mobile-theme-error-invalid = Este archivo no es un tema de Parla.
mobile-theme-error-empty = El archivo no contiene ningún tema.
mobile-theme-error-name = Un tema del archivo no tiene nombre, es demasiado largo o tiene caracteres de control.
mobile-theme-error-built-in = Un tema del archivo usa el nombre de un tema de Parla.
mobile-theme-error-save = No se ha podido guardar ni leer el tema.
