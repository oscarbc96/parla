## Keyboard shortcuts (the sheet and the Settings Keymap page)
shortcuts-area-navigation = Navegació
shortcuts-area-messages = Missatges
shortcuts-area-composer = Redactor
shortcuts-area-calls = Trucades
shortcuts-area-app = App i finestres
shortcuts-workspace-range = Canvia a l'espai de treball 1–9
shortcuts-area-text = Edició de text
settings-keymap-subtitle-before = Cada acció té una drecera que pots canviar. Les teves dreceres són a{" "}
settings-keymap-subtitle-after = {" "}i s'apliquen sobre les predeterminades.
settings-keymap-open-file = Obre keymap.json
settings-keymap-search = Cerca per acció o tecles
settings-keymap-search-by-keys = Cerca per tecles
settings-keymap-count = { $shown } de { $total } accions
settings-keymap-filter-all = Totes
settings-keymap-filter-changed = Canviades
settings-keymap-filter-conflicts = Conflictes · { $count }
settings-keymap-needs-modifier = Afegeix un modificador com Cmd, Ctrl o Alt: aquí una tecla sola s'activaria mentre escrius.
settings-keymap-shadow = També executa { $action }. Mentre { $context } té el focus, guanya la seva drecera.
settings-keymap-col-action = Acció
settings-keymap-col-shortcut = Drecera
settings-keymap-col-context = Context
settings-keymap-col-source = Origen
settings-keymap-context-any = A tot arreu
settings-keymap-context-composer = Redactor
settings-keymap-context-composer-send = Redactor (drecera d'enviament)
settings-keymap-context-message = Missatge (amb focus)
settings-keymap-context-sidebar = Barra lateral
settings-keymap-context-workspace = Espai de treball
settings-keymap-context-text-input = Camp de text
settings-keymap-context-picker = Selector
settings-keymap-context-confirm-write = Confirma l'escriptura
settings-keymap-source-default = Predeterminada
settings-keymap-source-user = Tu
settings-keymap-source-editing = Editant
settings-keymap-unbound = Sense assignar
settings-keymap-edit-label = Canvia la drecera de { $action }
settings-keymap-press-keys = Prem les tecles…
settings-keymap-save = Desa
settings-keymap-cancel = Cancel·la
settings-keymap-reset = Restableix
settings-keymap-conflict = També executa { $action } aquí. Si deses, la substitueix.
settings-keymap-footer = Retorn desa i Esc cancel·la; Tab no es pot enregistrar. Una segona tecla crea una seqüència com Cmd-K Cmd-S. Els contextos s'imbriquen: les dreceres del redactor guanyen a les globals mentre escrius.
settings-keymap-error-not-array = keymap.json no és un array JSON, així que no s'ha desat res. Corregeix el fitxer o esborra'l.

settings-logs-title = Registres i diagnòstic
settings-logs-desc = Els tokens, les cookies i el text dels missatges no entren al registre ni a l'exportació.
settings-log-level = Nivell de registre
settings-log-level-help = Quant escriu Parla al seu registre. S'aplica a l'instant.
settings-log-error = Error
settings-log-info = Info
settings-log-debug = Depuració
settings-open-logs = Obre la carpeta de registres
settings-open-logs-label = Registres
settings-open-logs-help = Mostra parla.log al teu gestor de fitxers.
settings-export-diagnostics = Exporta…
settings-export-label = Diagnòstic redactat per a un informe d'error
settings-export-help = Desa un fitxer de text amb la versió, els ajustos, les últimes línies del registre, els comptadors i l'últim informe d'errors, i el mostra. Llegeix-lo abans de compartir-lo.
settings-error-export = No s'ha pogut exportar el diagnòstic: { $reason }
lock-title = Parla està bloquejat
lock-detail = Parla ha tancat el magatzem xifrat després d'una estona sense ús. Desbloqueja'l per obrir-lo de nou amb la clau del clauer.
lock-unlock = Desbloqueja
lock-error = No s'ha pogut llegir la clau del magatzem xifrat del clauer. Torna a prémer Desbloqueja.

code-viewer-meta = { $sender } a { $place } · { $time }
code-viewer-meta-direct = { $sender } · { $time }
code-viewer-jump = Ves al missatge
code-viewer-view = Vista
code-viewer-view-preview = Previsualització
code-viewer-view-code = Codi
code-viewer-preview-limits = Sense scripts ni contingut web.
code-viewer-remote = Carrega el contingut remot
code-viewer-remote-warning = Si el carregues, el remitent podrà veure la teva adreça IP i que has obert aquest fitxer.
code-viewer-remote-load = Carrega
code-viewer-remote-cancel = Cancel·la
code-viewer-remote-on = Sense scripts. Amb imatges, estils i tipus de lletra remots.
code-viewer-preview-failed = No s'ha pogut mostrar aquesta pàgina. Se'n mostra el codi.
code-viewer-preview-unavailable = La previsualització d'HTML necessita macOS 15.4 o posterior. Es mostra el codi.
code-viewer-wrap = Ajusta
code-viewer-line-numbers = Números de línia
code-viewer-copy = Copia
code-viewer-download = Baixa
code-viewer-open-in-editor = Obre a l'editor
code-viewer-open-in-editor-tip = Obre una còpia al teu editor. Els canvis que hi facis no tornen a la conversa.
code-viewer-open-in-editor-failed = No s'ha pogut obrir el fitxer en un editor.
code-viewer-open-in-editor-failed-command = No s'ha pogut executar composer.external_editor.
code-viewer-encoding = UTF-8
code-viewer-eol-lf = LF
code-viewer-eol-crlf = CRLF
code-viewer-indent-spaces = Espais: { $count }
code-viewer-indent-tabs = Tabulacions
code-viewer-find-placeholder = Cerca al fitxer
code-viewer-find-count = { $index } de { $count }
code-viewer-find-count-capped = { $index } de { $count }+
code-viewer-find-none = Cap resultat
code-viewer-find-count-label = Coincidència { $index } de { $count }
code-viewer-find-count-label-capped = Coincidència { $index } de més de { $count }
code-viewer-region =
    { $count ->
        [one] Codi, 1 línia
       *[other] Codi, { $count } línies
    }
code-viewer-find-prev = Coincidència anterior
code-viewer-find-next = Coincidència següent
code-viewer-find-close = Tanca la cerca
code-viewer-loading = Carregant el fitxer sencer
code-viewer-failed = No s'ha pogut carregar el fitxer sencer; es mostra la previsualització.
code-viewer-failed-empty = No s'ha pogut carregar aquest fitxer. Baixa'l.
code-viewer-too-large = Aquest fitxer és massa gran per mostrar-lo aquí. Baixa'l.
code-viewer-not-text = Aquest fitxer no és text. Baixa'l.
code-viewer-lines =
    { $count ->
        [one] 1 línia
       *[other] { $count } línies
    }

# Cerca de GIF (la pàgina Connectors)
settings-gif-title = Connectors
settings-gif-subtitle = Connectors WebAssembly aïllats per cercar GIF i previsualitzar enllaços. Cadascun rep només els permisos que indica la seva targeta.
settings-plugins-auto-update = Actualitza els connectors automàticament
settings-plugins-auto-update-help = Instal·la una versió més recent d'un connector oficial en iniciar Parla, si no demana permisos nous.
settings-open-plugins-folder = Obre la carpeta de connectors
settings-gif-providers-title = Cerca de GIF
settings-gif-providers-desc = Res surt del teu ordinador fins que afegeixis una clau i activis un proveïdor. Les claus es guarden a la clau del sistema, mai a settings.json.
settings-gif-no-providers = Aquesta compilació no inclou cap proveïdor de GIF.
settings-gif-enabled = Utilitza aquest proveïdor
settings-gif-key = Clau d'API
settings-gif-key-saved = Clau desada
settings-gif-key-help = Es guarda a la clau del sistema, mai a settings.json.
settings-gif-key-placeholder = Enganxa la teva clau d'API
settings-gif-save = Desa
settings-gif-remove = Treu
settings-gif-get-key = Obtén una clau d'API
settings-gif-hosts = Es comunica amb { $hosts }
settings-gif-send-title = Enviament
settings-gif-send-desc = Com arriba a la conversa el GIF que tries.
settings-gif-rating = Classificació màxima
settings-gif-rating-help = Els proveïdors que filtren per classificació amaguen el que supera aquest límit.
settings-gif-send-as = Envia els GIF com a
settings-gif-send-help = Pujar baixa el GIF i l'envia com a fitxer; amb enllaç només s'envia l'adreça.
settings-gif-order-title = Ordre de les pestanyes
settings-gif-order-desc = El selector de GIF mostra les pestanyes en aquest ordre.
settings-gif-order-up = Puja { $title }
settings-gif-order-down = Baixa { $title }
settings-gif-folder = Carpeta d'Els meus GIF
settings-gif-folder-help = La pestanya Els meus GIF mostra els GIF més recents d'aquesta carpeta cada cop que s'obre.
settings-gif-folder-none = No has triat cap carpeta
settings-gif-folder-choose = Tria…
settings-gif-folder-clear = Treu
settings-gif-version = v{ $version }
settings-gif-update = Actualitza a { $version }
settings-plugin-channel = Canal
settings-plugin-channel-stable = Estable
settings-plugin-channel-beta = Beta
settings-plugin-version = Versió
settings-plugin-version-marked = { $version } ({ $marks })
settings-plugin-mark-latest = última
settings-plugin-mark-beta = beta
settings-plugin-mark-installed = instal·lada
settings-plugin-version-offline = Les altres versions no estan disponibles sense connexió.
settings-plugin-unpin = Deixa de fixar
settings-plugin-unpin-label = Deixa de fixar { $title } a la versió { $version }
settings-plugin-save-failed = No s'ha pogut desar el paràmetre
plugin-browser-channel-stable = Canal estable
plugin-browser-channel-beta = Canal beta
plugin-browser-version-line = Versió { $version } · { $channel }
plugin-browser-version-line-pinned = Versió { $version } (fixada) · { $channel }
settings-gif-send-link = Enllaç
settings-gif-send-upload = Pujada
settings-gif-key-failed = No s'ha pogut desar la clau. Torna-ho a provar.
settings-gif-unavailable = La cerca de GIF no està disponible en aquesta compilació.
settings-gif-install = Instal·la
settings-gif-uninstall = Desinstal·la
settings-gif-install-first = Instal·la { $title } per afegir una clau.
settings-gif-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
settings-gif-uninstall-failed = No s'ha pogut desinstal·lar el complement. Torna-ho a provar.

# Previsualitzacions d'enllaços (la pàgina Connectors)
settings-plugin-renderer-heading = Previsualitzacions d'enllaços
settings-plugin-renderer-desc = Connectors que afegeixen previsualitzacions sota els missatges. Alguns es connecten a serveis en línia; cadascun indica els seus accessos quan l'instal·les.
settings-plugin-enabled = Activa aquest connector
settings-plugin-install = Instal·la
settings-plugin-uninstall = Desinstal·la
settings-plugin-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
settings-plugin-uninstall-failed = No s'ha pogut desinstal·lar el connector. Torna-ho a provar.
settings-plugins-browse = Explora connectors
settings-plugins-install-file = Instal·la des d'un fitxer…
settings-plugins-local-heading = Instal·lats des de fitxers
settings-plugins-local-desc = Connectors que has instal·lat des d'un fitxer .parlaclientplugin. No tenen la suma de comprovació verificada i mai s'actualitzen sols.
settings-plugins-local-source = Fitxer local
settings-plugins-local-version = v{ $version }
settings-plugins-file-not-package = Aquest fitxer no és un paquet de connector de Parla (.parlaclientplugin).
settings-plugins-file-too-large = Aquest paquet de connector supera el límit de mida.
settings-plugins-file-invalid = Aquest paquet de connector està malmès o no és vàlid.
settings-plugins-file-official = Aquest paquet fa servir l'id d'un connector oficial. Instal·la els connectors oficials des d'Explora connectors.
settings-plugins-file-installed = Ja hi ha un connector instal·lat amb aquest id. Desinstal·la'l primer.
settings-plugins-file-runs-programs = Aquest connector demana executar programes al teu ordinador, cosa que només poden fer els connectors oficials.
settings-plugins-file-newer-app = Aquest connector necessita una versió més nova de Parla.
settings-plugins-file-failed = No s'ha pogut instal·lar el connector des d'aquest fitxer. Torna-ho a provar.
plugin-browser-back = Torna a Connectors
plugin-browser-title = Connectors
plugin-browser-tab-discover = Descobreix
plugin-browser-tab-installed = Instal·lats
plugin-browser-tab-updates = Actualitzacions
plugin-browser-categories = Categories
plugin-browser-category-media = Cerca de GIF
plugin-browser-category-renderer = Previsualitzacions d'enllaços
plugin-browser-source = Catàleg oficial d'aquesta versió · compilat des del codi font amb sumes de verificació
plugin-browser-search = Cerca connectors
plugin-browser-official = Oficial
plugin-browser-byline = { $author } · Oficial
plugin-browser-install = Instal·la
plugin-browser-installed = Instal·lat
plugin-browser-update = Actualitza a { $version }
plugin-browser-unavailable = No inclòs en aquesta versió
plugin-browser-program-missing = No s'ha trobat { $program }. Instal·la'l o indica'n el camí a la pàgina Connectors.
plugin-browser-install-failed = No s'ha pogut instal·lar el connector. Torna-ho a provar; el registre té els detalls.
plugin-browser-loading = S'estan carregant els connectors
plugin-install-working = S'està instal·lant
settings-plugin-install-program-missing = No s'ha trobat { $program }. Instal·la'l o indica'n la ruta a continuació.
plugin-install-error-not-in-build = Aquest connector no està disponible en aquesta versió de Parla.
plugin-install-error-index-unavailable = No s'ha pogut carregar de GitHub la llista de connectors oficials. Comprova la connexió i torna-ho a provar.
plugin-install-error-index-expired = La llista de connectors està desactualitzada, així que Parla no pot instal·lar ni actualitzar connectors. Comprova la connexió i la data i l'hora del dispositiu, i torna-ho a provar més tard.
plugin-install-error-offline = No s'ha pogut connectar amb GitHub per baixar el connector. Comprova la connexió i torna-ho a provar.
plugin-install-error-not-published = No s'ha trobat a GitHub el paquet del connector per a aquesta versió de Parla.
plugin-install-error-download = La baixada del connector ha fallat. Torna-ho a provar més tard.
plugin-install-error-verification = El connector baixat no ha superat la verificació, així que no s'ha instal·lat.
plugin-install-error-newer-app = Aquest connector necessita una versió més recent de Parla.
plugin-install-error-grant-changed = Els permisos del connector o la ubicació del seu programa han canviat abans d'Instal·lar. Torna-ho a provar.
plugin-install-error-blocked = Aquest connector està bloquejat i no es pot instal·lar.
plugin-install-error-version-unavailable = Aquesta versió no està disponible.
plugin-install-error-already-installed = Aquest connector ja està instal·lat.
plugin-browser-empty-title = Cap connector no coincideix
plugin-browser-empty-hint = Prova una altra paraula o categoria.
plugin-browser-updates-empty-title = Tot està al dia
plugin-browser-updates-empty-hint = Els connectors instal·lats coincideixen amb les versions d'aquesta versió de l'app.
plugin-browser-installed-empty-title = No hi ha cap connector instal·lat
plugin-browser-installed-empty-hint = Instal·la'n un des de Descobreix.
plugin-browser-chip-network = { $count ->
    [one] xarxa · 1 amfitrió
   *[other] xarxa · { $count } amfitrions
}
plugin-browser-chip-network-wildcard = { $count ->
    [one] xarxa · qualsevol lloc sota 1 domini
   *[other] xarxa · qualsevol lloc sota { $count } dominis
}
plugin-browser-chip-reads = { $count ->
    [one] llegeix · 1 àrea
   *[other] llegeix · { $count } àrees
}
plugin-browser-chip-writes = { $count ->
    [one] escriu · 1 àrea
   *[other] escriu · { $count } àrees
}
plugin-browser-chip-exec = exec · { $program }
plugin-browser-chip-panel = panell
plugin-browser-chip-windows = finestres
plugin-browser-chip-storage = emmagatzematge
plugin-browser-chip-notifications = notificacions
plugin-browser-chip-clipboard = porta-retalls
settings-plugin-no-package = No disponible en aquesta compilació
settings-plugin-path-regrant-failed = Desat, però el connector no ha pogut fer servir aquesta ruta.
plugin-toast = { $name }: { $text }
plugin-stopped-title = { $name } s'ha aturat
plugin-stopped-memory = Ha fet servir més del seu límit de memòria de { $mb } MB. Parla ha continuat funcionant.
plugin-stopped-deadline = Ha trigat massa a respondre. Parla ha continuat funcionant.
plugin-stopped-crashed = Ha fallat. Parla ha continuat funcionant.
plugin-stopped-view-log = Mostra el registre
plugin-stopped-disable = Desactiva
plugin-stopped-restart = Reinicia
plugin-denied = { $name } ha intentat fer servir { $capability }: { $detail } (no permès)
plugin-denied-bare = { $name } ha intentat fer servir { $capability } (no permès)
plugin-denied-review = Revisa
plugin-pin-dropped = { $name } { $pinned } ja no està disponible; s'ha instal·lat { $installed }.
plugin-auto-updated = { $name } s'ha actualitzat a { $version }.
plugin-update-needs-consent = { $name } { $version } demana permisos nous.
plugin-blocked = { $name } s'ha desactivat. Motiu: { $reason }
plugin-blocked-no-reason = { $name } s'ha desactivat perquè ja no es considera segur.
plugin-blocked-malicious = { $name } s'ha desactivat perquè s'ha marcat com a maliciós.
plugin-blocked-learn-more = Més informació
plugin-blocked-card-title = { $name } s'ha desactivat
plugin-blocked-card-no-reason = Ja no es considera segur.
plugin-blocked-card-malicious = Marcat com a maliciós.
plugin-blocked-card-advisory = Més informació
plugin-blocked-card-advisory-label = Més informació sobre per què s'ha desactivat { $name }
plugin-window-title = { $title } - { $plugin }

# Plugin install dialog: one row per capability (client_plugin_host card rows)
plugin-cap-workspace-read = Veure el nom de l'espai de treball i el teu compte
plugin-cap-conversations-read = Veure els teus canals i converses
plugin-cap-messages-read = Llegir els missatges de les converses que obris
plugin-cap-history-read = Llegir l'historial dels canals
plugin-cap-dms-read = Llegir els teus missatges directes
plugin-cap-people-read = Veure els noms i perfils de les persones
plugin-cap-search-read = Cercar missatges
plugin-cap-files-read = Llegir els fitxers compartits
plugin-cap-reminders-read = Llegir els teus recordatoris
plugin-cap-scheduled-read = Llegir els teus missatges programats
plugin-cap-saved-read = Llegir els teus elements desats
plugin-cap-pins-read = Llegir els missatges fixats
plugin-cap-status-read = Veure el teu estat
plugin-cap-messages-write = Enviar missatges en el teu nom
plugin-cap-messages-edit = Editar i suprimir els teus missatges
plugin-cap-reactions-write = Afegir i treure reaccions
plugin-cap-reminders-write = Crear i completar recordatoris
plugin-cap-scheduled-write = Programar missatges
plugin-cap-files-write = Pujar fitxers
plugin-cap-status-write = Canviar el teu estat
plugin-cap-saved-write = Desar i treure elements desats
plugin-cap-pins-write = Fixar i desfixar missatges
plugin-cap-read-state-write = Marcar converses com a llegides
plugin-cap-writes-detail = Les escriptures actuen en el teu nom. Parla pregunta abans de la primera.
plugin-cap-network = { $count ->
    [one] Connectar-se a un servidor
   *[other] Connectar-se a { $count } servidors
}
plugin-cap-network-wildcard = { $count ->
    [one] Connectar-se a qualsevol lloc sota { $name }
   *[other] Connectar-se a qualsevol lloc sota { $count } dominis
}
plugin-cap-web = { $count ->
    [one] Mostrar pàgines web d'un lloc al seu propi panell o finestra
   *[other] Mostrar pàgines web de { $count } llocs al seu propi panell o finestra
}
plugin-cap-storage = Tenir el seu propi emmagatzematge
plugin-cap-windows = Obrir la seva pròpia finestra
plugin-cap-panel = Mostrar un tauler lateral
plugin-cap-notifications = Mostrar notificacions
plugin-cap-clipboard-write = Copiar text al porta-retalls
plugin-cap-exec = Executar { $program } en aquest ordinador
plugin-cap-exec-detail = Només les ordres que apareixen a plugin.toml.
plugin-cap-composer-check = Llegir el teu esborrany abans d'enviar-lo
plugin-cap-notification-filter = Llegir totes les notificacions
plugin-cap-renderer = { $count ->
    [one] Previsualitzar enllaços d'un tipus
   *[other] Previsualitzar enllaços de { $count } tipus
}
plugin-cap-hooks = Respondre a esdeveniments de Parla
plugin-cap-adds-commands = Afegir ordres
plugin-cap-adds-slash-commands = Afegir ordres de barra
plugin-cap-adds-message-actions = Afegir accions de missatge
plugin-cap-adds-media-providers = Afegir una cerca de GIF al selector multimèdia
plugin-cap-adds-mcp-tools = Afegir eines per a clients MCP
plugin-cap-can-send-what-it-reads = Pot enviar el que llegeix a aquests destins
plugin-cap-memory = Fer servir fins a { $mb } MB de memòria
