package dev.oxi.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistantTest {
    private fun delivery(seq: Long) = Delivery(seq, "t$seq", "", false, "c")

    /** The shape of `assistant.get` (src/headless/assistant.rs). */
    @Test
    fun readsTheAnswer() {
        val info = parseAssistant(
            JSONObject(
                """
                {"root": "/home/me/oxi-assistant", "chat": null, "running": true, "approval": {"tool": "bash", "summary": "ls"},
                 "schedules": [
                   {"id": "a", "title": "Report", "prompt": "Write it", "when": "Every day at 08:00", "cron": "0 8 * * *",
                    "enabled": true, "next_run": 200, "last_run": null},
                   {"id": "b", "title": "Off", "prompt": "", "when": "Once", "cron": null,
                    "enabled": false, "next_run": 100, "last_run": 50}],
                 "activity": [{"chat": "x", "root": "/p", "project": "p", "title": "Fix", "approval": true, "mine": true}],
                 "deliveries": [{"seq": 3, "at": 1, "title": "Report", "text": "All good", "failed": false, "chat": "c"}]}
                """
            )
        )
        assertNull(info.chat)
        assertTrue(info.running)
        assertEquals("ls", info.approval?.optString("summary"))
        assertTrue(info.schedules[0].repeats)
        assertFalse(info.schedules[1].repeats)
        assertEquals("a paused schedule does not count", 200L, info.nextRun)
        assertTrue(info.activity.single().approval)
        assertEquals(3L, info.deliveries.single().seq)
        assertFalse(info.memorySupported)
        assertTrue(info.memory.isEmpty())
        assertNull(info.context)
    }

    @Test
    fun readsMemoryAndContextAndSummaryTitles() {
        val info = parseAssistant(
            JSONObject(
                """
                {"root": "/home/me/oxi-assistant", "chat": "/c/s.jsonl",
                 "memory": [
                   {"id": "m1", "section": "open_loop", "key": "Deploy", "content": "Mac mini",
                    "created": 10, "updated": 20, "source": "user"}
                 ],
                 "context": {
                   "estimated_tokens": 4200, "turns": 12, "messages": 24,
                   "compact_at_turns": 24, "compactions": 1, "chapters_rotated": 2,
                   "compacting": false
                 }}
                """
            )
        )
        assertTrue(info.memorySupported)
        assertEquals(1, info.memory.size)
        assertEquals("Open loop", info.memory[0].sectionLabel)
        assertEquals("user", info.memory[0].source)
        assertEquals("12 turns · 4.2k tok · 1x compact · 2 ch.", info.context?.summaryLine())
        assertEquals(
            "Compacting context…",
            info.context?.copy(compacting = true)?.summaryLine(),
        )
        assertEquals("Previous chapter", summaryCardTitle("Continued from previous chapter \u201cOld\u201d\n\nBody"))
        assertEquals("Conversation summary", summaryCardTitle("## Active context\nBody"))
    }

    @Test
    fun onlyNewDeliveriesAreShown() {
        val all = listOf(delivery(4), delivery(5), delivery(6))
        assertEquals(emptyList<Delivery>(), unseen(all, null))
        assertEquals(listOf(6L), unseen(all, 5).map { it.seq })
        assertEquals(emptyList<Delivery>(), unseen(all, 6))
        assertEquals("the server's list started over", listOf(1L), unseen(listOf(delivery(1)), 6).map { it.seq })
    }

    @Test
    fun looksLessAndLessOften() {
        assertEquals(180L, AssistantStore.lookDelay(0))
        assertEquals(360L, AssistantStore.lookDelay(1))
        assertEquals(3600L, AssistantStore.lookDelay(50))
    }

    @Test
    fun parsesChapterLinkAndDividerHelpers() {
        val link = parseChapterLink(
            JSONObject("""{"id": "/c/old.jsonl", "title": "Old chapter", "rotated_at": 1766300000}""")
        )
        assertEquals("/c/old.jsonl", link?.id)
        assertEquals("Old chapter", link?.title)
        assertEquals(1766300000L, link?.rotatedAt)
        assertNull(parseChapterLink(JSONObject("""{"id": "", "title": "Empty"}""")))
        assertNull(parseChapterLink(null))

        val handoff = Message.User(
            text = "Continued from previous chapter \u201cOld\u201d\n\nSummary",
            attachments = emptyList(),
            summary = true,
        )
        val compaction = Message.User(
            text = "## Active context\nSummary",
            attachments = emptyList(),
            summary = true,
        )
        assertTrue(isPreviousChapterHandoff(handoff))
        assertFalse(isPreviousChapterHandoff(compaction))
        assertTrue(chapterDividerLabel(1766300000L).startsWith("New chapter · "))
        assertTrue(chapterDividerLabel(1766300000L).endsWith(" · Context reset"))
        assertEquals("New chapter · Context reset", chapterDividerLabel(0L))

        val activeLink = ChapterLink("/c/ch2.jsonl", "Ch 2", 200L)
        val olderLink = ChapterLink("/c/ch1.jsonl", "Ch 1", 100L)
        val chat = OpenChat(
            root = "/r",
            id = "/c/ch3.jsonl",
            title = "Assistant",
            config = null,
            previousChapter = activeLink,
        )
        assertEquals(activeLink, chat.oldestPreviousChapter)
        val withArchived = chat.copy(
            archivedChapters = listOf(
                ArchivedChapter("/c/ch2.jsonl", "Ch 2", 200L, emptyList(), olderLink)
            )
        )
        assertEquals(olderLink, withArchived.oldestPreviousChapter)
    }

    @Test
    fun assistantPriorityUsesPairedAliasesAndWaitsForIdle() {
        val primary = Server("one", "Mini", "100.0.0.1", 1, "a")
        val backup = Server("two", "Laptop", "100.0.0.2", 1, "b")
        val info = parseAssistant(JSONObject("""{"assistant_hosts":["mini","missing","local","mini"],"fallback_mode":true,"assistant_host":"local"}"""))
        assertTrue(info.fallback)
        assertEquals("local", info.alias)
        assertEquals(listOf(primary, backup), hubOrder(listOf(backup, primary), info.hosts, mapOf("two" to "local")))
        assertFalse(canFailOver(27_999L, false))
        assertFalse(canFailOver(90_000L, true))
        assertTrue(canFailOver(28_000L, false))
        assertEquals(listOf("mini"), parseAssistant(JSONObject("""{"hub_host":"mini"}""")).hosts)
        assertEquals(145L, AssistantStore.nextLookAt(null, pendingWork = true, now = 100L))
    }

    @Test
    fun isolatedHubConnectionAuthenticatesAndSkipsNotifications() {
        java.net.ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { listener ->
            val responder = java.util.concurrent.CompletableFuture.runAsync {
                listener.accept().use { socket ->
                    socket.soTimeout = 4000
                    val input = socket.getInputStream().bufferedReader()
                    val output = socket.getOutputStream().bufferedWriter()
                    for (method in listOf("daemon.hello", "assistant.get")) {
                        val request = JSONObject(input.readLine())
                        assertEquals(method, request.getString("method"))
                        if (method == "daemon.hello") assertEquals("test", request.getJSONObject("params").getString("token"))
                        output.write("{\"method\":\"turn\"}\n")
                        output.write(JSONObject().put("id", request.getInt("id"))
                            .put("result", JSONObject().put("fallback_mode", true)).toString() + "\n")
                        output.flush()
                    }
                }
            }
            HubPeer(Server("test", "test", "127.0.0.1", listener.localPort, "test")).use {
                it.connect()
                assertTrue(parseAssistant(it.call("assistant.get")).fallback)
            }
            responder.get(5, java.util.concurrent.TimeUnit.SECONDS)
        }
    }
}
