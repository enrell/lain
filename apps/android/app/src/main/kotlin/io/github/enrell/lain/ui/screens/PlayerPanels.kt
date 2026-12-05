package io.github.enrell.lain.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.C
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.TrackSelectionParameters
import androidx.media3.exoplayer.ExoPlayer
import android.content.Context
import io.github.enrell.lain.Prefs
import io.github.enrell.lain.R
import io.github.enrell.lain.core.SourceKind
import io.github.enrell.lain.domain.SKIP_CHOICES
import io.github.enrell.lain.domain.skipSeconds
import io.github.enrell.lain.graph
import io.github.enrell.lain.player.VideoEffect
import io.github.enrell.lain.ui.PlayerModel
import io.github.enrell.lain.ui.PlayerState
import io.github.enrell.lain.ui.theme.LocalLain

private val SPEEDS = listOf(0.5f, 0.75f, 1f, 1.25f, 1.5f, 2f)

/** A list over the picture closes with a tap outside it. */
@Composable
internal fun PanelScrim(ui: PlayerUi) {
    Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.55f)).pointerInput(Unit) { detectTapGestures { ui.settings = false; ui.tracksPanel = 0 } })
}

/*
 * Picking a track, from the settings panel or the bar's quick list: what
 * Media3 plays, what this title keeps for its next part, and the line said
 * over the picture. One place, so both lists behave alike.
 */

/** Subtitles off, kept for this title. */
internal fun subtitlesOff(ui: PlayerUi, player: ExoPlayer, prefs: Prefs, title: String) {
    ui.textOff = true
    player.trackSelectionParameters = player.trackSelectionParameters.buildUpon().setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).build()
    prefs.setTrackLanguageOf(title, "text", "")
}

/** A subtitle or (direct and offline plays) audio track of the file, kept for this title. */
internal fun pickTrack(ui: PlayerUi, player: ExoPlayer, prefs: Prefs, title: String, context: Context, t: TextTrack, subs: Boolean) {
    val type = if (subs) C.TRACK_TYPE_TEXT else C.TRACK_TYPE_AUDIO
    if (subs) ui.textOff = false
    player.trackSelectionParameters = player.trackSelectionParameters.buildUpon().setTrackTypeDisabled(type, false)
        .setOverrideForType(TrackSelectionOverride(t.group.mediaTrackGroup, t.index)).build()
    // Kept for this title, so its next part opens with the same choice.
    t.group.getTrackFormat(t.index).language?.let { prefs.setTrackLanguageOf(title, if (subs) "text" else "audio", it) }
    // Said, since nothing on the picture shows which track plays.
    ui.note.value = context.getString(if (subs) R.string.player_subtitles_now else R.string.player_audio_now, t.label)
}

/**
 * One of the file's audio streams while an HLS session plays (D-280): the
 * session carries one, so another is a new session ([onStreamAudio]).
 */
internal fun pickStreamAudio(ui: PlayerUi, player: ExoPlayer, prefs: Prefs, title: String, context: Context, a: StreamAudio, onStreamAudio: (Long) -> Unit) {
    if (!a.selected) onStreamAudio(a.stream)
    a.language.takeIf { it.isNotEmpty() && it != "und" }?.let { lang ->
        // Kept for this title as a direct pick is, so its next part opens with it.
        prefs.setTrackLanguageOf(title, "audio", lang)
        // And by this player: "Original" plays the file itself again, where Media3
        // picks the audio, and it still held the language it opened with.
        player.trackSelectionParameters = preferAudio(player.trackSelectionParameters, lang)
    }
    ui.note.value = context.getString(R.string.player_audio_now, a.label)
}

/**
 * The subtitle or the audio list ([PlayerUi.tracksPanel]), above the bar; a pick is kept under [title] (the work's).
 * On a transcode the audio list is the file's streams ([PlayerUi.streamAudio]) and a pick goes to [onStreamAudio],
 * which asks for a session with it: the session carries only the one it plays.
 */
@Composable
internal fun BoxScope.TracksPanel(ui: PlayerUi, player: ExoPlayer, title: String, onStreamAudio: (Long) -> Unit) {
    val l = LocalLain.current
    val context = LocalContext.current
    val prefs = context.graph.prefs
    val subs = ui.tracksPanel == 1
    Column(
        Modifier.align(Alignment.BottomEnd).safeDrawingPadding().padding(end = 12.dp, bottom = 104.dp).width(264.dp).heightIn(max = 360.dp).clip(RoundedCornerShape(10.dp))
            .verticalScroll(rememberScrollState()).background(l.bg).border(1.dp, l.line.copy(alpha = 0.6f), RoundedCornerShape(10.dp)).padding(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(if (subs) R.string.player_subtitles else R.string.player_audio), Modifier.weight(1f).padding(start = 8.dp), color = l.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
            IconBtn(Ic.Close, stringResource(R.string.player_settings_close), { ui.tracksPanel = 0 }, tint = l.text)
        }
        if (subs) {
            OptionRow(stringResource(R.string.player_off), null, ui.textOff || ui.textTracks.none { it.selected }, inset = 0.dp, onClick = {
                subtitlesOff(ui, player, prefs, title)
                ui.tracksPanel = 0
            })
        }
        if (!subs && ui.streamAudio.size > 1) {
            for (a in ui.streamAudio) {
                OptionRow(a.label, null, a.selected, inset = 0.dp, onClick = {
                    pickStreamAudio(ui, player, prefs, title, context, a, onStreamAudio)
                    ui.tracksPanel = 0
                })
            }
        }
        for (t in if (subs) ui.textTracks else if (ui.streamAudio.size > 1) emptyList() else ui.audioTracks) {
            OptionRow(t.label, null, t.selected && !(subs && ui.textOff), inset = 0.dp, onClick = {
                pickTrack(ui, player, prefs, title, context, t, subs)
                ui.tracksPanel = 0
            })
        }
    }
}

/**
 * Media3's audio choice after a pick among a session's streams (D-280): the
 * picked [language] first, and no earlier pick among the file's own tracks,
 * which would otherwise win again when the file plays directly.
 */
private fun preferAudio(params: TrackSelectionParameters, language: String): TrackSelectionParameters =
    params.buildUpon().clearOverridesOfType(C.TRACK_TYPE_AUDIO).setPreferredAudioLanguage(language).build()

/** The web player's quality rung: its name, and its bitrate rounded to Mbps. */
internal fun qualityRung(name: String, kbps: Long): String = if (kbps > 0) "$name · ${Math.round(kbps / 1000.0)} Mbps" else name

/**
 * The player's settings, behind the gear: the web player's panel
 * (Player.svelte `#player-settings`) in its order, names and shape, so a
 * viewer who knows one knows the other. Speed, Screen, Turn, Skip; Effects
 * and where they render; Quality; Audio, Subtitles and their style and
 * size; Playback information folded at the end. The phone keeps two things
 * of its own: Picture (fit or fill, no web equivalent) and the ASS burn-in,
 * which a browser does not need.
 *
 * As on the web, a phone shows no heading: a tap outside, Back or Escape
 * closes it; a tablet (768 dp wide, over 500 dp tall) gets the heading and
 * the wider panel.
 */
@Composable
internal fun BoxScope.PlaybackPanel(
    ui: PlayerUi,
    moves: PlayerMoves,
    model: PlayerModel,
    state: PlayerState,
    player: ExoPlayer,
    /** The work's title: track picks are kept under it. */
    title: String,
    /** Another of the file's audio streams on an HLS session: a new session. */
    onStreamAudio: (Long) -> Unit,
) {
    val l = LocalLain.current
    val context = LocalContext.current
    val graph = context.graph
    val prefs = graph.prefs
    val src = state.source
    val conf = LocalConfiguration.current
    // The web's breakpoints: phone below 768 wide, or any screen 500 or less tall.
    val roomy = conf.screenWidthDp >= 768 && conf.screenHeightDp > 500
    // Above the bar: run to the bottom, the panel cut the bar's labels in half and
    // covered the seek line. It scrolls when the screen is short.
    Column(
        Modifier.align(Alignment.BottomEnd).safeDrawingPadding().padding(end = 12.dp, top = 12.dp, bottom = 104.dp)
            .width(if (roomy) 352.dp else 248.dp).clip(RoundedCornerShape(8.dp))
            .background(l.bg).border(1.dp, l.line.copy(alpha = 0.6f), RoundedCornerShape(8.dp))
            .verticalScroll(rememberScrollState()).padding(horizontal = if (roomy) 16.dp else 12.dp, vertical = if (roomy) 16.dp else 6.dp),
    ) {
        if (roomy) {
            Row(Modifier.padding(bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.player_playback), Modifier.weight(1f), color = l.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                IconBtn(Ic.Close, stringResource(R.string.player_settings_close), { ui.settings = false }, tint = l.text)
            }
        }
        SelectRow(
            stringResource(R.string.player_speed),
            if (ui.speed == 1f) stringResource(R.string.player_normal) else "${ui.speed}×",
            SPEEDS.map { (if (it == 1f) stringResource(R.string.player_normal) else "$it×") to (it == ui.speed) },
        ) { i ->
            ui.speed = SPEEDS[i]
            prefs.speed = ui.speed
            player.setPlaybackSpeed(ui.speed)
        }
        // How the screen is held, and the picture turned for a clip filmed on its side.
        val orients = listOf(
            PlayerOrientation.Auto to stringResource(R.string.player_orient_auto),
            PlayerOrientation.Device to stringResource(R.string.player_orient_device),
            PlayerOrientation.Landscape to stringResource(R.string.player_orient_landscape),
            PlayerOrientation.Portrait to stringResource(R.string.player_orient_portrait),
        )
        SelectRow(
            stringResource(R.string.player_orientation),
            orients.first { it.first == ui.orient }.second,
            orients.map { it.second to (it.first == ui.orient) },
        ) { i ->
            ui.orient = orients[i].first
            prefs.playerOrientation = ui.orient.id
        }
        val turns = listOf(0, 90, 180, 270)
        SelectRow(
            stringResource(R.string.player_turn),
            if (ui.turn == 0) stringResource(R.string.player_turn_none) else "${ui.turn}°",
            turns.map { (if (it == 0) stringResource(R.string.player_turn_none) else "$it°") to (it == ui.turn) },
        ) { i ->
            ui.turn = turns[i]
            prefs.setTurnOf(model.itemId, ui.turn)
        }
        SelectRow(
            stringResource(R.string.player_picture),
            stringResource(if (ui.fill) R.string.player_fill else R.string.player_fit),
            listOf(stringResource(R.string.player_fit) to !ui.fill, stringResource(R.string.player_fill) to ui.fill),
        ) { i -> ui.fill = i == 1 }
        val byLength = stringResource(R.string.player_skip_auto, skipSeconds(0, moves.totalSec()))
        SelectRow(
            stringResource(R.string.player_skip),
            if (ui.skipChoice == 0) byLength else "${ui.skipChoice} s",
            SKIP_CHOICES.map { (if (it == 0) byLength else "$it s") to (it == ui.skipChoice) },
        ) { i ->
            ui.skipChoice = SKIP_CHOICES[i]
            prefs.skipSec = ui.skipChoice
        }
        // A server-rendered effect is baked into the transcode, so a pick
        // (of effect or of where it renders) rebuilds the session at the
        // viewer's position; a device effect is a live shader and needs no
        // rebuild. Going back to the device restores the original delivery
        // unless a quality choice still needs the session.
        val applyEffectChange: () -> Unit = {
            if (src != null && src.kind != SourceKind.OFFLINE) {
                ui.pendingSec = moves.nowSec()
                val serverSide = ui.effectRenderer == "server" && ui.effect != VideoEffect.Off
                if (serverSide || state.quality.isNotEmpty()) model.rebuild(moves.nowSec()) else model.original(moves.nowSec())
            }
        }
        SelectRow(
            stringResource(R.string.player_effects),
            ui.effect.label,
            VideoEffect.entries.map { it.label to (it == ui.effect) },
        ) { i ->
            ui.effectError = null
            ui.effect = VideoEffect.entries[i]
            prefs.videoEffect = ui.effect.id
            applyEffectChange()
        }
        SelectRow(
            stringResource(R.string.player_effect_renderer),
            stringResource(if (ui.effectRenderer == "server") R.string.player_effect_server else R.string.player_effect_device),
            listOf(
                stringResource(R.string.player_effect_device) to (ui.effectRenderer != "server"),
                stringResource(R.string.player_effect_server) to (ui.effectRenderer == "server"),
            ),
        ) { i ->
            val pick = if (i == 1) "server" else "device"
            if (pick != ui.effectRenderer) {
                ui.effectError = null
                ui.effectRenderer = pick
                prefs.videoEffectRenderer = pick
                if (ui.effect != VideoEffect.Off) applyEffectChange()
            }
        }
        if (ui.effect != VideoEffect.Off) {
            ui.effectError?.let { Text(stringResource(R.string.player_effect_failed, it), Modifier.padding(top = 4.dp), color = l.danger, fontSize = 12.sp, lineHeight = 16.sp) }
            if (state.serverEffectDropped.isNotEmpty()) {
                Text(stringResource(R.string.player_effect_server_dropped, state.serverEffectDropped), Modifier.padding(top = 4.dp), color = l.muted, fontSize = 12.sp, lineHeight = 16.sp)
            }
        }
        // Offered in direct play as well, as on the web: a smaller stream had no other way in.
        if (src != null && src.kind != SourceKind.OFFLINE && state.qualities.isNotEmpty()) {
            // The file as it is ("Original") while it plays directly; else the server's choice ("Auto").
            val direct = state.directFirst
            val auto = stringResource(if (direct) R.string.player_original_short else R.string.player_auto)
            SelectRow(
                stringResource(R.string.player_quality),
                state.qualities.firstOrNull { it.name == state.quality }?.let { qualityRung(it.name, it.bitrateKbps.toLong()) } ?: auto,
                listOf(auto to state.quality.isEmpty()) + state.qualities.map { q -> qualityRung(q.name, q.bitrateKbps.toLong()) to (q.name == state.quality) },
            ) { i ->
                val pick = if (i == 0) "" else state.qualities[i - 1].name
                if (pick != state.quality) {
                    ui.pendingSec = moves.nowSec()
                    if (pick.isEmpty() && direct) model.original(moves.nowSec()) else model.rebuild(moves.nowSec(), quality = pick)
                }
            }
        }
        // Audio, when there is a choice: the file's streams on a session, else the tracks Media3 sees.
        val sessionAudio = ui.streamAudio.size > 1
        if (sessionAudio || ui.audioTracks.size > 1) {
            val names = if (sessionAudio) ui.streamAudio.map { it.label to it.selected } else ui.audioTracks.map { it.label to it.selected }
            SelectRow(
                stringResource(R.string.player_audio),
                names.firstOrNull { it.second }?.first ?: stringResource(R.string.player_track_default),
                names,
            ) { i ->
                if (sessionAudio) {
                    pickStreamAudio(ui, player, prefs, title, context, ui.streamAudio[i], onStreamAudio)
                } else {
                    pickTrack(ui, player, prefs, title, context, ui.audioTracks[i], subs = false)
                }
            }
        }
        if (ui.textTracks.isNotEmpty()) {
            val off = ui.textOff || ui.textTracks.none { it.selected }
            val shown = ui.textTracks.firstOrNull { it.selected && !off }
            SelectRow(
                stringResource(R.string.player_subtitles),
                shown?.label ?: stringResource(R.string.player_off),
                listOf(stringResource(R.string.player_off) to off) + ui.textTracks.map { it.label to (it.selected && !off) },
            ) { i ->
                if (i == 0) subtitlesOff(ui, player, prefs, title) else pickTrack(ui, player, prefs, title, context, ui.textTracks[i - 1], subs = true)
            }
            SelectRow(
                stringResource(R.string.player_subtitle_style),
                stringResource(if (ui.subtitleBox) R.string.player_style_box else R.string.player_style_none),
                listOf(stringResource(R.string.player_style_none) to !ui.subtitleBox, stringResource(R.string.player_style_box) to ui.subtitleBox),
            ) { i ->
                ui.subtitleBox = i == 1
                prefs.subtitleBox = ui.subtitleBox
            }
            val sizes = listOf(R.string.size_small, R.string.size_medium, R.string.size_large).map { stringResource(it) }
            SelectRow(
                stringResource(R.string.player_subtitle_size),
                sizes[ui.subtitleSize],
                sizes.mapIndexed { i, name -> name to (i == ui.subtitleSize) },
            ) { i ->
                ui.subtitleSize = i
                prefs.subtitleSize = i
            }
        }
        val burnable = model.burnable()
        if (burnable.isNotEmpty()) {
            Text(stringResource(R.string.player_ass_note), Modifier.padding(top = 6.dp), color = l.muted, fontSize = 12.sp, lineHeight = 16.sp)
            WButton(
                stringResource(R.string.player_burn_in, burnable.first().label),
                { ui.settings = false; model.burnIn(burnable.first(), player.currentPosition) },
                Modifier.fillMaxWidth().padding(vertical = 6.dp),
                kind = Btn.Secondary,
            )
        }
        PlaybackInfo(state, ui)
    }
}

/**
 * The web panel's folded "Playback information": how the video reaches the
 * player, where the effect renders, how the subtitles are drawn and the
 * session's own note. Facts for the curious, out of the way of the picture.
 */
@Composable
private fun PlaybackInfo(state: PlayerState, ui: PlayerUi) {
    val l = LocalLain.current
    val src = state.source ?: return
    var open by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(top = 12.dp)) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(l.line.copy(alpha = 0.4f)))
        Row(
            Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.player_info)) { open = !open }.padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Ic.ChevronDown, null, tint = l.muted, modifier = Modifier.size(14.dp).graphicsLayer { rotationZ = if (open) 0f else -90f })
            Text(stringResource(R.string.player_info), Modifier.padding(start = 4.dp), color = l.muted, fontSize = 13.sp)
        }
        if (open) {
            val small = Modifier.padding(top = 6.dp)
            val telemetry = when (src.kind) {
                SourceKind.HLS -> "HLS · " + state.quality.ifEmpty { stringResource(R.string.player_auto) }
                SourceKind.OFFLINE -> stringResource(R.string.player_info_offline)
                else -> stringResource(R.string.player_info_direct)
            }
            Text(telemetry, small, color = l.muted, fontSize = 12.sp, lineHeight = 17.sp, fontFamily = FontFamily.Monospace)
            if (ui.effect != VideoEffect.Off) {
                val where = if (ui.effectsOn) stringResource(R.string.player_info_effects_device) else stringResource(R.string.player_info_effects_server)
                Text(stringResource(R.string.player_info_effects, where), small, color = l.muted, fontSize = 12.sp, lineHeight = 17.sp)
            }
            if (state.burnStream != null) {
                Text(stringResource(R.string.player_info_subtitles_burned), small, color = l.muted, fontSize = 12.sp, lineHeight = 17.sp)
            } else if (ui.textTracks.isNotEmpty()) {
                Text(stringResource(R.string.player_info_subtitles_media3), small, color = l.muted, fontSize = 12.sp, lineHeight = 17.sp)
            }
            // The session's own note (its profile, quality and effect); a direct play has said all of it above.
            if (src.kind == SourceKind.HLS) src.note.takeIf { it.isNotBlank() }?.let { Text(it, small, color = l.muted, fontSize = 12.sp, lineHeight = 17.sp) }
        }
    }
}

/**
 * One setting as the web panel's `chrome-chip` lays it out on a phone: the
 * name on the left, the choice in a bordered box six tenths of the row wide
 * on the right (one column of boxes, not a ragged edge), which opens the
 * list as a select does. Enter opens it; the list takes the arrows and Enter.
 */
@Composable
private fun SelectRow(label: String, value: String, options: List<Pair<String, Boolean>>, onPick: (Int) -> Unit) {
    val l = LocalLain.current
    var open by remember { mutableStateOf(false) }
    val box = RoundedCornerShape(6.dp)
    Row(
        Modifier.fillMaxWidth().padding(vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(label, Modifier.weight(0.4f), color = l.text, fontSize = 13.sp, lineHeight = 16.sp)
        Box(Modifier.weight(0.6f)) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 32.dp).clip(box).background(l.bg).border(1.dp, l.line, box)
                    .clickable(onClickLabel = label) { open = true }.padding(start = 6.dp, end = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(value, Modifier.weight(1f), color = l.text, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Icon(Ic.ChevronDown, null, tint = l.muted, modifier = Modifier.size(16.dp))
            }
            DropdownMenu(open, { open = false }, containerColor = l.bg, shape = box, border = androidx.compose.foundation.BorderStroke(1.dp, l.line)) {
                options.forEachIndexed { i, (name, on) ->
                    DropdownMenuItem(
                        text = { Text(name, color = if (on) l.text else l.muted, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal) },
                        onClick = { open = false; onPick(i) },
                        trailingIcon = if (on) ({ Icon(Ic.Check, null, tint = l.accent, modifier = Modifier.size(16.dp)) }) else null,
                    )
                }
            }
        }
    }
}
