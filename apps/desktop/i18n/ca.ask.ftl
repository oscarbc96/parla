## Ask window

ask-model-label = { $model } · { $provider }
ask-source-label = { $place } · { $time }
ask-trace-summary = { $count ->
    [one] S'ha fet servir 1 eina · { $seconds } s
   *[other] S'han fet servir { $count } eines · { $seconds } s
}
ask-trace-running = { $count ->
    [one] S'està fent servir 1 eina…
   *[other] S'estan fent servir { $count } eines…
}
ask-trace-size = { $size } KB
ask-trace-failed = Error
ask-trace-waiting = Esperant la teva resposta
ask-trace-confirmed = Confirmat
ask-trace-denied = Denegat
