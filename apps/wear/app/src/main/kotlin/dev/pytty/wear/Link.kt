package dev.pytty.wear

import android.os.Handler
import android.os.Looper
import android.util.Log
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/** The connection to a pytty with its web page on. The callbacks run on the main thread, but
 * [frame] on the thread of the network. */
class Link(
    private val opened: () -> Unit,
    private val message: (JSONObject) -> Unit,
    private val frame: (ByteArray) -> Unit,
    private val lost: (String) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    private val client = OkHttpClient.Builder()
        // A watch that changes its network gets no end of its connection.
        .pingInterval(10, TimeUnit.SECONDS)
        .connectTimeout(10, TimeUnit.SECONDS)
        .build()
    private var server: HttpUrl? = null
    @Volatile private var socket: WebSocket? = null
    private var wait = FIRST_WAIT
    /** The server and the pane before: a new connection comes back to it. */
    var place: Pair<String, Long>? = null

    fun open(url: HttpUrl) {
        close()
        server = url
        wait = FIRST_WAIT
        connect()
    }

    /** Says goodbye: a session that another computer shows gets its size back. */
    fun close() {
        main.removeCallbacksAndMessages(null)
        val old = socket
        socket = null
        server = null
        old?.close(1000, null)
    }

    private fun connect() {
        val server = server ?: return
        val url = server.newBuilder().encodedPath("/ws")
        place?.let { (name, pane) -> url.addQueryParameter("server", name).addQueryParameter("pane", "$pane") }
        val usual = server.port == HttpUrl.defaultPort(server.scheme)
        val origin = "${server.scheme}://${server.host}${if (usual) "" else ":${server.port}"}"
        // The server takes only its own page, so that no other page in a browser can connect.
        val request = Request.Builder().url(url.build()).header("Origin", origin).build()
        socket = client.newWebSocket(request, Listener())
    }

    fun send(kind: String, vararg parts: Pair<String, Any?>) {
        val message = JSONObject().put("t", kind)
        for ((key, value) in parts) message.put(key, value ?: JSONObject.NULL)
        socket?.send(message.toString())
    }

    /** A file of the server, such as a font. */
    fun get(path: String, query: Pair<String, String>, done: (ByteArray) -> Unit) {
        val url = (server ?: return).newBuilder().encodedPath(path).addQueryParameter(query.first, query.second).build()
        client.newCall(Request.Builder().url(url).build()).enqueue(object : okhttp3.Callback {
            override fun onFailure(call: okhttp3.Call, e: java.io.IOException) = Unit
            override fun onResponse(call: okhttp3.Call, response: Response) =
                response.use { if (it.isSuccessful) done(it.body.bytes()) }
        })
    }

    private inner class Listener : WebSocketListener() {
        private fun now(socket: WebSocket, body: () -> Unit) {
            main.post { if (this@Link.socket === socket) body() }
        }

        override fun onOpen(webSocket: WebSocket, response: Response) = now(webSocket) {
            wait = FIRST_WAIT
            opened()
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            val json = JSONObject(text)
            now(webSocket) { message(json) }
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
            if (socket === webSocket) frame(bytes.toByteArray())
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = ended(webSocket, "closed")

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            Log.w("pytty", "connection: $t")
            ended(webSocket, if (response?.code == 403) "This watch is not let in" else t.message ?: "no connection")
        }

        private fun ended(webSocket: WebSocket, why: String) = now(webSocket) {
            socket = null
            webSocket.cancel()
            lost(why)
            main.postDelayed(::connect, wait)
            wait = (wait * 2).coerceAtMost(5000)
        }
    }

    private companion object {
        const val FIRST_WAIT = 250L
    }
}
