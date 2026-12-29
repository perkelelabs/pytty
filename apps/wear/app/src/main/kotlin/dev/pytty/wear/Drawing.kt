package dev.pytty.wear

import android.content.res.AssetManager
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** The size of a terminal on the watch: what the server has to know to choose its columns and rows. */
data class Room(val width: Int, val height: Int, val cellWidth: Int, val cellHeight: Int, val scale: Float)

/**
 * The contents of the panes and the surface that shows one of them, on a thread of their own.
 * [ack] tells the server that a frame arrived, [measured] that the size of the cells is known, and
 * [missing] that no font has some texts.
 */
class Drawing(
    assets: AssetManager,
    private val scale: Float,
    private val ack: () -> Unit,
    private val measured: (Room) -> Unit,
    private val missing: (List<String>) -> Unit,
) {
    private val thread = HandlerThread("pytty-draw").apply { start() }
    private val handler = Handler(thread.looper)
    private val panes = HashMap<Long, Long>()
    private var surface: Surface? = null
    private var width = 0
    private var height = 0
    private var screen = 0L
    private var font = 0L
    private var look = Look()
    private var columns = 40
    private var shown = 0L
    private var scheduled = false

    init {
        run {
            for (style in listOf("Regular", "Bold", "Italic", "BoldItalic")) {
                val name = "AdwaitaMono-$style"
                Native.addFont(name, assets.open("fonts/$name.ttf").use { it.readBytes() })
            }
        }
    }

    private fun run(body: () -> Unit) {
        handler.post {
            try {
                body()
            } catch (error: IllegalStateException) {
                Log.e("pytty", "draw", error)
            }
        }
    }

    fun frame(message: ByteArray) = run {
        val id = ByteBuffer.wrap(message).order(ByteOrder.LITTLE_ENDIAN).getLong()
        val pane = panes.getOrPut(id) { Native.newPane() }
        if (!Native.updatePane(pane, message)) Log.e("pytty", "a broken frame of pane $id")
        if (id == shown) schedule()
        ack()
    }

    fun show(pane: Long) = run {
        shown = pane
        schedule()
    }

    fun gone(pane: Long) = run { panes.remove(pane)?.let(Native::freePane) }

    /** A new connection: the server sends everything again. */
    fun forget() = run {
        panes.values.forEach(Native::freePane)
        panes.clear()
    }

    fun use(look: Look, columns: Int) = run {
        if (look != this.look || columns != this.columns || font == 0L) {
            this.look = look
            this.columns = columns
            choose()
        }
    }

    fun addFont(name: String, data: ByteArray) = run {
        Native.addFont(name, data)
        if (screen != 0L && font != 0L) {
            Native.setFont(screen, font)
            schedule()
        }
    }

    fun surface(surface: Surface, width: Int, height: Int) = run {
        val same = this.surface === surface && screen != 0L
        this.surface = surface
        this.width = width
        this.height = height
        if (same) Native.resizeScreen(screen, width, height, scale) else freeScreen()
        choose()
    }

    /** Android takes the surface back after this, so it waits until nothing draws on it. */
    fun surfaceEnds() {
        val done = CountDownLatch(1)
        run {
            try {
                freeScreen()
                surface = null
            } finally {
                done.countDown()
            }
        }
        done.await(2, TimeUnit.SECONDS)
    }

    private fun freeScreen() {
        if (screen != 0L) Native.freeScreen(screen)
        screen = 0
    }

    private fun make(size: Float): Long = Native.newFont(
        look.families.joinToString("\n"), size, look.weight, look.bold, look.features.joinToString("\n"),
        look.line, look.cell, look.sprites,
    )

    /** The largest font that gives the wanted number of columns. */
    private fun choose() {
        if (width == 0) return
        val room = width - 2 * Math.round(look.padding * scale)
        var low = 8
        var high = 80
        while (low < high) {
            val middle = (low + high + 1) / 2
            val font = make(middle / 4f)
            val cell = (Native.cellSize(font, scale) shr 32).toInt()
            Native.freeFont(font)
            if (cell * columns <= room) low = middle else high = middle - 1
        }
        if (font != 0L) Native.freeFont(font)
        font = make(low / 4f)
        val cell = Native.cellSize(font, scale)
        if (screen != 0L) Native.setFont(screen, font)
        measured(Room(width, height, (cell shr 32).toInt(), cell.toInt(), scale))
        schedule()
    }

    private fun schedule() {
        if (scheduled) return
        scheduled = true
        run {
            scheduled = false
            draw()
        }
    }

    private fun draw() {
        val surface = surface ?: return
        val pane = panes[shown] ?: return
        if (font == 0L) return
        if (screen == 0L) screen = Native.newScreen(surface, width, height, font, scale, look.padding)
        Native.draw(screen, pane)
        val texts = Native.missingText().orEmpty().split("\n").filter(String::isNotEmpty)
        if (texts.isNotEmpty()) missing(texts)
    }
}
