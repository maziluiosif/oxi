package dev.oxi.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject

class VoiceTest {
    @Test
    fun parsesVoiceInfoAndResolvesBackend() {
        val init = JSONObject(
            """
            {
              "features": ["file_attachments", "voice"],
              "voice": {
                "backend": "local",
                "language": "ro",
                "available": ["claude", "codex"]
              }
            }
            """.trimIndent(),
        )
        val info = parseVoiceInfo(init)!!
        assertEquals("local", info.backend)
        assertEquals("ro", info.language)
        assertEquals(listOf("claude", "codex"), info.available)
        // Server default `local` isn't available; falls back to Claude over Codex.
        assertEquals("claude", resolveVoiceBackend(info, null))
        assertEquals("codex", resolveVoiceBackend(info, "codex"))
        // Unavailable preferred backend falls back to available.
        assertEquals("claude", resolveVoiceBackend(info, "local"))
        assertNull(parseVoiceInfo(JSONObject("{}")))
    }

    @Test
    fun mergesTranscriptCleanly() {
        assertEquals("Salut", mergeTranscript("", "  Salut  "))
        assertEquals("Hi Salut", mergeTranscript("Hi", "Salut"))
        assertEquals("Hi\nSalut", mergeTranscript("Hi\n", "Salut"))
        assertEquals("Existing", mergeTranscript("Existing", "   "))
    }

    @Test
    fun rmsLevelTracksAmplitude() {
        val quiet = ByteArray(64)
        assertEquals(0f, rmsLevel(quiet, quiet.size), 0.001f)
        val loud = ByteArray(64) { i -> if (i % 2 == 0) 0xff.toByte() else 0x3f.toByte() }
        assertTrue(rmsLevel(loud, loud.size) > 0.7f)
    }
}

class ComposerSendTest {
    @Test
    fun anEmptyFinalPassKeepsTheLiveText() {
        assertEquals("Final", dictatedText("  Final ", "live"))
        assertEquals("trimite asta", dictatedText("", " trimite asta "))
        assertEquals("trimite asta", dictatedText(null, "trimite asta"))
        assertNull(dictatedText("  ", "   "))
        assertNull(dictatedText(null, ""))
    }

    @Test
    fun aMessageThatCannotGoNowIsRefusedNotDropped() {
        assertNull(sendRefusal("salut", 0, 0, false))
        assertNull(sendRefusal("", 1, 0, false))
        assertEquals("", sendRefusal("  ", 0, 0, false))
        assertTrue(sendRefusal("salut", 0, 1, false)!!.isNotEmpty())
        assertTrue(sendRefusal("salut", 0, 0, true)!!.isNotEmpty())
    }
}

class RemovalCheckTest {
    @Test
    fun parsesWhatDeletingAProjectFolderWouldLose() {
        val clean = parseRemovalCheck(JSONObject("""{"git": true, "unversioned": false, "blockers": [], "busy": false}"""))
        assertTrue(clean.allowsTrash(false))
        val dirty = parseRemovalCheck(JSONObject("""{"blockers": ["2 uncommitted changes (a, b)"], "busy": false}"""))
        assertEquals(listOf("2 uncommitted changes (a, b)"), dirty.blockers)
        assertTrue(!dirty.allowsTrash(true))
        val plain = parseRemovalCheck(JSONObject("""{"unversioned": true, "blockers": []}"""))
        assertTrue(!plain.allowsTrash(false))
        assertTrue(plain.allowsTrash(true))
        assertTrue(!parseRemovalCheck(JSONObject("""{"busy": true}""")).allowsTrash(true))
    }
}
