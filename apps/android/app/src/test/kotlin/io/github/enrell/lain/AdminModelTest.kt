package io.github.enrell.lain

import io.github.enrell.lain.core.LainException
import io.github.enrell.lain.core.TranscodeSessionInfo
import io.github.enrell.lain.ui.ADMIN_POLL_ACTIVE_MS
import io.github.enrell.lain.ui.ADMIN_POLL_IDLE_MS
import io.github.enrell.lain.ui.AdminModel
import io.github.enrell.lain.ui.AdminNote
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AdminModelTest {
    private val main = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(main)

    @After
    fun tearDown() = Dispatchers.resetMain()

    @Test
    fun anAdminSeesTheWholeServer() = runTest(main) {
        val core = FakeCore()
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        val s = m.state.value
        assertFalse(s.loading)
        assertEquals("0.0.0-test", s.version)
        assertEquals(40L, s.scan!!.identified)
        assertTrue(s.tagging!!.available)
        assertEquals(listOf("Anime"), s.libraries.map { it.name })
        assertEquals(listOf("admin", "bob"), s.users.map { it.username })
        assertNull(s.error)
    }

    @Test
    fun aManagerSeesTheScanAndAsksNothingElse() = runTest(main) {
        // The server refuses the rest to a manager: the model must not ask, or it would show an error.
        val core = FakeCore().apply { adminForbidden = true }
        val m = AdminModel(core, this, admin = false, io = main)
        m.refresh()
        advanceUntilIdle()
        val s = m.state.value
        assertEquals(40L, s.scan!!.identified)
        assertNull(s.tagging)
        assertTrue(s.users.isEmpty() && s.libraries.isEmpty())
        assertNull("nothing was refused", s.error)
    }

    @Test
    fun actionsRunAndSayWhatHappened() = runTest(main) {
        val core = FakeCore()
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        m.startScan()
        advanceUntilIdle()
        assertEquals("running", m.state.value.scan!!.state)
        // A second scan while one runs waits behind it, and the screen says so.
        m.startScan()
        advanceUntilIdle()
        assertEquals(AdminNote.ScanQueued, m.state.value.note)
        core.queueNext = true
        m.startEnrich(retry = true)
        advanceUntilIdle()
        assertEquals(AdminNote.EnrichQueued, m.state.value.note)
        m.setTagger("lib-1", "joytag")
        advanceUntilIdle()
        assertEquals("joytag", m.state.value.libraries.single().tagger)
        m.setUserRole("user-bob", "manager")
        m.setUserDisabled("user-bob", true)
        advanceUntilIdle()
        val bob = m.state.value.users.single { it.id == "user-bob" }
        assertTrue(bob.disabled && bob.role == "manager")
        assertEquals(
            listOf("scan", "scan", "enrich:true", "tagger:lib-1:joytag", "role:user-bob:manager", "disabled:user-bob:true"),
            core.adminCalls,
        )
    }

    @Test
    fun theTKeyStartsTaggingThenStopsIt() = runTest(main) {
        val core = FakeCore()
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        m.toggleTagging()
        advanceUntilIdle()
        assertEquals("running", m.state.value.tagging!!.state)
        m.toggleTagging()
        advanceUntilIdle()
        assertEquals("stopping", m.state.value.tagging!!.state)
        assertEquals(AdminNote.TagStopping, m.state.value.note)
        // Stopping: nothing more to do until it has stopped.
        m.toggleTagging()
        advanceUntilIdle()
        assertEquals(listOf("tag:false", "stop-tag"), core.adminCalls)
    }

    @Test
    fun noTaggerMeansTNeverStartsOne() = runTest(main) {
        val core = FakeCore().apply { tagInfo = tagInfo.copy(available = false) }
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        m.toggleTagging()
        advanceUntilIdle()
        assertTrue(core.adminCalls.isEmpty())
    }

    @Test
    fun itLooksAgainOftenOnlyWhileSomethingRuns() = runTest(main) {
        val core = FakeCore()
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        val watching = launch { m.watch() }
        val before = core.scanReads
        // At rest: once per idle period.
        advanceTimeBy(ADMIN_POLL_IDLE_MS + 1)
        runCurrent()
        assertEquals(before + 1, core.scanReads)
        // A session runs: closely.
        core.adminSessionList += TranscodeSessionInfo("s1", "user-bob", "running", "transcode", "hls", "h264_nvenc", "nvenc", 1920, 1080, 0.5, 24.0, false, true, listOf("video effect (anime4k-a)"))
        advanceTimeBy(ADMIN_POLL_IDLE_MS + 1)
        runCurrent()
        val active = core.scanReads
        advanceTimeBy(ADMIN_POLL_ACTIVE_MS * 3 + 1)
        runCurrent()
        assertEquals(active + 3, core.scanReads)
        m.stopSession("s1")
        advanceTimeBy(ADMIN_POLL_ACTIVE_MS)
        runCurrent()
        assertTrue(m.state.value.sessions.isEmpty())
        watching.cancel()
    }

    @Test
    fun aSectionThatFailsKeepsTheOthers() = runTest(main) {
        val core = object : io.github.enrell.lain.core.LainCoreInterface by FakeCore() {
            override suspend fun adminUsers() = throw LainException.Offline("down")
        }
        val m = AdminModel(core, this, admin = true, io = main)
        m.refresh()
        advanceUntilIdle()
        val s = m.state.value
        assertTrue(s.error is LainException.Offline)
        assertEquals(40L, s.scan!!.identified)
        assertEquals(listOf("Anime"), s.libraries.map { it.name })
    }
}
