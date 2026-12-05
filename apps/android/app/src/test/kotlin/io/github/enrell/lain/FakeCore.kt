package io.github.enrell.lain

import io.github.enrell.lain.core.CatalogSnapshot
import io.github.enrell.lain.core.ComicBook
import io.github.enrell.lain.core.CopyState
import io.github.enrell.lain.core.CoreEvent
import io.github.enrell.lain.core.DestinationInfo
import io.github.enrell.lain.core.DownloadObserver
import io.github.enrell.lain.core.DownloadRun
import io.github.enrell.lain.core.FlushSummary
import io.github.enrell.lain.core.Item
import io.github.enrell.lain.core.LainCoreInterface
import io.github.enrell.lain.core.LainException
import io.github.enrell.lain.core.LibraryInfo
import io.github.enrell.lain.core.ModuleInfo
import io.github.enrell.lain.core.OfflineCopy
import io.github.enrell.lain.core.OfflinePolicy
import io.github.enrell.lain.core.OfflineUsage
import io.github.enrell.lain.core.PlaySource
import io.github.enrell.lain.core.ProgressInfo
import io.github.enrell.lain.core.SaveOutcome
import io.github.enrell.lain.core.SessionInfo
import io.github.enrell.lain.core.SourceKind
import io.github.enrell.lain.core.SubtitleTrack
import io.github.enrell.lain.core.UserInfo
import io.github.enrell.lain.core.AdminLibrary
import io.github.enrell.lain.core.AdminUser
import io.github.enrell.lain.core.EnrichInfo
import io.github.enrell.lain.core.ScanInfo
import io.github.enrell.lain.core.TagInfo
import io.github.enrell.lain.core.TranscodeSessionInfo
import kotlinx.coroutines.channels.Channel

fun item(id: String, title: String, ep: Long = 0, kind: String = "episode", lib: String = "lib-1", updated: Long = 0, missing: Boolean = false) =
    Item(id = id, libraryId = lib, kind = kind, title = title, season = 0, episode = ep, year = 2023, size = 100, updatedAt = updated, missing = missing, fileName = "$id.mkv")

fun progress(id: String, pos: Double, dur: Double = 1440.0, done: Boolean = false, at: Long = 1) =
    ProgressInfo(itemId = id, positionSec = pos, durationSec = dur, completed = done, updatedAt = at)

fun module(id: String, enabled: Boolean, vararg dests: String) =
    ModuleInfo(id = id, name = id, enabled = enabled, state = if (enabled) "active" else "disabled", destinations = dests.map { DestinationInfo(it, it) })

/** An in-memory lain-client: what the view models see, no native library. */
class FakeCore : LainCoreInterface {
    var serverUrl: String? = null
    var sessionInfo: SessionInfo? = null
    var password = "secret-for-tests"
    var offline = false
    var items = listOf(item("e1", "Frieren", 1, updated = 5), item("e2", "Frieren", 2, updated = 6), item("m1", "Tiny Blade", 1, kind = "manga", lib = "lib-2"))
    var modules = listOf(module("core", true, "home", "library", "settings"), module("search", true, "search"), module("read", false, "read"))
    val saved = mutableListOf<ProgressInfo>()
    val progress = mutableMapOf<String, ProgressInfo>()
    val stopped = mutableListOf<String>()
    var source = PlaySource(SourceKind.DIRECT, "http://s/api/items/e1/stream?token=t", "direct play", 0.0, 0.0, 1440.0, emptyList(), "", emptyList(), null)
    var burned: PlaySource? = null
    val playCaps = mutableListOf<List<String>>()
    /** The audio language each playSource asked for. */
    val playLanguages = mutableListOf<String>()
    var book = ComicBook("m1", "rtl", List(5) { io.github.enrell.lain.core.PageInfo(it.toLong(), 16, 24, "image/png") }, false)
    val events = Channel<CoreEvent?>(Channel.UNLIMITED)

    private fun reachable() {
        if (offline) throw LainException.Offline("connection refused")
    }

    override suspend fun catalog(): CatalogSnapshot = CatalogSnapshot(items, offline, 1)
    override suspend fun continueWatching(): List<ProgressInfo> {
        reachable()
        return progress.values.filter { !it.completed }.sortedByDescending { it.updatedAt }
    }

    override suspend fun allProgress(): List<ProgressInfo> {
        reachable()
        return progress.values.sortedByDescending { it.updatedAt }
    }
    override suspend fun episodes(itemId: String): List<Item> = items
    override suspend fun flushProgress() = FlushSummary(0, 0, 0, 0, null)
    override suspend fun health(): String {
        reachable()
        return "0.1.0"
    }
    override suspend fun libraries(): List<LibraryInfo> {
        reachable()
        return listOf(LibraryInfo("lib-1", "Anime", "anime", false, false), LibraryInfo("lib-2", "Manga", "manga", false, false))
    }
    override suspend fun login(username: String, password: String): UserInfo {
        reachable()
        if (password != this.password) throw LainException.LoginFailed("invalid credentials")
        sessionInfo = SessionInfo(serverUrl ?: "", "user-$username", username)
        return me()
    }
    override fun logout() {
        sessionInfo = null
    }
    var language = "jpn"
    var tracks = Triple("jpn", "jpn", "auto")
    override suspend fun me(): UserInfo =
        UserInfo(sessionInfo?.userId ?: "", sessionInfo?.username ?: "", "user", "", language, tracks.first, tracks.second, tracks.third)
    override suspend fun setPreferredLanguage(language: String): UserInfo {
        this.language = language
        tracks = Triple(language, language, tracks.third)
        return me()
    }
    override suspend fun setTrackPreferences(audioLanguage: String, subtitleLanguage: String, subtitleMode: String): UserInfo {
        tracks = Triple(audioLanguage, subtitleLanguage, subtitleMode.ifEmpty { "auto" })
        language = subtitleLanguage.ifEmpty { audioLanguage }
        return me()
    }
    override suspend fun modules(): List<ModuleInfo> {
        reachable()
        return modules
    }
    override suspend fun nextEvent(): CoreEvent? = events.receive()
    override suspend fun offlineAdd(itemId: String) = copy(itemId, CopyState.QUEUED)
    override fun offlineCopies(): List<OfflineCopy> = emptyList()
    override fun offlineCopy(itemId: String): OfflineCopy? = null
    override suspend fun offlineFetch(itemId: String, observer: DownloadObserver?) = copy(itemId, CopyState.DONE)
    override fun offlinePause(itemId: String) = copy(itemId, CopyState.PAUSED)
    override fun offlinePolicy() = OfflinePolicy(10L shl 30, 5L shl 30, true)
    override fun offlineRemove(itemId: String): Long = 0
    override fun offlineResume(itemId: String) = copy(itemId, CopyState.QUEUED)
    override suspend fun offlineRun(observer: DownloadObserver?) = DownloadRun(0, 0, null)
    override fun offlineUsage() = OfflineUsage(0, 10L shl 30, 5L shl 30, null)
    override suspend fun progress(itemId: String): ProgressInfo = progress[itemId] ?: progress(itemId, 0.0, 0.0, at = 0)
    override fun queuedProgress(): Long = 0
    override suspend fun refreshWatched(): Long = 0
    val favoriteIds = mutableListOf<String>()

    private fun favoriteList() = favoriteIds.mapNotNull { id -> items.firstOrNull { it.id == id } }.map { io.github.enrell.lain.core.FavoriteInfo(it.id, it.kind, it.title) }

    override suspend fun favorites(): List<io.github.enrell.lain.core.FavoriteInfo> = favoriteList()

    override suspend fun setFavorite(itemId: String, on: Boolean): List<io.github.enrell.lain.core.FavoriteInfo> {
        favoriteIds.remove(itemId)
        if (on) favoriteIds.add(itemId)
        return favoriteList()
    }

    val scores = mutableMapOf<String, UInt>()

    private fun ratingOf(itemId: String): io.github.enrell.lain.core.RatingInfo {
        val mine = scores[itemId] ?: 0u
        return io.github.enrell.lain.core.RatingInfo(mine, mine.toDouble(), if (mine > 0u) 1u else 0u)
    }

    override suspend fun rating(itemId: String): io.github.enrell.lain.core.RatingInfo = ratingOf(itemId)

    override suspend fun rate(itemId: String, score: UInt): io.github.enrell.lain.core.RatingInfo {
        if (score == 0u) scores.remove(itemId) else scores[itemId] = score
        return ratingOf(itemId)
    }

    override suspend fun durations(itemIds: List<String>): List<io.github.enrell.lain.core.DurationInfo> = emptyList()

    override suspend fun saveProgress(itemId: String, positionSec: Double, durationSec: Double, completed: Boolean): SaveOutcome {
        val p = progress(itemId, positionSec, durationSec, completed, at = saved.size + 10L)
        saved += p
        progress[itemId] = p
        return if (offline) SaveOutcome.Queued("server unreachable") else SaveOutcome.Synced(p)
    }
    override suspend fun search(query: String, limit: Long): List<Item> = items.filter { it.title.contains(query, ignoreCase = true) }
    override fun server(): String? = serverUrl
    override fun session(): SessionInfo? = sessionInfo
    override fun setOfflinePolicy(policy: OfflinePolicy) = Unit
    /** The raw text the app handed over, before any scheme is chosen. */
    var setServerRaw: String? = null
    override fun setServer(url: String): String {
        setServerRaw = url
        // The core's scheme rule (D-277) for the addresses these tests use.
        val full = when {
            url.startsWith("http://") || url.startsWith("https://") -> url
            url.startsWith("192.168.") || url.startsWith("10.") -> "http://$url"
            "://" in url -> throw LainException.Invalid("only http and https")
            else -> "https://$url"
        }
        serverUrl = full.trimEnd('/')
        return serverUrl!!
    }
    override suspend fun setupRequired(): Boolean = false
    override fun stopEvents() {
        events.trySend(null)
    }
    override fun purgePrivateCache(): Long = 0L
    override suspend fun thumbnail(itemId: String): ByteArray = ByteArray(0)
    override suspend fun frame(itemId: String, atSec: Double, width: UInt): ByteArray = ByteArray(0)
    data class Transcode(val startSec: Double, val quality: String, val burnStream: Long?, val audioStream: Long? = null, val videoEffect: String = "")
    var transcodes = mutableListOf<Transcode>()
    /** Set: the server cannot render video effects, and says this as the reason. */
    var effectsUnavailable: String? = null
    /** Set: a session's subtitles, as the core shifts them to the session's start. */
    var sessionSubtitles: ((Double) -> List<SubtitleTrack>)? = null
    override suspend fun playTranscoded(itemId: String, startSec: Double, quality: String, burnStream: Long?, audioStream: Long?, videoEffect: String): PlaySource {
        transcodes += Transcode(startSec, quality, burnStream, audioStream, videoEffect)
        val dropped = if (videoEffect.isNotEmpty()) effectsUnavailable.orEmpty() else ""
        // As the core answers: the session's own audio stream, not the file's list.
        val subs = sessionSubtitles?.invoke(startSec).orEmpty()
        return burned ?: PlaySource(SourceKind.HLS, "http://s/hls?session=t${transcodes.size}", "transcode", startSec, startSec, null, subs, "sess-t${transcodes.size}", emptyList(), audioStream, dropped)
    }
    override suspend fun playQualities(): List<io.github.enrell.lain.core.QualityInfo> = listOf(io.github.enrell.lain.core.QualityInfo("720p", 720, 4000))
    override suspend fun storyboard(itemId: String): io.github.enrell.lain.core.StoryboardSheet = throw LainException.NotFound("")
    override suspend fun overlays(itemIds: List<String>): List<io.github.enrell.lain.core.Overlay> = emptyList()
    override suspend fun unlockLibrary(libraryId: String, secret: String, pin: Boolean): LibraryInfo = LibraryInfo(libraryId, "", "", true, false)
    override suspend fun lockLibrary(libraryId: String): LibraryInfo = LibraryInfo(libraryId, "", "", true, true)
    override suspend fun playBurnedIn(itemId: String, stream: Long, startSec: Double): PlaySource =
        burned ?: PlaySource(SourceKind.HLS, "http://s/hls?session=b", "burned", startSec, startSec, null, emptyList(), "sess-b", emptyList(), null)
    override suspend fun playSource(itemId: String, caps: List<String>, audioLanguage: String): PlaySource {
        playCaps += caps
        playLanguages += audioLanguage
        val start = progress[itemId]?.takeIf { !it.completed && it.positionSec > 3 }?.positionSec ?: 0.0
        return source.copy(startSec = start)
    }
    override suspend fun stopTranscode(itemId: String, session: String) {
        stopped += session
    }
    override suspend fun comic(itemId: String): ComicBook = book
    override suspend fun comicPage(itemId: String, index: Long): ByteArray = byteArrayOf(index.toByte())
    /** The book manifests [book] answers; any other item is not a book, as on the server. */
    val books = mutableMapOf<String, io.github.enrell.lain.core.BookInfo>()
    val chapters = mutableMapOf<Pair<String, Long>, String>()
    override suspend fun book(itemId: String): io.github.enrell.lain.core.BookInfo {
        reachable()
        return books[itemId] ?: throw LainException.Api(400.toUShort(), "not-a-book", "item is not a book")
    }
    override suspend fun bookChapter(itemId: String, n: Long): String {
        reachable()
        return chapters[itemId to n] ?: throw LainException.NotFound("no such chapter")
    }
    /** Where [anchors] puts an anchor; any other is the chapter's start, as in the core. */
    val anchors = mutableMapOf<Triple<String, Long, String>, Double>()
    override suspend fun bookAnchorFraction(itemId: String, n: Long, anchor: String): Double {
        reachable()
        if (chapters[itemId to n] == null) throw LainException.NotFound("no such chapter")
        return anchors[Triple(itemId, n, anchor)] ?: 0.0
    }

    private fun copy(id: String, state: CopyState) = OfflineCopy(id, "t", "episode", 0, 1, 100, 0, state, "", "", false)

    // ---- the admin dashboard: a server with one library, two accounts, no session ----

    /** What the dashboard asked for, in order ("scan", "enrich:true", "tag:false", "stop-tag", ...). */
    val adminCalls = mutableListOf<String>()
    /** Admin calls refused as an ordinary account's would be. */
    var adminForbidden = false
    var scanInfo = ScanInfo("done", "", null, false, 1_800_000_000, 1_800_000_060, "", 40, 2, 1, 0, 0, 0, EnrichInfo("done", 42, 42, 40, 2, 1_800_000_100, ""))
    var tagInfo = TagInfo("idle", true, false, 0, 0, 0, 0, 0, "", "", "", 0, "")
    var adminLibs = mutableListOf(AdminLibrary("lib-1", "Anime", "anime", "/m/anime", "off", false, "everyone", false))
    var adminSessionList = mutableListOf<TranscodeSessionInfo>()
    var adminUserList = mutableListOf(AdminUser("user-admin", "admin", "admin", false, 1_800_000_000), AdminUser("user-bob", "bob", "user", false, 1_800_000_000))
    /** Set: what the next start answers for queued. */
    var queueNext = false
    /** How many times the dashboard read the scan (its polling). */
    var scanReads = 0

    private fun gate() { if (adminForbidden) throw LainException.Forbidden("admin required") }
    override suspend fun serverVersion(): String = "0.0.0-test"
    override suspend fun adminScan(): ScanInfo { scanReads++; return scanInfo }
    override suspend fun adminStartScan() { gate(); adminCalls += "scan"; scanInfo = scanInfo.copy(state = "running", phase = "identify") }
    override suspend fun adminStartEnrich(retry: Boolean): Boolean { gate(); adminCalls += "enrich:$retry"; return queueNext }
    override suspend fun adminTagging(): TagInfo { gate(); return tagInfo }
    override suspend fun adminStartTagging(force: Boolean): Boolean {
        gate(); adminCalls += "tag:$force"; tagInfo = tagInfo.copy(state = "running", total = 10); return queueNext
    }
    override suspend fun adminStopTagging(): TagInfo { gate(); adminCalls += "stop-tag"; tagInfo = tagInfo.copy(state = "stopping"); return tagInfo }
    override suspend fun adminLibraries(): List<AdminLibrary> { gate(); return adminLibs.toList() }
    override suspend fun adminSetTagger(libraryId: String, tagger: String): AdminLibrary {
        gate(); adminCalls += "tagger:$libraryId:$tagger"
        val i = adminLibs.indexOfFirst { it.id == libraryId }
        adminLibs[i] = adminLibs[i].copy(tagger = tagger)
        return adminLibs[i]
    }
    override suspend fun adminSessions(): List<TranscodeSessionInfo> { gate(); return adminSessionList.toList() }
    override suspend fun adminStopSession(session: String) { gate(); adminCalls += "stop:$session"; adminSessionList.removeAll { it.session == session } }
    override suspend fun adminUsers(): List<AdminUser> { gate(); return adminUserList.toList() }
    override suspend fun adminSetUserDisabled(userId: String, disabled: Boolean): AdminUser {
        gate(); adminCalls += "disabled:$userId:$disabled"
        val i = adminUserList.indexOfFirst { it.id == userId }
        adminUserList[i] = adminUserList[i].copy(disabled = disabled)
        return adminUserList[i]
    }
    override suspend fun adminSetUserRole(userId: String, role: String): AdminUser {
        gate(); adminCalls += "role:$userId:$role"
        val i = adminUserList.indexOfFirst { it.id == userId }
        adminUserList[i] = adminUserList[i].copy(role = role)
        return adminUserList[i]
    }
}
