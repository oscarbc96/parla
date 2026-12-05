## Ask window

ask-model-label = { $model } · { $provider }
ask-source-label = { $place } · { $time }
ask-trace-summary = { $count ->
    [one] Se usó 1 herramienta · { $seconds } s
   *[other] Se usaron { $count } herramientas · { $seconds } s
}
ask-trace-running = { $count ->
    [one] Usando 1 herramienta…
   *[other] Usando { $count } herramientas…
}
ask-trace-size = { $size } KB
ask-trace-failed = Error
ask-trace-waiting = Esperando tu respuesta
ask-trace-confirmed = Confirmado
ask-trace-denied = Denegado
