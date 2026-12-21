package dev.oxi.android.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.core.content.ContextCompat
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.Checklist
import androidx.compose.material.icons.rounded.Commit
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.PhotoCamera
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.AttachFile
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.AddComment
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.Psychology
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.oxi.android.Approval
import dev.oxi.android.Block
import dev.oxi.android.approvalTitle
import dev.oxi.android.ConnState
import dev.oxi.android.MainActivity
import dev.oxi.android.Message
import dev.oxi.android.Todo
import dev.oxi.android.latestTodoArgs
import dev.oxi.android.parseTodos
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import dev.oxi.android.OpenChat
import dev.oxi.android.OxiViewModel
import dev.oxi.android.PendingAttachment
import dev.oxi.android.UiState
import dev.oxi.android.VoiceState
import dev.oxi.android.isPreviousChapterHandoff

@Composable
fun ChatScreen(vm: OxiViewModel, state: UiState) {
    val chat = state.chat ?: return
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // The view model keeps drafts per chat; the seed says it changed one behind our back.
    var draft by remember(chat.root, chat.id, chat.draftSeed) { mutableStateOf(vm.draftFor(chat)) }
    var picker by remember { mutableStateOf(false) }
    var rename by remember { mutableStateOf(false) }
    var schedules by remember { mutableStateOf(false) }
    var memorySheet by remember { mutableStateOf(false) }
    val assistant = state.assistant?.takeIf { state.onAssistant }
    var zoom by remember { mutableStateOf<ImageBitmap?>(null) }
    val images by vm.images.collectAsState()
    val imageErrors by vm.imageErrors.collectAsState()
    val pickPhotos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(MAX_PICK)) { vm.attach(it) }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { vm.attach(it) }
    val recordAudioPerm = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) vm.startVoice(draft)
        else vm.toast("Allow microphone access to use voice input")
    }
    val startVoice = {
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (granted) vm.startVoice(draft) else recordAudioPerm.launch(Manifest.permission.RECORD_AUDIO)
    }
    val list = rememberLazyListState()
    // Jump to the end once the transcript has loaded, then follow only from the bottom.
    var opened by remember(chat.id) { mutableStateOf(false) }
    // Keep following the reply while the user is at the bottom.
    val atBottom by remember {
        derivedStateOf {
            val info = list.layoutInfo
            val last = info.visibleItemsInfo.lastOrNull()
            last == null || (last.index >= info.totalItemsCount - 1 && last.offset + last.size <= info.viewportEndOffset + 80)
        }
    }
    // Follow the reply until the user scrolls up, not whenever the end is out of view: the
    // checklist or an approval card appearing shrinks the list without anyone scrolling.
    var follow by remember(chat.id) { mutableStateOf(true) }
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress to atBottom }.collect { (scrolling, bottom) -> if (scrolling) follow = bottom }
    }
    val hasArchived = assistant != null && chat.archivedChapters.isNotEmpty()
    val hideActiveHandoff = hasArchived && chat.messages.firstOrNull()?.let(::isPreviousChapterHandoff) == true
    val activeVisibleStart = if (hideActiveHandoff) 1 else 0
    val prefixItemCount = if (assistant == null) 0 else {
        var count = 0
        if (chat.loadingPreviousChapter || chat.oldestPreviousChapter != null) count += 1
        chat.archivedChapters.forEachIndexed { ci, ch ->
            if (ci > 0) count += 1
            val start = if (ci > 0 && ch.messages.firstOrNull()?.let(::isPreviousChapterHandoff) == true) 1 else 0
            count += (ch.messages.size - start).coerceAtLeast(0)
        }
        if (hasArchived) count += 1
        count
    }
    val lastActiveListIndex = (prefixItemCount + (chat.messages.size - activeVisibleStart) - 1).coerceAtLeast(0)
    val contentKey = chat.messages.size to (chat.messages.lastOrNull()?.let(::contentSize) ?: 0)
    LaunchedEffect(contentKey, chat.approval, chat.messages.lastOrNull()?.let(::latestTodoArgsOf)) {
        if ((follow || !opened) && chat.messages.isNotEmpty()) {
            list.scrollToItem(lastActiveListIndex, Int.MAX_VALUE / 2)
            opened = true
        }
    }
    // Preserve scroll position when older chapters are prepended above the viewport.
    var prevArchivedCount by remember(chat.id) { mutableStateOf(chat.archivedChapters.size) }
    var prevFirstVisibleKey by remember(chat.id) { mutableStateOf<Any?>(null) }
    var prevFirstVisibleOffset by remember(chat.id) { mutableStateOf(0) }
    LaunchedEffect(list) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.firstOrNull()?.let { it.key to it.offset } }
            .collect { pair ->
                if (pair != null) {
                    prevFirstVisibleKey = pair.first
                    prevFirstVisibleOffset = pair.second
                }
            }
    }
    LaunchedEffect(chat.archivedChapters.size) {
        val grew = chat.archivedChapters.size > prevArchivedCount
        prevArchivedCount = chat.archivedChapters.size
        val anchorKey = prevFirstVisibleKey
        val anchorOffset = (-prevFirstVisibleOffset).coerceAtLeast(0)
        if (grew && !follow && anchorKey != null) {
            val idx = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == anchorKey }?.index
                ?: run {
                    // Locate the previously visible key in the flat item sequence.
                    var pos = 0
                    var found = -1
                    if (assistant != null && (chat.loadingPreviousChapter || chat.oldestPreviousChapter != null)) pos += 1
                    for ((ci, ch) in chat.archivedChapters.withIndex()) {
                        if (ci > 0) {
                            if ("div:${ch.id}" == anchorKey) { found = pos; break }
                            pos += 1
                        }
                        val start = if (ci > 0 && ch.messages.firstOrNull()?.let(::isPreviousChapterHandoff) == true) 1 else 0
                        for (mi in start until ch.messages.size) {
                            if ("${ch.id}:$mi" == anchorKey) { found = pos; break }
                            pos += 1
                        }
                        if (found >= 0) break
                    }
                    if (found < 0 && hasArchived) {
                        if ("div:active" == anchorKey) found = pos
                        pos += 1
                    }
                    if (found < 0) {
                        for (mi in activeVisibleStart until chat.messages.size) {
                            if ("active:$mi" == anchorKey) { found = pos; break }
                            pos += 1
                        }
                    }
                    found
                }
            if (idx >= 0) list.scrollToItem(idx, anchorOffset)
        }
    }
    LaunchedEffect(list, opened, chat.oldestPreviousChapter, chat.loadingPreviousChapter) {
        if (assistant == null || !opened || chat.loadingPreviousChapter || chat.oldestPreviousChapter == null) return@LaunchedEffect
        snapshotFlow { list.firstVisibleItemIndex }.collect { idx ->
            if (idx <= 1 && !chat.loadingPreviousChapter && chat.oldestPreviousChapter != null) {
                vm.loadPreviousChapter()
            }
        }
    }
    LaunchedEffect(chat.id == null) {
        if (chat.id == null && chat.messages.isEmpty() && !hasArchived) list.scrollToItem(0)
    }

    Column(Modifier.fillMaxSize().background(Oxi.bg).imePadding()) {
        if (assistant != null) TopBar(
            title = "Assistant",
            subtitle = listOfNotNull(
                state.active?.name?.takeIf { state.servers.size > 1 },
                when (state.conn) {
                    is ConnState.Failed -> "offline, retrying"
                    ConnState.Connecting -> "connecting…"
                    else -> null
                },
                if (assistant.context?.compacting == true) "compacting…" else chat.contextPct?.let { "$it% context" },
            ).joinToString(" · "),
            leading = { Icon(Icons.Rounded.AutoAwesome, null, tint = Oxi.copper, modifier = Modifier.padding(end = 8.dp).size(20.dp)) },
            actions = {
                IconButton(onClick = { vm.openProjects() }) { Icon(Icons.Rounded.Folder, "Projects", tint = Oxi.muted) }
                if (assistant.memorySupported || assistant.context != null) {
                    IconButton(onClick = { memorySheet = true }) {
                        Icon(
                            Icons.Rounded.Psychology,
                            "Memory and context",
                            tint = if (assistant.context?.compacting == true) Oxi.copper else Oxi.muted,
                        )
                    }
                }
                IconButton(onClick = { schedules = true }) {
                    Icon(Icons.Rounded.Schedule, "Scheduled", tint = if (assistant.nextRun != null) Oxi.copper else Oxi.muted)
                }
                if (chat.id != null) IconButton(onClick = { vm.freshAssistant() }) { Icon(Icons.Rounded.AddComment, "Start fresh", tint = Oxi.muted) }
                ServerSwitchButton(vm, state)
            },
        ) else TopBar(
            title = chat.title.ifBlank { "New chat" },
            subtitle = listOfNotNull(
                state.active?.name?.takeIf { state.servers.size > 1 },
                chat.root.substringAfterLast('/'),
                chat.contextPct?.let { "$it% context" },
            ).joinToString(" · "),
            onBack = { vm.closeChat() },
            actions = {
                IconButton(onClick = { vm.openGit() }) { Icon(Icons.Rounded.Commit, "Source control", tint = Oxi.muted) }
                if (chat.id != null) IconButton(onClick = { rename = true }) { Icon(Icons.Rounded.Edit, "Rename", tint = Oxi.muted) }
                ServerSwitchButton(vm, state)
            },
        )
        if (assistant != null && (assistant.fallback || state.hubStatus != null)) {
            val label = if (assistant.fallback) "Running on fallback · ${state.active?.name} → ${assistant.hosts.firstOrNull().orEmpty()} · " else ""
            Text(label + (state.hubStatus ?: "Sync pending"), color = Oxi.copper, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (chat.loading && chat.messages.isEmpty() && !hasArchived) {
                CircularProgressIndicator(Modifier.align(Alignment.Center), color = Oxi.copper)
            } else if (chat.messages.isEmpty() && !hasArchived && assistant != null) {
                EmptyAssistant(Modifier.align(Alignment.Center)) { draft = it; vm.setDraft(chat, it) }
            } else if (chat.messages.isEmpty() && !hasArchived) {
                EmptyChat(chat, Modifier.align(Alignment.Center))
            }
            LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (assistant != null) {
                    if (chat.loadingPreviousChapter || chat.oldestPreviousChapter != null) {
                        item(key = "load_prev_chapter") {
                            Box(Modifier.fillMaxWidth().padding(vertical = 6.dp), contentAlignment = Alignment.Center) {
                                if (chat.loadingPreviousChapter) {
                                    Text("Loading earlier chapter…", style = MaterialTheme.typography.labelSmall, color = Oxi.muted)
                                } else {
                                    Text(
                                        "Load earlier chapter",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = Oxi.muted,
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(50))
                                            .clickable { vm.loadPreviousChapter() }
                                            .padding(horizontal = 12.dp, vertical = 4.dp),
                                    )
                                }
                            }
                        }
                    }
                    chat.archivedChapters.forEachIndexed { ci, chapter ->
                        if (ci > 0) {
                            val prevAt = chat.archivedChapters[ci - 1].rotatedAt
                            val dividerAt = chapter.previousChapter?.rotatedAt?.takeIf { it > 0L } ?: prevAt
                            item(key = "div:${chapter.id}") {
                                ChapterDividerRow(dividerAt)
                            }
                        }
                        val startIdx = if (ci > 0 && chapter.messages.firstOrNull()?.let(::isPreviousChapterHandoff) == true) 1 else 0
                        val visible = chapter.messages.drop(startIdx)
                        itemsIndexed(
                            visible,
                            key = { offset, _ -> "${chapter.id}:${startIdx + offset}" },
                        ) { offset, message ->
                            val index = startIdx + offset
                            when (message) {
                                is Message.User -> when {
                                    message.report -> ReportRow(message)
                                    message.summary -> SummaryRow(message)
                                    else -> UserBubble(message, index, chapter.id, vm, images) { zoom = it }
                                }
                                is Message.Assistant -> AssistantMessage(message, live = false, vm, images, imageErrors) { zoom = it }
                            }
                        }
                    }
                    if (hasArchived) {
                        val fallbackAt = chat.archivedChapters.lastOrNull()?.rotatedAt ?: 0L
                        val activeDividerAt = chat.previousChapter?.rotatedAt?.takeIf { it > 0L } ?: fallbackAt
                        item(key = "div:active") {
                            ChapterDividerRow(activeDividerAt)
                        }
                    }
                }
                val activeMessages = chat.messages.drop(activeVisibleStart)
                itemsIndexed(
                    activeMessages,
                    key = { offset, _ -> "active:${activeVisibleStart + offset}" },
                ) { offset, message ->
                    val index = activeVisibleStart + offset
                    when (message) {
                        is Message.User -> when {
                            message.report -> ReportRow(message)
                            message.summary -> SummaryRow(message)
                            else -> UserBubble(message, index, chat.id, vm, images) { zoom = it }
                        }
                        is Message.Assistant -> AssistantMessage(message, live = chat.running && index == chat.messages.lastIndex, vm, images, imageErrors) { zoom = it }
                    }
                }
                if (chat.status != null || chat.error != null) {
                    item(key = "status_error") {
                        Text(
                            chat.error ?: chat.status ?: "",
                            color = if (chat.error != null) Oxi.red else Oxi.yellow,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
            if (!atBottom && chat.messages.isNotEmpty()) {
                Box(
                    Modifier
                        .align(Alignment.BottomCenter)
                        .padding(bottom = 10.dp)
                        .size(36.dp)
                        .clip(CircleShape)
                        .background(Oxi.raised)
                        .border(1.dp, Oxi.line, CircleShape)
                        .clickable { follow = true; scope.launch { list.scrollToItem(lastActiveListIndex, Int.MAX_VALUE / 2) } },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.ArrowDownward, "Jump to the end", tint = Oxi.text, modifier = Modifier.size(18.dp)) }
            }
        }
        if (assistant != null) ActivityStrip(assistant.activity) { vm.openActivity(it) }
        val todoArgs = remember(chat.messages) { latestTodoArgs(chat.messages) }
        val todos = remember(todoArgs) { parseTodos(todoArgs) }
        if (todos != null && (chat.running || todos.any { it.status != "completed" })) TodoStrip(todos)
        chat.approval?.let { a -> if (a.question != null) QuestionCard(a.question, vm) else ApprovalCard(a, vm) }
        Composer(
            chat = chat,
            draft = draft,
            voice = state.voice,
            voiceSupported = "voice" in state.features,
            onDraft = { draft = it; vm.setDraft(chat, it) },
            onSend = {
                // BasicTextField includes composing text in onValueChange. The server
                // acknowledgement refreshes draftSeed, ending that composition.
                if (vm.send(draft)) {
                    (context as? MainActivity)?.askForNotifications()
                }
            },
            onStop = { vm.cancel() },
            onPicker = { picker = true },
            onCamera = { (context as? MainActivity)?.takePhoto() },
            onPlan = { vm.setPlan(!chat.plan) },
            onPhotos = { pickPhotos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
            onFiles = { pickFiles.launch(arrayOf("*/*")) },
            onRemove = { vm.removeAttachment(it) },
            onEvidence = { vm.setEvidence(!chat.evidence) },
            onVoiceStart = startVoice,
            onVoiceStop = { sendAfter ->
                vm.stopVoice(sendAfter)
                if (sendAfter) (context as? MainActivity)?.askForNotifications()
            },
            onVoiceCancel = { vm.cancelVoice() },
        )
    }
    zoom?.let { ImageZoom(it) { zoom = null } }
    if (schedules) SchedulesSheet(vm, state) { schedules = false }
    if (memorySheet) MemorySheet(vm, state) { memorySheet = false }
    if (picker) ProviderSheet(vm, state, chat) { picker = false }
    if (rename) {
        var title by remember { mutableStateOf(chat.title) }
        AlertDialog(
            onDismissRequest = { rename = false },
            containerColor = Oxi.surface,
            title = { Text("Rename chat") },
            text = { OutlinedTextField(title, { title = it }, singleLine = true) },
            confirmButton = { TextButton(onClick = { vm.renameChat(title); rename = false }) { Text("Save") } },
            dismissButton = { TextButton(onClick = { rename = false }) { Text("Cancel") } },
        )
    }
}

/** The checklist a reply carries, to follow the list as it appears. */
private fun latestTodoArgsOf(m: Message): String? = latestTodoArgs(listOf(m))

private fun contentSize(m: Message): Int = when (m) {
    is Message.User -> m.text.length
    is Message.Assistant -> m.blocks.sumOf {
        when (it) {
            is Block.Answer -> it.text.length
            is Block.Thinking -> it.text.length
            is Block.Tool -> it.output.length + it.status.length + 1
        }
    } + (if (m.streaming) 0 else 1)
}

@Composable
private fun EmptyChat(chat: OpenChat, modifier: Modifier) {
    Column(modifier.padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text("What should we work on?", style = MaterialTheme.typography.titleMedium)
        Text(
            listOfNotNull(chat.config?.label, chat.root.substringAfterLast('/')).joinToString(" in "),
            color = Oxi.muted,
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(top = 6.dp),
        )
    }
}

/** Photos that can be picked at once. */
private const val MAX_PICK = 8

@Composable
private fun UserBubble(
    m: Message.User,
    index: Int,
    chatId: String?,
    vm: OxiViewModel,
    images: Map<String, ImageBitmap?>,
    onZoom: (ImageBitmap) -> Unit,
) {
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Column(
            Modifier
                .widthIn(max = 320.dp)
                .clip(RoundedCornerShape(18.dp, 18.dp, 4.dp, 18.dp))
                .background(Oxi.raised)
                .padding(horizontal = 14.dp, vertical = 10.dp)
        ) {
            if (chatId != null && m.images.isNotEmpty()) {
                Row(
                    Modifier.horizontalScroll(androidx.compose.foundation.rememberScrollState()).padding(bottom = if (m.text.isBlank()) 0.dp else 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    m.images.forEach { i ->
                        val key = vm.chatImageKey(chatId, index, i)
                        LaunchedEffect(key) { vm.loadChatImage(index, i) }
                        ImageThumb(images[key], loaded = key in images, size = 120, onZoom = onZoom)
                    }
                }
            }
            if (m.text.isNotBlank()) SelectionContainer { Text(m.text, style = MaterialTheme.typography.bodyLarge) }
            // Images show above; list the rest (text files, or images not saved yet).
            val others = m.attachments.filterIndexed { i, _ -> chatId == null || i !in m.images }
            if (others.isNotEmpty()) {
                Text(others.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.padding(top = 4.dp))
            }
        }
    }
}

@Composable
private fun AssistantMessage(
    m: Message.Assistant,
    live: Boolean,
    vm: OxiViewModel,
    images: Map<String, ImageBitmap?>,
    imageErrors: Map<String, String>,
    onZoom: (ImageBitmap) -> Unit,
) {
    val media = remember(vm, images, imageErrors, onZoom) {
        MarkdownMedia(
            vm = vm,
            images = images,
            imageErrors = imageErrors,
            onZoom = onZoom,
            onOpenFile = { dest -> vm.openFileLink(dest, onZoom) },
        )
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        // Consecutive tool calls read as one group.
        var i = 0
        val blocks = m.blocks
        while (i < blocks.size) {
            when (val b = blocks[i]) {
                is Block.Answer -> if (b.text.isNotBlank()) Markdown(b.text, media = media)
                is Block.Thinking -> if (b.text.isNotBlank()) ThinkingRow(b.text, live && i == blocks.lastIndex)
                is Block.Tool -> {
                    val group = mutableListOf<Block.Tool>()
                    while (i < blocks.size && blocks[i] is Block.Tool) { group += blocks[i] as Block.Tool; i++ }
                    ToolGroup(group)
                    continue
                }
            }
            i++
        }
        m.evidence?.takeIf { it.worthShowing && !m.streaming }?.let { EvidenceCard(it, vm, images, onZoom) }
        if (live && m.streaming) {
            WorkingDots()
        } else if (!m.streaming) {
            val answer = remember(m) { m.blocks.filterIsInstance<Block.Answer>().joinToString("\n\n") { it.text.trim() }.trim() }
            if (answer.isNotEmpty() || m.routeLabel != null || m.workedSecs != null) MessageFooter(m, answer)
        }
    }
}

/** Who answered and how long it took, with copy and share for the reply's text. */
@Composable
private fun MessageFooter(m: Message.Assistant, answer: String) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1500); copied = false } }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            listOfNotNull(m.routeLabel, m.workedSecs?.let { formatSecs(it) }).joinToString(" · "),
            style = MaterialTheme.typography.labelSmall,
            color = Oxi.faint,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (answer.isNotEmpty()) {
            IconButton(
                onClick = {
                    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("reply", answer))
                    copied = true
                },
                modifier = Modifier.size(32.dp),
            ) {
                Icon(
                    if (copied) Icons.Rounded.Check else Icons.Rounded.ContentCopy,
                    "Copy reply",
                    tint = if (copied) Oxi.green else Oxi.faint,
                    modifier = Modifier.size(15.dp),
                )
            }
            IconButton(
                onClick = {
                    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, answer)
                    runCatching { context.startActivity(Intent.createChooser(send, null)) }
                },
                modifier = Modifier.size(32.dp),
            ) { Icon(Icons.Rounded.Share, "Share reply", tint = Oxi.faint, modifier = Modifier.size(15.dp)) }
        }
    }
}

/** The agent's checklist, above the composer: where it is, and the whole list on a tap. */
@Composable
private fun TodoStrip(todos: List<Todo>) {
    var open by remember { mutableStateOf(false) }
    val done = todos.count { it.status == "completed" }
    val current = todos.firstOrNull { it.status == "in_progress" } ?: todos.firstOrNull { it.status != "completed" }
    Column(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(Oxi.surface)
            .border(1.dp, Oxi.line, RoundedCornerShape(14.dp))
            .clickable { open = !open }
            .padding(horizontal = 14.dp, vertical = 9.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("$done/${todos.size}", style = MonoSmall, color = Oxi.copper)
            Text(
                if (open) "Plan" else current?.text ?: "All done",
                style = MaterialTheme.typography.bodySmall,
                color = if (open) Oxi.muted else Oxi.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(horizontal = 10.dp),
            )
            Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(16.dp).rotate(if (open) 0f else 180f))
        }
        AnimatedVisibility(open) {
            Column(
                Modifier.padding(top = 8.dp).heightIn(max = 260.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(7.dp),
            ) {
                todos.forEach { todo ->
                    Row(verticalAlignment = Alignment.Top) {
                        Box(Modifier.padding(top = 2.dp).size(16.dp), contentAlignment = Alignment.Center) {
                            when (todo.status) {
                                "completed" -> Icon(Icons.Rounded.Check, "Done", tint = Oxi.green, modifier = Modifier.size(15.dp))
                                "in_progress" -> CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp, color = Oxi.copper)
                                else -> Box(Modifier.size(11.dp).border(1.5.dp, Oxi.faint, CircleShape))
                            }
                        }
                        Text(
                            todo.text,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (todo.status == "completed") Oxi.faint else Oxi.text,
                            modifier = Modifier.padding(start = 9.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun formatSecs(s: Long): String = when {
    s < 60 -> "${s}s"
    s < 3600 -> "${s / 60}m ${s % 60}s"
    else -> "${s / 3600}h ${(s % 3600) / 60}m"
}

@Composable
private fun WorkingDots() {
    val t = rememberInfiniteTransition(label = "dots")
    Row(horizontalArrangement = Arrangement.spacedBy(5.dp), modifier = Modifier.padding(vertical = 4.dp)) {
        repeat(3) { n ->
            val a by t.animateFloat(
                0.25f, 1f,
                infiniteRepeatable(tween(600, delayMillis = n * 180), RepeatMode.Reverse),
                label = "dot$n",
            )
            Box(Modifier.size(6.dp).alpha(a).clip(CircleShape).background(Oxi.copper))
        }
    }
}

@Composable
private fun ThinkingRow(text: String, live: Boolean) {
    var open by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { open = !open }.padding(vertical = 4.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Rounded.Psychology, null, tint = Oxi.faint, modifier = Modifier.size(16.dp))
            Text(
                if (live) "Thinking…" else "Thought",
                style = MaterialTheme.typography.bodySmall,
                color = Oxi.muted,
                modifier = Modifier.padding(start = 6.dp),
            )
            Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(16.dp).rotate(if (open) 180f else 0f))
        }
        AnimatedVisibility(open) {
            Text(text.trim(), style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.padding(start = 22.dp, top = 4.dp))
        }
    }
}

@Composable
private fun ToolGroup(tools: List<Block.Tool>) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .border(1.dp, Oxi.line, RoundedCornerShape(12.dp))
            .background(Oxi.surface)
            .padding(vertical = 4.dp)
    ) {
        tools.forEach { ToolRow(it) }
    }
}

private fun toolVerb(t: Block.Tool): String {
    val n = t.name.lowercase()
    return when {
        t.kind == "read" || n == "read" -> "Read"
        t.kind == "edit" || n == "edit" || n == "write" || n == "multiedit" -> "Edit"
        t.kind == "execute" || n == "bash" -> "Run"
        t.kind == "search" || n == "grep" || n == "glob" || n == "find" -> "Search"
        t.kind == "fetch" || n.contains("fetch") || n.contains("web") -> "Fetch"
        n == "todo_write" || n.contains("todo") -> "Plan"
        n.endsWith("start_work") -> "Start work"
        n.endsWith("message_chat") -> "Message chat"
        n.endsWith("list_projects") -> "Look at projects"
        n.endsWith("list_chats") -> "Look at chats"
        n.endsWith("schedule_create") -> "Schedule"
        n.endsWith("schedule_update") -> "Change schedule"
        n.endsWith("schedule_delete") -> "Delete schedule"
        else -> t.name.replaceFirstChar { it.uppercase() }.ifBlank { "Tool" }
    }
}

@Composable
private fun ToolRow(t: Block.Tool) {
    var open by remember { mutableStateOf(false) }
    val hasBody = t.output.isNotBlank() || !t.diff.isNullOrBlank()
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .clickable(enabled = hasBody) { open = !open }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            StatusMark(t.status)
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(fontWeight = FontWeight.Medium, color = Oxi.text)) { append(toolVerb(t)) }
                    if (t.title.isNotBlank()) {
                        append("  ")
                        withStyle(SpanStyle(fontFamily = Oxi.mono, fontSize = 12.5.sp, color = Oxi.muted)) {
                            append(t.title.lineSequence().first())
                        }
                    }
                },
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(start = 10.dp),
            )
            if (hasBody) Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(18.dp).rotate(if (open) 180f else 0f))
        }
        AnimatedVisibility(open) {
            Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp)) {
                val diff = t.diff
                if (!diff.isNullOrBlank()) DiffBox(diff) else CodeBox(t.output.trimEnd().takeLast(4000))
            }
        }
    }
}

@Composable
private fun StatusMark(status: String) {
    Box(Modifier.size(16.dp), contentAlignment = Alignment.Center) {
        when (status) {
            "pending", "in_progress" -> CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp, color = Oxi.copper)
            "failed" -> Icon(Icons.Rounded.Close, "Failed", tint = Oxi.red, modifier = Modifier.size(15.dp))
            "interrupted" -> Box(Modifier.size(7.dp).clip(CircleShape).background(Oxi.faint))
            else -> Icon(Icons.Rounded.Check, "Done", tint = Oxi.green, modifier = Modifier.size(15.dp))
        }
    }
}

@Composable
fun DiffBox(diff: String, maxLines: Int = 400) {
    val text: AnnotatedString = remember(diff, maxLines) {
        buildAnnotatedString {
            diff.trimEnd().lineSequence().take(maxLines).forEach { line ->
                val color = when {
                    line.startsWith("+++") || line.startsWith("---") -> Oxi.faint
                    line.startsWith("+") -> Oxi.green
                    line.startsWith("-") -> Oxi.red
                    line.startsWith("@@") -> Color(0xFF7FA7D9)
                    else -> Oxi.muted
                }
                if (length > 0) append('\n')
                withStyle(SpanStyle(color = color)) { append(line) }
            }
        }
    }
    Box(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Oxi.codeBg)
            .horizontalScrollCompat().padding(horizontal = 12.dp, vertical = 10.dp)
    ) { Text(text, style = MonoSmall) }
}

@Composable
private fun Modifier.horizontalScrollCompat(): Modifier =
    this.then(Modifier.horizontalScroll(androidx.compose.foundation.rememberScrollState()))

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ApprovalCard(a: Approval, vm: OxiViewModel) {
    Column(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(Oxi.raised)
            .border(1.dp, Oxi.yellow.copy(alpha = 0.35f), RoundedCornerShape(16.dp))
            .padding(14.dp)
    ) {
        Text(approvalTitle(a.tool), style = MaterialTheme.typography.titleSmall, color = Oxi.yellow)
        Text(
            a.summary,
            style = MonoSmall,
            color = Oxi.text,
            maxLines = 6,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp, bottom = 10.dp),
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Pill("Allow", primary = true) { vm.respond("approve") }
            if (a.allowPrefix != null) Pill("Always `${a.allowPrefix}`") { vm.respond("allow_prefix") }
            else if (a.tool != "bash") Pill("Always here") { vm.respond("allow_tool") }
            Pill("Allow all this turn") { vm.respond("approve_rest") }
            Pill("Deny", danger = true) { vm.respond("deny") }
        }
    }
}

@Composable
fun Pill(text: String, primary: Boolean = false, danger: Boolean = false, onClick: () -> Unit) {
    val bg = when {
        primary -> Oxi.copper
        else -> Oxi.surface
    }
    val fg = when {
        primary -> Color(0xFF1A0E05)
        danger -> Oxi.red
        else -> Oxi.text
    }
    Box(
        Modifier
            .clip(RoundedCornerShape(50))
            .background(bg)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp)
    ) {
        Text(text, color = fg, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun Composer(
    chat: OpenChat,
    draft: String,
    voice: VoiceState,
    voiceSupported: Boolean,
    onDraft: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
    onPicker: () -> Unit,
    onCamera: () -> Unit,
    onPlan: () -> Unit,
    onPhotos: () -> Unit,
    onFiles: () -> Unit,
    onRemove: (PendingAttachment) -> Unit,
    onEvidence: () -> Unit,
    onVoiceStart: () -> Unit,
    onVoiceStop: (Boolean) -> Unit,
    onVoiceCancel: () -> Unit,
) {
    var attachMenu by remember { mutableStateOf(false) }
    Column(
        Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(start = 12.dp, end = 12.dp, bottom = 10.dp, top = 4.dp)
            .clip(RoundedCornerShape(22.dp))
            .background(Oxi.surface)
            .border(1.dp, if (voice is VoiceState.Recording) Oxi.copper.copy(alpha = 0.55f) else Oxi.line, RoundedCornerShape(22.dp))
            .padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 8.dp)
    ) {
        if (voice !is VoiceState.Idle) {
            VoiceBar(voice, onStop = onVoiceStop, onCancel = onVoiceCancel)
            return@Column
        }
        if (chat.attachments.isNotEmpty() || chat.attaching > 0) {
            Row(
                Modifier.fillMaxWidth().horizontalScroll(androidx.compose.foundation.rememberScrollState()).padding(end = 8.dp, bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                chat.attachments.forEach { AttachmentChip(it) { onRemove(it) } }
                if (chat.attaching > 0) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Oxi.copper)
            }
        }
        BasicTextField(
            value = draft,
            readOnly = chat.sending,
            onValueChange = onDraft,
            textStyle = MaterialTheme.typography.bodyLarge.copy(color = Oxi.text),
            cursorBrush = SolidColor(Oxi.copper),
            modifier = Modifier.fillMaxWidth().heightIn(min = 24.dp, max = 180.dp).padding(end = 8.dp),
            decorationBox = { inner ->
                if (draft.isEmpty()) {
                    Text(
                        when {
                            chat.running -> "Queue a follow-up…"
                            chat.plan -> "Ask oxi for a plan…"
                            else -> "Ask oxi…"
                        },
                        style = MaterialTheme.typography.bodyLarge,
                        color = Oxi.faint,
                    )
                }
                inner()
            },
        )
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
            Box {
                IconButton(onClick = { attachMenu = true }, modifier = Modifier.size(34.dp)) {
                    Icon(Icons.Rounded.Add, "Attach", tint = Oxi.muted)
                }
                DropdownMenu(expanded = attachMenu, onDismissRequest = { attachMenu = false }, containerColor = Oxi.raised) {
                    DropdownMenuItem(
                        text = { Text("Camera") },
                        leadingIcon = { Icon(Icons.Rounded.PhotoCamera, null, tint = Oxi.muted) },
                        onClick = { attachMenu = false; onCamera() },
                    )
                    DropdownMenuItem(
                        text = { Text("Photos") },
                        leadingIcon = { Icon(Icons.Rounded.Image, null, tint = Oxi.muted) },
                        onClick = { attachMenu = false; onPhotos() },
                    )
                    DropdownMenuItem(
                        text = { Text("Files") },
                        leadingIcon = { Icon(Icons.Rounded.AttachFile, null, tint = Oxi.muted) },
                        onClick = { attachMenu = false; onFiles() },
                    )
                }
            }
            IconButton(onClick = onEvidence, modifier = Modifier.size(34.dp)) {
                Icon(
                    Icons.Rounded.Shield,
                    if (chat.evidence) "Evidence mode on" else "Evidence mode off",
                    tint = if (chat.evidence) Oxi.green else Oxi.faint,
                )
            }
            IconButton(onClick = onPlan, modifier = Modifier.size(34.dp)) {
                Icon(
                    Icons.Rounded.Checklist,
                    if (chat.plan) "Plan mode on" else "Plan mode off",
                    tint = if (chat.plan) Oxi.copper else Oxi.faint,
                )
            }
            Row(
                Modifier
                    .weight(1f)
                    .clip(RoundedCornerShape(50))
                    .clickable(onClick = onPicker)
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    chat.config?.let { c -> listOf(c.label, c.model).filter { it.isNotBlank() }.joinToString(" · ") } ?: "…",
                    style = MaterialTheme.typography.labelLarge,
                    color = Oxi.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Icon(Icons.Rounded.ExpandMore, null, tint = Oxi.faint, modifier = Modifier.size(16.dp))
            }
            if (chat.queued > 0) {
                Text("${chat.queued} queued", style = MaterialTheme.typography.labelSmall, color = Oxi.faint, maxLines = 1, modifier = Modifier.padding(start = 4.dp))
            }
            if (voiceSupported) {
                IconButton(onClick = onVoiceStart, modifier = Modifier.size(36.dp)) {
                    Icon(Icons.Rounded.Mic, "Voice input", tint = Oxi.muted, modifier = Modifier.size(20.dp))
                }
            }
            Spacer(Modifier.width(4.dp))
            if (chat.running && draft.isBlank() && chat.attachments.isEmpty()) {
                RoundButton(Icons.Rounded.Stop, "Stop", Oxi.raised, Oxi.text, onStop)
            } else {
                val enabled = (draft.isNotBlank() || chat.attachments.isNotEmpty()) && !chat.sending && chat.attaching == 0
                RoundButton(
                    if (chat.running) Icons.AutoMirrored.Rounded.ArrowForward else Icons.Rounded.ArrowUpward,
                    "Send",
                    if (enabled) Oxi.copper else Oxi.raised,
                    if (enabled) Color(0xFF1A0E05) else Oxi.faint,
                    onClick = { if (enabled) onSend() },
                )
            }
        }
    }
}

@Composable
private fun VoiceBar(
    voice: VoiceState,
    onStop: (Boolean) -> Unit,
    onCancel: () -> Unit,
) {
    val backendLabel = when (voice) {
        is VoiceState.Starting -> voice.backend
        is VoiceState.Recording -> voice.backend
        is VoiceState.Transcribing -> voice.backend
        VoiceState.Idle -> ""
    }.let {
        when (it) {
            "claude" -> "Claude"
            "codex" -> "Codex"
            "local" -> "Whisper"
            else -> it
        }
    }
    val liveText = when (voice) {
        is VoiceState.Recording -> voice.liveText
        is VoiceState.Transcribing -> voice.liveText
        else -> ""
    }
    Column(Modifier.fillMaxWidth().padding(end = 4.dp)) {
        if (liveText.isNotBlank()) {
            Text(
                liveText,
                style = MaterialTheme.typography.bodyLarge,
                color = Oxi.text,
                maxLines = 4,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(bottom = 8.dp, end = 6.dp),
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
            IconButton(onClick = onCancel, modifier = Modifier.size(34.dp)) {
                Icon(Icons.Rounded.Close, "Cancel recording", tint = Oxi.muted, modifier = Modifier.size(20.dp))
            }
            when (voice) {
                is VoiceState.Starting -> {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Oxi.copper)
                    Text(
                        "Connecting $backendLabel…",
                        style = MaterialTheme.typography.bodySmall,
                        color = Oxi.muted,
                        modifier = Modifier.weight(1f).padding(horizontal = 10.dp),
                    )
                }
                is VoiceState.Transcribing -> {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Oxi.copper)
                    Text(
                        "Transcribing with $backendLabel…",
                        style = MaterialTheme.typography.bodySmall,
                        color = Oxi.muted,
                        modifier = Modifier.weight(1f).padding(horizontal = 10.dp),
                    )
                }
                is VoiceState.Recording -> {
                    var elapsedSecs by remember(voice.startedAtMs) { mutableStateOf(0L) }
                    LaunchedEffect(voice.startedAtMs) {
                        while (true) {
                            elapsedSecs = ((System.currentTimeMillis() - voice.startedAtMs) / 1000L).coerceAtLeast(0L)
                            delay(500)
                        }
                    }
                    val pulse by rememberInfiniteTransition(label = "rec").animateFloat(
                        initialValue = 0.4f,
                        targetValue = 1f,
                        animationSpec = infiniteRepeatable(tween(700), RepeatMode.Reverse),
                        label = "dot",
                    )
                    Box(Modifier.size(8.dp).alpha(pulse).clip(CircleShape).background(Oxi.copper))
                    Spacer(Modifier.width(8.dp))
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.height(18.dp),
                    ) {
                        val weights = floatArrayOf(0.45f, 0.75f, 1f, 0.8f, 0.5f)
                        weights.forEach { w ->
                            val barH = (4f + 14f * (voice.level * w).coerceIn(0f, 1f)).dp
                            Box(
                                Modifier
                                    .width(3.dp)
                                    .height(barH)
                                    .clip(RoundedCornerShape(2.dp))
                                    .background(Oxi.copper),
                            )
                        }
                    }
                    Text(
                        "%d:%02d · %s".format(elapsedSecs / 60, elapsedSecs % 60, backendLabel),
                        style = MonoSmall,
                        color = Oxi.muted,
                        maxLines = 1,
                        modifier = Modifier.weight(1f).padding(horizontal = 10.dp),
                    )
                    RoundButton(Icons.Rounded.Check, "Insert transcript", Oxi.raised, Oxi.text) { onStop(false) }
                    Spacer(Modifier.width(6.dp))
                    RoundButton(Icons.Rounded.ArrowUpward, "Stop and send", Oxi.copper, Color(0xFF1A0E05)) { onStop(true) }
                }
                VoiceState.Idle -> Unit
            }
        }
    }
}

@Composable
private fun AttachmentChip(a: PendingAttachment, onRemove: () -> Unit) {
    Row(
        Modifier
            .clip(RoundedCornerShape(10.dp))
            .background(Oxi.raised)
            .padding(start = if (a is PendingAttachment.Image) 4.dp else 10.dp, end = 2.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (a is PendingAttachment.Image) {
            val thumb = remember(a) { a.thumb.asImageBitmap() }
            androidx.compose.foundation.Image(
                thumb, a.name,
                contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                modifier = Modifier.size(40.dp).clip(RoundedCornerShape(7.dp)),
            )
        } else {
            Icon(Icons.Rounded.AttachFile, null, tint = Oxi.muted, modifier = Modifier.size(16.dp))
            Column(Modifier.widthIn(max = 160.dp).padding(start = 4.dp)) {
                Text(a.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (a is PendingAttachment.File) {
                    Text(dev.oxi.android.Attachments.sizeLabel(a.bytes.size), style = MaterialTheme.typography.labelSmall, color = Oxi.faint)
                }
            }
        }
        IconButton(onClick = onRemove, modifier = Modifier.size(28.dp)) {
            Icon(Icons.Rounded.Close, "Remove", tint = Oxi.muted, modifier = Modifier.size(16.dp))
        }
    }
}

@Composable
private fun RoundButton(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    bg: Color,
    fg: Color,
    onClick: () -> Unit,
) {
    Box(
        Modifier.size(38.dp).clip(CircleShape).background(bg).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, label, tint = fg, modifier = Modifier.size(20.dp)) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ProviderSheet(vm: OxiViewModel, state: UiState, chat: OpenChat, onDismiss: () -> Unit) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val current = chat.config?.provider
    LaunchedEffect(current) {
        if (current != null) {
            if (state.models[current] == null) vm.loadModels(current)
            vm.loadQuota(current)
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheet, containerColor = Oxi.surface) {
        LazyColumn(Modifier.fillMaxWidth().padding(bottom = 24.dp)) {
            item { SectionLabelPadded("Agent") }
            itemsIndexed(state.providers) { _, p ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clickable { vm.setProvider(p.id) }
                        .padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(p.label, style = MaterialTheme.typography.bodyLarge)
                        Text(p.description, style = MaterialTheme.typography.bodySmall, color = Oxi.faint)
                    }
                    if (p.id == current) Icon(Icons.Rounded.Check, null, tint = Oxi.copper)
                }
            }
            val quota = current?.let { state.quota[it] }.orEmpty()
            if (quota.isNotEmpty()) {
                item { SectionLabelPadded("Usage") }
                item {
                    Column(Modifier.padding(horizontal = 20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        quota.forEach { w ->
                            val color = when { w.usedPct >= 90 -> Oxi.red; w.usedPct >= 70 -> Oxi.yellow; else -> Oxi.copper }
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(w.label, style = MaterialTheme.typography.bodySmall, color = Oxi.muted, modifier = Modifier.widthIn(min = 64.dp))
                                Box(Modifier.weight(1f).padding(horizontal = 10.dp).heightIn(min = 6.dp).clip(RoundedCornerShape(3.dp)).background(Oxi.raised)) {
                                    Box(Modifier.fillMaxWidth((w.usedPct / 100.0).toFloat().coerceIn(0f, 1f)).heightIn(min = 6.dp).background(color))
                                }
                                Text(
                                    "${w.usedPct.toInt()}%" + (w.resetsIn?.let { " · ↻" + formatSecs(it) } ?: ""),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = Oxi.muted,
                                )
                            }
                        }
                    }
                }
            }
            val models = current?.let { state.models[it] }
            item { SectionLabelPadded("Model") }
            if (models == null) {
                item {
                    Row(Modifier.padding(horizontal = 20.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Oxi.copper)
                        Text("Asking the agent…", color = Oxi.faint, modifier = Modifier.padding(start = 10.dp))
                    }
                }
            } else {
                itemsIndexed(models) { _, model ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clickable { vm.setProvider(current, model); onDismiss() }
                            .padding(horizontal = 20.dp, vertical = 11.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(model, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = Oxi.mono), modifier = Modifier.weight(1f))
                        if (model == chat.config?.model) Icon(Icons.Rounded.Check, null, tint = Oxi.copper)
                    }
                }
            }
            val voiceInfo = state.voiceInfo
            if ("voice" in state.features && voiceInfo != null && voiceInfo.available.isNotEmpty()) {
                val activeVoice = state.effectiveVoiceBackend
                item {
                    Spacer(Modifier.height(8.dp))
                    SectionLabelPadded("Voice input")
                }
                item {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        voiceInfo.available.forEach { id ->
                            Pill(voiceInfo.label(id), primary = id == activeVoice) { vm.setVoiceBackend(id) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SectionLabelPadded(text: String) {
    Box(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) { SectionLabel(text) }
}
