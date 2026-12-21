package dev.oxi.android

import android.app.Application
import android.content.Context
import android.net.Uri
import androidx.core.content.FileProvider
import androidx.lifecycle.SavedStateHandle
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** The chat on screen. `id == null` until the first prompt of a new chat comes back. */
data class OpenChat(
    val root: String,
    val id: String?,
    val title: String,
    val config: ChatConfig?,
    val messages: List<Message> = emptyList(),
    val running: Boolean = false,
    val queued: Int = 0,
    val approval: Approval? = null,
    val status: String? = null,
    val error: String? = null,
    val loading: Boolean = false,
    val sending: Boolean = false,
    /** Picked in the composer for the next prompt, and how many are still being read. */
    val attachments: List<PendingAttachment> = emptyList(),
    val attaching: Int = 0,
    /** Evidence mode for the next prompt. */
    val evidence: Boolean = false,
    /** Plan mode for the next prompt: the agent proposes before it changes anything. */
    val plan: Boolean = false,
    /** Tokens of the agent's context window in use, and its size. */
    val context: Pair<Long, Long>? = null,
    /** Bumped when the draft was changed from outside the composer (a share, a failed send). */
    val draftSeed: Int = 0,
    /** Link to the preceding Assistant chapter after rotation (UI-only continuity). */
    val previousChapter: ChapterLink? = null,
    /** Earlier Assistant chapters loaded strictly for UI display above [messages]. */
    val archivedChapters: List<ArchivedChapter> = emptyList(),
    /** Whether an older Assistant chapter is currently being fetched via `chat.open`. */
    val loadingPreviousChapter: Boolean = false,
) {
    val contextPct: Int? get() = context?.takeIf { it.second > 0 }?.let { (it.first * 100 / it.second).toInt().coerceIn(0, 100) }
    val oldestPreviousChapter: ChapterLink?
        get() = if (archivedChapters.isNotEmpty()) archivedChapters.first().previousChapter else previousChapter
}

/** Shared into oxi from another app, waiting for a chat to go to. */
data class Share(val text: String = "", val attachments: List<PendingAttachment> = emptyList(), val loading: Int = 0) {
    val count get() = attachments.size + loading + if (text.isNotBlank()) 1 else 0
}

/** The source control sheet of a workspace. */
data class GitView(
    val root: String,
    val state: GitState? = null,
    /** What is being done, to show while waiting. */
    val busy: String? = null,
    val error: String? = null,
    /** A commit message written by the server's model, and a counter to notice a new one. */
    val generated: String = "",
    val generatedSeed: Int = 0,
    val generating: Boolean = false,
)

sealed interface UpdateState {
    data object None : UpdateState
    data class Downloading(val version: String, val progress: Float) : UpdateState
    data class Ready(val version: String, val apk: java.io.File) : UpdateState
    data class Installing(val version: String) : UpdateState
    data class Failed(val version: String, val message: String) : UpdateState
}

sealed interface VoiceState {
    data object Idle : VoiceState
    data class Starting(val backend: String) : VoiceState
    data class Recording(
        val backend: String,
        val liveText: String = "",
        val level: Float = 0f,
        val startedAtMs: Long = System.currentTimeMillis(),
    ) : VoiceState
    data class Transcribing(val backend: String, val liveText: String = "") : VoiceState
}

data class UiState(
    val update: UpdateState = UpdateState.None,
    val servers: List<Server> = emptyList(),
    val activeId: String? = null,
    val hubStatus: String? = null,
    /** The add-server screen is open (it is the only screen while no server is paired). */
    val adding: Boolean = false,
    val conn: ConnState = ConnState.Idle,
    val host: String = "",
    val home: String? = null,
    val providers: List<Provider> = emptyList(),
    val workspaces: List<Workspace> = emptyList(),
    val workspacesLoaded: Boolean = false,
    val root: String? = null,
    val chats: List<ChatSummary> = emptyList(),
    val chatsLoading: Boolean = false,
    val chat: OpenChat? = null,
    val models: Map<String, List<String>> = emptyMap(),
    val quota: Map<String, List<QuotaWindow>> = emptyMap(),
    /** What the server supports beyond the basics (`initialize`'s `features`). */
    val features: Set<String> = emptySet(),
    val voiceInfo: VoiceInfo? = null,
    val voiceBackend: String? = null,
    val voice: VoiceState = VoiceState.Idle,
    val toast: String? = null,
    val share: Share? = null,
    val git: GitView? = null,
    /** The server's assistant, the first screen; null when the server is too old to have one. */
    val assistant: AssistantInfo? = null,
    /** The open chat was reached from the assistant's screen: Back returns there. */
    val fromAssistant: Boolean = false,
) {
    val onAssistant: Boolean get() = chat != null && chat.root == assistant?.root
    val active: Server? get() = servers.firstOrNull { it.id == activeId }
    val endpoint: Endpoint? get() = active?.endpoint
    val effectiveVoiceBackend: String?
        get() = resolveVoiceBackend(voiceInfo, voiceBackend)
}

/** Why a message can't be sent now: `""` when there is nothing to send, `null` when it can go. */
internal fun sendRefusal(text: String, attachments: Int, attaching: Int, sending: Boolean): String? = when {
    text.isBlank() && attachments == 0 -> ""
    attaching > 0 -> "Wait for the attachments to finish loading"
    sending -> "Still sending the previous message"
    else -> null
}

internal fun resolveVoiceBackend(info: VoiceInfo?, preferred: String?): String? {
    val available = info?.available.orEmpty()
    if (available.isEmpty()) return preferred?.takeIf { it.isNotBlank() } ?: info?.backend
    if (preferred != null && preferred in available) return preferred
    if (info != null && info.backend in available) return info.backend
    return available.firstOrNull { it == "claude" } ?: available.firstOrNull { it == "codex" } ?: available.first()
}

class OxiViewModel(app: Application, private val saved: SavedStateHandle) : AndroidViewModel(app) {
    private val prefs = ServerStore.prefs(app)
    private val oxi = app as OxiApp
    private val client = oxi.client
    private val watch = oxi.watch
    private val _ui = MutableStateFlow(UiState())
    val ui: StateFlow<UiState> = _ui

    /** Images shown in chats, by [chatImageKey], [fileImageKey], or [markdownImageKey]; null when it can't be shown. */
    private val _images = MutableStateFlow<Map<String, ImageBitmap?>>(emptyMap())
    val images: StateFlow<Map<String, ImageBitmap?>> = _images

    /** Error message for images that failed to load, keyed like [images]. */
    private val _imageErrors = MutableStateFlow<Map<String, String>>(emptyMap())
    val imageErrors: StateFlow<Map<String, String>> = _imageErrors

    /** What is typed and not sent, by server, folder and chat. Not in [ui]: it changes per key. */
    private val drafts = HashMap<String, String>()

    /** The first screen was shown, or something else was opened instead. */
    private var landed = false
    private var assistantJob: kotlinx.coroutines.Job? = null

    // Voice dictation session state (one active recording at a time).
    private val recorder = VoiceRecorder()
    private var voiceSessionId: Long? = null
    private var voiceBaseDraft: String = ""
    private var voiceChatKey: String? = null
    private var voiceChunkChannel: kotlinx.coroutines.channels.Channel<String>? = null
    private var voiceChunkJob: kotlinx.coroutines.Job? = null
    private var voiceOpJob: kotlinx.coroutines.Job? = null

    init {
        viewModelScope.launch {
            client.state.collect { s ->
                _ui.update { it.copy(conn = s) }
                if (s !is ConnState.Connected && _ui.value.voice !is VoiceState.Idle) {
                    // Switching networks drops the socket mid-dictation: keep what was heard.
                    keepLiveDictation()
                    resetVoiceUi()
                }
            }
        }
        viewModelScope.launch { client.connected.collect { onConnected() } }
        viewModelScope.launch { client.notes.collect(::onNote) }
        val servers = ServerStore.load(app)
        val active = prefs.getString("active", null)?.takeIf { id -> servers.any { it.id == id } } ?: servers.firstOrNull()?.id
        val savedVoiceBackend = prefs.getString("voice_backend", null)
        _ui.update { it.copy(servers = servers, voiceBackend = savedVoiceBackend) }
        loadDrafts()
        active?.let { switchServer(it, restore = true) }
        viewModelScope.launch {
            var missing: Long? = null
            var discoveredAt = -60_000L
            while (true) {
                kotlinx.coroutines.delay(4000)
                val state = _ui.value
                if (!state.onAssistant || state.adding) { missing = null; continue }
                if (android.os.SystemClock.elapsedRealtime() - discoveredAt >= 60_000) {
                    discoveredAt = android.os.SystemClock.elapsedRealtime()
                    AssistantHub.discover(oxi)
                }
                val order = AssistantHub.order(oxi)
                val primary = order.firstOrNull() ?: continue
                val activeServer = state.active ?: continue
                if (order.size < 2 && activeServer == primary) continue
                fun safe(): Boolean {
                    val current = _ui.value
                    val chat = current.chat ?: return false
                    return current.activeId == activeServer.id && current.onAssistant && !chat.running &&
                        !chat.sending && chat.approval == null && chat.attachments.isEmpty() && chat.attaching == 0 &&
                        current.voice is VoiceState.Idle && draftFor(chat).isBlank()
                }
                if (state.conn is ConnState.Connected) {
                    missing = null
                    if (primary == activeServer || !safe()) continue
                    val primaryInfo = AssistantHub.read(primary) ?: continue
                    if (primaryInfo.fallback || primaryInfo.running) continue
                    if (state.assistant?.fallback == true) {
                        _ui.update { it.copy(hubStatus = "Syncing…") }
                        val result = runCatching { AssistantHub.reconcile(primary, activeServer) }
                        if (result.isFailure) {
                            _ui.update { it.copy(hubStatus = "Sync error · retrying") }
                            continue
                        }
                    }
                    if (safe()) {
                        AssistantStore.save(oxi, primary.id, primaryInfo)
                        switchServer(primary.id)
                        _ui.update { it.copy(hubStatus = "Synced") }
                    }
                } else {
                    val now = android.os.SystemClock.elapsedRealtime()
                    val since = missing ?: now.also { missing = it }
                    if (!canFailOver(now - since, !safe())) continue
                    for (candidate in order) {
                        if (candidate == activeServer || (candidate == primary && state.assistant?.fallback == true)) continue
                        val remote = AssistantHub.read(candidate) ?: continue
                        if (!remote.fallback || remote.running || !safe() || _ui.value.conn is ConnState.Connected) continue
                        AssistantStore.save(oxi, candidate.id, remote)
                        switchServer(candidate.id)
                        _ui.update { it.copy(hubStatus = "Sync pending", assistant = remote) }
                        missing = null
                        break
                    }
                }
            }
        }
    }

    // ---- servers ---------------------------------------------------------------------------

    private fun saveServers(servers: List<Server>) = ServerStore.save(getApplication(), servers)

    private fun newId() = ServerStore.newId()

    /** Add a server, or update the one at the same address, and switch to it. */
    fun addServer(endpoint: Endpoint, name: String?) {
        val servers = _ui.value.servers
        val existing = servers.firstOrNull { it.host == endpoint.host && it.port == endpoint.port }
        val server = Server(
            existing?.id ?: newId(),
            name?.takeIf { it.isNotBlank() } ?: existing?.name ?: endpoint.host,
            endpoint.host, endpoint.port, endpoint.token,
        )
        val updated = if (existing != null) servers.map { if (it.id == server.id) server else it } else servers + server
        saveServers(updated)
        _ui.update { it.copy(servers = updated, adding = false) }
        switchServer(server.id, force = true)
    }

    /** `oxi://pair?host=..&port=..&token=..&name=..`, from a QR code, a link or a paste. */
    fun pairFromText(text: String): Boolean {
        val uri = runCatching { Uri.parse(text.trim()) }.getOrNull() ?: return false
        return pairFromUri(uri)
    }

    fun pairFromUri(uri: Uri): Boolean {
        if (uri.scheme != "oxi" || uri.host != "pair") return false
        val host = uri.getQueryParameter("host") ?: return false
        val token = uri.getQueryParameter("token") ?: return false
        val port = uri.getQueryParameter("port")?.toIntOrNull() ?: 47811
        addServer(Endpoint(host, port, token), uri.getQueryParameter("name"))
        return true
    }

    fun retryConnection() = client.reconnect()

    /** [restore]: the screen comes back (a new activity, or the process after Android killed it). */
    fun switchServer(id: String, force: Boolean = false, restore: Boolean = false) {
        val server = _ui.value.servers.firstOrNull { it.id == id } ?: return
        if (!force && _ui.value.activeId == id) return
        if (_ui.value.chat != null) persistDrafts()
        prefs.edit().putString("active", id).apply()
        val root = prefs.getString("root:$id", null)
        // The chat that was open, e.g. when the camera app pushed oxi out of memory.
        val chat = saved.get<String>("chat")?.takeIf { restore && root != null && saved.get<String>("chat_root") == root }
        if (!restore) {
            saved.remove<String>("chat")
            if (client.current != server.endpoint) watch.reset()
        }
        val assistant = AssistantStore.load(getApplication(), id)
        landed = assistant != null || chat != null
        // A new conversation was open when Android took the app's memory (the camera, say).
        val fresh = restore && saved.get<String>("chat") == "" && saved.get<String>("chat_root") == assistant?.root
        _ui.update {
            UiState(
                update = it.update,
                servers = it.servers,
                activeId = id,
                root = root.takeIf { chat != null || assistant == null },
                assistant = assistant,
                chat = when {
                    chat != null -> if (chat.isEmpty()) OpenChat(root!!, null, "New chat", null) else OpenChat(root!!, chat, "", null, loading = true)
                    assistant != null -> assistantChat(if (fresh) assistant.copy(chat = null) else assistant)
                    else -> null
                },
                toast = it.toast,
                share = it.share,
            )
        }
        // The connection belongs to the app: it may be up already, for this very server.
        client.start(server.endpoint)
        if (client.state.value is ConnState.Connected) viewModelScope.launch { onConnected() }
    }

    fun renameServer(id: String, name: String) {
        val updated = _ui.value.servers.map { if (it.id == id) it.copy(name = name.trim().ifBlank { it.name }) else it }
        saveServers(updated)
        _ui.update { it.copy(servers = updated) }
    }

    fun removeServer(id: String) {
        val updated = _ui.value.servers.filterNot { it.id == id }
        saveServers(updated)
        prefs.edit().remove("root:$id").apply()
        AssistantStore.forget(getApplication(), id)
        if (_ui.value.activeId == id) {
            client.stop()
            watch.reset()
            _ui.update { UiState(update = it.update, servers = updated) }
            updated.firstOrNull()?.let { switchServer(it.id) } ?: prefs.edit().remove("active").apply()
        } else {
            _ui.update { it.copy(servers = updated) }
        }
    }

    fun showAddServer(show: Boolean) = _ui.update { it.copy(adding = show) }

    fun onResume() {
        client.kick()
        checkForUpdate()
    }

    // ---- self-update -----------------------------------------------------------------------

    private var lastUpdateCheck = 0L

    /** Look for a newer release at most every few hours and download it in the background. */
    fun checkForUpdate(force: Boolean = false) {
        val now = System.currentTimeMillis()
        if (!force && now - lastUpdateCheck < 4 * 3600_000L) return
        if (_ui.value.update is UpdateState.Downloading || _ui.value.update is UpdateState.Installing) return
        lastUpdateCheck = now
        viewModelScope.launch {
            val release = runCatching { Updater.check() }.getOrNull() ?: return@launch
            val context = getApplication<Application>()
            _ui.update { it.copy(update = UpdateState.Downloading(release.version, 0f)) }
            runCatching {
                Updater.download(context, release.version) { p ->
                    _ui.update { it.copy(update = UpdateState.Downloading(release.version, p)) }
                }
            }.onSuccess { apk -> _ui.update { it.copy(update = UpdateState.Ready(release.version, apk)) } }
                .onFailure { e -> _ui.update { it.copy(update = UpdateState.Failed(release.version, e.message ?: "download failed")) } }
        }
    }

    /** Install the downloaded update. Returns false when Android first needs the user's OK. */
    fun installUpdate(): Boolean {
        val ready = _ui.value.update as? UpdateState.Ready ?: return true
        val context = getApplication<Application>()
        if (!Updater.canInstall(context)) return false
        _ui.update { it.copy(update = UpdateState.Installing(ready.version)) }
        runCatching { Updater.install(context, ready.apk) }
            .onFailure { e -> _ui.update { it.copy(update = UpdateState.Failed(ready.version, e.message ?: "install failed")) } }
        return true
    }

    fun updateFailed(message: String) {
        val version = when (val u = _ui.value.update) {
            is UpdateState.Installing -> u.version
            is UpdateState.Ready -> u.version
            else -> return toast(message)
        }
        _ui.update { it.copy(update = UpdateState.Failed(version, message)) }
    }

    /** Back to "ready" after the user dismissed Android's confirmation. */
    fun updateDismissed() {
        val u = _ui.value.update as? UpdateState.Installing ?: return
        val context = getApplication<Application>()
        val apk = java.io.File(context.cacheDir, "update/oxi-${u.version}.apk")
        if (apk.exists()) _ui.update { it.copy(update = UpdateState.Ready(u.version, apk)) }
    }

    private suspend fun onConnected() {
        runCatching {
            val init = client.request("initialize") as JSONObject
            val info = client.request("server.info") as? JSONObject
            _ui.update {
                it.copy(
                    providers = parseProviders(init),
                    features = parseFeatures(init),
                    voiceInfo = parseVoiceInfo(init),
                    host = info?.optString("host").orEmpty(),
                    home = info?.optString("home"),
                )
            }
            val hostName = info?.optString("host").orEmpty()
            _ui.value.active?.let { server ->
                if (hostName.isNotBlank() && server.name == server.host) renameServer(server.id, hostName)
            }
        }.onFailure { toast(it.message) }
        refreshAssistant()
        refreshWorkspaces()
        _ui.value.root?.let { refreshChats(it) }
        _ui.value.chat?.let { chat ->
            if (chat.id != null) reopen(chat.root, chat.id) else if (chat.config == null) loadDefaultConfig(chat.root)
        }
    }

    // ---- the assistant ---------------------------------------------------------------------

    private fun assistantChat(info: AssistantInfo, archivedChapters: List<ArchivedChapter> = emptyList()) =
        OpenChat(
            info.root,
            info.chat,
            TurnWatch.ASSISTANT_TITLE,
            null,
            loading = info.chat != null,
            archivedChapters = archivedChapters,
        )

    private val failedChapters = mutableSetOf<String>()

    private suspend fun refreshAssistant() {
        val server = _ui.value.activeId ?: return
        if ("assistant" !in _ui.value.features) {
            // An older server: the project list stays the first screen.
            if (_ui.value.conn is ConnState.Connected && _ui.value.features.isNotEmpty() && _ui.value.assistant != null) {
                AssistantStore.forget(getApplication(), server)
                _ui.update { it.copy(assistant = null, chat = it.chat.takeUnless { _ -> it.onAssistant }) }
            }
            return
        }
        val info = runCatching { parseAssistant(client.request("assistant.get") as JSONObject) }.getOrNull() ?: return
        if (_ui.value.activeId != server) return
        AssistantStore.save(getApplication(), server, info)
        if (info.fallback) AssistantStore.lookAgain(oxi, server)
        val app = getApplication<Application>()
        if (AssistantStore.seen(app, server) == null || _ui.value.onAssistant) AssistantStore.markSeen(app, server, info.deliveries)
        // What it handed over may need an answer while the app is away.
        info.activity.filter { it.mine }.forEach { watch.follow(it.root, it.chat, it.title, running = true) }
        val previous = _ui.value.assistant
        _ui.update { it.copy(assistant = info) }
        val open = _ui.value.chat
        when {
            !landed && open == null && _ui.value.root == null -> openAssistant()
            // Another device started over: go on there, unless something is being written here.
            open != null && open.root == info.root && info.chat != null && open.id != info.chat &&
                open.id == previous?.chat && !open.sending && draftFor(open).isBlank() -> openAssistant()
        }
        landed = true
    }

    /** What runs changed: read it again, once for a burst of notes. */
    private fun assistantChanged() {
        if (_ui.value.assistant == null || assistantJob?.isActive == true) return
        assistantJob = viewModelScope.launch {
            kotlinx.coroutines.delay(600)
            refreshAssistant()
        }
    }

    fun openAssistant(carryArchived: List<ArchivedChapter> = emptyList()) {
        val info = _ui.value.assistant ?: return
        persistDrafts()
        _ui.value.activeId?.let { prefs.edit().putString("root:$it", null).apply() }
        _ui.update { it.copy(root = null, chats = emptyList(), chat = assistantChat(info, carryArchived), git = null, fromAssistant = false) }
        rememberChat()
        deliverShare()
        info.chat?.let { id ->
            watch.clear(id)
            viewModelScope.launch { reopen(info.root, id) }
        } ?: loadDefaultConfig(info.root)
        assistantChanged()
    }

    /** Leave the conversation as it is and begin another; schedules stay. */
    fun freshAssistant() {
        val info = _ui.value.assistant ?: return
        if (_ui.value.voice !is VoiceState.Idle) cancelVoice()
        persistDrafts()
        _ui.update { it.copy(chat = OpenChat(info.root, null, TurnWatch.ASSISTANT_TITLE, null)) }
        rememberChat()
        loadDefaultConfig(info.root)
    }

    /** From the assistant's screen to the project list. */
    fun openProjects() {
        closeChat()
        _ui.update { it.copy(root = null, chats = emptyList()) }
        refreshWorkspaces()
    }

    /** A chat at work, tapped on the assistant's screen. */
    fun openActivity(a: Activity) {
        openChatAt(a.root, a.chat, a.title)
        _ui.update { it.copy(fromAssistant = true) }
    }

    private fun scheduleRequest(method: String, params: JSONObject) = viewModelScope.launch {
        runCatching { client.request(method, params) }.onFailure { toast(it.message) }
        refreshAssistant()
    }

    fun setScheduleEnabled(s: Schedule, on: Boolean) =
        scheduleRequest("schedule.update", JSONObject().put("id", s.id).put("enabled", on))

    fun deleteSchedule(s: Schedule) = scheduleRequest("schedule.delete", JSONObject().put("id", s.id))

    fun runSchedule(s: Schedule) = scheduleRequest("schedule.run", JSONObject().put("id", s.id))

    fun saveMemory(section: String, key: String, content: String, id: String? = null) = viewModelScope.launch {
        val params = JSONObject()
            .put("section", section)
            .put("key", key.trim())
            .put("content", content.trim())
        if (!id.isNullOrBlank()) params.put("id", id)
        runCatching { client.request("memory.save", params) }.onFailure { toast(it.message) }
        refreshAssistant()
    }

    fun deleteMemory(entry: MemoryEntry) = viewModelScope.launch {
        runCatching { client.request("memory.delete", JSONObject().put("id", entry.id)) }.onFailure { toast(it.message) }
        refreshAssistant()
    }

    fun compactAssistant() = viewModelScope.launch {
        runCatching { client.request("assistant.compact") }
            .onSuccess { toast("Compacting context\u2026") }
            .onFailure { toast(it.message) }
        refreshAssistant()
    }

    fun rotateAssistant() = viewModelScope.launch {
        runCatching { client.request("assistant.rotate") }
            .onSuccess { toast("Starting new chapter\u2026") }
            .onFailure { toast(it.message) }
        refreshAssistant()
    }

    // ---- workspaces and chats --------------------------------------------------------------

    fun refreshWorkspaces() = viewModelScope.launch {
        runCatching { client.request("workspaces.list") as JSONArray }
            .onSuccess { arr -> _ui.update { it.copy(workspaces = parseWorkspaces(arr), workspacesLoaded = true) } }
            .onFailure { toast(it.message) }
    }

    /** What deleting project [path]'s folder would lose. */
    suspend fun removalCheck(path: String): Result<RemovalCheck> =
        runCatching { parseRemovalCheck(client.request("workspaces.removal_check", JSONObject().put("root", path)) as JSONObject) }

    /** Remove project [path] from oxi on the server; with [deleteFromDisk] its folder goes to the Trash there. */
    fun removeWorkspace(path: String, deleteFromDisk: Boolean, allowUnversioned: Boolean) = viewModelScope.launch {
        val params = JSONObject().put("root", path).put("delete_from_disk", deleteFromDisk).put("allow_unversioned", allowUnversioned)
        runCatching { client.request("workspaces.remove", params) as JSONObject }
            .onSuccess { r ->
                toast(r.optString("message").ifBlank { "Removed" })
                _ui.update { s -> s.copy(workspaces = s.workspaces.filterNot { it.path == path }) }
                if (_ui.value.root == path) openWorkspace(null)
                refreshWorkspaces()
            }
            .onFailure { toast(it.message) }
    }

    fun openWorkspace(path: String?, fromPicker: Boolean = false) {
        _ui.value.activeId?.let { prefs.edit().putString("root:$it", path).apply() }
        persistDrafts()
        _ui.update { it.copy(root = path, chats = emptyList(), chat = null, git = null) }
        rememberChat()
        if (path != null) refreshChats(path, fromPicker)
    }

    fun refreshChats(root: String, fromPicker: Boolean = false) = viewModelScope.launch {
        _ui.update { it.copy(chatsLoading = true) }
        val params = JSONObject().put("root", root)
        if (fromPicker) params.put("reopen_removed", true)
        runCatching { client.request("chats.list", params) as JSONArray }
            .onSuccess { arr ->
                _ui.update { if (it.root == root) it.copy(chats = parseChats(arr), chatsLoading = false) else it }
            }
            .onFailure { e -> _ui.update { it.copy(chatsLoading = false) }; toast(e.message) }
    }

    fun listFolder(path: String, done: (String, String?, List<String>) -> Unit) = viewModelScope.launch {
        runCatching { client.request("fs.list", JSONObject().put("path", path)) as JSONObject }
            .onSuccess { obj ->
                val entries = obj.optJSONArray("entries")
                val dirs = (0 until (entries?.length() ?: 0)).mapNotNull { i ->
                    entries!!.optJSONObject(i)?.takeIf { it.optBoolean("dir") }?.optString("name")
                }
                done(obj.optString("path"), obj.optString("parent").takeIf { it.isNotEmpty() && !obj.isNull("parent") }, dirs)
            }
            .onFailure { toast(it.message) }
    }

    fun newChat() {
        val root = _ui.value.root ?: return
        val last = _ui.value.chat?.config
        _ui.update { it.copy(chat = OpenChat(root, null, "New chat", last)) }
        rememberChat()
        deliverShare()
        loadDefaultConfig(root)
    }

    fun openChat(id: String) {
        val root = _ui.value.root ?: return
        val title = _ui.value.chats.firstOrNull { it.id == id }?.title ?: ""
        _ui.update { it.copy(chat = OpenChat(root, id, title, null, loading = true)) }
        rememberChat()
        watch.clear(id)
        deliverShare()
        viewModelScope.launch { reopen(root, id) }
    }

    /** From a notification: the chat may be in another folder than the one on screen. */
    fun openChatAt(root: String, id: String, title: String) {
        if (root.isBlank() || _ui.value.activeId == null) return
        if (_ui.value.chat?.id == id) return watch.clear(id)
        persistDrafts()
        landed = true
        // The assistant's chat has a screen of its own, not one under a project.
        val project = root.takeIf { it != _ui.value.assistant?.root }
        _ui.value.activeId?.let { prefs.edit().putString("root:$it", project).apply() }
        _ui.update { s ->
            s.copy(fromAssistant = false, root = project, chats = if (s.root == root) s.chats else emptyList(), chat = OpenChat(root, id, title, null, loading = true), git = null)
        }
        rememberChat()
        watch.clear(id)
        deliverShare()
        project?.let { refreshChats(it) }
        viewModelScope.launch { reopen(root, id) }
    }

    /** Keep the open chat (empty for a new one) across the activity being destroyed. */
    private fun rememberChat() {
        val chat = _ui.value.chat
        saved["chat"] = chat?.let { it.id.orEmpty() }
        saved["chat_root"] = chat?.root
    }

    /** The daemon's default agent and model for a new chat in [root]. */
    private fun loadDefaultConfig(root: String) = viewModelScope.launch {
        runCatching { client.request("chat.set_config", JSONObject().put("root", root)) as JSONObject }
            .onSuccess { cfg ->
                _ui.update { s -> s.copy(chat = s.chat?.takeIf { it.id == null && it.root == root }?.copy(config = parseConfig(cfg)) ?: s.chat) }
            }
    }

    private suspend fun reopen(root: String, id: String) {
        runCatching { client.request("chat.open", JSONObject().put("root", root).put("chat", id)) as JSONObject }
            .onSuccess { obj ->
                val prevLink = parseChapterLink(obj.optJSONObject("previous_chapter"))
                _ui.update { s ->
                    if (s.chat?.id != id) return@update s
                    s.copy(
                        chat = s.chat.copy(
                            title = if (root == s.assistant?.root) TurnWatch.ASSISTANT_TITLE else obj.optString("title").ifBlank { s.chat.title },
                            config = parseConfig(obj.optJSONObject("config")),
                            messages = parseMessages(obj.optJSONArray("messages")),
                            running = obj.optBoolean("running"),
                            queued = obj.optInt("queued"),
                            approval = parseApproval(obj.optJSONObject("approval")),
                            evidence = obj.optBoolean("evidence"),
                            plan = obj.optBoolean("plan"),
                            context = parseContext(obj.optJSONObject("context")),
                            status = obj.optString("status").takeIf { !obj.isNull("status") && it.isNotEmpty() },
                            previousChapter = prevLink,
                            loading = false,
                            error = null,
                        )
                    )
                }
                if (obj.optBoolean("running")) watch.follow(root, id, obj.optString("title"), running = true)
                val open = _ui.value.chat
                if (root == _ui.value.assistant?.root && open?.id == id && open.archivedChapters.isEmpty() && prevLink != null) {
                    loadPreviousChapter()
                }
            }
            .onFailure { e -> _ui.update { s -> s.copy(chat = s.chat?.copy(loading = false, error = e.message)) } }
    }

    /** Fetch the next older Assistant chapter into [OpenChat.archivedChapters] (UI-only). */
    fun loadPreviousChapter() {
        val chat = _ui.value.chat ?: return
        if (chat.root != _ui.value.assistant?.root || chat.loadingPreviousChapter) return
        val activeId = chat.id ?: return
        val link = chat.oldestPreviousChapter ?: return
        if (link.id in failedChapters || chat.archivedChapters.any { it.id == link.id }) return
        _ui.update { s ->
            if (s.chat?.id != activeId) s
            else s.copy(chat = s.chat.copy(loadingPreviousChapter = true))
        }
        viewModelScope.launch {
            runCatching {
                client.request("chat.open", JSONObject().put("root", chat.root).put("chat", link.id)) as JSONObject
            }.onSuccess { obj ->
                val archived = ArchivedChapter(
                    id = link.id,
                    title = obj.optString("title").ifBlank { link.title },
                    rotatedAt = link.rotatedAt,
                    messages = parseMessages(obj.optJSONArray("messages")),
                    previousChapter = parseChapterLink(obj.optJSONObject("previous_chapter")),
                )
                _ui.update { s ->
                    val current = s.chat ?: return@update s
                    if (current.id != activeId) return@update s
                    val updated = if (current.archivedChapters.any { it.id == archived.id }) {
                        current.archivedChapters
                    } else {
                        listOf(archived) + current.archivedChapters
                    }
                    s.copy(chat = current.copy(archivedChapters = updated, loadingPreviousChapter = false))
                }
            }.onFailure {
                failedChapters.add(link.id)
                _ui.update { s ->
                    if (s.chat?.id != activeId) s
                    else s.copy(chat = s.chat.copy(loadingPreviousChapter = false))
                }
            }
        }
    }

    fun closeChat() {
        if (_ui.value.voice !is VoiceState.Idle) cancelVoice()
        persistDrafts()
        if (_ui.value.fromAssistant && _ui.value.assistant != null) return openAssistant()
        _ui.update { it.copy(chat = null, fromAssistant = false) }
        rememberChat()
        _ui.value.root?.let { refreshChats(it) }
    }

    fun deleteChat(id: String) = viewModelScope.launch {
        val root = _ui.value.root ?: return@launch
        runCatching { client.request("chat.delete", JSONObject().put("root", root).put("chat", id)) }
            .onFailure { toast(it.message) }
    }

    fun renameChat(title: String) = viewModelScope.launch {
        val chat = _ui.value.chat ?: return@launch
        val id = chat.id ?: return@launch
        runCatching { client.request("chat.rename", JSONObject().put("root", chat.root).put("chat", id).put("title", title)) }
            .onFailure { toast(it.message) }
    }

    // ---- turns -----------------------------------------------------------------------------

    /**
     * True means the request started. Keep the draft until the server accepts it,
     * including when it queues a follow-up behind a running turn.
     */
    fun send(text: String): Boolean {
        val chat = _ui.value.chat ?: return false
        val trimmed = text.trim()
        val attachments = chat.attachments
        // Captured now: after a server switch the active id, and so the key, differ.
        val key = draftKey(chat.root, chat.id)
        sendRefusal(trimmed, attachments.size, chat.attaching, chat.sending)?.let { reason ->
            if (text.isNotBlank()) drafts[key] = text
            if (reason.isNotEmpty()) toast(reason)
            return false
        }
        setDraft(chat, text)
        persistDrafts()
        if (_ui.value.conn !is ConnState.Connected) {
            toast("Message not sent. Reconnect and try again.")
            return false
        }
        val params = JSONObject().put("root", chat.root).put("text", trimmed).put("evidence", chat.evidence).put("plan", chat.plan)
        if (attachments.isNotEmpty()) params.put("attachments", JSONArray(attachments.map { it.toJson() }))
        if (chat.id != null) params.put("chat", chat.id)
        else chat.config?.let { params.put("provider", it.provider).put("model", it.model).put("effort", it.effort) }
        _ui.update { s -> s.copy(chat = s.chat?.copy(sending = true, error = null)) }
        viewModelScope.launch {
            runCatching { client.request("prompt.send", params) as JSONObject }
                .onSuccess { r ->
                    val id = r.optString("chat")
                    if (drafts[key] == text) drafts.remove(key)
                    persistDrafts()
                    if (draftKey(chat.root, chat.id) != key) return@onSuccess
                    val queued = r.optInt("queued")
                    val userIndex = if (r.isNull("user_index")) -1 else r.optInt("user_index", -1)
                    _ui.update { s ->
                        val c = s.chat ?: return@update s
                        if (c.root != chat.root || (c.id != null && c.id != id)) return@update s
                        // The server announces the prompt (a `message` note) before it answers, so
                        // it is usually here already; add it only when it isn't.
                        val messages = if (queued == 0 && userIndex !in c.messages.indices) {
                            c.messages + Message.User(trimmed, attachments.map { it.label })
                        } else c.messages
                        s.copy(
                            chat = c.copy(
                                id = id,
                                title = r.optString("title").ifBlank { c.title },
                                messages = messages,
                                running = true,
                                queued = queued,
                                sending = false,
                                draftSeed = c.draftSeed + 1,
                                attachments = c.attachments - attachments.toSet(),
                            )
                        )
                    }
                    watch.follow(chat.root, id, r.optString("title").ifBlank { chat.title }, running = true)
                    if (chat.id == null) {
                        rememberChat()
                        reopen(chat.root, id)
                        if (chat.root == _ui.value.assistant?.root) refreshAssistant()
                    }
                }
                .onFailure { e ->
                    if (draftKey(chat.root, chat.id) != key) return@onFailure
                    _ui.update { s ->
                        val c = s.chat?.takeIf { it.root == chat.root && it.id == chat.id } ?: return@update s
                        s.copy(chat = c.copy(sending = false, error = e.message ?: "Message not sent", draftSeed = c.draftSeed + 1))
                    }
                }
        }
        return true
    }

    fun setEvidence(on: Boolean) = _ui.update { s -> s.copy(chat = s.chat?.copy(evidence = on)) }

    fun setPlan(on: Boolean) = _ui.update { s -> s.copy(chat = s.chat?.copy(plan = on)) }

    // ---- voice dictation -------------------------------------------------------------------

    fun setVoiceBackend(backend: String) {
        prefs.edit().putString("voice_backend", backend).apply()
        _ui.update { it.copy(voiceBackend = backend) }
    }

    fun startVoice(currentDraft: String) {
        val chat = _ui.value.chat ?: return
        if (_ui.value.voice !is VoiceState.Idle) return
        if ("voice" !in _ui.value.features) {
            toast("Update oxi on the server to use voice input")
            return
        }
        val info = _ui.value.voiceInfo
        if (info != null && info.available.isEmpty()) {
            toast("Sign in to Claude Code or Codex on the server first")
            return
        }
        val backend = _ui.value.effectiveVoiceBackend ?: "claude"
        voiceBaseDraft = currentDraft
        voiceChatKey = draftKey(chat.root, chat.id)
        _ui.update { it.copy(voice = VoiceState.Starting(backend)) }

        voiceOpJob = viewModelScope.launch {
            val params = JSONObject().put("backend", backend)
            info?.language?.takeIf { it.isNotBlank() }?.let { params.put("language", it) }
            val result = runCatching { client.request("voice.start", params) as JSONObject }
            val started = result.getOrNull()
            if (started == null) {
                resetVoiceUi()
                toast(result.exceptionOrNull()?.message ?: "Could not start voice input")
                return@launch
            }
            val sessionId = started.optLong("id", -1L)
            val activeBackend = started.optString("backend").ifBlank { backend }
            if (sessionId < 0L) {
                resetVoiceUi()
                toast("Could not start voice input")
                return@launch
            }
            voiceSessionId = sessionId
            val channel = kotlinx.coroutines.channels.Channel<String>(kotlinx.coroutines.channels.Channel.UNLIMITED)
            voiceChunkChannel = channel
            voiceChunkJob = viewModelScope.launch(Dispatchers.IO) {
                for (chunk in channel) {
                    val req = JSONObject().put("id", sessionId).put("audio", chunk)
                    runCatching { client.request("voice.chunk", req) }
                }
            }
            val ok = recorder.start(
                onChunk = { chunk -> channel.trySend(chunk) },
                onLevel = { level ->
                    _ui.update { s ->
                        val v = s.voice
                        if (v is VoiceState.Recording) s.copy(voice = v.copy(level = level)) else s
                    }
                },
                onError = { err ->
                    viewModelScope.launch {
                        toast(err)
                        keepLiveDictation()
                        cancelVoice()
                    }
                },
            )
            if (!ok) {
                cancelVoice()
                return@launch
            }
            _ui.update {
                it.copy(
                    voice = VoiceState.Recording(
                        backend = activeBackend,
                        startedAtMs = System.currentTimeMillis(),
                    ),
                )
            }
        }
    }

    fun stopVoice(sendAfter: Boolean = false) {
        val current = _ui.value.voice
        if (current !is VoiceState.Recording) return
        val sessionId = voiceSessionId ?: return
        val liveText = current.liveText
        val base = voiceBaseDraft
        val targetKey = voiceChatKey
        _ui.update { it.copy(voice = VoiceState.Transcribing(current.backend, liveText)) }

        voiceOpJob = viewModelScope.launch {
            withContext(Dispatchers.IO) {
                recorder.stop()
            }
            voiceChunkChannel?.close()
            voiceChunkJob?.join()
            voiceChunkChannel = null
            voiceChunkJob = null
            voiceSessionId = null

            val result = runCatching {
                client.request("voice.stop", JSONObject().put("id", sessionId)) as JSONObject
            }
            _ui.update { it.copy(voice = VoiceState.Idle) }
            val finalText = result.getOrNull()?.optString("text")
            if (finalText == null) toast(result.exceptionOrNull()?.message ?: "Transcription failed")
            // An empty or failed final pass keeps the live text the user saw; dropping it lost
            // whole dictated messages on Send.
            val dictated = dictatedText(finalText, liveText)
            if (targetKey != null && dictated != null) {
                applyVoiceTranscript(targetKey, base, dictated, sendAfter)
            } else if (sendAfter && base.isNotBlank() && finalText != null && targetKey != null) {
                applyVoiceTranscript(targetKey, base, "", true)
            }
        }
    }

    private fun applyVoiceTranscript(targetKey: String, base: String, dictated: String, sendAfter: Boolean) {
        val merged = mergeTranscript(base, dictated)
        val chat = _ui.value.chat
        if (sendAfter && chat != null && draftKey(chat.root, chat.id) == targetKey) {
            // `send` keeps the text as the draft when it can't go now.
            send(merged)
            _ui.update { s ->
                s.copy(chat = s.chat?.let { it.copy(draftSeed = it.draftSeed + 1) })
            }
        } else {
            drafts[targetKey] = merged
            _ui.update { s ->
                s.copy(
                    chat = s.chat?.takeIf { draftKey(it.root, it.id) == targetKey }
                        ?.let { it.copy(draftSeed = it.draftSeed + 1) } ?: s.chat,
                )
            }
        }
    }

    /** Put the live text of a dictation that is cut short into its chat's draft. */
    private fun keepLiveDictation() {
        val live = when (val v = _ui.value.voice) {
            is VoiceState.Recording -> v.liveText
            is VoiceState.Transcribing -> v.liveText
            else -> ""
        }
        val key = voiceChatKey ?: return
        val dictated = dictatedText(null, live) ?: return
        drafts[key] = mergeTranscript(voiceBaseDraft, dictated)
        persistDrafts()
        _ui.update { s ->
            s.copy(
                chat = s.chat?.takeIf { draftKey(it.root, it.id) == key }
                    ?.let { it.copy(draftSeed = it.draftSeed + 1) } ?: s.chat,
            )
        }
    }

    fun cancelVoice() {
        val sessionId = voiceSessionId
        resetVoiceUi()
        if (sessionId != null) {
            viewModelScope.launch {
                runCatching { client.request("voice.cancel", JSONObject().put("id", sessionId)) }
            }
        }
    }

    private fun resetVoiceUi() {
        voiceOpJob?.cancel()
        voiceOpJob = null
        voiceChunkChannel?.close()
        voiceChunkChannel = null
        voiceChunkJob?.cancel()
        voiceChunkJob = null
        voiceSessionId = null
        recorder.stop()
        _ui.update { it.copy(voice = VoiceState.Idle) }
    }

    override fun onCleared() {
        resetVoiceUi()
        super.onCleared()
    }

    // ---- drafts ----------------------------------------------------------------------------

    private fun draftKey(root: String, id: String?) = "${_ui.value.activeId}|$root|${id.orEmpty()}"

    private fun loadDrafts() {
        val obj = runCatching { JSONObject(prefs.getString("drafts", null) ?: return) }.getOrNull() ?: return
        obj.keys().forEach { drafts[it] = obj.optString(it) }
    }

    fun persistDrafts() {
        val obj = JSONObject()
        drafts.filterValues { it.isNotBlank() }.forEach { (k, v) -> obj.put(k, v) }
        prefs.edit().putString("drafts", obj.toString()).apply()
    }

    fun draftFor(chat: OpenChat): String = drafts[draftKey(chat.root, chat.id)].orEmpty()

    fun setDraft(chat: OpenChat, text: String) {
        val key = draftKey(chat.root, chat.id)
        if (text.isEmpty()) drafts.remove(key) else drafts[key] = text
    }

    // ---- shared from other apps ------------------------------------------------------------

    /** Text and files sent to oxi from another app: into the open chat, else the next one opened. */
    fun share(text: String?, uris: List<Uri>) {
        if (text.isNullOrBlank() && uris.isEmpty()) return
        if (_ui.value.servers.isEmpty()) return toast("Connect to a computer first")
        _ui.update { s ->
            val old = s.share ?: Share()
            s.copy(share = old.copy(text = listOf(old.text, text.orEmpty().trim()).filter { it.isNotBlank() }.joinToString("\n\n"), loading = old.loading + uris.size))
        }
        // Read them now: the permission to is only lent for as long as this screen lives.
        val context = getApplication<Application>()
        uris.forEach { uri ->
            viewModelScope.launch {
                val files = "file_attachments" in _ui.value.features || _ui.value.conn !is ConnState.Connected
                val result = runCatching { Attachments.load(context, uri, files) }
                val added = listOfNotNull(result.getOrNull())
                _ui.update { s ->
                    val share = s.share
                    // Still waiting for a chat, or already handed to the open one.
                    if (share != null) s.copy(share = share.copy(attachments = share.attachments + added, loading = (share.loading - 1).coerceAtLeast(0)))
                    else s.copy(chat = s.chat?.let { it.copy(attachments = it.attachments + added, attaching = (it.attaching - 1).coerceAtLeast(0)) })
                }
                result.exceptionOrNull()?.let { toast(it.message ?: "Can't attach that") }
            }
        }
        deliverShare()
    }

    fun cancelShare() = _ui.update { it.copy(share = null) }

    private fun deliverShare() {
        val share = _ui.value.share ?: return
        val chat = _ui.value.chat ?: return
        if (share.text.isNotBlank()) {
            val key = draftKey(chat.root, chat.id)
            drafts[key] = listOf(drafts[key].orEmpty(), share.text).filter { it.isNotBlank() }.joinToString("\n\n")
        }
        _ui.update { s ->
            val c = s.chat ?: return@update s
            val given = s.share ?: return@update s
            s.copy(
                share = null,
                chat = c.copy(attachments = c.attachments + given.attachments, attaching = c.attaching + given.loading, draftSeed = c.draftSeed + 1),
            )
        }
    }

    // ---- camera ----------------------------------------------------------------------------

    /** Where the camera app should write the next photo. */
    fun newPhoto(): Uri {
        val context = getApplication<Application>()
        val dir = java.io.File(context.cacheDir, "camera").apply { mkdirs() }
        // Photos left behind by a camera that never came back.
        dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 3600_000L }?.forEach { it.delete() }
        val stamp = java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.US).format(java.util.Date())
        val file = java.io.File(dir, "photo-$stamp.jpg")
        saved["photo"] = file.absolutePath
        return FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    }

    fun photoTaken(ok: Boolean) {
        val context = getApplication<Application>()
        val file = saved.remove<String>("photo")?.let { java.io.File(it) } ?: return
        if (!ok || file.length() == 0L) {
            file.delete()
            return
        }
        attach(listOf(FileProvider.getUriForFile(context, "${context.packageName}.files", file))) { file.delete() }
    }

    // ---- attachments -----------------------------------------------------------------------

    fun attach(uris: List<Uri>, done: () -> Unit = {}) {
        val target = _ui.value.chat ?: return
        if (uris.isEmpty()) return
        val context = getApplication<Application>()
        _ui.update { s -> s.copy(chat = s.chat?.let { it.copy(attaching = it.attaching + uris.size) }) }
        uris.forEach { uri ->
            viewModelScope.launch {
                val files = "file_attachments" in _ui.value.features
                val result = runCatching { Attachments.load(context, uri, files) }
                done()
                _ui.update { s ->
                    val c = s.chat ?: return@update s
                    // Another chat was opened meanwhile.
                    if (c.root != target.root || c.id != target.id) return@update s
                    val added = result.getOrNull()
                    s.copy(chat = c.copy(attaching = (c.attaching - 1).coerceAtLeast(0), attachments = c.attachments + listOfNotNull(added)))
                }
                result.exceptionOrNull()?.let { toast(it.message ?: "Can't attach that") }
            }
        }
    }

    fun removeAttachment(attachment: PendingAttachment) =
        _ui.update { s -> s.copy(chat = s.chat?.let { it.copy(attachments = it.attachments - attachment) }) }

    // ---- images in chats -------------------------------------------------------------------

    private val imageLoads = mutableSetOf<String>()

    fun chatImageKey(chat: String, message: Int, index: Int) = "chat:$chat:$message:$index"
    fun fileImageKey(path: String) = "file:$path"

    fun markdownImageKey(dest: String): String {
        val ep = client.current
        val scope = if (ep != null) "${ep.host}:${ep.port}" else "offline"
        return "md:$scope:${dest.trim()}"
    }

    /** An image attached to user message [message] of the open chat. */
    fun loadChatImage(message: Int, index: Int) {
        val chat = _ui.value.chat ?: return
        val id = chat.id ?: return
        val params = JSONObject().put("root", chat.root).put("chat", id).put("message", message).put("index", index)
        loadImage(chatImageKey(id, message, index)) { client.request("chat.image", params) as JSONObject }
    }

    /** An evidence capture: a file on the server. */
    fun loadFileImage(path: String) {
        val params = JSONObject().put("path", path).put("max", 20_000_000)
        loadImage(fileImageKey(path)) { client.request("fs.read", params) as JSONObject }
    }

    /** An inline Markdown image (`data:`, `https://`, `file://`, or daemon path). */
    fun loadMarkdownImage(dest: String) {
        val key = markdownImageKey(dest)
        if (key in _images.value || !imageLoads.add(key)) return
        val context = getApplication<Application>()
        val chat = _ui.value.chat
        val ep = client.current
        val scope = if (ep != null) "${ep.host}:${ep.port}" else "local"
        val cacheKey = ChatFiles.cacheKey(scope, dest.trim())
        viewModelScope.launch {
            val result = runCatching {
                val bytes = when {
                    ChatFiles.isDataImageUrl(dest) -> {
                        ChatFiles.decodeDataImageUrl(dest) ?: error("Invalid embedded image")
                    }
                    ChatFiles.isSafeHttpsImageUrl(dest) -> withContext(Dispatchers.IO) {
                        ChatFiles.readImageCache(context, cacheKey) ?: ChatFiles.fetchHttpsImage(dest).also {
                            ChatFiles.writeImageCache(context, cacheKey, it)
                        }
                    }
                    else -> {
                        val ref = ChatFiles.parseLocalFileRef(dest) ?: error("Unsupported image path")
                        val cached = withContext(Dispatchers.IO) { ChatFiles.readImageCache(context, cacheKey) }
                        if (cached != null) cached
                        else {
                            val root = chat?.root ?: ""
                            val (fetched, _, _) = fetchChatFileChunked(root, chat?.id, ref.path)
                            withContext(Dispatchers.IO) { ChatFiles.writeImageCache(context, cacheKey, fetched) }
                            fetched
                        }
                    }
                }
                withContext(Dispatchers.Default) {
                    Attachments.bitmapFromBytes(bytes)?.asImageBitmap()
                        ?: error("Could not decode image")
                }
            }
            imageLoads.remove(key)
            val err = result.exceptionOrNull()
            if (err != null) {
                val msg = ChatFiles.formatRemoteFileError(err.message)
                _imageErrors.update { it + (key to msg) }
                _images.update { it + (key to null) }
            } else {
                _imageErrors.update { it - key }
                _images.update { it + (key to result.getOrNull()) }
            }
        }
    }

    /** Retry loading a failed inline Markdown image. */
    fun retryMarkdownImage(dest: String) {
        val key = markdownImageKey(dest)
        _images.update { it - key }
        _imageErrors.update { it - key }
        loadMarkdownImage(dest)
    }

    /** Open a clicked `file://` or absolute path link from a chat message. */
    fun openFileLink(dest: String, onZoom: (ImageBitmap) -> Unit) {
        val ref = ChatFiles.parseLocalFileRef(dest)
        if (ref == null) {
            toast("Unsupported file link")
            return
        }
        val context = getApplication<Application>()
        val chat = _ui.value.chat
        val ep = client.current
        val scope = if (ep != null) "${ep.host}:${ep.port}" else "offline"
        val cacheKey = ChatFiles.cacheKey(scope, ref.path)
        val fileName = ref.path.substringAfterLast('/').substringAfterLast('\\').ifBlank { "file" }
        val isImage = ChatFiles.isImageFileRef(ref.path)
        if (isImage) {
            val mdKey = markdownImageKey(dest)
            _images.value[mdKey]?.let { onZoom(it); return }
        }
        viewModelScope.launch {
            toast(if (isImage) "Loading $fileName…" else "Downloading $fileName…")
            val result = runCatching {
                if (isImage) {
                    val bytes = withContext(Dispatchers.IO) { ChatFiles.readImageCache(context, cacheKey) }
                        ?: run {
                            val (fetched, _, _) = fetchChatFileChunked(chat?.root.orEmpty(), chat?.id, ref.path)
                            withContext(Dispatchers.IO) { ChatFiles.writeImageCache(context, cacheKey, fetched) }
                            fetched
                        }
                    val bitmap = withContext(Dispatchers.Default) {
                        Attachments.bitmapFromBytes(bytes)?.asImageBitmap() ?: error("Could not decode image")
                    }
                    _images.update { it + (markdownImageKey(dest) to bitmap) }
                    _imageErrors.update { it - markdownImageKey(dest) }
                    onZoom(bitmap)
                } else {
                    val (bytes, serverName, serverMime) = fetchChatFileChunked(chat?.root.orEmpty(), chat?.id, ref.path)
                    val safeName = serverName.ifBlank { fileName }
                    val file = withContext(Dispatchers.IO) {
                        ChatFiles.writeOpenableFile(context, cacheKey, safeName, bytes)
                    }
                    val mime = serverMime.ifBlank { ChatFiles.mimeForPath(safeName) }
                    ChatFiles.openFileWithSystem(context, file, mime).getOrThrow()
                }
            }
            result.exceptionOrNull()?.let { err ->
                toast(ChatFiles.formatRemoteFileError(err.message))
            }
        }
    }

    /** Chunked `chat.file` RPC download with strict size enforcement. */
    private suspend fun fetchChatFileChunked(root: String, chatId: String?, path: String): Triple<ByteArray, String, String> {
        val out = java.io.ByteArrayOutputStream()
        var offset = 0L
        var name = ""
        var mime = ""
        while (true) {
            val params = JSONObject()
                .put("path", path)
                .put("offset", offset)
                .put("limit", ChatFiles.CHUNK_BYTES)
                .put("max", ChatFiles.MAX_FILE_BYTES)
            if (root.isNotEmpty()) params.put("root", root)
            if (!chatId.isNullOrEmpty()) params.put("chat", chatId)
            val resp = client.request("chat.file", params) as JSONObject
            val total = resp.optLong("len", 0L)
            if (total > ChatFiles.MAX_FILE_BYTES) error("too_large: exceeds ${ChatFiles.MAX_FILE_BYTES}")
            val chunk = android.util.Base64.decode(resp.optString("data"), android.util.Base64.DEFAULT)
            if (out.size().toLong() + chunk.size > ChatFiles.MAX_FILE_BYTES) {
                error("too_large: exceeds ${ChatFiles.MAX_FILE_BYTES}")
            }
            if (name.isEmpty()) name = resp.optString("name")
            if (mime.isEmpty()) mime = resp.optString("mime")
            out.write(chunk)
            offset += chunk.size
            if (resp.optBoolean("eof", true) || chunk.isEmpty()) break
        }
        return Triple(out.toByteArray(), name, mime)
    }

    private fun loadImage(key: String, fetch: suspend () -> JSONObject) {
        if (key in _images.value || !imageLoads.add(key)) return
        viewModelScope.launch {
            val result = runCatching { fetch() }
            imageLoads.remove(key)
            // Not connected: try again when the image is next on screen.
            if (result.exceptionOrNull()?.message.let { it == "Not connected" || it == "Disconnected" }) return@launch
            val bitmap = result.getOrNull()?.optString("data")?.takeIf { it.isNotEmpty() }?.let { data ->
                withContext(Dispatchers.Default) { Attachments.bitmapFromBase64(data)?.asImageBitmap() }
            }
            _images.update { it + (key to bitmap) }
        }
    }

    fun cancel() = viewModelScope.launch {
        val id = _ui.value.chat?.id ?: return@launch
        runCatching { client.request("cancel", JSONObject().put("chat", id)) }.onFailure { toast(it.message) }
    }

    fun respond(decision: String) = viewModelScope.launch {
        val chat = _ui.value.chat ?: return@launch
        val id = chat.id ?: return@launch
        val params = JSONObject().put("chat", id).put("decision", decision)
        if (decision == "allow_prefix") params.put("prefix", chat.approval?.allowPrefix ?: return@launch)
        runCatching { client.request("approval.respond", params) }.onFailure { toast(it.message) }
    }

    /** Answer the agent's question: [content] of the filled form, or null to decline. */
    fun answer(content: JSONObject?) = viewModelScope.launch {
        val id = _ui.value.chat?.id ?: return@launch
        val response = if (content == null) JSONObject().put("action", "decline")
        else JSONObject().put("action", "accept").put("content", content)
        val params = JSONObject().put("chat", id).put("decision", "elicitation").put("response", response)
        runCatching { client.request("approval.respond", params) }.onFailure { toast(it.message) }
    }

    // ---- git -------------------------------------------------------------------------------

    fun openGit() {
        val root = _ui.value.chat?.root ?: _ui.value.root ?: return
        _ui.update { it.copy(git = GitView(root)) }
        git("refresh", "Reading")
    }

    fun closeGit() = _ui.update { it.copy(git = null) }

    fun closeDiff() = _ui.update { s -> s.copy(git = s.git?.let { g -> g.copy(state = g.state?.copy(diff = null)) }) }

    /** Run a git operation on the server; every one answers with the repository's new state. */
    fun git(op: String, label: String, params: JSONObject = JSONObject(), then: (suspend () -> Unit)? = null) {
        val view = _ui.value.git ?: return
        if (view.busy != null) return
        _ui.update { s -> s.copy(git = s.git?.copy(busy = label, error = null)) }
        viewModelScope.launch {
            val result = runCatching { client.request("git", params.put("root", view.root).put("op", op)) as JSONObject }
            _ui.update { s ->
                val g = s.git?.takeIf { it.root == view.root } ?: return@update s
                val state = result.getOrNull()?.let(::parseGit)
                val old = g.state
                // A diff answers with the diff alone; keep the lists already shown.
                val merged = if (state != null && old != null && (op == "diff" || op == "show_commit")) old.copy(diff = state.diff, error = state.error) else state ?: old
                s.copy(git = g.copy(state = merged, busy = null, error = result.exceptionOrNull()?.message ?: state?.error))
            }
            if (result.isSuccess && result.getOrNull()?.isNull("error") != false) then?.invoke()
        }
    }

    private fun paths(files: List<GitFile>) = JSONObject().put("paths", JSONArray(files.map { it.path }))

    fun gitStage(files: List<GitFile>) = git("stage", "Staging", paths(files))

    fun gitUnstage(files: List<GitFile>) = git("unstage", "Unstaging", paths(files))

    /** Commit what is staged; with nothing staged, everything that changed. */
    fun gitCommit(message: String) {
        val state = _ui.value.git?.state ?: return
        val commit = { git("commit", "Committing", JSONObject().put("message", message.trim())) { toast("Committed") } }
        if (state.staged.isEmpty() && state.unstaged.isNotEmpty()) git("stage", "Staging", paths(state.unstaged)) { commit() }
        else commit()
    }

    fun gitWriteMessage() {
        val view = _ui.value.git ?: return
        if (view.generating) return
        _ui.update { s -> s.copy(git = s.git?.copy(generating = true)) }
        viewModelScope.launch {
            val result = runCatching { client.request("git.commit_message", JSONObject().put("root", view.root)) as JSONObject }
            _ui.update { s ->
                val g = s.git ?: return@update s
                val text = result.getOrNull()?.optString("message").orEmpty()
                if (text.isBlank()) g.copy(generating = false).let { s.copy(git = it) }
                else s.copy(git = g.copy(generating = false, generated = text, generatedSeed = g.generatedSeed + 1))
            }
            result.exceptionOrNull()?.let { toast(it.message) }
        }
    }

    fun setProvider(provider: String, model: String? = null) = viewModelScope.launch {
        val chat = _ui.value.chat ?: return@launch
        val params = JSONObject().put("root", chat.root).put("provider", provider)
        if (model != null) params.put("model", model)
        if (chat.id != null) params.put("chat", chat.id)
        runCatching { client.request("chat.set_config", params) as JSONObject }
            .onSuccess { cfg -> _ui.update { s -> s.copy(chat = s.chat?.copy(config = parseConfig(cfg))) } }
            .onFailure { toast(it.message) }
    }

    fun loadModels(provider: String) = viewModelScope.launch {
        val root = _ui.value.chat?.root ?: _ui.value.root ?: return@launch
        runCatching { client.request("models.list", JSONObject().put("root", root).put("provider", provider)) as JSONObject }
            .onSuccess { obj -> _ui.update { it.copy(models = it.models + (provider to parseModels(obj))) } }
            .onFailure { toast(it.message) }
    }

    fun loadQuota(provider: String) = viewModelScope.launch {
        runCatching { client.request("quota.get", JSONObject().put("provider", provider)) as JSONObject }
            .onSuccess { obj -> _ui.update { it.copy(quota = it.quota + (provider to parseQuota(obj))) } }
    }

    // ---- notifications ---------------------------------------------------------------------

    private fun onNote(note: Note) {
        val p = note.params
        val chatId = p.optString("chat")
        when (note.method) {
            "voice.transcript" -> {
                val id = p.optLong("id", -1L)
                if (id == voiceSessionId) {
                    val text = p.optString("text")
                    _ui.update { s ->
                        val v = s.voice
                        if (v is VoiceState.Recording && text.isNotBlank()) s.copy(voice = v.copy(liveText = text)) else s
                    }
                }
            }
            "voice.error" -> {
                val id = p.optLong("id", -1L)
                if (id == voiceSessionId) {
                    val err = p.optString("error").ifBlank { "Voice input failed" }
                    toast(err)
                }
            }
            "schedules" -> {
                val schedules = parseSchedules(p.optJSONArray("schedules"))
                val info = _ui.value.assistant?.copy(schedules = schedules) ?: return
                _ui.update { it.copy(assistant = info) }
                _ui.value.activeId?.let { AssistantStore.save(getApplication(), it, info) }
            }
            "assistant_memory" -> {
                val memory = parseMemories(p.optJSONArray("memory"))
                val info = _ui.value.assistant?.copy(memory = memory, memorySupported = true) ?: return
                _ui.update { it.copy(assistant = info) }
            }
            "assistant_context" -> {
                val info = _ui.value.assistant ?: return
                val ctx = parseAssistantContext(p.optJSONObject("context")) ?: info.context
                val newChat = p.str("chat")
                val chatChanged = newChat != null && newChat != info.chat
                val updated = info.copy(chat = newChat ?: info.chat, context = ctx)
                _ui.update { it.copy(assistant = updated) }
                if (chatChanged) {
                    _ui.value.activeId?.let { AssistantStore.save(getApplication(), it, updated) }
                    val open = _ui.value.chat
                    if (open != null && open.root == info.root && open.id != newChat &&
                        !open.sending && !open.running && draftFor(open).isBlank()
                    ) {
                        val carried = if (open.id != null && open.messages.isNotEmpty()) {
                            val snap = ArchivedChapter(
                                id = open.id,
                                title = open.title,
                                rotatedAt = System.currentTimeMillis() / 1000L,
                                messages = open.messages,
                                previousChapter = open.previousChapter,
                            )
                            if (open.archivedChapters.any { it.id == snap.id }) open.archivedChapters
                            else open.archivedChapters + snap
                        } else {
                            open.archivedChapters
                        }
                        openAssistant(carryArchived = carried)
                    } else {
                        assistantChanged()
                    }
                }
            }
            "assistant_delivery" -> {
                if (!_ui.value.onAssistant) toast("Assistant: ${p.optString("title")}")
                assistantChanged()
            }
            "workspace_removed" -> {
                if (_ui.value.root == p.optString("path")) openWorkspace(null)
            }
            "settings_changed" -> refreshWorkspaces()
            "chats_changed" -> if (p.optString("root") == _ui.value.root) _ui.value.root?.let { refreshChats(it) }
            "chat_removed" -> {
                _ui.update { s -> s.copy(chats = s.chats.filterNot { it.id == chatId }, chat = s.chat?.takeIf { it.id != chatId }) }
            }
            "chat_reloaded" -> _ui.value.chat?.takeIf { it.id == chatId }?.let { c ->
                viewModelScope.launch { reopen(c.root, chatId) }
            }
            else -> {
                if (note.method == "turn" || note.method == "approval") assistantChanged()
                updateOpenChat(chatId) { c -> applyChatNote(note.method, p, c) }
            }
        }
    }

    private fun applyChatNote(method: String, p: JSONObject, c: OpenChat): OpenChat = when (method) {
        "message" -> {
            val index = p.optInt("index")
            val message = parseMessage(p.getJSONObject("message"))
            when {
                index < c.messages.size -> c.copy(messages = c.messages.toMutableList().also { it[index] = message })
                index == c.messages.size -> c.copy(messages = c.messages + message)
                else -> {
                    // Prompts we didn't see (another client, a queued one): read the chat again.
                    c.id?.let { id -> viewModelScope.launch { reopen(c.root, id) } }
                    c
                }
            }
        }
        "turn" -> c.copy(
            running = p.optBoolean("running").also { running -> if (running) c.id?.let { watch.follow(c.root, it, c.title, running = true) } },
            plan = if (p.has("plan") && p.optBoolean("running") && !p.has("outcome")) p.optBoolean("plan") else c.plan,
            // A turn starting reports the mode it runs in; later notes would undo a choice made
            // on the phone meanwhile for the next prompt.
            evidence = if (p.has("evidence") && p.optBoolean("running") && !p.has("outcome")) p.optBoolean("evidence") else c.evidence,
            queued = p.optInt("queued"),
            error = p.optString("error").takeIf { !p.isNull("error") && it.isNotEmpty() } ?: c.error.takeIf { p.optBoolean("running") },
        )
        "approval" -> c.copy(approval = parseApproval(p.optJSONObject("approval")))
        "status" -> c.copy(status = p.optString("text").takeIf { !p.isNull("text") && it.isNotEmpty() })
        "title" -> if (c.root == _ui.value.assistant?.root) c else c.copy(title = p.optString("title"))
        "config" -> c.copy(config = parseConfig(p.optJSONObject("config")))
        "context" -> c.copy(context = parseContext(p))
        else -> c
    }

    private fun updateOpenChat(id: String, change: (OpenChat) -> OpenChat) {
        if (id.isEmpty()) return
        _ui.update { s ->
            val c = s.chat
            if (c?.id == id) s.copy(chat = change(c)) else s
        }
    }

    fun toast(message: String?) {
        if (message != null) _ui.update { it.copy(toast = message) }
    }

    fun toastShown() = _ui.update { it.copy(toast = null) }
}
