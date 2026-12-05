package io.github.enrell.lain.ui

import io.github.enrell.lain.core.AdminLibrary
import io.github.enrell.lain.core.AdminUser
import io.github.enrell.lain.core.LainCoreInterface
import io.github.enrell.lain.core.LainException
import io.github.enrell.lain.core.ScanInfo
import io.github.enrell.lain.core.TagInfo
import io.github.enrell.lain.core.TranscodeSessionInfo
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What just happened that the screen says once: a request queued behind one running, a stop under way. */
enum class AdminNote { ScanQueued, EnrichQueued, TagQueued, TagStopping, Saved }

data class AdminState(
    val loading: Boolean = true,
    val version: String = "",
    val scan: ScanInfo? = null,
    /** Admin only from here down; a manager sees the scan and the metadata pass. */
    val tagging: TagInfo? = null,
    val libraries: List<AdminLibrary> = emptyList(),
    val sessions: List<TranscodeSessionInfo> = emptyList(),
    val users: List<AdminUser> = emptyList(),
    val error: Throwable? = null,
    val note: AdminNote? = null,
) {
    /** Something runs that the screen follows closely. */
    val active: Boolean
        get() = scan?.state == "running" || scan?.enrich?.state == "running" ||
            tagging?.state == "running" || tagging?.state == "stopping" || sessions.isNotEmpty()
}

/** How often the dashboard looks again: closely while something runs (the web's 1.5 s), else at rest. */
const val ADMIN_POLL_ACTIVE_MS = 1_500L
const val ADMIN_POLL_IDLE_MS = 10_000L

/**
 * The admin dashboard (the web's admin pages on a phone): the scan and its
 * metadata pass, visual tagging, the libraries' taggers, the sessions
 * running and the accounts. [admin] false is a manager, who sees and starts
 * scans and metadata passes only, as the server allows (D-296).
 */
class AdminModel(
    private val core: LainCoreInterface,
    private val scope: CoroutineScope,
    private val admin: Boolean,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val _state = MutableStateFlow(AdminState())
    val state: StateFlow<AdminState> = _state.asStateFlow()

    /** Everything, as the screen opens or Refresh (R) asks. */
    fun refresh(): Job = scope.launch { load(full = true) }

    /**
     * Follows what runs while the screen is up: the screen runs it in a
     * LaunchedEffect, which cancels it as the screen goes.
     */
    suspend fun watch() {
        while (true) {
            delay(if (_state.value.active) ADMIN_POLL_ACTIVE_MS else ADMIN_POLL_IDLE_MS)
            load(full = false)
        }
    }

    /**
     * One look at the server. [full] also reads what changes only by hand
     * here (version, libraries, accounts). A section that fails keeps what it
     * had and the first failure is shown; the others still load.
     */
    private suspend fun load(full: Boolean) {
        var failed: Throwable? = null
        suspend fun <T> read(f: suspend () -> T): T? = try {
            withContext(io) { f() }
        } catch (e: LainException) {
            if (failed == null) failed = e
            null
        }
        val s = _state.value
        val version = if (full) read { core.serverVersion() } else null
        val scan = read { core.adminScan() }
        val tagging = if (admin) read { core.adminTagging() } else null
        val sessions = if (admin) read { core.adminSessions() } else null
        val libraries = if (admin && full) read { core.adminLibraries() } else null
        val users = if (admin && full) read { core.adminUsers() } else null
        _state.value = s.copy(
            loading = false,
            version = version ?: s.version,
            scan = scan ?: s.scan,
            tagging = tagging ?: s.tagging,
            sessions = sessions ?: s.sessions,
            libraries = libraries ?: s.libraries,
            users = users ?: s.users,
            error = failed,
        )
    }

    /** Runs [f]; a failure is shown; then looks again ([full] for what only a hand changes). */
    private fun act(full: Boolean = false, f: suspend () -> AdminNote?) {
        scope.launch {
            try {
                val note = withContext(io) { f() }
                _state.update { it.copy(note = note, error = null) }
            } catch (e: LainException) {
                _state.update { it.copy(error = e) }
            }
            load(full)
        }
    }

    fun clearNote() = _state.update { it.copy(note = null) }

    /** Scans every library; while one runs this one waits behind it (S). */
    fun startScan() = act {
        val running = _state.value.scan?.state == "running"
        core.adminStartScan()
        if (running) AdminNote.ScanQueued else null
    }

    /** A metadata pass (M); [retry] takes what was skipped before. */
    fun startEnrich(retry: Boolean = false) = act { if (core.adminStartEnrich(retry)) AdminNote.EnrichQueued else null }

    /** Starts or resumes visual tagging (T); [force] re-tags what is tagged already. */
    fun startTagging(force: Boolean = false) = act { if (core.adminStartTagging(force)) AdminNote.TagQueued else null }

    /** Stops visual tagging after its chunk and frees the GPU (T while it runs). */
    fun stopTagging() = act {
        val t = core.adminStopTagging()
        _state.update { it.copy(tagging = t) }
        AdminNote.TagStopping
    }

    /** T: stops a pass that runs, else starts one. */
    fun toggleTagging() {
        val t = _state.value.tagging ?: return
        when (t.state) {
            "running" -> stopTagging()
            "stopping" -> Unit
            else -> if (t.available) startTagging()
        }
    }

    fun setTagger(libraryId: String, tagger: String) = act(full = true) {
        core.adminSetTagger(libraryId, tagger)
        AdminNote.Saved
    }

    fun stopSession(session: String) = act { core.adminStopSession(session); null }

    fun setUserDisabled(userId: String, disabled: Boolean) = act(full = true) {
        core.adminSetUserDisabled(userId, disabled)
        AdminNote.Saved
    }

    fun setUserRole(userId: String, role: String) = act(full = true) {
        core.adminSetUserRole(userId, role)
        AdminNote.Saved
    }
}
