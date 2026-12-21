package dev.oxi.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatFilesTest {
    @Test
    fun parsesLocalAndFileUriReferences() {
        val raw = "/Users/manu/.gemini/antigravity-cli/brain/e635528f-214d-4c2c-a671-298176ebe45f/floating_island_cabin_paper_lanterns_1797861895831.jpg"
        assertEquals(LocalFileRef(raw, null), ChatFiles.parseLocalFileRef(raw))
        assertEquals(LocalFileRef(raw, null), ChatFiles.parseLocalFileRef("file://$raw"))
        assertEquals(
            LocalFileRef("/Users/manu/my pics/img (1).png", null),
            ChatFiles.parseLocalFileRef("file:///Users/manu/my%20pics/img%20(1).png"),
        )
        assertEquals(
            LocalFileRef("/Users/manu/src/main.rs", 42),
            ChatFiles.parseLocalFileRef("file:///Users/manu/src/main.rs#L42"),
        )
        assertEquals(
            LocalFileRef("~/Pictures/shot.png", null),
            ChatFiles.parseLocalFileRef("~/Pictures/shot.png"),
        )
        assertEquals(
            LocalFileRef("C:/Users/me/pic.png", null),
            ChatFiles.parseLocalFileRef("file:///C:/Users/me/pic.png"),
        )

        assertNull(ChatFiles.parseLocalFileRef("https://example.com/a.png"))
        assertNull(ChatFiles.parseLocalFileRef("http://example.com/a.png"))
        assertNull(ChatFiles.parseLocalFileRef("data:image/png;base64,AAAA"))
        assertNull(ChatFiles.parseLocalFileRef("javascript:alert(1)"))
        assertNull(ChatFiles.parseLocalFileRef("relative/a.png"))
        assertNull(ChatFiles.parseLocalFileRef("/tmp/a\u0000b.png"))
        assertNull(ChatFiles.parseLocalFileRef("file://evil.example/etc/passwd"))
    }

    @Test
    fun splitsInlineMarkdownImagesIncludingReportedCase() {
        val path = "/Users/manu/.gemini/antigravity-cli/brain/e635528f-214d-4c2c-a671-298176ebe45f/floating_island_cabin_paper_lanterns_1797861895831.jpg"
        val src = "Iată imaginea:\n![Cabană pe o insulă plutitoare la apus]($path)\nȘi linkul: [floating.jpg](file://$path)"
        val segments = ChatFiles.splitInlineImages(src)
        assertEquals(3, segments.size)
        assertEquals(MdInlineSegment.Text("Iată imaginea:\n"), segments[0])
        assertEquals(
            MdInlineSegment.Image("Cabană pe o insulă plutitoare la apus", path),
            segments[1],
        )
        assertTrue((segments[2] as MdInlineSegment.Text).text.contains("[floating.jpg](file://"))
    }

    @Test
    fun handlesAngleBracketsEscapesCodeSpansAndLinkedImages() {
        assertEquals(
            listOf(MdInlineSegment.Image("pic", "/a b/c.png")),
            ChatFiles.splitInlineImages("![pic](</a b/c.png>)"),
        )
        assertEquals(
            listOf(MdInlineSegment.Image("thumb", "/a.png", "https://example.com")),
            ChatFiles.splitInlineImages("[![thumb](/a.png)](https://example.com)"),
        )
        assertEquals(
            listOf(MdInlineSegment.Text("Use `![alt](/path.png)` syntax")),
            ChatFiles.splitInlineImages("Use `![alt](/path.png)` syntax"),
        )
        assertEquals(
            listOf(MdInlineSegment.Text("\\![not](/a.png)")),
            ChatFiles.splitInlineImages("\\![not](/a.png)"),
        )
    }

    @Test
    fun validatesHttpsAndExtensionsAndFormatsErrors() {
        assertTrue(ChatFiles.isSafeHttpsImageUrl("https://example.com/pic.png"))
        assertFalse(ChatFiles.isSafeHttpsImageUrl("http://example.com/pic.png"))
        assertFalse(ChatFiles.isSafeHttpsImageUrl("file:///tmp/pic.png"))
        assertTrue(ChatFiles.isImageFileRef("/tmp/a.JPG"))
        assertFalse(ChatFiles.isImageFileRef("/tmp/report.pdf"))
        assertEquals("a_b_c__.png", ChatFiles.sanitizeCacheFileName("a/b:c*?.png"))
        assertEquals("file", ChatFiles.sanitizeCacheFileName(".."))
        assertTrue(ChatFiles.formatRemoteFileError("not_found: /x").contains("not found"))
        assertTrue(ChatFiles.formatRemoteFileError("access_denied: sensitive").contains("sensitive"))
        assertTrue(ChatFiles.formatRemoteFileError("too_large: 99").contains("too large"))
        assertTrue(ChatFiles.formatRemoteFileError("unknown method: chat.file").contains("Update oxi"))
        assertTrue(ChatFiles.formatRemoteFileError("Not connected").contains("offline"))
    }
}
