package org.sheprd.remote.ui.chat

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.delay

/** What a speech recognizer says while it listens to one phrase. */
internal interface PhraseListener {
    fun onGuess(words: String)

    /** The phrase ended, as [words] or with nothing heard. */
    fun onPhrase(words: String)

    /** Listening ended; [message] is null when the person only stopped talking. */
    fun onEnd(message: String?)
}

/** Listens to one phrase at a time. */
internal interface PhraseRecognizer {
    fun listen(listener: PhraseListener)

    /** Stops the microphone and settles what was said so far. */
    fun finish()

    /** Stops the microphone and drops what was not settled. */
    fun cancel()
}

/**
 * Dictation into the composer: the words follow what was typed before it and
 * appear as they are spoken. It listens phrase after phrase until the person
 * stops it, edits the draft, or falls silent. Main thread only.
 */
internal class Dictation(
    private val recognizer: PhraseRecognizer,
    private val onDraft: (String) -> Unit,
    private val onError: (String) -> Unit,
) {
    enum class Phase { IDLE, LISTENING, FINISHING }

    var phase by mutableStateOf(Phase.IDLE)
        private set
    val active: Boolean get() = phase != Phase.IDLE

    /** The typed draft and every settled phrase. */
    private var settled = ""

    /** Which phrase is being heard: what an earlier one still reports is ignored. */
    private var current = 0

    fun start(draft: String) {
        if (active) return
        settled = draft
        phase = Phase.LISTENING
        listen()
    }

    /** Stops listening; the last words settle shortly after. */
    fun finish() {
        if (phase != Phase.LISTENING) return
        phase = Phase.FINISHING
        recognizer.finish()
    }

    /** Ends at once and keeps the words already in the draft. */
    fun cancel() {
        if (!active) return
        end()
        recognizer.cancel()
    }

    private fun end() {
        current += 1
        phase = Phase.IDLE
    }

    private fun listen() {
        current += 1
        val mine = current
        recognizer.listen(
            object : PhraseListener {
                override fun onGuess(words: String) {
                    if (mine == current && words.isNotBlank()) onDraft(withDictated(settled, words))
                }

                override fun onPhrase(words: String) {
                    if (mine != current) return
                    if (words.isNotBlank()) {
                        settled = withDictated(settled, words)
                        onDraft(settled)
                    }
                    if (phase == Phase.LISTENING) listen() else end()
                }

                override fun onEnd(message: String?) {
                    if (mine != current) return
                    end()
                    if (message != null) onError(message)
                }
            },
        )
    }
}

/** [words] after [draft], one space apart. */
internal fun withDictated(draft: String, words: String): String {
    val spoken = words.trim()
    return if (draft.isEmpty() || draft.last().isWhitespace()) draft + spoken else "$draft $spoken"
}

/** Why dictation ended, in words for the person, or null when they only stopped talking. */
internal fun dictationFailure(error: Int): String? = when (error) {
    SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> null
    SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> MICROPHONE_REFUSED
    SpeechRecognizer.ERROR_NETWORK, SpeechRecognizer.ERROR_NETWORK_TIMEOUT, SpeechRecognizer.ERROR_SERVER ->
        "Dictation could not reach this phone's speech service."
    SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED, SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE ->
        "Dictation does not support this phone's language yet."
    else -> "Dictation stopped (code $error)."
}

private const val MICROPHONE_REFUSED = "Allow the microphone in Settings to dictate."

/** The phone's own speech service, in the phone's language. */
private class SystemPhraseRecognizer(private val context: Context) : PhraseRecognizer {
    private var recognizer: SpeechRecognizer? = null

    override fun listen(listener: PhraseListener) {
        if (recognizer == null && SpeechRecognizer.isRecognitionAvailable(context)) {
            recognizer = SpeechRecognizer.createSpeechRecognizer(context)
        }
        val speech = recognizer ?: run {
            listener.onEnd("This phone has no speech service. Use your keyboard's microphone instead.")
            return
        }
        speech.setRecognitionListener(
            object : RecognitionListener {
                override fun onPartialResults(partialResults: Bundle?) = listener.onGuess(partialResults.words())
                override fun onResults(results: Bundle?) = listener.onPhrase(results.words())
                override fun onError(error: Int) = listener.onEnd(dictationFailure(error))
                override fun onReadyForSpeech(params: Bundle?) = Unit
                override fun onBeginningOfSpeech() = Unit
                override fun onRmsChanged(rmsdB: Float) = Unit
                override fun onBufferReceived(buffer: ByteArray?) = Unit
                override fun onEndOfSpeech() = Unit
                override fun onEvent(eventType: Int, params: Bundle?) = Unit
            },
        )
        speech.startListening(
            Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true),
        )
    }

    override fun finish() {
        recognizer?.stopListening()
    }

    override fun cancel() {
        recognizer?.cancel()
    }

    fun destroy() {
        recognizer?.destroy()
        recognizer = null
    }

    private fun Bundle?.words(): String =
        this?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty()
}

/** How long the last words may take to settle before what is shown is kept. */
private const val SETTLE_MS = 2_000L

/** Dictation for the composer of [key], and the action that starts it, asking for the microphone first. */
@Composable
internal fun rememberDictation(
    key: Any,
    draft: () -> String,
    onDraft: (String) -> Unit,
    onError: (String) -> Unit,
): Pair<Dictation, () -> Unit> {
    val context = LocalContext.current
    val setDraft by rememberUpdatedState(onDraft)
    val report by rememberUpdatedState(onError)
    val readDraft by rememberUpdatedState(draft)
    val recognizer = remember(key) { SystemPhraseRecognizer(context.applicationContext) }
    val dictation = remember(key) { Dictation(recognizer, { setDraft(it) }, { report(it) }) }
    DisposableEffect(key) {
        onDispose {
            dictation.cancel()
            recognizer.destroy()
        }
    }
    // The microphone never stays open behind another app.
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { dictation.cancel() }
    LaunchedEffect(dictation, dictation.phase) {
        if (dictation.phase == Dictation.Phase.FINISHING) {
            delay(SETTLE_MS)
            dictation.cancel()
        }
    }
    val askForMicrophone = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) dictation.start(readDraft()) else report(MICROPHONE_REFUSED)
    }
    return dictation to {
        val allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (allowed) dictation.start(readDraft()) else askForMicrophone.launch(Manifest.permission.RECORD_AUDIO)
    }
}
