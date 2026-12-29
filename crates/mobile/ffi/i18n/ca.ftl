# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-title mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-other-host mobile-signin-other-host-label mobile-signin-other-host-hint mobile-signin-method mobile-signin-result-body mobile-sidebar-expanded mobile-sidebar-collapsed mobile-session-sign-in-again mobile-session-retry-now mobile-session-offline-cached mobile-home-workspaces mobile-home-loading mobile-home-load-failed mobile-timeline-a11y-head mobile-timeline-a11y-file mobile-timeline-a11y-reaction mobile-timeline-sending mobile-timeline-image mobile-timeline-unsupported mobile-timeline-unsupported-text mobile-timeline-call mobile-timeline-call-titled mobile-timeline-file-image mobile-timeline-file-video mobile-timeline-file-audio mobile-timeline-file-pdf mobile-timeline-file-snippet mobile-timeline-file-list mobile-timeline-file-canvas mobile-timeline-file-other mobile-timeline-file-removed mobile-timeline-load-older mobile-composer-send mobile-composer-retry mobile-composer-discard mobile-composer-send-failed mobile-timeline-action-link mobile-timeline-action-user mobile-timeline-action-conversation mobile-workspaces-add mobile-first-sync-open
mobile-welcome-title = El xat del teu equip, lleuger al mòbil.
mobile-welcome-subtitle = Una aplicació independent i de codi obert per als serveis de xat que ja fas servir.
mobile-welcome-battery-title = Lleugera amb la bateria
mobile-welcome-battery-text = Dibuix natiu, sense vista web a l'aplicació i res en marxa mentre no la fas servir.
# PAR-395: phones keep messages in memory only. Restore the encrypted-store claim
# when the persistent store lands, with the first sync store step: that needs
# mobile-first-sync-key and `phone_key_text` back (else the desktop's
# "SQLCipher" detail shows), and a true mobile-first-sync-note if wanted.
mobile-welcome-encrypted-title = La teva sessió es queda al teu dispositiu
mobile-welcome-encrypted-text = La teva sessió està protegida { $keystore }. Els missatges només es mantenen en memòria i desapareixen en tancar l'app.
mobile-welcome-workspaces-text = Cada espai de treball manté la sessió iniciada, amb una sola safata combinada.
mobile-service-planned = Previstos
mobile-signin-method = Mètode d'inici de sessió
mobile-signin-result-body = Espais de treball trobats
mobile-keystore-ios = al clauer d'iOS
mobile-continue = Continua
mobile-service-planned-hint = Encara no disponible
mobile-keystore-android = al Keystore d'Android
mobile-signin-retry = Torna-ho a provar
mobile-signin-done = Sessió iniciada
mobile-signin-copy-label = Copia el fragment de configuració
mobile-signin-other-host = Has escrit { $typed }. La pàgina d'inici de sessió d'aquest servidor és en un altre amfitrió:
mobile-signin-other-host-label = Has escrit { $typed }. La pàgina d'inici de sessió d'aquest servidor és en un altre amfitrió: { $host }
mobile-signin-other-host-hint = Continua només si confies en aquest amfitrió. Fins aleshores no s'obre res.
mobile-sidebar-expanded = Desplegada
mobile-sidebar-collapsed = Plegada
mobile-session-retry-now = Reintenta ara
mobile-session-offline-cached = Sense connexió, es mostren els missatges desats
mobile-session-sign-in-again = Torna a iniciar sessió
mobile-home-workspaces = Espais de treball
mobile-home-loading = Carregant els teus espais de treball
mobile-home-load-failed = No s'han pogut carregar els teus espais de treball.
mobile-timeline-a11y-head = { $author }, { $time }
mobile-timeline-a11y-file = { $kind }: { $name }
mobile-timeline-a11y-reaction = { $emoji } { $count }
mobile-timeline-sending = Enviant
mobile-timeline-image = Imatge
mobile-timeline-unsupported = Bloc no compatible
mobile-timeline-unsupported-text = Bloc no compatible: { $text }
mobile-timeline-call = Trucada
mobile-timeline-call-titled = Trucada: { $title }
mobile-timeline-file-image = Imatge
mobile-timeline-file-video = Vídeo
mobile-timeline-file-audio = Àudio
mobile-timeline-file-pdf = PDF
mobile-timeline-file-snippet = Fragment
mobile-timeline-file-list = Llista
mobile-timeline-file-canvas = Llenç
mobile-timeline-file-other = Fitxer
mobile-timeline-file-removed = Fitxer eliminat
mobile-timeline-load-older = Carrega els missatges anteriors
mobile-composer-placeholder = Escriu un missatge
mobile-composer-placeholder-conversation = Missatge a { $conversation }
mobile-composer-blank = Escriu primer un missatge
mobile-composer-not-connected = Encara no hi ha connexió. Torna-ho a provar d'aquí a un moment.
mobile-composer-session-expired = La sessió ha caducat. Torna a iniciar la sessió per enviar.
mobile-composer-slash-unsupported = /{ $name } no és compatible amb Parla
mobile-composer-send = Envia el missatge
mobile-composer-retry = Torna a provar l'enviament
mobile-composer-discard = Descarta el missatge
mobile-composer-send-failed = No s'ha pogut enviar. Torna-ho a provar.
mobile-timeline-action-link = Obre l'enllaç { $name }
mobile-timeline-action-user = Mostra { $name }
mobile-timeline-action-conversation = Obre { $name }
mobile-thread-title = Fil a { $conversation }
mobile-thread-placeholder = Respon…
mobile-thread-also-send = Envia també a { $conversation }
mobile-profile-failed = No s'ha pogut carregar aquest perfil.
mobile-profile-presence-active = Actiu
mobile-profile-presence-away = Absent
mobile-profile-presence-dnd = No molestar
mobile-profile-presence-offline = Desconnectat
mobile-profile-in-call = En una trucada
mobile-profile-status-until = Fins { $when }
mobile-profile-message-not-ready = Encara no hi ha connexió. Torna-ho a provar d'aquí a un moment.
mobile-profile-message-unavailable = No pots escriure a aquesta persona des d'aquí.
mobile-profile-message-failed = No s'ha pogut obrir la conversa. Torna-ho a provar.
mobile-profile-deactivated = Desactivat
mobile-profile-message = Missatge
mobile-profile-message-opening = Obrint la conversa
mobile-profile-retry = Torna-ho a provar
mobile-header-members = { $total ->
    [one] 1 membre
   *[other] { $total } membres
  }
mobile-channel-intro-line = Els missatges d'aquest canal apareixen aquí.
mobile-thread-heading = Fil
mobile-first-sync-body = Només es baixa el que cal per començar. La teva sessió està protegida { $keystore }. Els missatges només es mantenen en memòria i desapareixen en tancar l'app.
mobile-first-sync-failed = { $workspace } no s'ha acabat de configurar. Torna-ho a provar.
mobile-first-sync-row-failed = No s'ha acabat. Torna-ho a provar.
# PAR-395: nothing is stored on the phone. When the persistent store lands, say
# it loads from this phone first, then the server.
mobile-loading-history = Carregant l'historial del servidor
mobile-workspaces-add = Afegeix un espai de treball
mobile-first-sync-open = Obre Parla
mobile-appearance = Aparença
mobile-appearance-follows-system = L'aplicació segueix l'aparença clara o fosca del sistema.
mobile-theme-light = Tema clar
mobile-theme-dark = Tema fosc
mobile-theme-default = Parla (predeterminat)
mobile-theme-import = Importa un fitxer de tema
mobile-theme-remove = Elimina
mobile-theme-error-too-large = El fitxer de tema ocupa més de 256 KB.
mobile-theme-error-invalid = Aquest fitxer no és un tema de Parla.
mobile-theme-error-empty = El fitxer no conté cap tema.
mobile-theme-error-name = Un tema del fitxer no té nom, és massa llarg o té caràcters de control.
mobile-theme-error-built-in = Un tema del fitxer fa servir el nom d'un tema de Parla.
mobile-theme-error-save = No s'ha pogut desar ni llegir el tema.
