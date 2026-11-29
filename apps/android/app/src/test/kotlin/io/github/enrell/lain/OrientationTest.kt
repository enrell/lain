package io.github.enrell.lain

import android.content.pm.ActivityInfo
import io.github.enrell.lain.ui.screens.PlayerOrientation
import io.github.enrell.lain.ui.screens.nextTurn
import io.github.enrell.lain.ui.screens.playerOrientation
import io.github.enrell.lain.ui.screens.shownAspect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OrientationTest {
    @Test
    fun autoFollowsThePictureAndWaitsForIt() {
        // Nothing forced before the first frame: a tall clip no longer swings to landscape first.
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_LOCKED, playerOrientation(PlayerOrientation.Auto, null))
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE, playerOrientation(PlayerOrientation.Auto, 16f / 9f))
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT, playerOrientation(PlayerOrientation.Auto, 9f / 16f))
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_FULL_USER, playerOrientation(PlayerOrientation.Auto, 1f))
    }

    @Test
    fun theOtherModesIgnoreThePicture() {
        for (aspect in listOf(null, 9f / 16f, 16f / 9f)) {
            assertEquals(ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR, playerOrientation(PlayerOrientation.Device, aspect))
            assertEquals(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE, playerOrientation(PlayerOrientation.Landscape, aspect))
            assertEquals(ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT, playerOrientation(PlayerOrientation.Portrait, aspect))
        }
        assertEquals(PlayerOrientation.Auto, PlayerOrientation.of("nonsense"))
        assertEquals(PlayerOrientation.Device, PlayerOrientation.of("device"))
    }

    @Test
    fun theShapeAsShownCountsRotationAndTurns() {
        assertNull(shownAspect(0, 1080, 1f, 0, 0))
        assertEquals(16f / 9f, shownAspect(1920, 1080, 1f, 0, 0)!!, 1e-4f)
        // A clip filmed on its side, turned a quarter by the viewer, stands upright.
        assertEquals(9f / 16f, shownAspect(1920, 1080, 1f, 0, 90)!!, 1e-4f)
        // A rotation flag the decoder left to the view, then turned back.
        assertEquals(9f / 16f, shownAspect(1920, 1080, 1f, 270, 0)!!, 1e-4f)
        assertEquals(16f / 9f, shownAspect(1920, 1080, 1f, 90, 90)!!, 1e-4f)
        // Anamorphic pixels.
        assertEquals(16f / 9f, shownAspect(1440, 1080, 4f / 3f, 0, 180)!!, 1e-4f)
        assertEquals(listOf(90, 180, 270, 0), listOf(0, 90, 180, 270).map(::nextTurn))
    }
}
