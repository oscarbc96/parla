## Channel admin dialogs
channel-cancel = Cancel·la
confirm-type-name = Escriu { $name } per confirmar
channel-close = Tanca
channel-field-name = Nom
channel-field-topic = Tema
channel-field-purpose = Descripció
channel-name-empty = Posa un nom al canal.
channel-name-too-long = Els noms poden tenir com a màxim { $max } caràcters.
channel-name-characters = Fes servir minúscules, números, guions i guions baixos.
channel-create-title = Crea un canal
channel-create-subtitle = Els canals són on un equip parla d'un tema.
channel-create-step-details = Detalls
channel-create-step-people = Afegeix persones
channel-create-purpose = Descripció (opcional)
channel-create-next = Següent
channel-create-next-hint = Següent: afegeix persones o omet-ho de moment
channel-create-name-placeholder = p. ex., pla-pressupost
channel-create-as = Es crearà com a #{ $name }.
channel-create-visibility = Visibilitat
channel-create-public = Públic
channel-create-public-hint = Qualsevol persona de l'espai de treball el pot trobar i unir-s'hi.
channel-create-private = Privat
channel-create-private-hint = Només el veuen les persones convidades.
channel-browse-title = Explora els canals
channel-browse-placeholder = Cerca pel nom del canal
channel-browse-create = Crea un canal
channel-browse-join = Uneix-t'hi
channel-browse-joining = T'hi estàs unint…
channel-browse-open = Obre
channel-browse-join-label = Uneix-te a #{ $name }
channel-browse-open-label = Obre #{ $name }
channel-browse-joined = Ja hi ets
channel-browse-archived = Arxivat
channel-browse-unarchive = Desarxiva
channel-browse-unarchiving = S'està desarxivant…
channel-browse-unarchive-label = Desarxiva #{ $name }
channel-browse-members = { $count ->
    [one] 1 membre
   *[other] { $count } membres
}
channel-browse-results = { $count ->
    [one] 1 resultat per a «{ $query }»
   *[other] { $count } resultats per a «{ $query }»
}
channel-browse-loading = S'estan carregant els canals…
channel-browse-empty = Cap canal coincideix amb aquesta cerca.
channel-browse-more = Mostra'n més
channel-browse-filter-all = Tots els canals
channel-browse-filter-joined = Hi ets
channel-browse-filter-not-joined = No hi ets
channel-browse-filter-archived = Arxivats
channel-browse-sort = Ordena
channel-browse-sort-label = Ordena: { $sort }
channel-browse-sort-recommended = Recomanats
channel-browse-sort-name = Nom
channel-browse-sort-members = Més membres
channel-browse-within-loaded = Filtrat i ordenat dins dels canals carregats
channel-browse-filtered-empty = Cap canal carregat no coincideix amb aquest filtre.
channel-edit-title = Edita el canal
channel-edit-topic-placeholder = De què es parla ara
channel-edit-purpose-placeholder = Per a què serveix aquest canal
channel-edit-save = Desa
channel-invite-placeholder = Cerca pel nom
channel-invite-none = Ningú per afegir coincideix amb aquesta cerca.
channel-invite-submit = { $count ->
    [0] Afegeix
    [one] Afegeix 1 persona
   *[other] Afegeix { $count } persones
}
## Sidebar settings and organise mode
sidebar-settings = Paràmetres de la barra lateral
sidebar-settings-unreads = Mostra la secció Sense llegir
sidebar-settings-sort = Ordre
sidebar-settings-sort-alpha = A–Z
sidebar-settings-sort-recent = Recents
sidebar-settings-density = Densitat
sidebar-settings-density-compact = Compacta
sidebar-settings-density-cozy = Còmoda
sidebar-settings-organise = Organitza la barra lateral
sidebar-done = Fet
sidebar-organise-hint = Arrossega files i seccions per la nansa.
sidebar-new-section-placeholder = Nom de la secció nova
sidebar-new-section-hint = retorn
sidebar-section-menu-title = Secció: { $name }
sidebar-section-rename = Canvia el nom
sidebar-section-move-up = Puja
sidebar-section-move-down = Baixa
sidebar-section-delete = Suprimeix la secció

# Spoken names of the key symbols drawn as icons (screen readers).
keycap-command = Ordre
keycap-shift = Majúscules
keycap-option = Opció
keycap-control = Control
keycap-return = Intro
keycap-backspace = Esborrar
keycap-tab = Tabulador
keycap-up = Fletxa amunt
keycap-down = Fletxa avall
keycap-left = Fletxa esquerra
keycap-right = Fletxa dreta
keycap-check = Seleccionat

# Fallback for gpui-pre's missing aria_disabled: appended to a disabled
# control's name, or used alone as its description.
a11y-unavailable-suffix = , no disponible
a11y-unavailable = No disponible

# Plugin views: the host's own strings around and inside a view a plugin
# describes (link preview cards under messages, the plugin panel).
plugin-tag-label = Connector: { $name }
plugin-preview-loading = S'està carregant la previsualització
plugin-preview-failed = Aquesta previsualització no està disponible
plugin-preview-open-code = Obre al visor de codi
plugin-panel-permissions = Permisos
plugin-panel-refresh = Actualitza
plugin-panel-footer = Dibuixat per Parla a partir de l'arbre de vista del connector
plugin-panel-slow = { $plugin } tarda a respondre…
plugin-panel-cancel = Cancel·la
plugin-panel-failed = { $plugin } no ha pogut acabar: { $error }
plugin-panel-failed-unknown = { $plugin } no ho ha pogut acabar.
plugin-panel-retry = Torna-ho a provar
plugin-view-button-busy = { $label }, en curs
plugin-view-loading = S'està carregant
plugin-view-load-more = Carrega'n més
plugin-view-progress = Progrés
plugin-view-picker-unsupported = Encara no disponible
confirm-write-plugin-title-command = { $plugin } vol executar { $program }
confirm-write-subtitle-command = No s'executa res fins que ho permetis.
confirm-write-label-command = Ordre
confirm-write-as-program = Tu, mitjançant { $program } en aquest ordinador
confirm-write-exact-text = Text exacte
plugin-panel-pop-out = Obre en una finestra a part
plugin-header-more = Més accions
plugin-tree-filter-clear = Esborra el filtre
plugin-pane-resize = Canvia la mida del panell
welcome-all-set = Tot a punt
welcome-synced = { $workspace } està sincronitzat: { $channels ->
        [one] 1 canal
       *[other] { $channels } canals
    } i { $direct ->
        [one] 1 missatge directe.
       *[other] { $direct } missatges directes.
    }
welcome-pick = Tria una conversa a la barra lateral o salta a una amb el camp de cerca.

# Plugin install consent dialog (board PluginInstall)
plugin-install-title = Instal·la { $name }
plugin-install-version = Versió { $version }
plugin-install-version-by = Versió { $version } · de { $authors }
plugin-install-official = Oficial
plugin-install-verified = Suma de verificació comprovada
plugin-install-unverified = Fitxer sense verificar
plugin-install-close = Tanca
plugin-install-heading = Aquest connector podrà
plugin-install-no-code = No executa codi: només afegeix temes o icones.
plugin-install-risk-low = Baix
plugin-install-risk-medium = Mitjà
plugin-install-risk-writes = Escriu
plugin-install-sandbox-title = Mai no veu el teu testimoni de sessió.
plugin-install-sandbox = Les crides passen per Parla, que només permet el que apareix a dalt. S'executa aïllat amb un límit de memòria de { $mb } MB.
plugin-install-reuses-data = Es conserven les dades que havia desat abans.
plugin-install-cancel = Cancel·la
plugin-install-confirm = Instal·la
plugin-install-read-only = només lectura
plugin-install-manifest-note = Els permisos són el límit del mateix connector; l'amfitrió els aplica a cada crida.
plugin-install-view-source = Mostra el codi font

## Clip recorder (composer)

clip-recorder-max = màx. { $time }
clip-recorder-level = Nivell d'àudio
clip-recorder-audio = Àudio
clip-recorder-camera = Càmera
clip-recorder-screen = Pantalla
clip-recorder-kind = Grava
clip-recorder-default-device = Micròfon del sistema
clip-recorder-discard = Descarta
clip-recorder-stop = Atura
clip-recorder-send = Envia el clip
clip-recorder-close = Tanca
clip-recorder-open-settings = Obre la Configuració del Sistema
clip-recorder-error-denied = Parla no pot fer servir el micròfon. Permet-ho a Configuració del Sistema, Privacitat i seguretat, Micròfon, i torna-ho a provar.
clip-recorder-error-denied-camera = Parla no pot fer servir la càmera. Permet l'accés a la càmera a la configuració de privadesa del sistema i torna-ho a provar.
clip-recorder-error-denied-screen = Parla no pot gravar la pantalla. Permet-ho a Configuració del Sistema, Privacitat i seguretat, Gravació de pantalla i àudio del sistema, reinicia Parla i torna-ho a provar.
clip-recorder-error-device = No s'ha pogut obrir cap micròfon, càmera ni pantalla.
clip-recorder-error-write = No s'ha pogut desar el clip.
clip-recorder-error-unsupported = Gravar clips no està disponible en aquest sistema.
clip-review-title = Clip gravat
clip-review-caption = Afegeix un text…
clip-review-retake = Torna a gravar
plugin-diff-viewed = Vist
plugin-diff-hidden-lines = { $count ->
    [one] 1 línia amagada
   *[other] { $count } línies amagades
}
