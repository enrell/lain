package io.github.enrell.lain.ui.screens

import android.text.format.DateUtils
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.enrell.lain.R
import io.github.enrell.lain.core.AdminLibrary
import io.github.enrell.lain.core.AdminUser
import io.github.enrell.lain.core.LainCoreInterface
import io.github.enrell.lain.core.ScanInfo
import io.github.enrell.lain.core.TagInfo
import io.github.enrell.lain.core.TranscodeSessionInfo
import io.github.enrell.lain.ui.AdminModel
import io.github.enrell.lain.ui.AdminNote
import io.github.enrell.lain.ui.AdminState
import io.github.enrell.lain.ui.theme.LocalLain

/**
 * The server's administration on the phone: the web's admin pages
 * (Settings → Libraries, Transcoding, Users) as one dashboard. The scan and
 * its metadata pass first, then visual tagging, the libraries' taggers, the
 * sessions running and the accounts. A manager sees the first two, as the
 * server lets a manager run them.
 *
 * Keys, shown beside their actions: R looks again, S scans, M fetches
 * metadata, T starts or stops tagging. Everything is also focusable and
 * runs on Enter.
 */
@Composable
fun AdminScreen(core: LainCoreInterface, admin: Boolean, selfId: String) {
    val l = LocalLain.current
    val scope = rememberCoroutineScope()
    val model = remember { AdminModel(core, scope, admin) }
    val state by model.state.collectAsStateWithLifecycle()
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) {
        model.refresh()
        focus.requestFocus()
        model.watch()
    }
    Column(
        Modifier.fillMaxSize().focusRequester(focus).focusable()
            .onPreviewKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown || e.isCtrlPressed || e.isAltPressed) return@onPreviewKeyEvent false
                when (e.key) {
                    Key.R -> { model.refresh(); true }
                    Key.S -> { model.startScan(); true }
                    Key.M -> { model.startEnrich(retry = e.isShiftPressed); true }
                    Key.T -> if (admin) { model.toggleTagging(); true } else false
                    else -> false
                }
            }
            .verticalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 40.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.admin_title), color = l.text, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.4).sp)
                if (state.version.isNotEmpty()) {
                    Text(stringResource(R.string.admin_version, state.version), Modifier.padding(top = 2.dp), color = l.muted, fontSize = 13.sp)
                }
            }
            Action(stringResource(R.string.admin_refresh), "R", { model.refresh() })
        }
        NoteText(state, model)
        ErrorLine(state.error, Modifier.padding(top = 10.dp))
        ScanGroup(state.scan, model, admin)
        if (admin) {
            TaggingGroup(state.tagging, state.libraries.any { it.tagger != "off" }, model)
            LibrariesGroup(state.libraries, model)
            SessionsGroup(state.sessions, model)
            UsersGroup(state.users, selfId, model)
        }
    }
}

@Composable
private fun NoteText(state: AdminState, model: AdminModel) {
    val l = LocalLain.current
    val note = state.note ?: return
    val text = when (note) {
        AdminNote.ScanQueued -> stringResource(R.string.admin_scan_queued)
        AdminNote.EnrichQueued -> stringResource(R.string.admin_enrich_queued)
        AdminNote.TagQueued -> stringResource(R.string.admin_tag_queued)
        AdminNote.TagStopping -> stringResource(R.string.admin_tag_stopping_note)
        AdminNote.Saved -> stringResource(R.string.admin_saved)
    }
    Text(text, Modifier.padding(top = 10.dp), color = l.ok, fontSize = 13.sp)
    LaunchedEffect(note) {
        kotlinx.coroutines.delay(4_000)
        model.clearNote()
    }
}

/** "5 minutes ago", in the device's language; "just now" under a minute (not "0 minutes ago"). */
@Composable
private fun ago(unixSec: Long): String {
    val now = System.currentTimeMillis()
    if (now - unixSec * 1000 < DateUtils.MINUTE_IN_MILLIS) return stringResource(R.string.admin_just_now)
    return DateUtils.getRelativeTimeSpanString(unixSec * 1000, now, DateUtils.MINUTE_IN_MILLIS).toString()
}

@Composable
private fun Progress(fraction: Double?) {
    val l = LocalLain.current
    val m = Modifier.fillMaxWidth().padding(top = 8.dp)
    if (fraction != null) LinearProgressIndicator({ fraction.toFloat() }, m, color = l.accent, trackColor = l.tonal)
    else LinearProgressIndicator(m, color = l.accent, trackColor = l.tonal)
}

@Composable
private fun ScanGroup(scan: ScanInfo?, model: AdminModel, admin: Boolean) {
    val l = LocalLain.current
    SettingsGroup(stringResource(R.string.admin_scan)) {
        val running = scan?.state == "running"
        val hint = when {
            scan == null -> ""
            running -> stringResource(
                when (scan.phase) {
                    "walk" -> R.string.admin_scan_walk
                    "commit" -> R.string.admin_scan_commit
                    else -> R.string.admin_scan_identify
                },
            ) + (scan.fraction?.let { " · ${(it * 100).toInt()} %" } ?: "")
            scan.state == "error" -> stringResource(R.string.admin_failed, scan.error)
            scan.finishedAt > 0 -> stringResource(R.string.admin_scan_last, ago(scan.finishedAt), scan.identified, scan.unidentified, scan.missing) +
                (if (scan.unreadable > 0) " · " + stringResource(R.string.admin_scan_unreadable, scan.unreadable) else "")
            else -> stringResource(R.string.admin_scan_never)
        }
        SettingRow(stringResource(R.string.admin_scan_label), hint, below = true) {
            Column {
                Action(
                    stringResource(if (scan?.queued == true) R.string.admin_scan_waiting else if (running) R.string.admin_scan_after else R.string.admin_scan_now),
                    "S", { model.startScan() }, primary = !running, enabled = scan?.queued != true,
                )
                if (running) Progress(scan?.fraction)
            }
        }
        val e = scan?.enrich
        val enriching = e?.state == "running"
        val enrichHint = when {
            e == null -> stringResource(R.string.admin_enrich_hint)
            enriching -> stringResource(R.string.admin_enrich_running, e.done, e.total)
            e.state == "error" -> stringResource(R.string.admin_failed, e.error)
            e.finishedAt > 0 -> stringResource(R.string.admin_enrich_last, ago(e.finishedAt), e.enriched, e.skipped)
            else -> stringResource(R.string.admin_enrich_hint)
        }
        SettingRow(stringResource(R.string.admin_enrich), enrichHint, below = true) {
            Column {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Action(stringResource(R.string.admin_enrich_now), "M", { model.startEnrich() }, enabled = !enriching)
                    if ((e?.skipped ?: 0) > 0 && admin) Action(stringResource(R.string.admin_enrich_retry), "⇧M", { model.startEnrich(retry = true) }, enabled = !enriching)
                }
                if (enriching) Progress(e?.let { if (it.total > 0) it.done.toDouble() / it.total else null })
            }
        }
    }
}

@Composable
private fun TaggingGroup(tag: TagInfo?, anyTagger: Boolean, model: AdminModel) {
    val l = LocalLain.current
    SettingsGroup(stringResource(R.string.admin_tagging)) {
        val running = tag?.state == "running"
        val stopping = tag?.state == "stopping"
        val hint = when {
            tag == null -> ""
            !tag.available -> stringResource(R.string.admin_tag_unavailable)
            stopping -> stringResource(R.string.admin_tag_stopping)
            running && tag.total == 0L -> stringResource(R.string.admin_tag_starting)
            running -> stringResource(R.string.admin_tag_running, tag.done, tag.total, tag.currentLibrary, tag.currentModel)
            tag.state == "error" -> stringResource(R.string.admin_failed, tag.error)
            tag.state == "done" || tag.state == "stopped" -> stringResource(
                if (tag.state == "done") R.string.admin_tag_done else R.string.admin_tag_stopped,
                if (tag.finishedAt > 0) ago(tag.finishedAt) else "",
                tag.tagged, tag.skipped, tag.failed,
            )
            !anyTagger -> stringResource(R.string.admin_tag_none)
            else -> stringResource(R.string.admin_tag_hint)
        }
        SettingRow(stringResource(R.string.admin_tagging_label), hint, below = true) {
            Column {
                if (running && tag?.device?.isNotEmpty() == true) {
                    Text(
                        if (tag.device == "cpu") stringResource(R.string.admin_tag_cpu) else stringResource(R.string.admin_tag_cuda),
                        Modifier.padding(bottom = 8.dp), color = if (tag.device == "cpu") l.warn else l.muted, fontSize = 12.sp,
                    )
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    when {
                        running -> Action(stringResource(R.string.admin_tag_stop), "T", { model.stopTagging() })
                        stopping -> Action(stringResource(R.string.admin_tag_stopping_short), null, {}, enabled = false)
                        else -> {
                            val can = tag?.available == true && anyTagger
                            Action(
                                stringResource(if (tag?.state == "stopped") R.string.admin_tag_resume else R.string.admin_tag_start),
                                "T", { model.startTagging() }, primary = can, enabled = can,
                            )
                            Action(stringResource(R.string.admin_tag_force), null, { model.startTagging(force = true) }, enabled = can)
                        }
                    }
                }
                if (running || stopping) Progress(tag?.let { if (it.total > 0) it.done.toDouble() / it.total else null })
            }
        }
    }
}

private val TAGGERS = listOf("off", "joytag", "haruka")

@Composable
private fun taggerName(id: String): String = stringResource(
    when (id) {
        "joytag" -> R.string.admin_tagger_joytag
        "haruka" -> R.string.admin_tagger_haruka
        else -> R.string.admin_tagger_off
    },
)

@Composable
private fun LibrariesGroup(libraries: List<AdminLibrary>, model: AdminModel) {
    SettingsGroup(stringResource(R.string.admin_libraries)) {
        if (libraries.isEmpty()) {
            SettingRow(stringResource(R.string.admin_libraries_none)) {}
        }
        for (lib in libraries) {
            val facts = listOfNotNull(lib.kind.takeIf { it.isNotEmpty() }, stringResource(R.string.admin_private).takeIf { lib.private }, lib.path)
            SettingRow(lib.name, facts.joinToString(" · ")) {
                Choice(
                    stringResource(R.string.admin_tagger_for, lib.name),
                    taggerName(lib.tagger),
                    TAGGERS.map { taggerName(it) to (it == lib.tagger) },
                ) { i -> if (TAGGERS[i] != lib.tagger) model.setTagger(lib.id, TAGGERS[i]) }
            }
        }
    }
}

@Composable
private fun SessionsGroup(sessions: List<TranscodeSessionInfo>, model: AdminModel) {
    SettingsGroup(stringResource(R.string.admin_sessions)) {
        if (sessions.isEmpty()) {
            SettingRow(stringResource(R.string.admin_sessions_none), stringResource(R.string.admin_sessions_hint)) {}
        }
        for (s in sessions) {
            val what = buildList {
                add(s.method.ifEmpty { s.delivery })
                if (s.width > 0) add("${s.width}×${s.height}")
                if (s.encoder.isNotEmpty()) add(s.encoder + (if (s.hardware.isNotEmpty()) " (${s.hardware})" else ""))
                if (s.fps > 0) add("${s.fps.toInt()} fps")
                if (s.progress > 0) add("${(s.progress * 100).toInt()} %")
            }.joinToString(" · ")
            SettingRow(s.userId.removePrefix("user-").ifEmpty { s.session.take(8) } + " · " + s.state, what + if (s.reasons.isNotEmpty()) "\n" + s.reasons.joinToString(", ") else "") {
                Action(stringResource(R.string.admin_session_stop), null, { model.stopSession(s.session) })
            }
        }
    }
}

private val ROLES = listOf("user", "manager", "admin")

@Composable
private fun roleName(role: String): String = stringResource(
    when (role) {
        "admin" -> R.string.admin_role_admin
        "manager" -> R.string.admin_role_manager
        else -> R.string.admin_role_user
    },
)

@Composable
private fun UsersGroup(users: List<AdminUser>, selfId: String, model: AdminModel) {
    val l = LocalLain.current
    SettingsGroup(stringResource(R.string.admin_users)) {
        for (u in users) {
            val you = u.id == selfId
            val hint = listOfNotNull(
                stringResource(R.string.admin_you).takeIf { you },
                stringResource(R.string.admin_disabled).takeIf { u.disabled },
                stringResource(R.string.admin_joined, ago(u.createdAt)).takeIf { u.createdAt > 0 },
            ).joinToString(" · ")
            SettingRow(u.username, hint, below = !you) {
                if (you) {
                    Text(roleName(u.role), color = l.muted, fontSize = 13.sp)
                } else {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                        Choice(stringResource(R.string.admin_role_for, u.username), roleName(u.role), ROLES.map { roleName(it) to (it == u.role) }) { i ->
                            if (ROLES[i] != u.role) model.setUserRole(u.id, ROLES[i])
                        }
                        Toggle(!u.disabled, { on -> model.setUserDisabled(u.id, !on) }, stringResource(R.string.admin_active_for, u.username))
                        Text(stringResource(if (u.disabled) R.string.admin_disabled else R.string.admin_active), color = l.muted, fontSize = 13.sp)
                    }
                }
            }
        }
    }
}

/**
 * A choice as the player's settings show one: the value in a bordered box
 * that opens the list (a select). [label] names it for TalkBack.
 */
@Composable
private fun Choice(label: String, value: String, options: List<Pair<String, Boolean>>, onPick: (Int) -> Unit) {
    val l = LocalLain.current
    var open by remember { mutableStateOf(false) }
    val box = RoundedCornerShape(6.dp)
    Box {
        Row(
            Modifier.widthIn(min = 120.dp).heightIn(min = 36.dp).background(l.bg, box).border(1.dp, l.line, box)
                .clickable(onClickLabel = label) { open = true }.padding(start = 10.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(value, Modifier.weight(1f, fill = false).padding(end = 6.dp), color = l.text, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Ic.ChevronDown, null, tint = l.muted, modifier = Modifier.size(16.dp))
        }
        DropdownMenu(open, { open = false }, containerColor = l.bg, shape = box, border = BorderStroke(1.dp, l.line)) {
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
