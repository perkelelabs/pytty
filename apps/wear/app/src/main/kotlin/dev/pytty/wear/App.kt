package dev.pytty.wear

import android.content.Context
import android.content.SharedPreferences
import android.os.ParcelFileDescriptor
import android.speech.tts.TextToSpeech
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/** The state of the app and what its user does. Everything runs on the main thread. */
class App(private val context: Context) {
    private val settings: SharedPreferences = context.getSharedPreferences("pytty", Context.MODE_PRIVATE)
    private val link = Link(::opened, ::message, { drawing.frame(it) }, ::lost)
    val drawing: Drawing = Drawing(
        context.assets, context.resources.displayMetrics.density, { link.send("ack") }, ::measured, ::missing,
    )

    var server by mutableStateOf(settings.getString("server", "").orEmpty())
        private set
    var window by mutableStateOf(Window())
        private set
    var talk by mutableStateOf<Talk?>(null)
        private set
    /** Why there is no connection, or null. */
    var problem by mutableStateOf<String?>("Connecting…")
        private set
    var toast by mutableStateOf<String?>(null)
    /** A question of the server that waits for yes or no: its text and what each does. */
    var question by mutableStateOf<Pair<String, (Boolean) -> Unit>?>(null)
    /** The question with dictated text that the server still changes (`[web] dictation`). */
    var tidies by mutableStateOf<Pair<String, (Boolean) -> Unit>?>(null)
        private set
    private var dictated = 0
    var columns by mutableIntStateOf(settings.getInt("columns", 40))
        private set
    var speaks by mutableStateOf(settings.getBoolean("speaks", false))
        private set

    /** What the user speaks, also when the watch shows another language. */
    var language by mutableStateOf(settings.getString("language", null) ?: Locale.getDefault().toLanguageTag())
        private set
    val ears = Ears(context, ::heard) { toast = it }

    private val all = JSONObject()
    private var room: Room? = null
    private val asked = HashSet<String>()
    private var speech: TextToSpeech? = null
    private var speechReady = false

    // The connection

    fun start() {
        val url = address(server) ?: return
        problem = "Connecting…"
        link.open(url)
    }

    fun stop() {
        link.close()
        speech?.stop()
        ears.cancel()
    }

    fun useServer(text: String) {
        val url = address(text)
        if (url == null) {
            toast = "Not an address"
            return
        }
        server = text.trim()
        settings.edit().putString("server", server).apply()
        link.place = null
        start()
    }

    /** An address without a scheme is HTTPS. Only a build for tests takes another one. */
    private fun address(text: String): HttpUrl? {
        val full = if ("://" in text) text.trim() else "https://${text.trim()}"
        return full.toHttpUrlOrNull()?.takeIf { it.isHttps || BuildConfig.DEBUG }
    }

    private fun opened() {
        problem = null
        drawing.forget()
        all.keys().asSequence().toList().forEach(all::remove)
        sendRoom()
        link.send("focus")
        talk?.let { read(it.pane) }
    }

    private fun lost(why: String) {
        problem = why
    }

    private fun message(message: JSONObject) {
        when (message.optString("t")) {
            "state" -> {
                val changes = message.getJSONObject("state")
                changes.keys().forEach { all.put(it, changes.get(it)) }
                window = window(all)
                link.place = window.server to window.focus
                window.look?.let { drawing.use(it, columns) }
                drawing.show(window.focus)
            }
            "gone" -> drawing.gone(message.getLong("pane"))
            "toast" -> toast = message.optString("text")
            "notify" -> toast = listOfNotNull(message.text("title"), message.text("body")).joinToString("\n")
            "dictated" -> tidied(message.optInt("id"), message.optString("text"))
            "ask_paste" -> question = "Paste this text? It can run commands.\n\n${message.optString("text")}" to { yes ->
                if (yes) link.send("paste", "pane" to message.getLong("pane"), "text" to message.getString("text"), "sure" to true)
            }
            "ask_close" -> question = listOfNotNull(message.text("heading"), message.text("body")).joinToString("\n") to { yes ->
                link.send("confirm", "id" to message.getLong("id"), "yes" to yes)
            }
            "read", "read_older", "read_text", "read_status" -> {
                val old = talk?.takeIf { it.pane == message.optLong("pane") } ?: return
                val now = old.after(message)
                talk = now
                if (speaks && message.optString("t") == "read" && !message.optBoolean("fresh")) {
                    now.items.drop(old.items.size).filterIsInstance<Item.Said>().forEach { say(it.text, false) }
                }
            }
        }
    }

    // The terminal

    private fun measured(now: Room) {
        android.os.Handler(context.mainLooper).post {
            room = now
            sendRoom()
        }
    }

    private fun sendRoom() {
        val room = room ?: return
        link.send(
            "view", "width" to room.width / room.scale, "height" to room.height / room.scale,
            "cell" to JSONArray(listOf(room.cellWidth, room.cellHeight)), "scale" to room.scale,
            "one" to true, "dark" to true,
        )
    }

    private fun missing(texts: List<String>) {
        for (text in texts.filter { synchronized(asked) { asked.add(it) } }.take(20)) {
            val first = String(Character.toChars(text.codePointAt(0)))
            link.get("/font", "char" to first) { drawing.addFont("missing $first", it) }
        }
    }

    fun useColumns(count: Int) {
        columns = count
        settings.edit().putInt("columns", count).apply()
        window.look?.let { drawing.use(it, count) }
    }

    fun go(pane: Long) = link.send("go", "pane" to pane)
    fun machine(name: String?) = link.send("machine", "name" to name)
    fun space(id: Long) = link.send("space", "space" to id)
    fun act(id: String) = link.send("do", "id" to id, "pane" to window.focus)
    fun newAgent() = link.send("new_agent", "pane" to window.focus)
    fun scroll(lines: Float) = link.send("scroll", "pane" to window.focus, "lines" to lines)

    fun press(code: String, ctrl: Boolean = false, text: String? = null) {
        for (action in listOf("press", "release")) {
            link.send(
                "key", "pane" to window.focus, "action" to action, "code" to code, "mods" to if (ctrl) 2 else 0,
                "consumed" to 0, "text" to text, "plain" to text.orEmpty(),
            )
        }
    }

    /** Sends `text` to the program, with Enter after it when it is a message. */
    fun compose(text: String, submit: Boolean) {
        if (text.isBlank()) return
        link.send("compose", "pane" to window.focus, "text" to text, "submit" to submit)
        val now = talk
        if (submit && now != null && now.question == null && !text.trimStart().startsWith("/")) {
            talk = now.copy(sent = now.sent + text)
        }
    }

    /** What the dictation understood goes to the program after a look at it. */
    fun heard(text: String) {
        ask(text)
        if (!all.optBoolean("dictation")) return
        dictated++
        tidies = question
        link.send("dictated", "id" to dictated, "text" to text)
    }

    private fun ask(text: String) {
        question = text to { yes -> if (yes) compose(text, submit = true) }
    }

    /** The command of the user on the server made this of what the watch heard. */
    private fun tidied(id: Int, text: String) {
        if (id != dictated || tidies == null) return
        // Not over another question, or after the user sent the first text.
        if (question === tidies) ask(text)
        tidies = null
    }

    // The conversation

    fun read(pane: Long) {
        if (talk?.pane != pane) talk = Talk(pane)
        link.send("read", "pane" to pane, "open" to true)
    }

    fun endRead() {
        val pane = talk?.pane ?: return
        talk = null
        link.send("read", "pane" to pane, "open" to false)
    }

    fun older() {
        val now = talk ?: return
        if (!now.more || now.asksOlder) return
        talk = now.copy(asksOlder = true)
        link.send("read_older", "pane" to now.pane)
    }

    fun answer(question: Question, to: Int) =
        link.send("read_answer", "pane" to talk?.pane, "choices" to JSONArray(question.choices), "to" to to)

    // The voice

    fun useLanguage(text: String) {
        val locale = Locale.forLanguageTag(text.trim().replace('_', '-'))
        if (locale.language.isEmpty()) {
            toast = "Not a language, such as fi-FI"
            return
        }
        language = locale.toLanguageTag()
        settings.edit().putString("language", language).apply()
        speech?.language = locale
    }

    fun listen(sound: ParcelFileDescriptor? = null) {
        speech?.stop()
        ears.listen(language, sound)
    }

    fun useSpeech(on: Boolean) {
        speaks = on
        settings.edit().putBoolean("speaks", on).apply()
        if (!on) speech?.stop()
    }

    fun say(text: String, now: Boolean = true) {
        val words = plain(text).ifBlank { return }
        val engine = speech
        if (engine != null && speechReady) {
            engine.speak(words, if (now) TextToSpeech.QUEUE_FLUSH else TextToSpeech.QUEUE_ADD, null, "pytty")
            return
        }
        if (engine != null) return
        speech = TextToSpeech(context) { status ->
            speechReady = status == TextToSpeech.SUCCESS
            if (speechReady) {
                speech?.language = Locale.forLanguageTag(language)
                say(text, now)
            } else {
                toast = "This watch has no voice"
                speech = null
            }
        }
    }

    fun end() {
        link.close()
        speech?.shutdown()
    }
}
