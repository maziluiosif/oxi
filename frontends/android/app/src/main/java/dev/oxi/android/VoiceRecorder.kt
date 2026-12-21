package dev.oxi.android

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.util.Base64
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.math.log10
import kotlin.math.sqrt

/**
 * Records 16 kHz mono signed 16-bit little-endian PCM from the microphone and emits ~200 ms
 * base64 chunks to send to the server's `voice.chunk` RPC.
 */
class VoiceRecorder {
    companion object {
        const val SAMPLE_RATE = 16_000
        private const val CHUNK_BYTES = SAMPLE_RATE * 2 / 5 // 200 ms (6,400 bytes s16le)
    }

    private val running = AtomicBoolean(false)
    @Volatile private var recorder: AudioRecord? = null
    @Volatile private var worker: Thread? = null

    @SuppressLint("MissingPermission")
    fun start(
        onChunk: (String) -> Unit,
        onLevel: (Float) -> Unit,
        onError: (String) -> Unit,
    ): Boolean {
        if (!running.compareAndSet(false, true)) return false
        val minBuf = AudioRecord.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBuf <= 0) {
            running.set(false)
            onError("Microphone unavailable on this device")
            return false
        }
        val bufSize = (minBuf * 2).coerceAtLeast(CHUNK_BYTES * 2)
        val record = try {
            createRecorder(bufSize)
        } catch (e: SecurityException) {
            running.set(false)
            onError("Microphone permission is required")
            return false
        } catch (e: Exception) {
            running.set(false)
            onError(e.message ?: "Could not open microphone")
            return false
        }
        if (record == null || record.state != AudioRecord.STATE_INITIALIZED) {
            runCatching { record?.release() }
            running.set(false)
            onError("Could not initialize microphone")
            return false
        }
        return try {
            record.startRecording()
            recorder = record
            worker = thread(name = "oxi-voice-recorder", isDaemon = true) {
                readLoop(record, onChunk, onLevel, onError)
            }
            true
        } catch (e: Exception) {
            runCatching { record.release() }
            running.set(false)
            onError(e.message ?: "Could not start microphone")
            false
        }
    }

    @SuppressLint("MissingPermission")
    private fun createRecorder(bufSize: Int): AudioRecord? {
        for (source in intArrayOf(MediaRecorder.AudioSource.VOICE_RECOGNITION, MediaRecorder.AudioSource.MIC)) {
            val candidate = runCatching {
                AudioRecord(
                    source,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufSize,
                )
            }.getOrNull()
            if (candidate != null && candidate.state == AudioRecord.STATE_INITIALIZED) return candidate
            runCatching { candidate?.release() }
        }
        return null
    }

    private fun readLoop(
        record: AudioRecord,
        onChunk: (String) -> Unit,
        onLevel: (Float) -> Unit,
        onError: (String) -> Unit,
    ) {
        val readBuf = ByteArray(CHUNK_BYTES)
        val pending = ByteArrayOutputStream(CHUNK_BYTES)
        try {
            while (running.get()) {
                val n = record.read(readBuf, 0, readBuf.size)
                if (n > 0) {
                    val even = n and 1.inv()
                    if (even > 0) {
                        onLevel(rmsLevel(readBuf, even))
                        pending.write(readBuf, 0, even)
                        if (pending.size() >= CHUNK_BYTES) {
                            onChunk(Base64.encodeToString(pending.toByteArray(), Base64.NO_WRAP))
                            pending.reset()
                        }
                    }
                } else if (n < 0) {
                    if (running.get()) onError("Microphone read failed ($n)")
                    break
                }
            }
            if (pending.size() > 0) {
                onChunk(Base64.encodeToString(pending.toByteArray(), Base64.NO_WRAP))
            }
        } catch (e: Exception) {
            if (running.get()) onError(e.message ?: "Microphone error")
        } finally {
            running.set(false)
            runCatching { record.stop() }
            runCatching { record.release() }
            recorder = null
            onLevel(0f)
        }
    }

    /** Stop recording and wait briefly for the final audio chunk to flush. */
    fun stop() {
        running.set(false)
        runCatching { recorder?.stop() }
        worker?.let { t ->
            runCatching { t.join(800) }
        }
        worker = null
    }
}

internal fun rmsLevel(pcm: ByteArray, length: Int): Float {
    val samples = length / 2
    if (samples <= 0) return 0f
    var sum = 0.0
    var i = 0
    while (i + 1 < length) {
        val s = ((pcm[i].toInt() and 0xff) or (pcm[i + 1].toInt() shl 8)).toShort()
        val norm = s / 32767.0
        sum += norm * norm
        i += 2
    }
    val rms = sqrt(sum / samples).coerceAtLeast(0.001)
    return (((log10(rms) + 3.0) / 2.2)).toFloat().coerceIn(0f, 1f)
}

/** Combine text typed before dictation with a dictated segment without awkward spacing. */
/**
 * What a dictation ends with: the final pass, or the live text the user watched when the final
 * pass came back empty or failed. `null` when nothing was heard at all.
 */
internal fun dictatedText(finalText: String?, live: String): String? =
    finalText?.trim()?.takeIf { it.isNotEmpty() } ?: live.trim().takeIf { it.isNotEmpty() }

internal fun mergeTranscript(base: String, dictated: String): String {
    val trimmed = dictated.trim()
    if (trimmed.isEmpty()) return base
    if (base.isEmpty()) return trimmed
    return if (base.last().isWhitespace()) "$base$trimmed" else "$base $trimmed"
}
