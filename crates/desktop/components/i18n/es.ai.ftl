## Errores del proveedor de IA

ai-problem-not-reachable-title = No se puede conectar con { $provider }
ai-problem-not-reachable-body = Nada respondió en { $endpoint }. ¿Está { $provider } en marcha?
ai-problem-model-missing-title = El modelo { $model } no está instalado
ai-problem-model-missing-body = Instálalo y vuelve a intentarlo.
ai-problem-unauthorized-title = { $provider } rechazó la clave
ai-problem-unauthorized-body = Revisa la clave de API en los ajustes de IA.
ai-problem-timeout-title = { $provider } tardó demasiado en responder
ai-problem-timeout-body = Puede que aún esté cargando el modelo. Vuelve a intentarlo en un momento.
ai-problem-bad-response-title = { $provider } envió una respuesta que Parla no puede leer
ai-problem-bad-response-body = Comprueba que el endpoint sea la dirección de la API del servidor.
ai-problem-invalid-endpoint-title = El endpoint no es una dirección web
ai-problem-invalid-endpoint-body = Usa una dirección http:// o https://, como http://localhost:11434.
ai-problem-rate-limited-title = { $provider } pidió a Parla que vaya más despacio
ai-problem-rate-limited-body = Demasiadas solicitudes ahora mismo. Vuelve a intentarlo en un momento.
ai-problem-rate-limited-body-wait = Demasiadas solicitudes ahora mismo. Vuelve a intentarlo en { $seconds ->
    [one] { $seconds } segundo
   *[other] { $seconds } segundos
}.
ai-problem-quota-title = Se agotó tu crédito de { $provider }
ai-problem-quota-body = Añade crédito o sube el límite en tu cuenta de { $provider } y vuelve a intentarlo.
ai-problem-copy-command = Copiar comando
ai-problem-open-settings = Ajustes de IA
ai-problem-check-key = Revisar la clave de API
ai-problem-retry = Reintentar
ai-problem-other-model = Usar otro modelo
ai-problem-off-title = La IA está desactivada
ai-problem-off-body = Activa las funciones de IA en los ajustes de IA para usar Ponerse al día y Preguntar.
ai-problem-not-opted-in-title = La IA está desactivada en este espacio de trabajo
ai-problem-not-opted-in-body = Activa este espacio de trabajo en los ajustes de IA para usar aquí Ponerse al día y Preguntar.
ai-problem-no-model-title = No hay ningún modelo elegido
ai-problem-no-model-body = Elige un modelo de chat en los ajustes de IA.

## Catch-up (one workspace)
catch-up-title = Ponerse al día · { $workspace }
catch-up-subtitle = { $messages ->
    [one] 1 mensaje
   *[other] { $messages } mensajes
} en { $channels ->
    [one] 1 conversación
   *[other] { $channels } conversaciones
}
catch-up-model-local = { $model } · Local
catch-up-model-remote = { $model } · Remoto
catch-up-model-cloud = { $model } · { $company }
catch-up-regenerate = Regenerar
catch-up-mark-all-read = Marcar todo como leído
catch-up-topics = Temas principales
catch-up-topics-pending = Buscando temas…
catch-up-open-channel = Abrir canal
catch-up-mark-read = Marcar como leído
catch-up-collapse = Contraer
catch-up-expand = Expandir
catch-up-waiting = Esperando al modelo…
catch-up-writing = Resumiendo…
catch-up-nothing = Nada que resumir.
catch-up-empty = Estás al día.
catch-up-mentioned-you = Te han mencionado
catch-up-person-mentions = { $count ->
    [one] 1 mención
   *[other] { $count } menciones
} · { $conversation }
catch-up-person-direct = Mensaje directo

## Ask window

ask-title = Preguntar
ask-new = Nueva pregunta
ask-new-title = Nueva pregunta
ask-history-today = Hoy
ask-history-week = Esta semana
ask-history-note = Las preguntas solo se conservan hasta que cierras Parla. No se guarda nada.
ask-runs-locally = Se ejecuta en local
ask-runs-remote = Se ejecuta en un servidor
ask-placeholder = Pregunta sobre tus conversaciones
ask-placeholder-follow-up = Haz otra pregunta
ask-send = Preguntar
ask-stop = Detener
ask-thinking = Buscando en tus mensajes…
ask-stopped = Detenido.
ask-sources = Fuentes
ask-trace-read = Lectura
ask-trace-write = Escritura
ask-write-waiting = Esperando tu confirmación en la ventana que ha abierto Parla.
ask-trace-limit = Se alcanzó el límite de herramientas: la respuesta usa lo encontrado hasta ahora.
ask-empty-title = Pregunta sobre tus conversaciones
ask-empty-body = Las respuestas salen de tus mensajes, con enlaces a los que usan.
ask-writes-note = Preguntar nunca envía, reacciona ni cambia tu estado sin tu confirmación. Las escrituras siguen tus ajustes de MCP y aparecen en Actividad de agentes.
## Catch-up (all workspaces)
catch-up-all-title = Ponerse al día
catch-up-all-subtitle = Todos los espacios de trabajo · { $period }
catch-up-all-since-today = desde medianoche
catch-up-all-since-day = las últimas 24 horas
catch-up-all-since-week = los últimos 7 días
catch-up-all-period = Periodo
catch-up-all-period-today = Hoy
catch-up-all-period-day = 24 h
catch-up-all-period-week = Semana
catch-up-all-away = Mientras no estabas
catch-up-all-totals = { $messages ->
    [one] 1 mensaje
   *[other] { $messages } mensajes
} · { $channels ->
    [one] 1 conversación
   *[other] { $channels } conversaciones
} · { $threads ->
    [one] 1 hilo
   *[other] { $threads } hilos
}
catch-up-all-chip-reply = @{ $count } por responder
catch-up-all-chip-decision = Decisión tomada
catch-up-all-chip-quiet = Tranquilo · { $count ->
    [one] 1 mensaje
   *[other] { $count } mensajes
}
catch-up-all-nothing = Nada nuevo en este periodo.
catch-up-all-needs-reply = Necesita tu respuesta
catch-up-all-action-items = Tus tareas
catch-up-all-actions-pending = Buscando tareas…
catch-up-all-threads = Hilos que sigues
catch-up-all-thread-replies = { $count ->
    [one] 1 respuesta nueva
   *[other] { $count } respuestas nuevas
} · { $workspace }

# Search index progress card (Ask, while semantic search indexes)
index-card-title = Indexando tus espacios de trabajo
index-card-body-local = Las respuestas pueden estar incompletas hasta que termine la indexación. Se ejecuta en local con { $model }.
index-card-body-cloud = Las respuestas pueden estar incompletas hasta que termine la indexación. El texto de los mensajes va a { $company } para indexarlo con { $model }.
index-done = { $count ->
    [one] Hecho · 1 mensaje
   *[other] Hecho · { $count } mensajes
}
index-percent = { $percent } %
index-waiting = En espera
index-paused = En pausa · { $percent } %
index-failed = Error: el modelo de embeddings no respondió
index-pause = Pausar
index-resume = Reanudar
index-ask-anyway = Preguntar igualmente
