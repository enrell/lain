package io.github.enrell.lain.ui.screens

import androidx.compose.material3.Icon
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.enrell.lain.ui.Screen
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import io.github.enrell.lain.AppGraph
import io.github.enrell.lain.R
import io.github.enrell.lain.core.CopyState
import io.github.enrell.lain.domain.SubtitleMode
import io.github.enrell.lain.domain.TrackPrefs
import io.github.enrell.lain.download.DownloadService
import io.github.enrell.lain.ui.AppState
import io.github.enrell.lain.ui.AppViewModel
import io.github.enrell.lain.ui.DownloadsModel
import io.github.enrell.lain.ui.theme.LocalLain
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch


/** Offline copies: what they take, what is queued, and each one with its state. */
@Composable
fun DownloadsScreen(graph: AppGraph, vm: AppViewModel) {
    val l = LocalLain.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val model = remember { DownloadsModel(graph.core, scope) }
    val state by model.state.collectAsState()
    val live by graph.downloads.state.collectAsState()
    LaunchedEffect(live.running) {
        while (true) {
            model.refresh()
            delay(if (live.running) 1_000 else 5_000)
        }
    }
    val queued = state.copies.count { it.state == CopyState.QUEUED }
    var removing by remember { mutableStateOf<String?>(null) }
    // A whole title's copies at once (its header's Remove all), asked first like one.
    var removingAll by remember { mutableStateOf<List<String>?>(null) }
    removingAll?.let { ids ->
        Sheet(pluralStringResource(R.plurals.remove_downloads_q, ids.size, ids.size), { removingAll = null }, footer = {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                WButton(stringResource(R.string.player_cancel), { removingAll = null }, Modifier.weight(1f), kind = Btn.Secondary)
                WButton(stringResource(R.string.remove_all), { ids.forEach { model.remove(it) }; removingAll = null }, Modifier.weight(1f), kind = Btn.Danger)
            }
        }) {
            Text(stringResource(R.string.remove_download_body), color = l.muted, fontSize = 14.sp, lineHeight = 20.sp)
        }
    }
    removing?.let { id ->
        Sheet(stringResource(R.string.remove_download_q), { removing = null }, footer = {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                WButton(stringResource(R.string.player_cancel), { removing = null }, Modifier.weight(1f), kind = Btn.Secondary)
                WButton(stringResource(R.string.remove_download), { model.remove(id); removing = null }, Modifier.weight(1f), kind = Btn.Danger)
            }
        }) {
            Text(stringResource(R.string.remove_download_body), color = l.muted, fontSize = 14.sp, lineHeight = 20.sp)
        }
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 32.dp)) {
        item {
            Text(stringResource(R.string.nav_downloads), color = l.text, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.4).sp)
            Text(stringResource(R.string.downloads_hint), Modifier.padding(top = 4.dp), color = l.muted, fontSize = 14.sp, lineHeight = 20.sp)
            // What the copies take of the room they were given.
            state.usage?.let { u ->
                Column(Modifier.padding(top = 18.dp).fillMaxWidth().clip(l.panelShape).background(l.tonalLow).padding(16.dp)) {
                    Row(verticalAlignment = Alignment.Bottom) {
                        Text(bytes(u.usedBytes), color = l.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
                        if (u.maxBytes > 0) Text(stringResource(R.string.downloads_of, bytes(u.maxBytes)), Modifier.padding(start = 6.dp, bottom = 2.dp), color = l.muted, fontSize = 13.sp)
                        Box(Modifier.weight(1f))
                        Text(pluralStringResource(R.plurals.count_copies, state.copies.size, state.copies.size), color = l.muted, fontSize = 13.sp)
                    }
                    if (u.maxBytes > 0) {
                        // An empty track is faint: at nothing stored it must not look like a full bar.
                        Box(Modifier.padding(top = 12.dp).fillMaxWidth().height(6.dp).clip(CircleShape).background(Color.White.copy(alpha = 0.08f))) {
                            Box(Modifier.fillMaxWidth((u.usedBytes.toFloat() / u.maxBytes).coerceIn(if (u.usedBytes > 0) 0.02f else 0f, 1f)).height(6.dp).clip(CircleShape).background(l.accent))
                        }
                    }
                }
            }
            if (queued > 0 || live.running) {
                Row(Modifier.padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (live.running) {
                        WButton(stringResource(R.string.downloads_stop), { DownloadService.stop(context) }, kind = Btn.Secondary, icon = Ic.Pause)
                    } else {
                        WButton(pluralStringResource(R.plurals.downloads_start_n, queued, queued), { DownloadService.start(context) }, icon = Ic.Download)
                    }
                }
            }
            live.stopped?.let { Text(stringResource(R.string.downloads_stopped, it), Modifier.padding(top = 10.dp), color = l.warn, fontSize = 13.sp) }
            live.evicted.lastOrNull()?.let { Text(stringResource(R.string.downloads_evicted, it), Modifier.padding(top = 6.dp), color = l.muted, fontSize = 13.sp) }
            ErrorLine(state.error, Modifier.padding(top = 8.dp))
            Gap(18.dp)
            if (state.copies.isEmpty()) {
                EmptyState(Ic.Download, stringResource(R.string.downloads_empty_title), stringResource(R.string.downloads_empty)) {
                    WButton(stringResource(R.string.nav_library), { vm.go(Screen.Library) }, kind = Btn.Secondary)
                }
            }
        }
        // One group per title, its parts in order: a series reads as a series, not as a list of strays.
        val groups = state.copies.groupBy { it.title.trim().lowercase() }.values
            .map { g -> g.sortedWith(compareBy({ it.season }, { it.episode })) }
            .sortedBy { it.first().title.lowercase() }
        for (group in groups) {
            if (group.size > 1) item(key = "@" + group.first().title) {
                Row(Modifier.fillMaxWidth().padding(top = 14.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(group.first().title, color = l.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            pluralStringResource(R.plurals.count_downloads, group.size, group.size) + " · " + bytes(group.sumOf { it.bytes }),
                            color = l.muted, fontSize = 12.sp,
                        )
                    }
                    Text(
                        stringResource(R.string.remove_all),
                        // The word on the cards' right edge; the touch area runs into the gutter.
                        Modifier.offset(x = 10.dp).clip(l.buttonShape).clickable { removingAll = group.map { it.itemId } }.padding(horizontal = 10.dp, vertical = 8.dp),
                        color = l.text.copy(alpha = 0.85f), fontSize = 13.sp, fontWeight = FontWeight.Medium,
                    )
                }
            }
        items(group, key = { it.itemId }) { c ->
            val (done, total) = live.bytes[c.itemId] ?: (c.bytes to c.size)
            val item = vm.state.value.items[c.itemId]
            val reading = c.kind in io.github.enrell.lain.domain.READING_KINDS
            Row(
                Modifier.padding(vertical = 4.dp).fillMaxWidth().clip(l.cardShape).background(l.tonalLow)
                    .then(if (c.state == CopyState.DONE && item != null) Modifier.clickable { vm.open(item) } else Modifier),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.width(if (reading) 56.dp else 116.dp).aspectRatio(if (reading) 3f / 4f else 16f / 9f), contentAlignment = Alignment.Center) {
                    // A finished copy plays (or opens) with a tap on its row; no disc on the
                    // picture, which on every row was noise rather than news.
                    Art(c.itemId, Modifier.fillMaxSize())
                    if (c.state == CopyState.QUEUED && total > 0) {
                        Box(Modifier.align(Alignment.BottomStart).fillMaxWidth().height(4.dp).background(Color.Black.copy(alpha = 0.5f))) {
                            Box(Modifier.fillMaxWidth((done.toFloat() / total).coerceIn(0f, 1f)).height(4.dp).background(l.accent))
                        }
                    }
                }
                Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                    val ep = when {
                        c.episode <= 0L && c.season <= 0L -> ""
                        reading -> stringResource(R.string.volume_long, (if (c.season > 0) c.season else c.episode).toInt())
                        c.season > 0 -> stringResource(R.string.season_episode, c.season.toInt(), c.episode.toInt())
                        else -> stringResource(R.string.episode_n, c.episode.toInt())
                    }
                    // Under its title's heading a row is named by its part: the title again
                    // on every row said nothing, and pushed the part into the small line.
                    val grouped = group.size > 1 && ep.isNotEmpty()
                    Text(if (grouped) ep else c.title, color = l.text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        listOf(
                            if (grouped) "" else ep,
                            when (c.state) {
                                CopyState.DONE -> stringResource(R.string.copy_done, bytes(c.bytes))
                                CopyState.QUEUED -> stringResource(R.string.copy_queued, bytes(done), if (total > 0) bytes(total) else "?")
                                CopyState.PAUSED -> stringResource(R.string.copy_paused, bytes(done))
                                CopyState.FAILED -> stringResource(R.string.copy_failed, c.error.ifBlank { c.code })
                            },
                        ).filter { it.isNotEmpty() }.joinToString(" · "),
                        Modifier.padding(top = 4.dp),
                        // Done is the quiet, normal state ("Downloaded" says it is ready);
                        // colour is kept for what needs a look, a failure.
                        color = when (c.state) {
                            CopyState.FAILED -> l.danger
                            else -> l.muted
                        },
                        fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    )
                }
                when (c.state) {
                    CopyState.QUEUED -> IconBtn(Ic.Pause, stringResource(R.string.action_pause), { model.pause(c.itemId) })
                    CopyState.PAUSED, CopyState.FAILED -> IconBtn(Ic.Download, stringResource(R.string.action_resume), {
                        model.resume(c.itemId)
                        DownloadService.start(context)
                    })
                    CopyState.DONE -> Unit
                }
                IconBtn(Ic.Trash, stringResource(R.string.remove_download), { removing = c.itemId }, tint = l.text.copy(alpha = 0.85f))
            }
        }
        }
    }
}

/** Settings, in the web client's shape: a name and what it does on the left, the control on the right. */
@Composable
fun SettingsScreen(graph: AppGraph, state: AppState, vm: AppViewModel, themeId: String, onTheme: (String) -> Unit) {
    val l = LocalLain.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var queued by remember { mutableLongStateOf(0L) }
    var policy by remember { mutableStateOf(graph.core.offlinePolicy()) }
    var budget by remember { mutableStateOf((policy.maxBytes shr 30).toString()) }
    var floor by remember { mutableStateOf((policy.minFreeBytes shr 30).toString()) }
    var skip by remember { mutableStateOf(graph.prefs.skipSec) }
    var subSize by remember { mutableStateOf(graph.prefs.subtitleSize) }
    var subBox by remember { mutableStateOf(graph.prefs.subtitleBox) }
    var metered by remember { mutableStateOf(graph.prefs.meteredQuality) }
    var wifiOnly by remember { mutableStateOf(graph.prefs.wifiOnly) }
    var qualities by remember { mutableStateOf<List<String>>(emptyList()) }
    LaunchedEffect(Unit) { qualities = runCatching { graph.core.playQualities().map { it.name } }.getOrDefault(emptyList()) }
    LaunchedEffect(Unit) { queued = vm.queuedProgress() }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 40.dp)) {
        Text(stringResource(R.string.nav_settings), color = l.text, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.4).sp)
        // Who is signed in, where.
        Row(Modifier.padding(top = 18.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(56.dp).clip(CircleShape).background(l.raised), contentAlignment = Alignment.Center) {
                Text((state.user?.username ?: "?").take(1).uppercase(), color = l.accent, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            }
            Column(Modifier.padding(start = 14.dp)) {
                Text(state.user?.username ?: "", color = l.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                Text((state.user?.role ?: "").replaceFirstChar { it.uppercase() }, Modifier.padding(top = 2.dp), color = l.muted, fontSize = 13.sp)
            }
        }
        SettingsGroup(stringResource(R.string.settings_playback)) {
            SettingRow(stringResource(R.string.player_skip), if (skip == 0) stringResource(R.string.settings_skip_hint) else stringResource(R.string.settings_skip_fixed, skip), below = true) {
                Segmented(io.github.enrell.lain.domain.SKIP_CHOICES.map { it to if (it == 0) stringResource(R.string.settings_auto) else "$it s" }, skip, { skip = it; graph.prefs.skipSec = it }, Modifier.fillMaxWidth(), fill = true)
            }
            // The account's track preferences (D-280): the same three rows the web client edits.
            val tracks = trackPrefsOf(state.user)
            val failed = stringResource(R.string.settings_language_failed)
            fun save(next: TrackPrefs) = scope.launch {
                if (!vm.setTrackPreferences(next)) android.widget.Toast.makeText(context, failed, android.widget.Toast.LENGTH_SHORT).show()
            }
            fun named(code: String, none: String) = LANGUAGES.firstOrNull { it.first == code }?.second ?: code.ifEmpty { none }
            // A code set elsewhere (the CLI, the web) that the list does not name stays choosable.
            fun options(code: String, none: String) = listOf("" to none) + LANGUAGES + listOfNotNull(code.takeIf { c -> c.isNotEmpty() && LANGUAGES.none { it.first == c } }?.let { it to it })
            val asFile = stringResource(R.string.settings_language_auto)
            ChoiceRow(
                stringResource(R.string.settings_audio_language), stringResource(R.string.settings_audio_language_hint),
                named(tracks.audio, asFile), options(tracks.audio, asFile), tracks.audio,
            ) { code -> save(tracks.copy(audio = code)) }
            val noSubs = stringResource(R.string.settings_subtitle_language_none)
            ChoiceRow(
                stringResource(R.string.settings_subtitle_language), stringResource(R.string.settings_subtitle_language_hint),
                named(tracks.subtitle, noSubs), options(tracks.subtitle, noSubs), tracks.subtitle,
            ) { code -> save(tracks.copy(subtitle = code)) }
            val modes = listOf(
                SubtitleMode.AUTO to stringResource(R.string.settings_subtitle_mode_auto),
                SubtitleMode.ALWAYS to stringResource(R.string.settings_subtitle_mode_always),
                SubtitleMode.FORCED to stringResource(R.string.settings_subtitle_mode_forced),
                SubtitleMode.OFF to stringResource(R.string.settings_subtitle_mode_off),
            )
            val modeHint = stringResource(
                when (tracks.mode) {
                    SubtitleMode.AUTO -> R.string.settings_subtitle_mode_auto_hint
                    SubtitleMode.ALWAYS -> R.string.settings_subtitle_mode_always_hint
                    SubtitleMode.FORCED -> R.string.settings_subtitle_mode_forced_hint
                    SubtitleMode.OFF -> R.string.settings_subtitle_mode_off_hint
                },
            )
            ChoiceRow(
                stringResource(R.string.settings_subtitle_mode), modeHint,
                modes.first { it.first == tracks.mode }.second, modes.map { it.first.wire to it.second }, tracks.mode.wire,
            ) { wire -> save(tracks.copy(mode = SubtitleMode.of(wire))) }
            SettingRow(stringResource(R.string.settings_sub_size), below = true) {
                Segmented(listOf(0 to stringResource(R.string.size_small), 1 to stringResource(R.string.size_medium), 2 to stringResource(R.string.size_large)), subSize, { subSize = it; graph.prefs.subtitleSize = it }, Modifier.fillMaxWidth(), fill = true)
            }
            SettingRow(stringResource(R.string.settings_sub_box), stringResource(R.string.settings_sub_box_hint)) {
                Toggle(subBox, { on -> subBox = on; graph.prefs.subtitleBox = on }, stringResource(R.string.settings_sub_box))
            }
            if (qualities.isNotEmpty()) {
                val original = stringResource(R.string.settings_metered_original)
                ChoiceRow(
                    stringResource(R.string.settings_metered), stringResource(R.string.settings_metered_hint),
                    metered.ifEmpty { original },
                    listOf("" to original) + qualities.map { it to it },
                    metered,
                ) { q -> metered = q; graph.prefs.meteredQuality = q }
            }
        }
        SettingsGroup(stringResource(R.string.settings_offline)) {
            SettingRow(stringResource(R.string.settings_budget), stringResource(R.string.settings_budget_hint)) {
                Field(budget, { v ->
                    budget = v.filter(Char::isDigit).take(5)
                    budget.toLongOrNull()?.let { g -> policy = policy.copy(maxBytes = g shl 30); graph.savePolicy(policy) }
                }, "", Modifier.width(88.dp), keyboardType = KeyboardType.Number)
            }
            SettingRow(stringResource(R.string.settings_floor), stringResource(R.string.settings_floor_hint)) {
                Field(floor, { v ->
                    floor = v.filter(Char::isDigit).take(4)
                    floor.toLongOrNull()?.let { g -> policy = policy.copy(minFreeBytes = g shl 30); graph.savePolicy(policy) }
                }, "", Modifier.width(88.dp), keyboardType = KeyboardType.Number)
            }
            SettingRow(stringResource(R.string.settings_wifi_only), stringResource(R.string.settings_wifi_only_hint)) {
                Toggle(wifiOnly, { on -> wifiOnly = on; graph.prefs.wifiOnly = on }, stringResource(R.string.settings_wifi_only))
            }
            SettingRow(stringResource(R.string.settings_evict), stringResource(R.string.settings_evict_hint)) {
                Toggle(policy.evictWatched, { on -> policy = policy.copy(evictWatched = on); graph.savePolicy(policy) }, stringResource(R.string.settings_evict))
            }
        }
        // The server's own settings, for those who run it (the web's SERVER rail).
        if (state.user?.role == "admin" || state.user?.role == "manager") {
            SettingsGroup(stringResource(R.string.admin_title)) {
                SettingRow(stringResource(R.string.settings_admin), stringResource(R.string.settings_admin_hint)) {
                    WButton(stringResource(R.string.admin_open), { vm.go(Screen.Admin) }, kind = Btn.Secondary)
                }
            }
        }
        SettingsGroup(stringResource(R.string.settings_account)) {
            // A row only when something waits: with nothing to do it is a note under the group, not a setting.
            if (queued.toInt() > 0) SettingRow(stringResource(R.string.settings_sync), pluralStringResource(R.plurals.settings_sync_waiting, queued.toInt(), queued.toInt())) {
                run {
                    WButton(stringResource(R.string.settings_sync_now), {
                        scope.launch {
                            runCatching { graph.core.flushProgress() }
                            queued = vm.queuedProgress()
                            vm.refreshProgress()
                        }
                    }, kind = Btn.Secondary)
                }
            }
            SettingRow(stringResource(R.string.settings_server), listOf(state.server, state.serverVersion).filter { it.isNotEmpty() }.joinToString(" · ")) {
                WButton(stringResource(R.string.settings_change), { vm.changeServer() }, kind = Btn.Secondary)
            }
            SettingRow(stringResource(R.string.settings_session), stringResource(R.string.settings_session_hint)) {
                WButton(stringResource(R.string.settings_logout), { vm.logout() }, kind = Btn.Danger)
            }
        }
        if (queued.toInt() == 0) Text(stringResource(R.string.settings_sync_none), Modifier.padding(top = 28.dp), color = l.muted, fontSize = 12.sp)
        Text(stringResource(R.string.settings_about, io.github.enrell.lain.core.coreVersion()), Modifier.padding(top = if (queued.toInt() == 0) 6.dp else 28.dp), color = l.muted, fontSize = 12.sp)
    }
}

/** Languages offered for audio and subtitles: ISO 639-2/T, as the server keeps them. */
private val LANGUAGES = listOf(
    "eng" to "English", "por" to "Português", "spa" to "Español", "fra" to "Français", "deu" to "Deutsch",
    "ita" to "Italiano", "jpn" to "日本語", "kor" to "한국어", "zho" to "中文",
)

/** A setting chosen from a list: the row shows the choice, a tap opens the list in a sheet. */
@Composable
private fun ChoiceRow(label: String, hint: String, shown: String, options: List<Pair<String, String>>, chosen: String, onPick: (String) -> Unit) {
    val l = LocalLain.current
    var open by remember { mutableStateOf(false) }
    // The list under its hint: beside it, a two-line hint was squeezed to four.
    SettingRow(label, hint, below = true) {
        // As wide as the segmented controls above and below it: sized to its words, each
        // list on the page had a width of its own.
        Row(
            Modifier.fillMaxWidth().heightIn(min = 44.dp).clip(l.buttonShape).background(l.tonal).clickable(onClickLabel = label) { open = true }.padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(shown, Modifier.weight(1f), color = l.text, fontSize = 14.sp, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            Icon(Ic.ChevronDown, null, tint = l.muted, modifier = Modifier.size(16.dp))
        }
    }
    if (open) {
        Sheet(label, { open = false }) {
            for ((value, name) in options) OptionRow(name, null, value == chosen, { open = false; onPick(value) })
        }
    }
}
