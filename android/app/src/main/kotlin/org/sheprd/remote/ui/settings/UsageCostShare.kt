package org.sheprd.remote.ui.settings

import android.content.Context
import androidx.annotation.RawRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.CostCardDesign
import org.sheprd.model.CostFormat
import org.sheprd.model.UsageCardJson
import org.sheprd.model.UsageRange
import org.sheprd.model.UsageSummary
import org.sheprd.remote.R
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.postUsageCostCard
import org.sheprd.remote.ui.design.CardDesignOption
import org.sheprd.remote.ui.design.CardDesignPickerSheet
import org.sheprd.remote.ui.design.CardPreview

private const val PREFS = "sheprd_usage_share"
private const val COST_DESIGN_KEY = "cost_card_design"

/** The cost card look last shared, or Classic the first time. */
private fun savedCostDesign(context: Context): CostCardDesign =
    CostCardDesign.of(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(COST_DESIGN_KEY, null)) ?: CostCardDesign.DEFAULT

private fun saveCostDesign(context: Context, design: CostCardDesign) {
    context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(COST_DESIGN_KEY, design.wire).apply()
}

internal fun CostCardDesign.option() = CardDesignOption(wire, label, blurb, aspectRatio)

/** The bundled sample cost card shown and shared for [design] in demo mode. */
@RawRes
private fun demoCostCardRes(design: CostCardDesign): Int = when (design) {
    CostCardDesign.CLASSIC -> R.raw.cost_card_demo_classic
    CostCardDesign.RECEIPT -> R.raw.cost_card_demo_receipt
    CostCardDesign.STORY -> R.raw.cost_card_demo_story
    CostCardDesign.GRID -> R.raw.cost_card_demo_grid
}

/** Reads the bundled sample cost card for [design]. */
internal suspend fun demoCostCard(context: Context, design: CostCardDesign): ByteArray =
    withContext(Dispatchers.IO) { context.resources.openRawResource(demoCostCardRes(design)).use { it.readBytes() } }

/** Draw the snapshot locally, with a remote fallback for builds without JNI. */
internal suspend fun fetchCostCard(
    context: Context,
    fleet: FleetController,
    targets: List<String>,
    design: CostCardDesign,
    summary: UsageSummary,
): YouCardResult {
    if (fleet.state.value.demoMode) return YouCardResult.Image(demoCostCard(context, design))
    localCard { UsageCardJson.localCost(design, summary) }?.let { return it }
    return when (val posted = postToFirst(targets) { fleet.postUsageCostCard(it, design, summary) }) {
        is PostedCard.Image -> YouCardResult.Image(posted.bytes)
        is PostedCard.Failure -> YouCardResult.Failure(posted.failure)
        PostedCard.NotThere -> YouCardResult.Failure(YouShareFailure.TooOld)
    }
}

/** Hold the same snapshot for every preview and the accompanying text. */
@Composable
internal fun UsageCostShareSheet(fleet: FleetController, range: UsageRange, shown: CostShown, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val summary = shown.summary
    val name = shown.name
    var design by remember { mutableStateOf(savedCostDesign(context)) }
    val cards = remember { mutableStateMapOf<CostCardDesign, CardState>() }
    var sharing by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }

    val fetches = remember { mutableMapOf<CostCardDesign, Deferred<CardState>>() }
    fun cardAsync(of: CostCardDesign): Deferred<CardState> {
        fetches[of]?.takeIf { !it.isCompleted || cards[of] is CardState.Ready }?.let { return it }
        cards[of] = CardState.Loading
        return scope.async {
            val next = when (val result = fetchCostCard(context, fleet, shown.targets, of, summary)) {
                is YouCardResult.Image -> previewOf(result.bytes)?.let { CardState.Ready(result.bytes, it) }
                    ?: CardState.Failed(YouShareFailure.Failed("The card could not be read"))
                is YouCardResult.Failure -> CardState.Failed(result.failure)
            }
            cards[of] = next
            next
        }.also { fetches[of] = it }
    }

    val tooOld = cards.values.any { (it as? CardState.Failed)?.failure == YouShareFailure.TooOld }
    val empty = summary.isEmpty
    val note = when {
        tooOld -> "Update Sheprd on $name to share this card."
        failure != null -> failure
        empty -> "No token usage on $name in the last ${range.label} to share."
        else -> null
    }

    CardDesignPickerSheet(
        title = "Share on X",
        subtitle = "Your last ${range.label} of tokens on $name",
        onDismiss = onDismiss,
        options = CostCardDesign.entries.map { it.option() },
        selectedId = design.wire,
        onSelect = { id -> CostCardDesign.of(id)?.let { design = it } },
        preview = { option ->
            when (val card = CostCardDesign.of(option.id)?.let { cards[it] }) {
                is CardState.Ready -> CardPreview.Ready(card.image)
                is CardState.Failed -> CardPreview.Unavailable(
                    when (val why = card.failure) {
                        YouShareFailure.TooOld, YouShareFailure.ClassicOnly -> "Update Sheprd on $name to draw this card."
                        is YouShareFailure.Failed -> why.message
                    },
                )
                else -> CardPreview.Loading
            }
        },
        onPreviewNeeded = { option ->
            val of = CostCardDesign.of(option.id)
            if (of != null && cards[of] == null) cardAsync(of)
        },
        onExport = { action ->
            val image = cards[design] as? CardState.Ready ?: error("The card is still loading.")
            exportCardImage(context, image.bytes, "sheprd-cost-${range.wire}-${design.wire}.png", action)
        },
        onShare = {
            if (sharing) return@CardDesignPickerSheet
            sharing = true
            failure = null
            val chosen = design
            saveCostDesign(context, chosen)
            scope.launch {
                try {
                    val card = cardAsync(chosen).await()
                    when (card) {
                        is CardState.Ready -> {
                            val text = CostFormat.shareText(summary, range)
                            when (val why = shareCardImage(context, card.bytes, "sheprd-cost-${range.wire}-${chosen.wire}.png", text)) {
                                null -> onDismiss()
                                is YouShareFailure.Failed -> failure = "Couldn't share: ${why.message}"
                                else -> Unit
                            }
                        }
                        is CardState.Failed -> when (val why = card.failure) {
                            is YouShareFailure.Failed -> failure = "Couldn't share: ${why.message}"
                            else -> Unit
                        }
                        CardState.Loading -> Unit
                    }
                } finally {
                    sharing = false
                }
            }
        },
        shareEnabled = !tooOld && !empty,
        sharing = sharing,
        note = note,
        noteIsWarning = failure != null,
    )
}
