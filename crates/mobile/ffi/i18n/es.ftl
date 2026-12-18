# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-placeholder mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-method mobile-signin-result-body mobile-sidebar-unread mobile-sidebar-mentions mobile-sidebar-muted mobile-sidebar-presence-active mobile-sidebar-presence-away mobile-sidebar-live-call mobile-sidebar-external mobile-sidebar-selected mobile-sidebar-expanded mobile-sidebar-collapsed
mobile-welcome-title = Tu chat de equipo, ligero en el móvil.
mobile-welcome-subtitle = Una aplicación independiente y de código abierto para los servicios de chat que ya usas.
mobile-welcome-battery-title = Ligera con la batería
mobile-welcome-battery-text = Dibujo nativo, sin vista web en la aplicación y sin nada en marcha mientras no la usas.
mobile-welcome-encrypted-text = Los mensajes se guardan en un almacén cifrado. Las claves se quedan en { $keystore }.
mobile-welcome-workspaces-text = Cada espacio de trabajo mantiene la sesión iniciada, con una única bandeja combinada.
mobile-service-planned = Previstos
mobile-signin-placeholder = El inicio de sesión en { $name } llegará pronto.
mobile-signin-method = Método de inicio de sesión
mobile-signin-result-body = Espacios de trabajo encontrados
mobile-keystore-ios = el llavero de iOS
mobile-continue = Continuar
mobile-service-planned-hint = Aún no disponible
mobile-keystore-android = el Keystore de Android
mobile-signin-retry = Reintentar
mobile-signin-done = Sesión iniciada
mobile-signin-copy-label = Copiar el fragmento de configuración
mobile-sidebar-unread = Sin leer
mobile-sidebar-mentions = { $count ->
        [one] { $count } mención
       *[other] { $count } menciones
    }
mobile-sidebar-muted = Silenciado
mobile-sidebar-presence-active = Activo
mobile-sidebar-presence-away = Ausente
mobile-sidebar-live-call = { $count ->
        [one] Llamada en directo, { $count } persona
       *[other] Llamada en directo, { $count } personas
    }
mobile-sidebar-external = Compartido con otras organizaciones
mobile-sidebar-selected = Seleccionado
mobile-sidebar-expanded = Desplegada
mobile-sidebar-collapsed = Plegada
