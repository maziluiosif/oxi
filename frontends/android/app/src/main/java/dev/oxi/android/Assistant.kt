package dev.oxi.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** Something the assistant does by itself at set times (src/assistant/schedule.rs). */
data class Schedule(
    val id: String,
    val title: String,
    val prompt: String,
    /** "Every day at 08:00", "Once". */
    val whenText: String,
    val repeats: Boolean,
    val enabled: Boolean,
    val nextRun: Long?,
    val lastRun: Long?,
)

/** A saved fact, preference, open loop or on-demand note (src/assistant/memory.rs). */
data class MemoryEntry(
    val id: String,
    val section: String,
    val key: String,
    val content: String,
    val created: Long = 0,
    val updated: Long = 0,
    val source: String = "assistant",
) {
    val sectionLabel: String
        get() = when (section) {
            "profile" -> "Profile"
            "open_loop" -> "Open loop"
            "project" -> "Project"
            "note" -> "Note"
            else -> section
        }
}

/** Context lifecycle snapshot for the assistant chat (src/assistant/context.rs). */
data class AssistantContext(
    val estimatedTokens: Long = 0,
    val turns: Int = 0,
    val messages: Int = 0,
    val compactAtTurns: Int = 0,
    val compactions: Int = 0,
    val chaptersRotated: Int = 0,
    val compacting: Boolean = false,
) {
    fun summaryLine(): String {
        if (compacting) return "Compacting context\u2026"
        val tokens = if (estimatedTokens >= 1_000) {
            String.format(java.util.Locale.US, "%.1fk tok", estimatedTokens / 1_000.0)
        } else {
            "$estimatedTokens tok"
        }
        return buildList {
            add("$turns turns")
            add(tokens)
            if (compactions > 0) add("${compactions}x compact")
            if (chaptersRotated > 0) add("$chaptersRotated ch.")
        }.joinToString(" \u00b7 ")
    }
}

/** A chat of some project that works now, or waits for the user. [mine]: the assistant started it. */
data class Activity(val chat: String, val root: String, val project: String, val title: String, val approval: Boolean, val mine: Boolean)

/** An answer the assistant gave on its own: a schedule's run, or a report on work it started. */
data class Delivery(val seq: Long, val title: String, val text: String, val failed: Boolean, val chat: String)

/** `assistant.get`. [chat]: the conversation to go on with; null before the first one. */
data class AssistantInfo(
    val root: String,
    val chat: String?,
    val running: Boolean = false,
    /** What its conversation waits for the user to allow or answer. */
    val approval: JSONObject? = null,
    val schedules: List<Schedule> = emptyList(),
    val memory: List<MemoryEntry> = emptyList(),
    val memorySupported: Boolean = false,
    val context: AssistantContext? = null,
    val activity: List<Activity> = emptyList(),
    val deliveries: List<Delivery> = emptyList(),
    val hosts: List<String> = emptyList(),
    val alias: String = "",
    val fallback: Boolean = false,
) {
    /** Unix seconds of the next scheduled run. */
    val nextRun: Long? get() = schedules.filter { it.enabled }.mapNotNull { it.nextRun }.minOrNull()
    /** Whether the assistant itself is running or waits on work it delegated. */
    val hasPendingWork: Boolean get() = running || activity.any { it.mine }
}

fun parseMemories(arr: JSONArray?): List<MemoryEntry> = arr.objects().map {
    MemoryEntry(
        id = it.optString("id"),
        section = it.optString("section", "profile"),
        key = it.optString("key"),
        content = it.optString("content"),
        created = it.optLong("created"),
        updated = it.optLong("updated"),
        source = it.optString("source", "assistant"),
    )
}

fun parseAssistantContext(obj: JSONObject?): AssistantContext? = obj?.let {
    AssistantContext(
        estimatedTokens = it.optLong("estimated_tokens"),
        turns = it.optInt("turns"),
        messages = it.optInt("messages"),
        compactAtTurns = it.optInt("compact_at_turns"),
        compactions = it.optInt("compactions"),
        chaptersRotated = it.optInt("chapters_rotated"),
        compacting = it.optBoolean("compacting"),
    )
}

/** Label shown on a collapsed summary card in the transcript. */
fun summaryCardTitle(text: String): String =
    if (text.trimStart().startsWith("Continued from previous chapter")) "Previous chapter"
    else "Conversation summary"

/** Whether [message] is the synthetic index-0 handoff summary created on chapter rotation. */
fun isPreviousChapterHandoff(message: Message): Boolean =
    message is Message.User && message.summary &&
        message.text.trimStart().startsWith("Continued from previous chapter")

/** Short non-interactive label for the chapter rotation divider bar. */
fun chapterDividerLabel(rotatedAt: Long): String {
    if (rotatedAt > 0L) {
        val fmt = java.text.SimpleDateFormat("MMM d", java.util.Locale.getDefault())
        val date = fmt.format(java.util.Date(rotatedAt * 1000L))
        return "New chapter \u00b7 $date \u00b7 Context reset"
    }
    return "New chapter \u00b7 Context reset"
}

fun parseSchedules(arr: JSONArray?): List<Schedule> = arr.objects().map {
    Schedule(
        id = it.optString("id"),
        title = it.optString("title"),
        prompt = it.optString("prompt"),
        whenText = it.optString("when"),
        repeats = !it.isNull("cron"),
        enabled = it.optBoolean("enabled"),
        nextRun = if (it.isNull("next_run")) null else it.optLong("next_run"),
        lastRun = if (it.isNull("last_run")) null else it.optLong("last_run"),
    )
}

fun parseDelivery(o: JSONObject) =
    Delivery(o.optLong("seq"), o.optString("title"), o.optString("text"), o.optBoolean("failed"), o.optString("chat"))

fun parseAssistant(o: JSONObject): AssistantInfo = AssistantInfo(
    root = o.optString("root"),
    chat = o.str("chat"),
    fallback = o.optBoolean("fallback_mode"),
    alias = o.optString("assistant_host"),
    hosts = o.optJSONArray("assistant_hosts")?.let { a -> List(a.length()) { a.getString(it) } }
        ?: listOfNotNull(o.str("hub_host")),
    running = o.optBoolean("running"),
    approval = o.optJSONObject("approval"),
    schedules = parseSchedules(o.optJSONArray("schedules")),
    memory = parseMemories(o.optJSONArray("memory")),
    memorySupported = o.has("memory") && !o.isNull("memory"),
    context = parseAssistantContext(o.optJSONObject("context")),
    activity = o.optJSONArray("activity").objects().map {
        Activity(it.optString("chat"), it.optString("root"), it.optString("project"), it.optString("title"), it.optBoolean("approval"), it.optBoolean("mine"))
    },
    deliveries = o.optJSONArray("deliveries").objects().map(::parseDelivery),
)

/** What an approval asks, in words. */
fun approvalTitle(tool: String): String = when (tool) {
    "start_work" -> "Start work?"
    "message_chat" -> "Send to that chat?"
    else -> "Allow $tool?"
}

/** The deliveries not shown yet, given the last one that was; null when there is no telling. */
fun unseen(deliveries: List<Delivery>, seen: Long?): List<Delivery> = when {
    // The first look at this server: what came before the app knew of it is old news.
    seen == null -> emptyList()
    // The server's list started over.
    deliveries.isNotEmpty() && deliveries.last().seq < seen -> deliveries
    else -> deliveries.filter { it.seq > seen }
}

/**
 * What the phone remembers of each server's assistant: where its chat is, so the app opens on it
 * before it is connected, which deliveries were shown, and when to look for the next one.
 *
 * There is no push service in between: the phone knows when a schedule runs, wakes up shortly
 * after and asks the server.
 */
object AssistantStore {
    private const val FIRST_LOOK_SECS = 45L
    private const val NEXT_LOOK_SECS = 180L
    private const val MAX_LOOK_SECS = 3600L

    fun load(context: Context, server: String): AssistantInfo? {
        val prefs = ServerStore.prefs(context)
        val root = prefs.getString("assistant_root:$server", null) ?: return null
        val names = JSONArray(prefs.getString("assistant_hosts", "[]"))
        return AssistantInfo(root, prefs.getString("assistant_chat:$server", null),
            hosts = List(names.length()) { names.getString(it) }, fallback = prefs.getBoolean("assistant_fallback:$server", false))
    }

    fun save(context: Context, server: String, info: AssistantInfo) {
        AssistantHub.remember(context, server, info)
        ServerStore.prefs(context).edit()
            .putBoolean("assistant_fallback:$server", info.fallback)
            .putString("assistant_root:$server", info.root)
            .putString("assistant_chat:$server", info.chat)
            .remove("assistant_tries:$server")
            .apply()
        plan(context, server, info.nextRun, System.currentTimeMillis() / 1000, pendingWork = info.hasPendingWork)
    }

    fun forget(context: Context, server: String) {
        ServerStore.prefs(context).edit()
            .remove("assistant_root:$server").remove("assistant_chat:$server")
            .remove("assistant_seen:$server").remove("assistant_next:$server").apply()
        alarm(context, null)
    }

    fun seen(context: Context, server: String): Long? =
        ServerStore.prefs(context).getLong("assistant_seen:$server", -1).takeIf { it >= 0 }

    fun markSeen(context: Context, server: String, deliveries: List<Delivery>) {
        ServerStore.prefs(context).edit().putLong("assistant_seen:$server", deliveries.lastOrNull()?.seq ?: 0).apply()
    }

    /** Look at the server a little after [nextRun], or soon while [pendingWork] is active. */
    fun plan(context: Context, server: String, nextRun: Long?, now: Long, pendingWork: Boolean = false) {
        val at = nextLookAt(nextRun, pendingWork, now)
        ServerStore.prefs(context).edit().apply { if (at == null) remove("assistant_next:$server") else putLong("assistant_next:$server", at) }.apply()
        alarm(context, at)
    }

    internal fun nextLookAt(nextRun: Long?, pendingWork: Boolean, now: Long): Long? {
        val scheduled = nextRun?.let { maxOf(it, now) + FIRST_LOOK_SECS }
        if (!pendingWork) return scheduled
        val soon = now + FIRST_LOOK_SECS
        return if (scheduled == null) soon else minOf(scheduled, soon)
    }

    /** The run is not over yet, or the computer is off: look again, less and less often. */
    fun lookAgain(context: Context, server: String) {
        val prefs = ServerStore.prefs(context)
        val tries = prefs.getInt("assistant_tries:$server", 0)
        val at = System.currentTimeMillis() / 1000 + lookDelay(tries)
        prefs.edit().putLong("assistant_next:$server", at).putInt("assistant_tries:$server", tries + 1).apply()
        alarm(context, at)
    }

    internal fun lookDelay(tries: Int): Long = minOf(NEXT_LOOK_SECS shl tries.coerceIn(0, 5), MAX_LOOK_SECS)

    /** Alarms do not outlive a restart of the phone. */
    fun restore(context: Context) {
        val at = AssistantHub.order(context).map { ServerStore.prefs(context).getLong("assistant_next:${it.id}", 0) }
            .filter { it > 0 }.minOrNull() ?: return
        if (at > 0) alarm(context, maxOf(at, System.currentTimeMillis() / 1000 + 30))
    }

    /** A few minutes early or late is fine, so no exact alarm (and no permission for one). */
    private fun alarm(context: Context, at: Long?) {
        val manager = context.getSystemService(AlarmManager::class.java) ?: return
        val intent = PendingIntent.getBroadcast(
            context, 0, Intent(context, AssistantAlarm::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        if (at == null) manager.cancel(intent)
        else manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at * 1000, intent)
    }
}

/** A schedule was due (or the phone restarted): fetch the answer in a job, which gets the time. */
class AssistantAlarm : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> return AssistantStore.restore(context)
        }
        val job = JobInfo.Builder(JOB, ComponentName(context, AssistantJob::class.java))
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
        if (Build.VERSION.SDK_INT >= 31) job.setExpedited(true)
        context.getSystemService(JobScheduler::class.java)?.schedule(job.build())
    }

    private companion object {
        const val JOB = 7
    }
}

/** Reads what the assistant delivered and notifies; waits a while when it is still at it. */
class AssistantJob : JobService() {
    private var work: Job? = null

    override fun onStartJob(params: JobParameters): Boolean {
        val app = application as OxiApp
        work = app.scope.launch {
            AssistantHub.discover(app)
            val order = AssistantHub.order(app)
            val started = android.os.SystemClock.elapsedRealtime()
            for ((index, server) in order.withIndex()) {
                if (index == 1) delay((28_000 - (android.os.SystemClock.elapsedRealtime() - started)).coerceAtLeast(0))
                val info = AssistantHub.read(server) ?: continue
                if (index > 0 && !info.fallback) continue
                app.watch.deliver(info.deliveries, server.id, info.root)
                if (info.chat != null && info.approval != null) {
                    app.watch.waiting(info.root, info.chat, info.approval, server.id)
                }
                AssistantStore.save(app, server.id, info)
                if (index > 0 || info.fallback) AssistantStore.lookAgain(app, server.id)
                else {
                    val active = ServerStore.active(app)
                    if (active != null && active != server && active in order && AssistantStore.load(app, active.id)?.fallback == true) {
                        runCatching { AssistantHub.reconcile(server, active) }
                            .onFailure { AssistantStore.lookAgain(app, active.id) }
                    }
                }
                jobFinished(params, false)
                return@launch
            }
            order.firstOrNull()?.let { AssistantStore.lookAgain(app, it.id) }
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        work?.cancel()
        AssistantHub.order(this).firstOrNull()?.let { AssistantStore.lookAgain(this, it.id) }
        return false
    }
}
