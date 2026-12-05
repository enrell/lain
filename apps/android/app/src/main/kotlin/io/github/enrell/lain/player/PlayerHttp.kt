package io.github.enrell.lain.player

import android.content.Context
import android.net.Uri
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.TransferListener

/**
 * How long a subtitle request may wait for its first byte: the server's
 * own limit on an extraction (lain-watch `SUBTITLE_TIMEOUT`).
 */
const val SUBTITLE_READ_TIMEOUT_MS = 300_000

/**
 * Whether a request waits for the server to make its answer: an embedded
 * track's WebVTT (`/api/items/{id}/subtitles?stream=N`) is extracted on the
 * first request, which reads the whole source through ffmpeg.
 */
fun waitsForServer(path: String?): Boolean = path?.trimEnd('/')?.endsWith("/subtitles") == true

/**
 * The player's data sources: files for offline copies, HTTP for the rest.
 * Media3's HTTP gives up on a read after 8 s, and a large file on a slow
 * disk takes the server a minute to extract a subtitle track from: the
 * player gave up, asked again (each request starting another extraction)
 * and, its retries spent, played on without subtitles. Subtitle requests
 * now wait as long as the server may take; video and playlists keep the
 * short timeout, so a stalled stream still fails fast.
 */
@UnstableApi
fun playerDataSource(context: Context): DataSource.Factory {
    val quick = DefaultHttpDataSource.Factory()
    val patient = DefaultHttpDataSource.Factory().setReadTimeoutMs(SUBTITLE_READ_TIMEOUT_MS)
    return DefaultDataSource.Factory(context) { ByPath(quick.createDataSource(), patient.createDataSource()) }
}

/** One HTTP source per request, picked by what the request asks for. */
@UnstableApi
private class ByPath(private val quick: DataSource, private val patient: DataSource) : DataSource {
    private var current: DataSource? = null

    override fun addTransferListener(transferListener: TransferListener) {
        quick.addTransferListener(transferListener)
        patient.addTransferListener(transferListener)
    }

    override fun open(dataSpec: DataSpec): Long {
        val source = if (waitsForServer(dataSpec.uri.path)) patient else quick
        current = source
        return source.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int = checkNotNull(current) { "read before open" }.read(buffer, offset, length)

    override fun getUri(): Uri? = current?.uri

    override fun getResponseHeaders(): Map<String, List<String>> = current?.responseHeaders ?: emptyMap()

    override fun close() {
        try {
            current?.close()
        } finally {
            current = null
        }
    }
}
