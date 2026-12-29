package dev.pytty.wear

import org.json.JSONArray
import org.json.JSONObject

// What the server says (crates/pytty-web/src/state.rs, crates/pytty-read), as the app needs it.

data class Look(
    val background: String = "#000000",
    val families: List<String> = emptyList(),
    val weight: Float = 400f,
    val bold: Float = 700f,
    val features: List<String> = emptyList(),
    val line: Float = 1f,
    val cell: Float = 1f,
    val sprites: Boolean = true,
    val padding: Float = 0f,
    val colors: Map<String, String> = emptyMap(),
)

data class Machine(val id: String?, val name: String, val active: Boolean, val link: String)
data class Space(val id: Long, val name: String, val active: Boolean, val state: String?)
data class Place(val pane: Long, val title: String, val space: String, val state: String?)
data class Agent(val pane: Long, val title: String, val about: String, val state: String, val urgent: Boolean)

/** A pane that the server has laid out for this watch. */
data class Pane(val id: Long, val title: String, val agent: String?, val mouse: Boolean, val rows: Int)

data class Window(
    val machines: List<Machine> = emptyList(),
    val spaces: List<Space> = emptyList(),
    val row: List<Place> = emptyList(),
    val agents: List<Agent> = emptyList(),
    val panes: List<Pane> = emptyList(),
    val focus: Long = 0,
    val newAgent: Boolean = false,
    val server: String = "",
    val look: Look? = null,
) {
    val focused get() = panes.find { it.id == focus }
}

fun JSONArray?.objects(): List<JSONObject> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }

private fun JSONArray?.texts(): List<String> =
    if (this == null) emptyList() else (0 until length()).map { optString(it) }

fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).ifEmpty { null }

private fun look(json: JSONObject): Look {
    val font = json.getJSONObject("font")
    val states = json.optJSONObject("states") ?: JSONObject()
    return Look(
        background = json.optString("background", "#000000"),
        families = font.optJSONArray("families").texts(),
        weight = font.optDouble("weight", 400.0).toFloat(),
        bold = font.optDouble("bold", 700.0).toFloat(),
        features = font.optJSONArray("features").texts(),
        line = font.optDouble("line", 1.0).toFloat(),
        cell = font.optDouble("cell", 1.0).toFloat(),
        sprites = font.optBoolean("sprites", true),
        padding = json.optDouble("padding", 0.0).toFloat(),
        colors = states.keys().asSequence().associateWith { states.getJSONObject(it).optString("color") },
    )
}

/** The window from all that the server sent of it: a message has only what changed. */
fun window(all: JSONObject) = Window(
    machines = all.optJSONArray("machines").objects().map {
        Machine(it.text("id"), it.optString("name"), it.optBoolean("active"), it.optString("link"))
    },
    spaces = all.optJSONArray("spaces").objects().map {
        Space(it.getLong("id"), it.optString("name"), it.optBoolean("active"), it.text("state"))
    },
    row = all.optJSONArray("row").objects().map {
        Place(it.getLong("pane"), it.optString("title"), it.optString("space"), it.text("state"))
    },
    agents = all.optJSONArray("agents").objects().filter { it.has("pane") }.map {
        Agent(
            it.getLong("pane"), it.text("title") ?: it.optString("name"),
            "${it.optString("name")} · ${it.optString("about")}", it.optString("state"), it.optBoolean("urgent"),
        )
    },
    panes = all.optJSONObject("layout")?.optJSONArray("panes").objects().map {
        val rows = it.optJSONArray("grid")?.optInt(1) ?: 0
        Pane(it.getLong("id"), it.optString("title"), it.text("agent"), it.optBoolean("mouse"), rows)
    },
    focus = all.optLong("focus"),
    newAgent = all.optBoolean("new_agent"),
    server = all.optString("server"),
    look = all.optJSONObject("look")?.let(::look),
)

/** One thing in the conversation of an agent. */
sealed interface Item {
    data class Mine(val text: String) : Item
    /** One block of an answer: a list on a round screen makes room at the edges only between its items. */
    data class Said(val text: String) : Item
    data class Step(val id: String?, val name: String, val about: String, val runs: Boolean, val failed: Boolean) : Item
    data class Note(val text: String) : Item
}

data class Question(val text: String?, val choices: List<String>)

/** The conversation of the agent in [pane]. */
data class Talk(
    val pane: Long,
    val state: String? = null,
    val items: List<Item> = emptyList(),
    val more: Boolean = false,
    val asksOlder: Boolean = false,
    val work: String? = null,
    val stream: String? = null,
    val question: Question? = null,
    /** The last rows of the terminal, when nothing else explains what it shows. */
    val tail: String? = null,
    /** What the user sent and the log does not have yet. */
    val sent: List<String> = emptyList(),
) {
    fun after(message: JSONObject): Talk = when (message.optString("t")) {
        "read" -> {
            val old = if (message.optBoolean("fresh")) emptyList() else items
            val now = old.with(message.optJSONArray("items"))
            val mine = now.drop(old.size).filterIsInstance<Item.Mine>().map { it.text.trim() }
            copy(
                state = message.optString("state"), items = now, sent = sent.filter { it.trim() !in mine },
                more = if (message.optBoolean("fresh")) message.optBoolean("more") else more,
            )
        }
        "read_older" -> copy(
            items = emptyList<Item>().with(message.optJSONArray("items")) + items,
            more = message.optBoolean("more"), asksOlder = false,
        )
        "read_text" -> copy(items = listOf(Item.Note(message.optString("text").trimEnd())))
        "read_status" -> {
            val asked = message.optJSONObject("question")
            copy(
                work = message.optJSONObject("work")?.let { "${it.optString("text")} ${it.text("about").orEmpty()}".trim() },
                stream = message.text("stream"),
                question = asked?.let {
                    Question(it.text("text"), it.optJSONArray("choices").objects().map { each -> each.optString("text") })
                },
                tail = message.text("tail"),
            )
        }
        else -> this
    }
}

private fun List<Item>.with(new: JSONArray?): List<Item> {
    val all = toMutableList()
    for (item in new.objects()) {
        when (item.optString("is")) {
            "me" -> all += Item.Mine(item.optString("text"))
            "agent" -> blocks(item.optString("text")).mapTo(all, Item::Said)
            "tool" -> all += Item.Step(item.text("id"), item.optString("name"), item.optString("about"), runs = true, failed = false)
            "result" -> {
                val at = all.indexOfLast { it is Item.Step && it.id == item.text("id") }
                if (at >= 0) all[at] = (all[at] as Item.Step).copy(runs = false, failed = item.optBoolean("error"))
            }
            "note" -> all += Item.Note(item.optString("text"))
        }
    }
    return all
}
