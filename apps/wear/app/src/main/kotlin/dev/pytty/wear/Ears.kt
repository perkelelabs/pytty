package dev.pytty.wear

import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * The speech recognizer of the watch. The app does not open the dictation screen of the watch, because
 * the one of Google hears only the language of its keyboard and ignores the one that an app asks for.
 */
class Ears(private val context: Context, private val heard: (String) -> Unit, private val failed: (String) -> Unit) {
    /** What it understood until now, or null when it does not listen. */
    var words by mutableStateOf<String?>(null)
        private set
    private var recognizer: SpeechRecognizer? = null

    /** `sound` is for tests: 16 bits, 16 kHz, one channel, in place of the microphone. */
    fun listen(language: String, sound: ParcelFileDescriptor? = null) {
        cancel()
        if (!SpeechRecognizer.isRecognitionAvailable(context)) return failed("This watch has no dictation")
        words = ""
        recognizer = SpeechRecognizer.createSpeechRecognizer(context).apply {
            setRecognitionListener(Listener())
            startListening(
                Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                    .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                    .putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
                    .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                    .apply {
                        if (sound == null) return@apply
                        putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, sound)
                        putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                        putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
                        putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, 16000)
                    },
            )
        }
    }

    /** Ends the sentence now. The result comes after it. */
    fun finish() {
        recognizer?.stopListening()
    }

    fun cancel() {
        recognizer?.destroy()
        recognizer = null
        words = null
    }

    private fun end(problem: String) {
        val text = words.orEmpty()
        cancel()
        if (text.isBlank()) failed(problem) else heard(text)
    }

    private inner class Listener : RecognitionListener {
        /** The sentences before a pause: after it the recognizer starts again with an empty text. */
        private var before = ""
        private var paused = false

        private fun take(results: Bundle?) {
            // The last result of Google's recognizer can be empty after good ones.
            results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()
                ?.takeIf(String::isNotBlank)?.let { words = "$before ${it.trim()}".trim() }
        }

        override fun onPartialResults(results: Bundle?) = take(results)
        override fun onResults(results: Bundle?) {
            take(results)
            end("Heard nothing")
        }
        override fun onError(error: Int) = end(
            when (error) {
                SpeechRecognizer.ERROR_NETWORK, SpeechRecognizer.ERROR_NETWORK_TIMEOUT, SpeechRecognizer.ERROR_SERVER,
                SpeechRecognizer.ERROR_SERVER_DISCONNECTED -> "Dictation has no connection"
                SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED, SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE ->
                    "Dictation does not know this language"
                SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> "Heard nothing"
                else -> "Dictation failed ($error)"
            },
        )
        override fun onReadyForSpeech(params: Bundle?) = Unit
        override fun onBeginningOfSpeech() {
            if (paused) before = words.orEmpty()
            paused = false
        }
        override fun onRmsChanged(level: Float) = Unit
        override fun onBufferReceived(buffer: ByteArray?) = Unit
        override fun onEndOfSpeech() {
            paused = true
        }
        override fun onEvent(type: Int, params: Bundle?) = Unit
    }
}
