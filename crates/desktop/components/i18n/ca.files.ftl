## Fitxers i pujades
file-deleted = Fitxer eliminat
file-click-to-show = Fes clic per mostrar
file-saved = { $name } desat
file-show-in-folder = Mostra a la carpeta
file-download = Baixa
file-play-inline = Reprodueix aquí
file-attachments =
    { $count ->
        [one] 1 adjunt
       *[other] { $count } adjunts
    }
file-attachments-hide = Amaga els adjunts
file-attachments-show = Mostra els adjunts
file-download-all = Baixa-ho tot
file-scroll-previous = Mostra els adjunts anteriors
file-scroll-next = Mostra els adjunts següents
toast-dismiss = Tanca la notificació
toast-link-copied = Enllaç copiat
toast-email-copied = Adreça de correu copiada
toast-text-copied = Text copiat
size-bytes = { $value } B
size-kb = { NUMBER($value, minimumFractionDigits: 1) } KB
size-mb = { NUMBER($value, minimumFractionDigits: 1) } MB
size-gb = { NUMBER($value, minimumFractionDigits: 1) } GB
upload-not-a-file = { $name } no és un fitxer
upload-too-large = { $name } supera 1 GB i no s'ha pujat
upload-unreadable = No es pot llegir { $name }: { $error }

## Clips
clip-play = Reprodueix
clip-downloading = Baixant...
clip-opening = Obrint...
clip-pause = Pausa
clip-resume = Reprèn
clip-open-in-browser = Obre al navegador
clip-error-no-source = No hi ha cap font reproduïble.
clip-error-download = Ha fallat la baixada: { $detail }
clip-error-unsupported = La reproducció encara no és compatible amb aquest sistema.
clip-error-file-missing = Falta el fitxer.
clip-error-path = No es pot obrir la ruta del fitxer.
clip-error-thread = El reproductor s'ha d'obrir al fil principal.
clip-error-no-item = El fitxer no conté res reproduïble.
clip-error-decoder = Ha fallat el descodificador.
clip-error-decoder-detail = Ha fallat el descodificador: { $detail }
clip-mute = Silencia
clip-unmute = Activa el so
clip-captions = Subtítols
clip-captions-chip = CC
clip-speed-label = Velocitat de reproducció, { $speed }
clip-speed-value = { $fraction ->
    [whole] { $whole }x
   *[other] { $whole },{ $fraction }x
}
clip-seek-value = { $position } de { $total }
clip-volume-value = { $percent } %
clip-captions-error = No s'han pogut carregar els subtítols.
clip-transcript = Transcripció
clip-seek = Posició
clip-volume = Volum
clip-open-in-viewer = Obre al visor
clip-full-screen = Pantalla completa
clip-exit-full-screen = Surt de la pantalla completa

## Text enriquit
rich-open-in = Obre a { $provider }
rich-actions-disabled = Els controls interactius de l'aplicació s'obren al navegador
rich-unsupported = Bloc no compatible
rich-unsupported-text = Bloc no compatible: { $text }
rich-image = [imatge]
rich-image-alt = [imatge: { $alt }]

## Inici de sessió
sign-in-back = Enrere
sign-in-pick = Tria un espai de treball
sign-in-wordmark = Parla
sign-in-independent = Parla és independent i no està afiliat a cap servei de xat.
sign-in-consent = Ho entenc i ho accepto
sign-in-private = Finestra privada
sign-in-browser-note = Aquesta és la pàgina d'inici de sessió del teu espai de treball, mostrada en una vista web aïllada que es destrueix després.
sign-in-keychain = Només es desa al teu clauer
sign-in-other-host = Has escrit { $typed }. La pàgina d'inici de sessió d'aquest servidor és en un altre amfitrió:
sign-in-other-host-label = Has escrit { $typed }. La pàgina d'inici de sessió d'aquest servidor és en un altre amfitrió: { $host }
sign-in-other-host-hint = Continua només si confies en aquest amfitrió. Fins aleshores no s'obre res.
sign-in-other-host-continue = Continua
sign-in-manual-title = Enganxa la teva sessió
sign-in-show-secret = Mostra
sign-in-hide-secret = Amaga
sign-in-paste-secret = Enganxa
sign-in-where = On trobar-los
sign-in-aside-title = Inicia la sessió com sempre
sign-in-aside-body = Fes servir la pàgina de la dreta igual que el navegador. Quan arribis al teu espai de treball, la Parla recollirà la sessió i tancarà aquesta finestra.
sign-in-aside-step-address = Adreça de l'espai de treball
sign-in-aside-step-signin = Inicia la sessió a la pàgina
sign-in-aside-step-signin-detail = El correu, l'SSO o l'enllaç màgic funcionen
sign-in-aside-step-pick = Tria espais de treball
sign-in-aside-keeps = Què desa la Parla
sign-in-aside-keeps-session = Token de sessió i galeta
sign-in-aside-keeps-list = La teva llista d'espais de treball
sign-in-aside-keeps-password = La teva contrasenya, mai
sign-in-aside-info = La contrasenya es queda dins d'aquesta pàgina. Les credencials van directament al clauer del sistema, mai a un servidor nostre.
sign-in-aside-manual = Entra manualment
file-list = Llista
list-loading = Carregant la llista
list-load-error-title = No s'ha pogut carregar la llista
list-load-error-hint = Comprova la connexió i torna-ho a provar.
list-untitled = Llista sense títol
list-open-browser = Obre al navegador
list-viewer-title = Llista
list-too-large-title = Aquesta llista és massa gran per mostrar-la aquí
list-too-large-hint = Fes servir l'aplicació del propi servei per veure-la.
list-filter-placeholder = Filtra les files
list-rows =
    { $count ->
        [one] 1 fila
       *[other] { $count } files
    }
list-rows-filtered = { $shown } de { $total }
list-truncated = Només es mostren les primeres { $count } files
list-no-match-title = Cap fila coincideix
list-no-match-hint = Prova amb un altre filtre.
list-no-rows-title = Aquesta llista no té files
list-sort-none = sense ordenar
list-sort-asc = ordre ascendent
list-sort-desc = ordre descendent
list-column-label = { $column }, { $state }
list-check-on = Marcat
list-check-off = Sense marcar
list-link-open = Obre { $url }
list-date-today = Avui
list-date-tomorrow = Demà
list-date-yesterday = Ahir
list-date-overdue = Vençuda: { $date }
list-in-channel = a #{ $channel }
file-canvas = Canvas
app-form-submit = Envia
app-form-cancel = Cancel·la
app-form-choose = Tria
app-form-required = Obligatori
app-form-text-placeholder = Escriu la teva resposta
app-form-email-placeholder = nom@example.com
app-form-link-placeholder = https://example.com
app-form-number-placeholder = Escriu un número
app-form-time-placeholder = HH:MM
app-form-missing = Omple aquest camp.
app-form-time-invalid = Escriu l’hora com a HH:MM.
app-form-unsupported = Parla no pot mostrar aquest camp.
app-form-blocked = Aquest formulari té un camp obligatori que Parla no pot mostrar. Omple’l a l’aplicació pròpia del servei.
app-form-remove = Treu { $item }
app-date-previous-month = Mes anterior
app-date-next-month = Mes següent
app-control-more = Més accions
app-control-confirm-title = N’esteu segur?
app-control-confirm-ok = D’acord

## Files page
sidebar-files = Fitxers
files-page-title = Fitxers
files-page-close = Tanca els fitxers
files-filter-type-label = Filtra per tipus: { $kind }
files-filter-person-label = Filtra per persona: { $person }
files-type-all = Tots els tipus
files-type-image = Imatges
files-type-video = Vídeos
files-type-audio = Àudio
files-type-pdf = PDF
files-type-snippet = Fragments
files-type-other = Altres
files-person-anyone = Qualsevol
files-person-me = Tu
files-person-search = Cerca persones
files-person-search-label = Cerca persones per filtrar-hi els fitxers
files-workspace-empty-title = Cap fitxer coincideix
files-workspace-empty-hint = Prova un altre tipus o una altra persona.
files-workspace-none-title = Encara no hi ha fitxers
files-workspace-none-hint = Els fitxers compartits en aquest espai de treball apareixen aquí.
files-load-older = Cerca més enrere
