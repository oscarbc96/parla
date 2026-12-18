# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-placeholder mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-method mobile-signin-result-body mobile-sidebar-unread mobile-sidebar-mentions mobile-sidebar-muted mobile-sidebar-presence-active mobile-sidebar-presence-away mobile-sidebar-live-call mobile-sidebar-external mobile-sidebar-selected mobile-sidebar-expanded mobile-sidebar-collapsed
mobile-welcome-title = El xat del teu equip, lleuger al mòbil.
mobile-welcome-subtitle = Una aplicació independent i de codi obert per als serveis de xat que ja fas servir.
mobile-welcome-battery-title = Lleugera amb la bateria
mobile-welcome-battery-text = Dibuix natiu, sense vista web a l'aplicació i res en marxa mentre no la fas servir.
mobile-welcome-encrypted-text = Els missatges es desen en un magatzem xifrat. Les claus es queden { $keystore }.
mobile-welcome-workspaces-text = Cada espai de treball manté la sessió iniciada, amb una sola safata combinada.
mobile-service-planned = Previstos
mobile-signin-placeholder = L'inici de sessió a { $name } arribarà aviat.
mobile-signin-method = Mètode d'inici de sessió
mobile-signin-result-body = Espais de treball trobats
mobile-keystore-ios = al clauer d'iOS
mobile-continue = Continua
mobile-service-planned-hint = Encara no disponible
mobile-keystore-android = al Keystore d'Android
mobile-signin-retry = Torna-ho a provar
mobile-signin-done = Sessió iniciada
mobile-signin-copy-label = Copia el fragment de configuració
mobile-sidebar-unread = Sense llegir
mobile-sidebar-mentions = { $count ->
        [one] { $count } menció
       *[other] { $count } mencions
    }
mobile-sidebar-muted = Silenciat
mobile-sidebar-presence-active = Actiu
mobile-sidebar-presence-away = Absent
mobile-sidebar-live-call = { $count ->
        [one] Trucada en directe, { $count } persona
       *[other] Trucada en directe, { $count } persones
    }
mobile-sidebar-external = Compartit amb altres organitzacions
mobile-sidebar-selected = Seleccionat
mobile-sidebar-expanded = Desplegada
mobile-sidebar-collapsed = Plegada
