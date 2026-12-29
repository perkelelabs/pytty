package dev.pytty.wear

import android.content.Intent
import android.os.Bundle
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent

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

    /** The server, and text as if it was dictated: an emulator has no microphone. Another app must
     * not be able to do this, so only a build for tests takes it. */
    private fun forTests(intent: Intent) {
        if (!BuildConfig.DEBUG) return
        intent.getStringExtra("server")?.let(app::useServer)
        intent.getStringExtra("heard")?.let { app.heard(String(Base64.decode(it, Base64.DEFAULT))) }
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
