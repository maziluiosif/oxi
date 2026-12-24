package dev.oxi.android.ui

import android.text.format.DateUtils
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.oxi.android.Activity
import dev.oxi.android.MemoryEntry
import dev.oxi.android.Message
import dev.oxi.android.OxiViewModel
import dev.oxi.android.Schedule
import dev.oxi.android.UiState
import dev.oxi.android.chapterDividerLabel
import dev.oxi.android.summaryCardTitle

private val SUGGESTIONS = listOf(
    "What is running right now?",
    "What changed in my projects today?",
    "Every morning, tell me what's left to finish",
)

/** The first screen before the first message: what this is, and a few things to say. */
@Composable
fun EmptyAssistant(modifier: Modifier, onPick: (String) -> Unit) {
    Column(modifier.padding(horizontal = 28.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.size(52.dp).clip(CircleShape).background(Oxi.copperDim),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.Rounded.AutoAwesome, null, tint = Oxi.copper, modifier = Modifier.size(26.dp)) }
        Text("What can I do for you?", style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(top = 16.dp))
        Text(
            "I know all your projects and chats, can start work in any of them, and do things on a schedule.",
            color = Oxi.muted,
            style = MaterialTheme.typography.bodyMedium,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 6.dp, bottom = 18.dp),
        )
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            SUGGESTIONS.forEach { text ->
                Text(
                    text,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(Oxi.surface)
                        .border(1.dp, Oxi.line, RoundedCornerShape(14.dp))
                        .clickable { onPick(text) }
                        .padding(horizontal = 16.dp, vertical = 13.dp),
                )
            }
        }
    }
}

/** What works in the projects now, one tap away. Those waiting for an answer come first. */
@Composable
fun ActivityStrip(activity: List<Activity>, onOpen: (Activity) -> Unit) {
    if (activity.isEmpty()) return
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        activity.sortedByDescending { it.approval }.forEach { a ->
            Row(
                Modifier
                    .clip(RoundedCornerShape(50))
                    .background(Oxi.surface)
                    .border(1.dp, if (a.approval) Oxi.yellow.copy(alpha = 0.5f) else Oxi.line, RoundedCornerShape(50))
                    .clickable { onOpen(a) }
                    .padding(horizontal = 12.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(if (a.approval) Oxi.yellow else Oxi.copper))
                Text(
                    a.title.ifBlank { "New chat" },
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(start = 8.dp).widthIn(max = 170.dp),
                )
                Text(
                    if (a.approval) "needs you" else a.project,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (a.approval) Oxi.yellow else Oxi.faint,
                    maxLines = 1,
                    modifier = Modifier.padding(start = 8.dp),
                )
            }
        }
    }
}

/** A turn nobody typed: which schedule or finished task it is, and the rest on a tap. */
@Composable
fun ReportRow(m: Message.User) {
    var open by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Oxi.surface)
            .clickable { open = !open }.padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(
                if (m.scheduled != null) Icons.Rounded.Schedule else Icons.Rounded.CheckCircle,
                null, tint = Oxi.copper, modifier = Modifier.size(16.dp),
            )
            Text(
                m.scheduled ?: "Report on finished work",
                style = MaterialTheme.typography.labelLarge,
                color = Oxi.muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(horizontal = 9.dp),
            )
            Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(16.dp).rotate(if (open) 180f else 0f))
        }
        AnimatedVisibility(open) {
            // A schedule's prompt starts after the note to the assistant.
            val body = if (m.scheduled != null) m.text.substringAfter("\n\n") else m.text
            Text(body.trim(), style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.padding(top = 8.dp))
        }
    }
}

/** Simple, non-interactive divider bar marking a chapter rotation. */
@Composable
fun ChapterDividerRow(rotatedAt: Long) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        HorizontalDivider(Modifier.weight(1f), color = Oxi.line)
        Text(
            chapterDividerLabel(rotatedAt),
            style = MaterialTheme.typography.labelSmall,
            color = Oxi.muted,
            maxLines = 1,
            modifier = Modifier
                .padding(horizontal = 10.dp)
                .clip(RoundedCornerShape(50))
                .background(Oxi.surface)
                .border(1.dp, Oxi.line, RoundedCornerShape(50))
                .padding(horizontal = 10.dp, vertical = 3.dp),
        )
        HorizontalDivider(Modifier.weight(1f), color = Oxi.line)
    }
}

/** A collapsed summary or previous-chapter handoff card in the transcript. */
@Composable
fun SummaryRow(m: Message.User) {
    var open by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Oxi.surface)
            .border(1.dp, Oxi.line, RoundedCornerShape(12.dp))
            .clickable { open = !open }.padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Rounded.History, null, tint = Oxi.muted, modifier = Modifier.size(16.dp))
            Text(
                summaryCardTitle(m.text),
                style = MaterialTheme.typography.labelLarge,
                color = Oxi.muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(horizontal = 9.dp),
            )
            Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(16.dp).rotate(if (open) 180f else 0f))
        }
        AnimatedVisibility(open) {
            Text(m.text.trim(), style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.padding(top = 8.dp))
        }
    }
}

private val MEMORY_SECTIONS = listOf(
    "profile" to "Profile",
    "open_loop" to "Open loop",
    "project" to "Project",
    "note" to "Note",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MemorySheet(vm: OxiViewModel, state: UiState, onDismiss: () -> Unit) {
    val assistant = state.assistant ?: return
    val ctx = assistant.context
    val busy = ctx?.compacting == true || state.chat?.running == true
    var filter by remember { mutableStateOf("") }
    var editing by remember { mutableStateOf<MemoryEntry?>(null) }
    var adding by remember { mutableStateOf(false) }

    val needle = filter.trim().lowercase()
    val shown = remember(assistant.memory, needle) {
        if (needle.isEmpty()) assistant.memory
        else assistant.memory.filter {
            "${it.section} ${it.key} ${it.content}".lowercase().contains(needle)
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Oxi.surface,
    ) {
        Column(Modifier.fillMaxWidth().padding(bottom = 24.dp)) {
            if (ctx != null) {
                Box(Modifier.padding(horizontal = 16.dp)) { SectionLabel("Context") }
                Text(
                    ctx.summaryLine(),
                    style = MaterialTheme.typography.bodySmall,
                    color = Oxi.muted,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                )
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    ContextActionPill("Compact now", enabled = !busy) { vm.compactAssistant() }
                    ContextActionPill("New chapter", enabled = !busy) { vm.rotateAssistant() }
                }
                if (assistant.memorySupported || assistant.memory.isNotEmpty()) {
                    HorizontalDivider(Modifier.padding(vertical = 8.dp), color = Oxi.line)
                }
            }
            if (assistant.memorySupported || assistant.memory.isNotEmpty()) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.weight(1f)) { SectionLabel("Memory (${assistant.memory.size})") }
                    IconButton(onClick = { adding = true }) {
                        Icon(Icons.Rounded.Add, "Add memory", tint = Oxi.copper)
                    }
                }
                if (assistant.memory.size > 3 || filter.isNotEmpty()) {
                    OutlinedTextField(
                        value = filter,
                        onValueChange = { filter = it },
                        singleLine = true,
                        placeholder = { Text("Filter memory\u2026") },
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp),
                    )
                }
                if (shown.isEmpty()) {
                    Text(
                        if (assistant.memory.isEmpty()) "Nothing saved yet. The assistant remembers preferences and open loops here."
                        else "No entries match the filter.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = Oxi.muted,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
                    )
                } else {
                    LazyColumn(Modifier.weight(1f, fill = false)) {
                        items(shown, key = { it.id }) { entry ->
                            MemoryRow(
                                entry = entry,
                                onEdit = { editing = entry },
                                onDelete = { vm.deleteMemory(entry) },
                            )
                        }
                    }
                }
            }
        }
    }

    if (adding || editing != null) {
        MemoryEditorDialog(
            initial = editing,
            onDismiss = { adding = false; editing = null },
            onSave = { section, key, content ->
                vm.saveMemory(section, key, content, editing?.id)
                adding = false
                editing = null
            },
        )
    }
}

@Composable
private fun ContextActionPill(label: String, enabled: Boolean, onClick: () -> Unit) {
    val bg = if (enabled) Oxi.raised else Oxi.surface
    val fg = if (enabled) Oxi.text else Oxi.faint
    Box(
        Modifier
            .clip(RoundedCornerShape(50))
            .background(bg)
            .border(1.dp, Oxi.line, RoundedCornerShape(50))
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
    ) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = fg)
    }
}

@Composable
private fun MemoryRow(entry: MemoryEntry, onEdit: () -> Unit, onDelete: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clickable { onEdit() }.padding(start = 20.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(entry.sectionLabel, style = MaterialTheme.typography.labelSmall, color = Oxi.copper)
                Text(
                    entry.key,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(entry.content, style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.padding(top = 3.dp))
            Text("${entry.id} \u00b7 ${entry.source}", style = MaterialTheme.typography.labelSmall, color = Oxi.faint, modifier = Modifier.padding(top = 3.dp))
        }
        Box {
            IconButton(onClick = { menu = true }) {
                Icon(Icons.Rounded.MoreVert, "Manage ${entry.key}", tint = Oxi.muted)
            }
            DropdownMenu(menu, { menu = false }, containerColor = Oxi.raised) {
                DropdownMenuItem(text = { Text("Edit") }, onClick = { menu = false; onEdit() })
                DropdownMenuItem(text = { Text("Delete", color = Oxi.red) }, onClick = { menu = false; onDelete() })
            }
        }
    }
}

@Composable
private fun MemoryEditorDialog(
    initial: MemoryEntry?,
    onDismiss: () -> Unit,
    onSave: (section: String, key: String, content: String) -> Unit,
) {
    var section by remember(initial) { mutableStateOf(initial?.section ?: "profile") }
    var key by remember(initial) { mutableStateOf(initial?.key.orEmpty()) }
    var content by remember(initial) { mutableStateOf(initial?.content.orEmpty()) }
    val canSave = key.isNotBlank() && content.isNotBlank()

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Oxi.surface,
        title = { Text(if (initial != null) "Edit memory" else "Add memory") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    MEMORY_SECTIONS.forEach { (slug, label) ->
                        val active = section == slug
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(50))
                                .background(if (active) Oxi.copperDim else Oxi.raised)
                                .border(1.dp, if (active) Oxi.copper else Oxi.line, RoundedCornerShape(50))
                                .clickable { section = slug }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                        ) {
                            Text(label, style = MaterialTheme.typography.labelMedium, color = if (active) Oxi.copper else Oxi.muted)
                        }
                    }
                }
                OutlinedTextField(
                    value = key,
                    onValueChange = { key = it },
                    label = { Text("Key") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = content,
                    onValueChange = { content = it },
                    label = { Text("Note") },
                    minLines = 2,
                    maxLines = 5,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(enabled = canSave, onClick = { onSave(section, key, content) }) {
                Text(if (initial != null) "Update" else "Save")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SchedulesSheet(vm: OxiViewModel, state: UiState, onDismiss: () -> Unit) {
    val schedules = state.assistant?.schedules.orEmpty()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Oxi.surface,
    ) {
        Column(Modifier.fillMaxWidth().padding(bottom = 28.dp)) {
            Box(Modifier.padding(horizontal = 16.dp)) { SectionLabel("Scheduled") }
            if (schedules.isEmpty()) {
                Text(
                    "Nothing yet. Tell the assistant what you want and when, like \u201cevery morning, send me a report\u201d.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = Oxi.muted,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
                )
            }
            LazyColumn(Modifier.weight(1f, fill = false)) {
                items(schedules, key = { it.id }) { ScheduleRow(it, vm, onDismiss) }
            }
        }
    }
}

@Composable
private fun ScheduleRow(s: Schedule, vm: OxiViewModel, onDismiss: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var open by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val done = !s.repeats && s.nextRun == null && s.lastRun != null
    Row(
        Modifier.fillMaxWidth().clickable { open = !open }.padding(start = 20.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 10.dp)) {
            Text(s.title, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val next = s.nextRun?.let {
                DateUtils.formatDateTime(
                    context, it * 1000,
                    DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_ALL,
                )
            }
            Text(
                listOfNotNull(
                    s.whenText,
                    when {
                        done -> "done"
                        !s.enabled -> "paused"
                        else -> next?.let { "next $it" }
                    },
                ).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = Oxi.muted,
            )
            AnimatedVisibility(open) {
                Text(s.prompt, style = MaterialTheme.typography.bodySmall, color = Oxi.faint, modifier = Modifier.padding(top = 6.dp))
            }
        }
        if (!done) Switch(checked = s.enabled, onCheckedChange = { vm.setScheduleEnabled(s, it) })
        Box {
            IconButton(onClick = { menu = true }) { Icon(Icons.Rounded.MoreVert, "Manage ${s.title}", tint = Oxi.muted) }
            DropdownMenu(menu, { menu = false }, containerColor = Oxi.raised) {
                DropdownMenuItem(text = { Text("Run now") }, onClick = { menu = false; vm.runSchedule(s); onDismiss() })
                DropdownMenuItem(text = { Text("Delete", color = Oxi.red) }, onClick = { menu = false; vm.deleteSchedule(s) })
            }
        }
    }
}
