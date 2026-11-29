package io.github.enrell.lain.ui.screens

import android.content.pm.ActivityInfo

/**
 * The orientation outside the player. A phone's screens are laid out
 * upright, so a phone goes back upright by request instead of being left
 * to the system (with rotation locked it could stay on its side after a
 * video); a tablet follows the system.
 *
 * In its own file because MainActivity asks for it as the app starts: kept
 * in Player.kt it made the start load the player's file class, and a
 * release build that failed to load that class stopped the app at launch.
 */
fun restOrientation(activity: android.app.Activity?): Int =
    if ((activity?.resources?.configuration?.smallestScreenWidthDp ?: 0) < 600) ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
    else ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED

/**
 * How the player holds the screen, chosen in its settings and kept:
 * - [Auto]: the way the picture stands, on its side for a wide picture and
 *   upright for a tall one (a phone clip), whichever way the device is
 *   then turned; the sensor picks between the two sides of that way.
 * - [Device]: the way the device is held, all four ways, by its sensor
 *   (even with the system's auto-rotate off: it was asked for here).
 * - [Landscape], [Portrait]: always that way, whatever the picture is; with
 *   the picture turned (see [shownAspect]) a clip filmed on its side is
 *   watched upright with the device held sideways.
 */
enum class PlayerOrientation(val id: String) {
    Auto("auto"),
    Device("device"),
    Landscape("landscape"),
    Portrait("portrait"),
    ;

    companion object {
        fun of(id: String?): PlayerOrientation = entries.firstOrNull { it.id == id } ?: Auto
    }
}

/** A picture this close to square has no way it stands. */
private const val SQUARE = 0.05f

/**
 * The orientation the activity asks for while the player shows a picture
 * of [aspect] (width over height as shown, see [shownAspect]; null until
 * the first frame says). [Auto] before then keeps the screen as it is
 * held, so a tall clip no longer swings to landscape and back as it opens.
 */
fun playerOrientation(mode: PlayerOrientation, aspect: Float?): Int = when (mode) {
    PlayerOrientation.Device -> ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR
    PlayerOrientation.Landscape -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    PlayerOrientation.Portrait -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    PlayerOrientation.Auto -> when {
        aspect == null || aspect <= 0f -> ActivityInfo.SCREEN_ORIENTATION_LOCKED
        aspect > 1f + SQUARE -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        aspect < 1f - SQUARE -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
        // A square picture fits either way: the device's, as the system lets it turn.
        else -> ActivityInfo.SCREEN_ORIENTATION_FULL_USER
    }
}

/**
 * Width over height of the picture as it is shown: the decoded size, the
 * shape of its pixels, a rotation the decoder left to the view (a clip's
 * rotation flag), and the quarter turns the viewer gave it. Null for a
 * size not known yet.
 */
fun shownAspect(width: Int, height: Int, pixelRatio: Float, unappliedDegrees: Int, turn: Int): Float? {
    if (width <= 0 || height <= 0) return null
    val wide = width * (if (pixelRatio > 0f) pixelRatio else 1f) / height
    val quarter = ((unappliedDegrees + turn) / 90) % 2 != 0
    return if (quarter) 1f / wide else wide
}

/** The next quarter turn clockwise: 0, 90, 180, 270, then 0 again. */
fun nextTurn(turn: Int): Int = (Math.floorMod(turn, 360) / 90 * 90 + 90) % 360
