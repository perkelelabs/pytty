package dev.pytty.wear

import android.Manifest
import android.app.RemoteInput
import android.content.pm.PackageManager
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusTarget
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.rotary.onRotaryScrollEvent
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.wear.compose.foundation.lazy.ScalingLazyColumn
import androidx.wear.compose.foundation.lazy.ScalingLazyListScope
import androidx.wear.compose.foundation.lazy.items
import androidx.wear.compose.foundation.lazy.itemsIndexed
import androidx.wear.compose.foundation.lazy.rememberScalingLazyListState
import androidx.wear.compose.foundation.hierarchicalFocusGroup
import androidx.wear.compose.foundation.rememberActiveFocusRequester
import androidx.wear.compose.material3.AppScaffold
import androidx.wear.compose.material3.Button
import androidx.wear.compose.material3.ButtonDefaults
import androidx.wear.compose.material3.FilledTonalButton
import androidx.wear.compose.material3.Icon
import androidx.wear.compose.material3.IconButton
import androidx.wear.compose.material3.IconButtonDefaults
import androidx.wear.compose.material3.ListHeader
import androidx.wear.compose.material3.MaterialTheme
import androidx.wear.compose.material3.ScreenScaffold
import androidx.wear.compose.material3.SwitchButton
import androidx.wear.compose.material3.Text
import androidx.wear.compose.navigation.SwipeDismissableNavHost
import androidx.wear.compose.navigation.composable
import androidx.wear.compose.navigation.rememberSwipeDismissableNavController
import androidx.wear.input.RemoteInputIntentHelper
import java.util.Locale
import kotlinx.coroutines.delay

private const val TEXT = "text"

private fun color(text: String?, other: Color): Color =
    text?.let { runCatching { Color(android.graphics.Color.parseColor(it)) }.getOrNull() } ?: other

@Composable
fun Screens(app: App) {
    val pages = rememberSwipeDismissableNavController()
    MaterialTheme {
        AppScaffold {
            Box(Modifier.fillMaxSize().background(Color.Black)) {
                // Without this the crown stays with a question that is gone.
                Box(Modifier.hierarchicalFocusGroup(active = app.question == null && app.ears.words == null)) {
                    SwipeDismissableNavHost(pages, startDestination = "list") {
                        composable("list") {
                            List(app, { pages.navigate("pane") }, { pages.navigate("settings") })
                        }
                        composable("pane") { PanePage(app) { pages.navigate("keys") } }
                        composable("keys") { Keys(app) }
                        composable("settings") { Settings(app) }
                    }
                }
                Notices(app)
            }
        }
    }
}

@Composable
private fun Page(first: Int = 1, content: ScalingLazyListScope.() -> Unit) {
    val state = rememberScalingLazyListState(first)
    ScreenScaffold(scrollState = state) { padding ->
        ScalingLazyColumn(Modifier.fillMaxSize(), state = state, contentPadding = padding, content = content)
    }
}

@Composable
private fun Line(title: String, about: String?, mark: Color?, strong: Boolean = false, onClick: () -> Unit) {
    val colors = if (strong) ButtonDefaults.buttonColors() else ButtonDefaults.filledTonalButtonColors()
    Button(
        onClick, Modifier.fillMaxWidth(), colors = colors,
        secondaryLabel = about?.let { { Text(it, maxLines = 1, overflow = TextOverflow.Ellipsis) } },
        icon = mark?.let { { Box(Modifier.size(10.dp).background(it, CircleShape)) } },
    ) { Text(title, maxLines = 2, overflow = TextOverflow.Ellipsis) }
}

/** Agents first: they are why one looks at a watch. */
@Composable
private fun List(app: App, open: () -> Unit, settings: () -> Unit) {
    val window = app.window
    val colors = window.look?.colors.orEmpty()
    val go = { pane: Long -> app.go(pane); open() }
    Page {
        item { ListHeader { Text("PyTTY") } }
        if (app.server.isEmpty()) {
            item { Text("Set the address of your pytty first", textAlign = TextAlign.Center) }
        } else {
            app.problem?.let { item { Text(it, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center) } }
        }
        items(window.agents, key = { "agent ${it.pane}" }) { agent ->
            Line(agent.title, agent.about, color(colors[agent.state], Color.Gray), agent.urgent) { go(agent.pane) }
        }
        val agents = window.agents.map { it.pane }.toSet()
        val others = window.row.filter { it.pane !in agents }
        if (others.isNotEmpty()) item { ListHeader { Text("Terminals") } }
        items(others, key = { "pane ${it.pane}" }) { place ->
            Line(place.title, place.space, place.state?.let { color(colors[it], Color.Gray) }) { go(place.pane) }
        }
        if (app.problem == null && window.focus != 0L) {
            if (window.newAgent) item { Line("New Agent", null, null) { app.newAgent(); open() } }
            item { Line("New Terminal", null, null) { app.act("new_tab"); open() } }
        }
        if (window.spaces.size > 1) {
            item { ListHeader { Text("Spaces") } }
            items(window.spaces, key = { "space ${it.id}" }) { space ->
                Line(space.name, if (space.active) "Shows now" else null, space.state?.let { color(colors[it], Color.Gray) }) {
                    app.space(space.id)
                }
            }
        }
        if (window.machines.size > 1) {
            item { ListHeader { Text("Machines") } }
            items(window.machines, key = { "machine ${it.name}" }) { machine ->
                val about = if (machine.active) "Shows now" else machine.link.takeIf { it != "connected" && it != "here" }
                Line(machine.name, about, null) { app.machine(machine.id) }
            }
        }
        item { Line("Settings", null, null, onClick = settings) }
    }
}

@Composable
private fun PanePage(app: App, keys: () -> Unit) {
    val pane = app.window.focused
    // An agent shows its conversation first, as on the phone.
    var terminal by remember(app.window.focus, pane?.agent == null) { mutableStateOf(pane?.agent == null) }
    if (terminal || pane == null) {
        Terminal(app, pane, keys) { terminal = false }
    } else {
        DisposableEffect(pane.id) {
            app.read(pane.id)
            onDispose { app.endRead() }
        }
        Conversation(app) { terminal = true }
    }
}

/** A large rectangle inside the circle: the corners of the terminal must stay on the glass. */
@Composable
private fun Terminal(app: App, pane: Pane?, keys: () -> Unit, read: () -> Unit) {
    val screen = LocalConfiguration.current
    val side = minOf(screen.screenWidthDp, screen.screenHeightDp)
    val (width, height) = if (screen.isScreenRound) side * 0.83f to side * 0.55f else side * 0.98f to side * 0.7f
    val line = with(LocalDensity.current) { (height.dp.toPx() / (pane?.rows ?: 0).coerceAtLeast(1)) }
    // The crown belongs to the screen on top.
    val focus = rememberActiveFocusRequester()
    var owed by remember { mutableFloatStateOf(0f) }
    val scroll = { pixels: Float ->
        owed += pixels / line
        val whole = owed.toInt()
        if (whole != 0) {
            owed -= whole
            app.scroll(whole.toFloat())
        }
    }
    ScreenScaffold(timeText = {}) {
        Box(
            Modifier.fillMaxSize().background(color(app.window.look?.background, Color.Black))
                .onRotaryScrollEvent { scroll(it.verticalScrollPixels); true }
                .focusRequester(focus).focusTarget(),
        ) {
            Text(
                app.problem ?: pane?.title.orEmpty(), Modifier.align(Alignment.TopCenter).padding(top = 14.dp).fillMaxWidth(0.55f),
                fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
            )
            AndroidView(
                { context ->
                    SurfaceView(context).apply {
                        holder.addCallback(object : SurfaceHolder.Callback {
                            override fun surfaceCreated(holder: SurfaceHolder) = Unit
                            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) =
                                app.drawing.surface(holder.surface, width, height)
                            override fun surfaceDestroyed(holder: SurfaceHolder) = app.drawing.surfaceEnds()
                        })
                    }
                },
                Modifier.align(Alignment.Center).offset(y = (-4).dp).size(width.dp, height.dp)
                    .semantics { contentDescription = "Terminal" }
                    .pointerInput(line) { detectVerticalDragGestures { _, amount -> scroll(-amount) } }
                    .pointerInput(Unit) {
                        // Nearer for reading, further for the lines of a program.
                        detectTapGestures(onDoubleTap = { app.useColumns(SIZES[(SIZES.indexOf(app.columns) + 1) % SIZES.size]) })
                    },
            )
            Row(Modifier.align(Alignment.BottomCenter).padding(bottom = 8.dp), Arrangement.spacedBy(6.dp)) {
                if (pane?.agent != null) Round(R.drawable.chat, "Conversation", read)
                Dictate(app)
                Round(R.drawable.keyboard, "Keys", keys)
            }
        }
    }
}

val SIZES = listOf(32, 40, 56, 80)

@Composable
private fun Round(icon: Int, name: String, onClick: () -> Unit) {
    IconButton(onClick, Modifier.size(38.dp), colors = IconButtonDefaults.filledTonalIconButtonColors()) {
        Icon(painterResource(icon), name, Modifier.size(20.dp))
    }
}

/** Speech to text by the watch itself. What it heard goes to the program after a look at it. */
@Composable
private fun Dictate(app: App) {
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { yes ->
        if (yes) app.listen() else app.toast = "PyTTY may not use the microphone"
    }
    Round(R.drawable.mic, "Dictate") {
        val may = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (may) app.listen() else ask.launch(Manifest.permission.RECORD_AUDIO)
    }
}

/** The text input of the watch: its keyboard, its own dictation, or a paired phone. */
@Composable
private fun rememberInput(label: String, done: (String) -> Unit): () -> Unit {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val text = result.data?.let(RemoteInput::getResultsFromIntent)?.getCharSequence(TEXT)?.toString()
        if (!text.isNullOrEmpty()) done(text)
    }
    return {
        val intent = RemoteInputIntentHelper.createActionRemoteInputIntent()
        RemoteInputIntentHelper.putRemoteInputsExtra(intent, listOf(RemoteInput.Builder(TEXT).setLabel(label).build()))
        launcher.launch(intent)
    }
}

@Composable
private fun Conversation(app: App, terminal: () -> Unit) {
    val talk = app.talk ?: return
    val state = rememberScalingLazyListState()
    val steps = talk.items.takeLastWhile { it is Item.Step }.size
    val size = talk.items.size + talk.sent.size
    // The buttons are the last item, so the newest is above them.
    LaunchedEffect(size, talk.question, talk.stream?.length, steps) {
        val last = state.layoutInfo.totalItemsCount - 1
        if (last > 0 && (state.centerItemIndex >= last - 4 || state.centerItemIndex <= 1)) state.scrollToItem(last)
    }
    LaunchedEffect(state.centerItemIndex) { if (state.centerItemIndex in 1..2) app.older() }
    val type = rememberInput("Message") { app.compose(it, submit = true) }
    ScreenScaffold(scrollState = state) { padding ->
        ScalingLazyColumn(Modifier.fillMaxSize(), state = state, contentPadding = padding) {
            item { ListHeader { Text(app.window.focused?.title.orEmpty(), maxLines = 1, overflow = TextOverflow.Ellipsis) } }
            app.problem?.let { item { Text(it, color = MaterialTheme.colorScheme.error) } }
            if (talk.asksOlder) item { Small("Loading older messages…") }
            itemsIndexed(talk.items) { _, item -> ItemView(item) { app.say(it) } }
            items(talk.sent) { ItemView(Item.Mine(it)) {} }
            items(talk.stream?.let(::blocks).orEmpty()) { ItemView(Item.Said(it)) {} }
            val question = talk.question
            if (question != null) {
                question.text?.let { item { Text(it, fontSize = 13.sp) } }
                itemsIndexed(question.choices) { index, choice ->
                    FilledTonalButton({ app.answer(question, index) }, Modifier.fillMaxWidth()) { Text(choice, maxLines = 3) }
                }
            } else if (talk.tail != null && talk.state in listOf("log", "empty")) {
                item { Text(talk.tail, fontSize = 9.sp, fontFamily = FontFamily.Monospace) }
            }
            talk.work?.let { item { Small(it) } }
            item {
                Row(Modifier.padding(top = 4.dp), Arrangement.spacedBy(6.dp)) {
                    Round(R.drawable.terminal, "Terminal", terminal)
                    Dictate(app)
                    Round(R.drawable.keyboard, "Write", type)
                }
            }
            if (talk.work != null) {
                item { FilledTonalButton({ app.press("Escape") }, Modifier.fillMaxWidth()) { Text("Stop") } }
            }
        }
    }
}

@Composable
private fun Small(text: String) = Text(
    text, color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 11.sp,
    maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
)

@Composable
private fun ItemView(item: Item, say: (String) -> Unit) {
    when (item) {
        is Item.Mine -> Text(
            item.text,
            Modifier.padding(start = 24.dp).clip(RoundedCornerShape(14.dp))
                .background(MaterialTheme.colorScheme.primaryContainer).padding(10.dp, 6.dp),
            color = MaterialTheme.colorScheme.onPrimaryContainer, fontSize = 13.sp,
        )
        is Item.Said -> Column(Modifier.fillMaxWidth().padding(10.dp, 3.dp)) {
            Text(
                remember(item.text) { markdown(item.text) },
                Modifier.pointerInput(item.text) { detectTapGestures(onLongPress = { say(item.text) }) }
                    .semantics { contentDescription = plain(item.text) },
                fontSize = 13.sp, lineHeight = 17.sp,
            )
        }
        is Item.Step -> Text(
            "${if (item.runs) "…" else if (item.failed) "✗" else "✓"} ${item.name} ${item.about}", Modifier.fillMaxWidth(),
            color = if (item.failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        is Item.Note -> Text(item.text, Modifier.fillMaxWidth(), fontSize = 10.sp, fontFamily = FontFamily.Monospace)
    }
}

private class Key(val label: String, val code: String, val ctrl: Boolean = false, val text: String? = null)

private val KEYS = listOf(
    listOf(Key("Esc", "Escape"), Key("↑", "ArrowUp"), Key("Tab", "Tab")),
    listOf(Key("←", "ArrowLeft"), Key("↵", "Enter"), Key("→", "ArrowRight")),
    listOf(Key("⌫", "Backspace"), Key("↓", "ArrowDown"), Key("⌃C", "KeyC", true, "c")),
    listOf(Key("⌃D", "KeyD", true, "d"), Key("⌃R", "KeyR", true, "r"), Key("⌃Z", "KeyZ", true, "z")),
)

@Composable
private fun Keys(app: App) {
    val command = rememberInput("Command") { app.compose(it, submit = true) }
    val text = rememberInput("Text without Enter") { app.compose(it, submit = false) }
    Page {
        items(KEYS) { row ->
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for (key in row) {
                    IconButton(
                        { app.press(key.code, key.ctrl, key.text) }, Modifier.size(50.dp, 42.dp),
                        colors = IconButtonDefaults.filledTonalIconButtonColors(),
                    ) { Text(key.label) }
                }
            }
        }
        item { Line("Command…", "Types it and Enter", null, onClick = command) }
        item { Line("Text…", "Types it without Enter", null, onClick = text) }
        item { Line("Close Tab", null, null) { app.act("close_tab") } }
    }
}

@Composable
private fun Settings(app: App) {
    val address = rememberInput("Address") { app.useServer(it) }
    val language = rememberInput("Language, such as fi-FI") { app.useLanguage(it) }
    Page {
        item { ListHeader { Text("Settings") } }
        item { Line("Server", app.server.ifEmpty { "Not set" }, null, onClick = address) }
        item { Line("Speech", Locale.forLanguageTag(app.language).displayName, null, onClick = language) }
        item {
            Line("Columns", "${app.columns}", null) { app.useColumns(SIZES[(SIZES.indexOf(app.columns) + 1) % SIZES.size]) }
        }
        item {
            SwitchButton(app.speaks, { app.useSpeech(it) }, Modifier.fillMaxWidth()) { Text("Read answers aloud") }
        }
    }
}

/** What the server says and asks, over any page. */
@Composable
private fun Notices(app: App) {
    app.question?.let { (text, answer) ->
        val done = { yes: Boolean -> app.question = null; answer(yes) }
        Box(Modifier.fillMaxSize().background(Color.Black).hierarchicalFocusGroup(active = true)) {
            Page(first = 0) {
                item { Text(text, Modifier.padding(18.dp, 20.dp, 18.dp, 0.dp), fontSize = 14.sp, textAlign = TextAlign.Center) }
                if (app.tidies != null && app.tidies === app.question) item { Small("Tidying…") }
                item { Button({ done(true) }, Modifier.fillMaxWidth()) { Text("OK") } }
                item { FilledTonalButton({ done(false) }, Modifier.fillMaxWidth()) { Text("Cancel") } }
            }
        }
    }
    app.ears.words?.let { words ->
        BackHandler { app.ears.cancel() }
        Box(Modifier.fillMaxSize().background(Color.Black).hierarchicalFocusGroup(active = true)) {
            Page(first = 0) {
                item {
                    Text(
                        words.ifEmpty { "Speak now" }, Modifier.padding(18.dp, 20.dp, 18.dp, 0.dp).semantics { contentDescription = "Listening" },
                        fontSize = 14.sp, textAlign = TextAlign.Center,
                    )
                }
                item { Button({ app.ears.finish() }, Modifier.fillMaxWidth()) { Text("Done") } }
                item { FilledTonalButton({ app.ears.cancel() }, Modifier.fillMaxWidth()) { Text("Cancel") } }
            }
        }
    }
    app.toast?.let { text ->
        LaunchedEffect(text) {
            delay(3500)
            app.toast = null
        }
        Box(Modifier.fillMaxSize().padding(24.dp), Alignment.Center) {
            Text(
                text, Modifier.clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh)
                    .padding(12.dp),
                fontSize = 12.sp, maxLines = 6, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
            )
        }
    }
}
