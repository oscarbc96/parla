## AI provider errors

ai-problem-not-reachable-title = { $provider } is not reachable
ai-problem-not-reachable-body = Nothing answered at { $endpoint }. Is { $provider } running?
ai-problem-model-missing-title = Model { $model } is not installed
ai-problem-model-missing-body = Install it, then try again.
ai-problem-unauthorized-title = { $provider } refused the key
ai-problem-unauthorized-body = Check the API key in AI settings.
ai-problem-timeout-title = { $provider } took too long to answer
ai-problem-timeout-body = It may still be loading the model. Try again in a moment.
ai-problem-bad-response-title = { $provider } sent an answer Parla cannot read
ai-problem-bad-response-body = Check that the endpoint is the server's API address.
ai-problem-invalid-endpoint-title = The endpoint is not a web address
ai-problem-invalid-endpoint-body = Use an http:// or https:// address, such as http://localhost:11434.
ai-problem-rate-limited-title = { $provider } asked Parla to slow down
ai-problem-rate-limited-body = Too many requests right now. Try again in a moment.
ai-problem-rate-limited-body-wait = Too many requests right now. Try again in { $seconds ->
    [one] { $seconds } second
   *[other] { $seconds } seconds
}.
ai-problem-quota-title = Your { $provider } credit is used up
ai-problem-quota-body = Add credit or raise the limit in your { $provider } account, then try again.
ai-problem-copy-command = Copy command
ai-problem-open-settings = AI settings
ai-problem-check-key = Check API key
ai-problem-retry = Retry
ai-problem-other-model = Use another model
ai-problem-off-title = AI is off
ai-problem-off-body = Turn on AI features in AI settings to use catch-up and Ask.
ai-problem-not-opted-in-title = AI is off for this workspace
ai-problem-not-opted-in-body = Opt the workspace in under AI settings to use catch-up and Ask here.
ai-problem-no-model-title = No model chosen
ai-problem-no-model-body = Choose a chat model in AI settings.

## Catch-up (one workspace)
catch-up-title = Catch-up · { $workspace }
catch-up-subtitle = { $messages ->
    [one] 1 message
   *[other] { $messages } messages
} in { $channels ->
    [one] 1 conversation
   *[other] { $channels } conversations
}
catch-up-model-local = { $model } · Local
catch-up-model-remote = { $model } · Remote
catch-up-model-cloud = { $model } · { $company }
catch-up-regenerate = Regenerate
catch-up-mark-all-read = Mark all read
catch-up-topics = Top topics
catch-up-topics-pending = Finding topics…
catch-up-open-channel = Open channel
catch-up-mark-read = Mark read
catch-up-collapse = Collapse
catch-up-expand = Expand
catch-up-waiting = Waiting for the model…
catch-up-writing = Summarising…
catch-up-nothing = Nothing to summarise.
catch-up-empty = You are all caught up.
catch-up-mentioned-you = Mentioned you
catch-up-person-mentions = { $count ->
    [one] 1 mention
   *[other] { $count } mentions
} · { $conversation }
catch-up-person-direct = Direct message

## Ask window

ask-title = Ask
ask-new = New question
ask-new-title = New question
ask-history-today = Today
ask-history-week = This week
ask-history-note = Questions are kept only until Parla quits. Nothing is saved.
ask-runs-locally = Runs locally
ask-runs-remote = Runs on a server
ask-placeholder = Ask about your conversations
ask-placeholder-follow-up = Ask a follow-up
ask-send = Ask
ask-stop = Stop
ask-thinking = Looking through your messages…
ask-stopped = Stopped.
ask-sources = Sources
ask-trace-read = Read
ask-trace-write = Write
ask-write-waiting = Waiting for your confirmation in the window Parla opened.
ask-trace-limit = Tool limit reached: the answer uses what was found so far.
ask-empty-title = Ask about your conversations
ask-empty-body = Answers come from your messages, with links to the ones they use.
ask-writes-note = Ask never sends, reacts or sets your status without your confirmation. Writes follow your MCP settings and appear in Agent activity.
## Catch-up (all workspaces)
catch-up-all-title = Catch-up
catch-up-all-subtitle = All workspaces · { $period }
catch-up-all-since-today = since midnight
catch-up-all-since-day = the last 24 hours
catch-up-all-since-week = the last 7 days
catch-up-all-period = Period
catch-up-all-period-today = Today
catch-up-all-period-day = 24h
catch-up-all-period-week = Week
catch-up-all-away = While you were away
catch-up-all-totals = { $messages ->
    [one] 1 message
   *[other] { $messages } messages
} · { $channels ->
    [one] 1 conversation
   *[other] { $channels } conversations
} · { $threads ->
    [one] 1 thread
   *[other] { $threads } threads
}
catch-up-all-chip-reply = @{ $count } to reply
catch-up-all-chip-decision = Decision made
catch-up-all-chip-quiet = Quiet · { $count ->
    [one] 1 message
   *[other] { $count } messages
}
catch-up-all-nothing = Nothing new in this period.
catch-up-all-needs-reply = Needs your reply
catch-up-all-action-items = Your action items
catch-up-all-actions-pending = Finding action items…
catch-up-all-threads = Threads you follow
catch-up-all-thread-replies = { $count ->
    [one] 1 new reply
   *[other] { $count } new replies
} · { $workspace }

# Search index progress card (Ask, while semantic search indexes)
index-card-title = Indexing your workspaces
index-card-body-local = Answers may be incomplete until indexing finishes. Runs locally with { $model }.
index-card-body-cloud = Answers may be incomplete until indexing finishes. Message text goes to { $company } to be indexed with { $model }.
index-done = { $count ->
    [one] Done · 1 message
   *[other] Done · { $count } messages
}
index-percent = { $percent }%
index-waiting = Waiting
index-paused = Paused · { $percent }%
index-failed = Failed: the embeddings model did not answer
index-pause = Pause
index-resume = Resume
index-ask-anyway = Ask anyway
