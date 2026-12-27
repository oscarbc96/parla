## Errors del proveïdor d'IA

ai-problem-not-reachable-title = No es pot connectar amb { $provider }
ai-problem-not-reachable-body = No ha respost res a { $endpoint }. { $provider } està en marxa?
ai-problem-model-missing-title = El model { $model } no està instal·lat
ai-problem-model-missing-body = Instal·la'l i torna-ho a provar.
ai-problem-unauthorized-title = { $provider } ha rebutjat la clau
ai-problem-unauthorized-body = Revisa la clau d'API als paràmetres d'IA.
ai-problem-timeout-title = { $provider } ha trigat massa a respondre
ai-problem-timeout-body = Potser encara està carregant el model. Torna-ho a provar d'aquí a un moment.
ai-problem-bad-response-title = { $provider } ha enviat una resposta que Parla no pot llegir
ai-problem-bad-response-body = Comprova que l'endpoint sigui l'adreça de l'API del servidor.
ai-problem-invalid-endpoint-title = L'endpoint no és una adreça web
ai-problem-invalid-endpoint-body = Fes servir una adreça http:// o https://, com ara http://localhost:11434.
ai-problem-rate-limited-title = { $provider } ha demanat a Parla que vagi més a poc a poc
ai-problem-rate-limited-body = Massa sol·licituds ara mateix. Torna-ho a provar d'aquí a un moment.
ai-problem-rate-limited-body-wait = Massa sol·licituds ara mateix. Torna-ho a provar d'aquí a { $seconds ->
    [one] { $seconds } segon
   *[other] { $seconds } segons
}.
ai-problem-quota-title = S'ha esgotat el teu crèdit de { $provider }
ai-problem-quota-body = Afegeix crèdit o augmenta el límit al teu compte de { $provider } i torna-ho a provar.
ai-problem-copy-command = Copia l'ordre
ai-problem-open-settings = Paràmetres d'IA
ai-problem-check-key = Revisa la clau d'API
ai-problem-retry = Torna-ho a provar
ai-problem-other-model = Fes servir un altre model
ai-problem-off-title = La IA està desactivada
ai-problem-off-body = Activa les funcions d'IA als paràmetres d'IA per fer servir Posar-se al dia i Preguntar.
ai-problem-not-opted-in-title = La IA està desactivada en aquest espai de treball
ai-problem-not-opted-in-body = Activa aquest espai de treball als paràmetres d'IA per fer servir aquí Posar-se al dia i Preguntar.
ai-problem-no-model-title = No hi ha cap model triat
ai-problem-no-model-body = Tria un model de xat als paràmetres d'IA.

## Catch-up (one workspace)
catch-up-title = Posar-se al dia · { $workspace }
catch-up-subtitle = { $messages ->
    [one] 1 missatge
   *[other] { $messages } missatges
} en { $channels ->
    [one] 1 conversa
   *[other] { $channels } converses
}
catch-up-model-local = { $model } · Local
catch-up-model-remote = { $model } · Remot
catch-up-model-cloud = { $model } · { $company }
catch-up-regenerate = Regenera
catch-up-mark-all-read = Marca-ho tot com a llegit
catch-up-topics = Temes principals
catch-up-topics-pending = Cercant temes…
catch-up-open-channel = Obre el canal
catch-up-mark-read = Marca com a llegit
catch-up-collapse = Redueix
catch-up-expand = Amplia
catch-up-waiting = Esperant el model…
catch-up-writing = Resumint…
catch-up-nothing = No hi ha res a resumir.
catch-up-empty = Ja estàs al dia.
catch-up-mentioned-you = T'han mencionat
catch-up-person-mentions = { $count ->
    [one] 1 menció
   *[other] { $count } mencions
} · { $conversation }
catch-up-person-direct = Missatge directe

## Ask window

ask-title = Preguntar
ask-new = Pregunta nova
ask-new-title = Pregunta nova
ask-history-today = Avui
ask-history-week = Aquesta setmana
ask-history-note = Les preguntes només es conserven fins que tanques Parla. No es desa res.
ask-runs-locally = S'executa en local
ask-runs-remote = S'executa en un servidor
ask-placeholder = Pregunta sobre les teves converses
ask-placeholder-follow-up = Fes una altra pregunta
ask-send = Pregunta
ask-stop = Atura
ask-thinking = S'està cercant als teus missatges…
ask-stopped = Aturat.
ask-sources = Fonts
ask-trace-read = Lectura
ask-trace-write = Escriptura
ask-write-waiting = S'espera la teva confirmació a la finestra que ha obert Parla.
ask-trace-limit = S'ha arribat al límit d'eines: la resposta fa servir el que s'ha trobat fins ara.
ask-empty-title = Pregunta sobre les teves converses
ask-empty-body = Les respostes surten dels teus missatges, amb enllaços als que fan servir.
ask-writes-note = Preguntar mai no envia, reacciona ni canvia el teu estat sense la teva confirmació. Les escriptures segueixen els teus paràmetres de MCP i apareixen a Activitat d'agents.
## Catch-up (all workspaces)
catch-up-all-title = Posa't al dia
catch-up-all-subtitle = Tots els espais de treball · { $period }
catch-up-all-since-today = des de mitjanit
catch-up-all-since-day = les últimes 24 hores
catch-up-all-since-week = els últims 7 dies
catch-up-all-period = Període
catch-up-all-period-today = Avui
catch-up-all-period-day = 24 h
catch-up-all-period-week = Setmana
catch-up-all-away = Mentre no hi eres
catch-up-all-totals = { $messages ->
    [one] 1 missatge
   *[other] { $messages } missatges
} · { $channels ->
    [one] 1 conversa
   *[other] { $channels } converses
} · { $threads ->
    [one] 1 fil
   *[other] { $threads } fils
}
catch-up-all-chip-reply = @{ $count } per respondre
catch-up-all-chip-decision = Decisió presa
catch-up-all-chip-quiet = Tranquil · { $count ->
    [one] 1 missatge
   *[other] { $count } missatges
}
catch-up-all-nothing = Res de nou en aquest període.
catch-up-all-needs-reply = Necessita la teva resposta
catch-up-all-action-items = Les teves tasques
catch-up-all-actions-pending = Buscant tasques…
catch-up-all-threads = Fils que segueixes
catch-up-all-thread-replies = { $count ->
    [one] 1 resposta nova
   *[other] { $count } respostes noves
} · { $workspace }

# Search index progress card (Ask, while semantic search indexes)
index-card-title = S'estan indexant els teus espais de treball
index-card-body-local = Les respostes poden ser incompletes fins que acabi la indexació. S'executa en local amb { $model }.
index-card-body-cloud = Les respostes poden ser incompletes fins que acabi la indexació. El text dels missatges va a { $company } per indexar-lo amb { $model }.
index-done = { $count ->
    [one] Fet · 1 missatge
   *[other] Fet · { $count } missatges
}
index-percent = { $percent } %
index-waiting = En espera
index-paused = En pausa · { $percent } %
index-failed = Error: el model d'embeddings no ha respost
index-pause = Pausa
index-resume = Reprèn
index-ask-anyway = Pregunta igualment
