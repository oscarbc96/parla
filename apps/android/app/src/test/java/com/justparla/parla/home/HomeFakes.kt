package com.justparla.parla.home

import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.ComposerRequest
import com.justparla.parla.core.MessageOutcome
import com.justparla.parla.core.ProfileRequest
import com.justparla.parla.core.ProfileView
import com.justparla.parla.core.ComposerState
import com.justparla.parla.core.ComposerView
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SendOutcome
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ConversationHeader
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.ThreadRequest
import com.justparla.parla.core.ThreadView
import com.justparla.parla.core.SidebarKind
import com.justparla.parla.core.SidebarLevel
import com.justparla.parla.core.SidebarRequest
import com.justparla.parla.core.SidebarRowView
import com.justparla.parla.core.SidebarSectionKey
import com.justparla.parla.core.SidebarSectionView
import com.justparla.parla.core.SidebarStatus
import com.justparla.parla.core.SidebarView
import com.justparla.parla.core.TapAction
import com.justparla.parla.core.TimelineRequest
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus

internal fun entry(key: String, status: WorkspaceStatus = WorkspaceStatus.READY) =
    WorkspaceEntry(key, key.substringBefore('/'), "Name $key", null, "N", status)

internal fun row(id: String, section: String = "channels", withStatus: Boolean = false) = SidebarRowView(
    key = "$section/$id", id = id, label = id, kind = SidebarKind.CHANNEL, unread = false,
    mentions = 0, muted = false, level = SidebarLevel.DEFAULT, presence = null, members = 0,
    liveCall = null, external = false, peer = null,
    status = if (withStatus) SidebarStatus("x", null, "x") else null,
    accessibilityLabel = id,
)

/** [nextExpiry] is the core's answer: unix seconds the earliest status ends at, none by default. */
internal fun sidebar(
    vararg rows: SidebarRowView,
    nextExpiry: Long? = null,
) = SidebarView(
    listOf(SidebarSectionView(SidebarSectionKey.Channels, "Channels", false, true, rows.toList(), null)),
    nextExpiry,
)

internal class FakeSession(val key: String = "demo/1") : SessionInterface, AutoCloseable {
    var closes = 0
    var ends = 0
    var pauses = 0
    var resumes = 0
    var retries = 0
    val pulls = mutableListOf<SidebarRequest>()
    val selects = mutableListOf<Pair<SidebarRequest, String>>()
    var view: SidebarView = sidebar(row("C1"))
    var selectResult: ((SidebarRequest, String) -> SidebarRequest) = { r, id -> r.copy(selected = id) }
    override fun key() = key
    override fun firstSync(): FirstSyncView = error("unused")
    override fun retry() { retries++ }
    override fun pause() { pauses++ }
    override fun resume() { resumes++ }
    override fun end() { ends++ }
    val watched = mutableListOf<List<String>>()
    override fun watchVisible(conversationIds: List<String>) { watched += conversationIds }
    val opens = mutableListOf<String>()
    val focuses = mutableListOf<Pair<String, Boolean>>()
    var blurs = 0
    val olders = mutableListOf<String>()
    val historyRetries = mutableListOf<String>()
    val timelineRequests = mutableListOf<TimelineRequest>()
    var timelineView: TimelineView? = null
    /** Open, focus and blur in the order the bridge got them. */
    val events = mutableListOf<String>()
    var failTimeline = false
    override fun open(conversation: String) { opens += conversation; events += "open:$conversation" }
    override fun focus(conversation: String, atBottom: Boolean) { focuses += conversation to atBottom; events += "focus:$conversation:$atBottom" }
    override fun blur() { blurs++; events += "blur" }
    val focusedMessages = mutableListOf<Pair<String, String>>()
    override fun focusMessage(conversation: String, ts: String) { focusedMessages += conversation to ts; events += "focusMessage:$conversation:$ts" }
    /** The thread calls as (conversation, root, reply or at-bottom). */
    val openedThreads = mutableListOf<Triple<String, String, String?>>()
    val closedThreads = mutableListOf<Pair<String, String>>()
    val threadFocuses = mutableListOf<Triple<String, String, Boolean>>()
    val threadRetries = mutableListOf<Pair<String, String>>()
    val threadRequests = mutableListOf<ThreadRequest>()
    var failThread = false
    var threadView: ThreadView? = null
    override fun openThread(conversation: String, root: String, reply: String?) { openedThreads += Triple(conversation, root, reply); events += "openThread:$conversation:$root:$reply" }
    override fun closeThread(conversation: String, root: String) { closedThreads += conversation to root; events += "closeThread:$conversation:$root" }
    override fun focusThread(conversation: String, root: String, atBottom: Boolean) { threadFocuses += Triple(conversation, root, atBottom); events += "focusThread:$conversation:$root:$atBottom" }
    override fun retryThread(conversation: String, root: String) { threadRetries += conversation to root }
    val openedProfiles = mutableListOf<String>()
    val closedProfiles = mutableListOf<String>()
    val profileRetries = mutableListOf<String>()
    val messaged = mutableListOf<String>()
    var messageOutcome: MessageOutcome = MessageOutcome.Pending
    var profileView: ProfileView? = null
    val profileRequests = mutableListOf<ProfileRequest>()
    override fun openProfile(user: String) { openedProfiles += user }
    override fun closeProfile(user: String) { closedProfiles += user }
    override fun retryProfile(user: String) { profileRetries += user }
    override fun profile(request: ProfileRequest): ProfileView { profileRequests += request; return profileView ?: error("no profile view set") }
    var failMessage = false
    override fun messagePerson(user: String): MessageOutcome { messaged += user; if (failMessage) throw ParlaException.Io("down"); return messageOutcome }
    override fun thread(request: ThreadRequest): ThreadView {
        threadRequests += request
        if (failThread) throw ParlaException.Io("down")
        return threadView ?: ThreadView(null, TopEdgeView.None, emptyList(), null, "Thread", null, true)
    }
    override fun loadOlder(conversation: String) { olders += conversation }
    override fun retryHistory(conversation: String) { historyRetries += conversation }
    val composerRequests = mutableListOf<ComposerRequest>()
    val drafts = mutableListOf<Pair<ComposerRequest, String>>()
    val leftComposers = mutableListOf<ComposerRequest>()
    val sends = mutableListOf<Triple<ComposerRequest, String, Boolean>>()
    val retriedSends = mutableListOf<String>()
    val discardedSends = mutableListOf<String>()
    var composerView = ComposerView("", "Write a message", false, null)
    var sendOutcome: SendOutcome = SendOutcome.Sent("c1")
    var sendThrows = false
    override fun composer(request: ComposerRequest): ComposerView { composerRequests += request; return composerView }
    override fun setDraft(request: ComposerRequest, text: String): ComposerState {
        drafts += request to text
        return ComposerState(text.isNotBlank())
    }
    override fun leaveComposer(request: ComposerRequest) { leftComposers += request }
    override fun send(request: ComposerRequest, text: String, broadcast: Boolean): SendOutcome {
        sends += Triple(request, text, broadcast)
        if (sendThrows) throw IllegalStateException("send failed")
        return sendOutcome
    }
    override fun retrySend(clientId: String) { retriedSends += clientId }
    override fun discardSend(clientId: String) { discardedSends += clientId }
    override fun header(conversation: String): ConversationHeader? = null
    override fun timeline(request: TimelineRequest): TimelineView {
        timelineRequests += request
        if (failTimeline) throw ParlaException.Io("down")
        return timelineView ?: TimelineView(request.conversation, TopEdgeView.None, emptyList(), true, null, null)
    }
    override fun close() { closes++ }
    var failSidebar = false
    override fun sidebar(request: SidebarRequest): SidebarView { pulls += request; if (failSidebar) throw ParlaException.Io("down"); return view }
    override fun nextUnread(request: SidebarRequest): String? = error("unused")
    override fun prevUnread(request: SidebarRequest): String? = error("unused")
    override fun adjacentConversation(request: SidebarRequest, forward: Boolean): String? = error("unused")
    override fun select(request: SidebarRequest, id: String): SidebarRequest {
        selects += request to id
        return selectResult(request, id)
    }
}

internal class FakePort(var entries: List<WorkspaceEntry> = emptyList()) : HomePort {
    val sessions = mutableMapOf<String, FakeSession>()
    val opened = mutableListOf<String>()
    var listener: SessionListener? = null
    var failOpen = false
    var failList = false
    /** What the core's `launchKey` answers (null: no saved workspace); the first entry until a test sets it. */
    var launch: String? = null
        set(value) { field = value; launchSet = true }
        get() = if (launchSet) field else entries.firstOrNull()?.key
    private var launchSet = false
    var failLaunch = false
    var launchCalls = 0
    /** Runs inside `open`, before it returns: callbacks that beat the bind. */
    var duringOpen: ((SessionListener) -> Unit)? = null
    var affected: (List<ChangeKind>) -> Boolean = { k -> k.any { it == ChangeKind.Sidebar || it == ChangeKind.Conversations } }
    override fun list(): List<WorkspaceEntry> {
        if (failList) throw ParlaException.Io("down")
        return entries
    }
    /** What the core keeps: it wins over [launch] while saved. */
    var preferred: String? = null
    override fun chose(key: String) {
        if (preferred != key) preferred = null
    }

    override fun prefer(key: String) { preferred = key }
    override fun launchKey(): String? {
        launchCalls++
        if (failLaunch) throw ParlaException.Io("down")
        return preferred?.takeIf { key -> entries.any { it.key == key } } ?: launch
    }
    override fun open(key: String, listener: SessionListener): SessionInterface {
        if (failOpen) throw ParlaException.Io("down")
        opened += key
        this.listener = listener
        val session = sessions.getOrPut(key) { FakeSession(key) }
        duringOpen?.invoke(listener)
        return session
    }
    override fun errorText(error: Exception) = "failed"
    override fun entry(key: String): WorkspaceEntry? = entries.firstOrNull { it.key == key }
    val taps = mutableListOf<Pair<String, RunTarget>>()
    var tapResult: (RunTarget) -> TapAction = { TapAction.None }
    override fun tap(key: String, target: RunTarget): TapAction { taps += key to target; return tapResult(target) }
    override fun threadAffected(kinds: List<ChangeKind>, conversation: String, root: String) =
        kinds.any { (it is ChangeKind.Thread && it.conversation == conversation && it.root == root) || it == ChangeKind.Members }
    override fun profileAffected(kinds: List<ChangeKind>, user: String) =
        kinds.any {
            (it is ChangeKind.Profile && it.user == user) ||
                it == ChangeKind.Members || it == ChangeKind.Presence || it == ChangeKind.Conversations
        }
    override fun sidebarAffected(kinds: List<ChangeKind>) = affected(kinds)
    override fun timelineAffected(kinds: List<ChangeKind>, conversation: String) =
        kinds.any { (it is ChangeKind.Timeline && it.conversation == conversation) || it == ChangeKind.Members }
}

internal class FakeScheduler : Scheduler {
    class Task(val delayMillis: Long, val run: Runnable) { var cancelled = false; var fired = false }
    val tasks = mutableListOf<Task>()
    val live get() = tasks.filter { !it.cancelled && !it.fired }
    override fun schedule(delayMillis: Long, task: Runnable): () -> Unit {
        val t = Task(delayMillis, task)
        tasks += t
        return { t.cancelled = true }
    }
    fun fire() { val t = live.single(); t.fired = true; t.run.run() }
}

/** Work waits until the test runs it, in order: a real bridge thread or main looper. */
internal class QueueExecutor : java.util.concurrent.Executor {
    val queue = ArrayDeque<Runnable>()
    var rejecting = false
    override fun execute(command: Runnable) {
        if (rejecting) throw java.util.concurrent.RejectedExecutionException("shut down")
        queue.addLast(command)
    }
    fun runAll() { while (queue.isNotEmpty()) queue.removeFirst().run() }
}
