package dev.pytty.wear

import android.content.Intent
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import java.io.File
import kotlin.concurrent.thread

class MainActivity : ComponentActivity() {
    private lateinit var app: App

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        app = App(applicationContext)
        setContent { Screens(app) }
        forTests(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        forTests(intent)
    }

    /** The server, and sound or text as if it was dictated: an emulator has no microphone. Another app must
     * not be able to do this, so only a build for tests takes it. */
    private fun forTests(intent: Intent) {
        if (!BuildConfig.DEBUG) return
        intent.getStringExtra("server")?.let(app::useServer)
        intent.getStringExtra("language")?.let(app::useLanguage)
        intent.getStringExtra("sound")?.let { app.listen(play(it)) }
        intent.getStringExtra("heard")?.let { app.heard(String(Base64.decode(it, Base64.DEFAULT))) }
    }

    /** A file of the folder of the app as sound at the speed of speech. */
    private fun play(name: String): ParcelFileDescriptor {
        val (from, to) = ParcelFileDescriptor.createPipe()
        thread {
            runCatching {
                ParcelFileDescriptor.AutoCloseOutputStream(to).use { out ->
                    File(getExternalFilesDir(null), name).inputStream().use { file ->
                        val part = ByteArray(3200)
                        while (true) {
                            val count = file.read(part)
                            if (count < 0) break
                            out.write(part, 0, count)
                            Thread.sleep(100)
                        }
                    }
                }
            }
        }
        return from
    }

    override fun onStart() {
        super.onStart()
        app.start()
    }

    /** A watch that sleeps needs no connection. */
    override fun onStop() {
        super.onStop()
        app.stop()
    }

    override fun onDestroy() {
        super.onDestroy()
        app.end()
    }
}
