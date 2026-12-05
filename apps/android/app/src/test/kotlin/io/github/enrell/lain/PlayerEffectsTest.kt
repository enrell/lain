package io.github.enrell.lain

import io.github.enrell.lain.player.shownBox
import io.github.enrell.lain.player.waitsForServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayerEffectsTest {
    @Test
    fun theEffectIsLaidOutForTheScreenHeldThePicturesWay() {
        // A wide film's first frame arrives while the phone is still upright.
        assertEquals(2400 to 1080, shownBox(1920, 1080, 1080, 2400))
        // Already turned, or a tall clip on an upright screen: as measured.
        assertEquals(2400 to 1080, shownBox(1920, 1080, 2400, 1080))
        assertEquals(1080 to 2400, shownBox(1080, 1920, 1080, 2400))
        assertEquals(1080 to 2400, shownBox(1080, 1920, 2400, 1080))
    }

    @Test
    fun onlySubtitleExtractionsWaitForTheServer() {
        assertTrue(waitsForServer("/api/items/c8028b4d8625f8f9/subtitles"))
        assertTrue(waitsForServer("/api/items/x/subtitles/"))
        assertFalse(waitsForServer("/api/items/x/stream"))
        assertFalse(waitsForServer("/api/items/x/transcode/hls/seg00001.m4s"))
        assertFalse(waitsForServer("/api/items/x/sidecars/0"))
        assertFalse(waitsForServer(null))
    }
}
