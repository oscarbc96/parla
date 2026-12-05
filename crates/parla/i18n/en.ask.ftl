## Ask window

ask-model-label = { $model } · { $provider }
ask-source-label = { $place } · { $time }
ask-trace-summary = { $count ->
    [one] Used 1 tool · { $seconds } s
   *[other] Used { $count } tools · { $seconds } s
}
ask-trace-running = { $count ->
    [one] Using 1 tool…
   *[other] Using { $count } tools…
}
ask-trace-size = { $size } KB
ask-trace-failed = Failed
ask-trace-waiting = Waiting for you
ask-trace-confirmed = Confirmed
ask-trace-denied = Denied
