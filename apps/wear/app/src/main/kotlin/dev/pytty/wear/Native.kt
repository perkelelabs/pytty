package dev.pytty.wear

import android.view.Surface

/** The renderer (`apps/wear/client`). All calls after [start] are on the thread of [Drawing]. */
object Native {
    init {
        System.loadLibrary("pytty_wear_client")
        start()
    }

    private external fun start()
    external fun addFont(name: String, data: ByteArray)
    external fun missingText(): String?
    external fun newFont(
        families: String, size: Float, weight: Float, boldWeight: Float, features: String,
        lineHeight: Float, cellWidth: Float, builtinSprites: Boolean,
    ): Long
    external fun freeFont(font: Long)
    external fun cellSize(font: Long, scale: Float): Long
    external fun newPane(): Long
    external fun freePane(pane: Long)
    external fun updatePane(pane: Long, message: ByteArray): Boolean
    external fun newScreen(surface: Surface, width: Int, height: Int, font: Long, scale: Float, padding: Float): Long
    external fun freeScreen(screen: Long)
    external fun resizeScreen(screen: Long, width: Int, height: Int, scale: Float)
    external fun setFont(screen: Long, font: Long)
    external fun draw(screen: Long, pane: Long)
}
