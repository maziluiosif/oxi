package dev.oxi.android

import android.content.Context
import android.content.Intent
import android.util.Base64
import androidx.core.content.FileProvider
import java.io.File
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.security.MessageDigest

/** Parsed local/daemon path reference from a Markdown image or `file://` link. */
data class LocalFileRef(val path: String, val line: Int?)

/** One parsed segment inside a Markdown paragraph/item/quote containing inline images. */
sealed interface MdInlineSegment {
    data class Text(val text: String) : MdInlineSegment
    data class Image(val alt: String, val destination: String, val linkUrl: String? = null) : MdInlineSegment
}

/**
 * Pure parsing, caching, and validation helpers for inline Markdown images and `file://` links
 * served by the owning daemon over `chat.file`.
 */
object ChatFiles {
    const val MAX_FILE_BYTES: Long = 20L * 1024L * 1024L
    const val CHUNK_BYTES: Long = 4L * 1024L * 1024L
    const val MAX_HTTPS_IMAGE_BYTES: Long = 10L * 1024L * 1024L
    private const val DISK_CACHE_MAX_BYTES: Long = 120L * 1024L * 1024L

    private val imageExtensions = setOf(
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "heif", "avif",
    )

    private val mimeByExt = mapOf(
        "png" to "image/png",
        "jpg" to "image/jpeg",
        "jpeg" to "image/jpeg",
        "gif" to "image/gif",
        "webp" to "image/webp",
        "bmp" to "image/bmp",
        "heic" to "image/heic",
        "heif" to "image/heif",
        "avif" to "image/avif",
        "pdf" to "application/pdf",
        "md" to "text/markdown",
        "markdown" to "text/markdown",
        "txt" to "text/plain",
        "log" to "text/plain",
        "csv" to "text/csv",
        "tsv" to "text/tab-separated-values",
        "json" to "application/json",
        "yaml" to "application/yaml",
        "yml" to "application/yaml",
        "toml" to "application/toml",
        "xml" to "application/xml",
        "html" to "text/html",
        "htm" to "text/html",
        "docx" to "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" to "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" to "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "mp4" to "video/mp4",
        "mov" to "video/quicktime",
        "webm" to "video/webm",
        "mp3" to "audio/mpeg",
        "wav" to "audio/wav",
        "ogg" to "audio/ogg",
        "m4a" to "audio/mp4",
        "flac" to "audio/flac",
    )

    /** Parse `file://...`, `/abs/...`, `~/...`, or `C:\...` into a normalized daemon path. */
    fun parseLocalFileRef(input: String): LocalFileRef? {
        val trimmed = input.trim().removeSurrounding("<", ">").trim()
        if (trimmed.isEmpty() || '\u0000' in trimmed) return null
        val (body, line) = splitLocation(trimmed)
        if (body.isEmpty() || '\u0000' in body) return null
        val lower = body.lowercase()
        val path = when {
            lower.startsWith("file://") -> {
                val uri = runCatching { URI(body.replace(" ", "%20")) }.getOrNull() ?: return null
                val host = uri.host.orEmpty()
                if (host.isNotEmpty() && !host.equals("localhost", ignoreCase = true)) return null
                val decoded = percentDecode(uri.rawPath ?: return null)
                if (decoded.isEmpty() || '\u0000' in decoded) return null
                stripWindowsDriveSlash(decoded)
            }
            body.startsWith("~/") || body.startsWith("~\\") -> {
                percentDecode(body).takeIf { '\u0000' !in it } ?: return null
            }
            body.startsWith("/") || isWindowsDrivePath(body) -> {
                percentDecode(body).takeIf { '\u0000' !in it } ?: return null
            }
            else -> return null
        }
        return LocalFileRef(path, line)
    }

    fun isSafeHttpsImageUrl(url: String): Boolean {
        val trimmed = url.trim()
        if (!trimmed.lowercase().startsWith("https://")) return false
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return false
        return uri.scheme.equals("https", ignoreCase = true) && !uri.host.isNullOrBlank()
    }

    fun isDataImageUrl(url: String): Boolean =
        url.trim().lowercase().startsWith("data:image/") && ";base64," in url.lowercase()

    fun decodeDataImageUrl(url: String): ByteArray? {
        val rest = url.trim().let { if (it.startsWith("data:", ignoreCase = true)) it.substring(5) else return null }
        val comma = rest.indexOf(',')
        if (comma < 0) return null
        val header = rest.substring(0, comma).lowercase()
        if (!header.startsWith("image/") || "base64" !in header) return null
        val payload = rest.substring(comma + 1).trim()
        return runCatching { Base64.decode(payload, Base64.DEFAULT) }.getOrNull()
    }

    fun isImageFileRef(path: String): Boolean {
        val ext = path.substringAfterLast('/', path).substringAfterLast('\\')
            .substringAfterLast('.', "").lowercase()
        return ext in imageExtensions
    }

    fun mimeForPath(path: String): String {
        val ext = path.substringAfterLast('/', path).substringAfterLast('\\')
            .substringAfterLast('.', "").lowercase()
        return mimeByExt[ext] ?: "application/octet-stream"
    }

    fun sanitizeCacheFileName(name: String): String {
        val raw = name.substringAfterLast('/').substringAfterLast('\\')
        val cleaned = raw.map { c ->
            if (c in "/\\:*?\"<>|\u0000" || c.isISOControl()) '_' else c
        }.joinToString("").trim(' ', '.')
        return if (cleaned.isEmpty() || cleaned == "..") "file" else cleaned.take(180)
    }

    fun cacheKey(scope: String, target: String): String {
        val md = MessageDigest.getInstance("SHA-256")
        val digest = md.digest("$scope\u0000$target".toByteArray(Charsets.UTF_8))
        return digest.take(12).joinToString("") { "%02x".format(it) }
    }

    fun displayLabel(alt: String, destination: String): String {
        val trimmedAlt = alt.trim()
        if (trimmedAlt.isNotEmpty()) return trimmedAlt
        val parsed = parseLocalFileRef(destination)?.path ?: destination
        return parsed.substringAfterLast('/').substringAfterLast('\\').ifBlank { destination }
    }

    fun formatRemoteFileError(error: String?): String {
        val raw = error.orEmpty()
        val lower = raw.lowercase()
        return when {
            lower.startsWith("not_found:") -> "File not found on server"
            lower.startsWith("access_denied:") && "sensitive" in lower -> "Access denied: sensitive file blocked"
            lower.startsWith("access_denied:") && "file type" in lower -> "Access denied: file type not allowed"
            lower.startsWith("access_denied:") && "outside allowed" in lower -> "Access denied: outside allowed folders"
            lower.startsWith("access_denied:") -> "Access denied on server"
            lower.startsWith("too_large:") -> "File is too large (max 20 MB)"
            "unknown method" in lower -> "Update oxi on the server to view chat files"
            "not connected" in lower || "disconnected" in lower -> "Server is offline"
            raw.isNotBlank() -> raw
            else -> "Could not load file"
        }
    }

    /**
     * Split a Markdown text block into alternating text and inline image segments, supporting:
     * - `![alt](/path/to/image.jpg)`
     * - `![alt](file:///path/to/image%201.jpg)`
     * - `![alt](</path with spaces/img.png>)`
     * - `[![alt](img.png)](https://example.com)`
     * - escaped `\![not an image](x)`
     */
    fun splitInlineImages(text: String): List<MdInlineSegment> {
        val out = mutableListOf<MdInlineSegment>()
        val buf = StringBuilder()
        fun flushText() {
            if (buf.isNotEmpty()) {
                out += MdInlineSegment.Text(buf.toString())
                buf.clear()
            }
        }
        var i = 0
        while (i < text.length) {
            // Skip inline code spans so literal Markdown examples stay text.
            if (text[i] == '`') {
                val ticks = text.drop(i).takeWhile { it == '`' }.length
                val end = text.indexOf("`".repeat(ticks), i + ticks)
                if (end >= 0) {
                    buf.append(text, i, end + ticks)
                    i = end + ticks
                    continue
                }
            }
            if (text[i] == '\\' && i + 1 < text.length) {
                buf.append(text, i, i + 2)
                i += 2
                continue
            }
            // Linked image: `[![alt](img)](link)`
            if (text.startsWith("[![", i)) {
                val parsed = parseLinkedImage(text, i)
                if (parsed != null) {
                    flushText()
                    out += parsed.first
                    i = parsed.second
                    continue
                }
            }
            if (text.startsWith("![", i)) {
                val parsed = parseImage(text, i)
                if (parsed != null) {
                    flushText()
                    out += MdInlineSegment.Image(parsed.alt, parsed.dest)
                    i = parsed.nextIndex
                    continue
                }
            }
            buf.append(text[i])
            i++
        }
        flushText()
        return out
    }

    private data class ParsedImage(val alt: String, val dest: String, val nextIndex: Int)

    private fun parseLinkedImage(text: String, start: Int): Pair<MdInlineSegment.Image, Int>? {
        val img = parseImage(text, start + 1) ?: return null
        if (!text.startsWith("](", img.nextIndex)) return null
        val dest = parseDestination(text, img.nextIndex + 2) ?: return null
        return MdInlineSegment.Image(img.alt, img.dest, dest.first) to dest.second
    }

    private fun parseImage(text: String, start: Int): ParsedImage? {
        if (!text.startsWith("![", start)) return null
        val closeBracket = findClosingBracket(text, start + 2) ?: return null
        if (closeBracket + 1 >= text.length || text[closeBracket + 1] != '(') return null
        val alt = text.substring(start + 2, closeBracket)
        val dest = parseDestination(text, closeBracket + 2) ?: return null
        return ParsedImage(alt, dest.first, dest.second)
    }

    private fun findClosingBracket(text: String, from: Int): Int? {
        var depth = 0
        var i = from
        while (i < text.length) {
            when {
                text[i] == '\\' && i + 1 < text.length -> i += 2
                text[i] == '[' -> { depth++; i++ }
                text[i] == ']' -> {
                    if (depth == 0) return i
                    depth--
                    i++
                }
                else -> i++
            }
        }
        return null
    }

    /** Parse a Markdown link/image destination starting right after `(`, returning `(dest, indexAfterParen)`. */
    private fun parseDestination(text: String, from: Int): Pair<String, Int>? {
        var i = from
        while (i < text.length && text[i].isWhitespace()) i++
        if (i >= text.length) return null
        if (text[i] == '<') {
            val endAngle = text.indexOf('>', i + 1)
            if (endAngle < 0) return null
            val dest = text.substring(i + 1, endAngle).trim()
            val closeParen = text.indexOf(')', endAngle + 1)
            if (closeParen < 0 || dest.isEmpty()) return null
            return dest to (closeParen + 1)
        }
        var parenDepth = 0
        val start = i
        while (i < text.length) {
            val c = text[i]
            when {
                c == '\\' && i + 1 < text.length -> i += 2
                c == '(' -> { parenDepth++; i++ }
                c == ')' -> {
                    if (parenDepth == 0) {
                        val dest = text.substring(start, i).trim().substringBefore(' ')
                        return if (dest.isEmpty()) null else dest to (i + 1)
                    }
                    parenDepth--
                    i++
                }
                c.isWhitespace() -> {
                    val closeParen = text.indexOf(')', i)
                    if (closeParen < 0) return null
                    val dest = text.substring(start, i).trim()
                    return if (dest.isEmpty()) null else dest to (closeParen + 1)
                }
                else -> i++
            }
        }
        return null
    }

    private fun splitLocation(link: String): Pair<String, Int?> {
        val hash = link.indexOf('#')
        val withoutFrag = if (hash >= 0) link.substring(0, hash) else link
        val fragLine = if (hash >= 0) parseFragmentLine(link.substring(hash + 1)) else null
        val (body, suffixLine) = splitLineSuffix(withoutFrag)
        return body to (suffixLine ?: fragLine)
    }

    private fun parseFragmentLine(fragment: String): Int? {
        val digits = fragment.trimStart('L', 'l').takeWhile { it in '0'..'9' }
        return digits.toIntOrNull()?.takeIf { it > 0 }
    }

    private fun splitLineSuffix(body: String): Pair<String, Int?> {
        val parts = body.split(':')
        if (parts.size >= 3) {
            val last = parts.last()
            val prev = parts[parts.size - 2]
            if (last.isNotEmpty() && last.all { it in '0'..'9' } && prev.isNotEmpty() && prev.all { it in '0'..'9' }) {
                val prefix = body.substring(0, body.length - last.length - prev.length - 2)
                if (prefix.isNotEmpty()) return prefix to prev.toIntOrNull()
            }
        }
        if (parts.size >= 2) {
            val last = parts.last()
            if (last.isNotEmpty() && last.all { it in '0'..'9' }) {
                val prefix = body.substring(0, body.length - last.length - 1)
                if (prefix.isNotEmpty() && !(isWindowsDrivePath(body) && prefix.length == 1)) {
                    return prefix to last.toIntOrNull()
                }
            }
        }
        return body to null
    }

    private fun isWindowsDrivePath(text: String): Boolean =
        text.length >= 3 && text[0].isLetter() && text[1] == ':' && (text[2] == '\\' || text[2] == '/')

    private fun stripWindowsDriveSlash(path: String): String =
        if (path.length >= 4 && path[0] == '/' && path[1].isLetter() && path[2] == ':' && (path[3] == '/' || path[3] == '\\')) {
            path.substring(1)
        } else {
            path
        }

    fun percentDecode(input: String): String {
        if ('%' !in input) return input
        val bytes = input.toByteArray(Charsets.UTF_8)
        val out = ByteArray(bytes.size)
        var i = 0
        var n = 0
        while (i < bytes.size) {
            if (bytes[i] == '%'.code.toByte() && i + 2 < bytes.size) {
                val hi = hexVal(bytes[i + 1])
                val lo = hexVal(bytes[i + 2])
                if (hi >= 0 && lo >= 0) {
                    out[n++] = ((hi shl 4) or lo).toByte()
                    i += 3
                    continue
                }
            }
            out[n++] = bytes[i++]
        }
        return runCatching { String(out, 0, n, Charsets.UTF_8) }.getOrElse { input }
    }

    private fun hexVal(b: Byte): Int = when (val c = b.toInt().toChar()) {
        in '0'..'9' -> c - '0'
        in 'a'..'f' -> c - 'a' + 10
        in 'A'..'F' -> c - 'A' + 10
        else -> -1
    }

    // ---- Android disk cache & opening ----------------------------------------------------------

    fun readImageCache(context: Context, key: String): ByteArray? {
        val file = File(File(context.cacheDir, "chat-images"), key)
        if (!file.isFile || file.length() <= 0 || file.length() > MAX_FILE_BYTES) return null
        return runCatching { file.readBytes() }.getOrNull()
    }

    fun writeImageCache(context: Context, key: String, bytes: ByteArray) {
        val dir = File(context.cacheDir, "chat-images").apply { mkdirs() }
        val tmp = File(dir, "$key.tmp")
        val dst = File(dir, key)
        runCatching {
            tmp.writeBytes(bytes)
            if (!tmp.renameTo(dst)) {
                dst.writeBytes(bytes)
                tmp.delete()
            }
        }
        pruneCacheDir(dir)
    }

    fun writeOpenableFile(context: Context, key: String, fileName: String, bytes: ByteArray): File {
        val dir = File(File(context.cacheDir, "chat-files"), key).apply { mkdirs() }
        val safeName = sanitizeCacheFileName(fileName)
        val tmp = File(dir, "$safeName.tmp")
        val dst = File(dir, safeName)
        tmp.writeBytes(bytes)
        if (!tmp.renameTo(dst)) {
            dst.writeBytes(bytes)
            tmp.delete()
        }
        pruneCacheDir(File(context.cacheDir, "chat-files"))
        return dst
    }

    fun readOpenableFile(context: Context, key: String, fileName: String): File? {
        val file = File(File(context.cacheDir, "chat-files"), "$key/${sanitizeCacheFileName(fileName)}")
        return file.takeIf { it.isFile && it.length() > 0 && it.length() <= MAX_FILE_BYTES }
    }

    fun openFileWithSystem(context: Context, file: File, mime: String): Result<Unit> = runCatching {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        val view = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        if (view.resolveActivity(context.packageManager) != null) {
            context.startActivity(view)
        } else {
            val share = Intent(Intent.ACTION_SEND)
                .setType(mime)
                .putExtra(Intent.EXTRA_STREAM, uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            val chooser = Intent.createChooser(share, file.name)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            context.startActivity(chooser)
        }
    }

    /** Fetch an `https://` image safely (enforces HTTPS even across redirects and size cap). */
    fun fetchHttpsImage(url: String): ByteArray {
        var current = url.trim()
        var redirects = 0
        while (redirects < 5) {
            require(isSafeHttpsImageUrl(current)) { "Only HTTPS image URLs are allowed" }
            val conn = (URL(current).openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 15_000
                instanceFollowRedirects = false
                requestMethod = "GET"
            }
            try {
                val code = conn.responseCode
                if (code in 300..399) {
                    val loc = conn.getHeaderField("Location") ?: error("Invalid redirect")
                    current = URL(URL(current), loc).toString()
                    redirects++
                    continue
                }
                if (code !in 200..299) error("HTTP $code")
                val len = conn.contentLengthLong
                if (len > MAX_HTTPS_IMAGE_BYTES) error("Image too large (max 10 MB)")
                conn.inputStream.use { input ->
                    val out = java.io.ByteArrayOutputStream()
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        if (out.size().toLong() + n > MAX_HTTPS_IMAGE_BYTES) {
                            error("Image too large (max 10 MB)")
                        }
                        out.write(buf, 0, n)
                    }
                    return out.toByteArray()
                }
            } finally {
                conn.disconnect()
            }
        }
        error("Too many redirects")
    }

    private fun pruneCacheDir(root: File) {
        if (!root.isDirectory) return
        val files = root.walkTopDown().filter { it.isFile }.toList()
        var total = files.sumOf { it.length() }
        if (total <= DISK_CACHE_MAX_BYTES) return
        for (f in files.sortedBy { it.lastModified() }) {
            if (total <= DISK_CACHE_MAX_BYTES) break
            val len = f.length()
            if (f.delete()) total -= len
        }
    }
}
