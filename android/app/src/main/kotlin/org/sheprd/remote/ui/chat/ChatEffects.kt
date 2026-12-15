package org.sheprd.remote.ui.chat

import android.util.LruCache
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material.icons.filled.Replay
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.sheprd.model.AgentInteraction
import org.sheprd.model.AgentMessage
import org.sheprd.model.BubbleEffect
import org.sheprd.model.ComponentFence
import org.sheprd.model.DiagramFence
import org.sheprd.model.HtmlFence
import org.sheprd.model.InlineMarkdown
import org.sheprd.model.InlineTextSize
import org.sheprd.model.InteractionPayload
import org.sheprd.model.MarkdownBlock
import org.sheprd.model.ScreenEffect
import org.sheprd.remote.ui.chat.component.ChatComponents
import org.sheprd.remote.ui.chat.component.ComponentFenceCard
import org.sheprd.remote.ui.chat.component.ComponentKey
import org.sheprd.remote.ui.theme.LocalCodeFontFamily
import org.sheprd.remote.ui.theme.SheprdColors
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.random.Random

private val agentMessageCache = object : LruCache<String, AgentMessage>(256) {}

internal fun cachedAgentMessage(text: String): AgentMessage {
    synchronized(agentMessageCache) {
        agentMessageCache.get(text)?.let { return it }
    }
    val parsed = AgentMessage.parse(text)
    synchronized(agentMessageCache) {
        agentMessageCache.put(text, parsed)
    }
    return parsed
}

/** Renders a parsed [AgentMessage] with Markdown, `:big[...]` sizes, bubble effects, and interactive cards. */
@Composable
fun AgentMessageView(
    text: String,
    onReplayScreenEffect: (ScreenEffect) -> Unit,
    onSendQuickReply: (String) -> Unit,
    onOpenLink: (String) -> Unit = {},
) {
    val parsed = remember(text) { cachedAgentMessage(text) }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        parsed.parts.forEach { part ->
            when (part) {
                is AgentMessage.Part.Markdown -> MarkdownBlocksView(part.blocks, onOpenLink)
                is AgentMessage.Part.Bubble -> BubbleEffectView(part.effect, part.blocks, onOpenLink)
                is AgentMessage.Part.Interaction -> AgentInteractionCard(part.interaction, onSendQuickReply)
                is AgentMessage.Part.Buttons -> ActionButtonRow(part.buttons, onOpenLink)
                is AgentMessage.Part.Cue -> {}
            }
        }
        parsed.screen?.let { effect ->
            TextButton(onClick = { onReplayScreenEffect(effect) }) {
                Icon(Icons.Default.Replay, contentDescription = null, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(4.dp))
                Text("Replay ${effect.label}", style = MaterialTheme.typography.labelSmall)
            }
        }
    }
}

@Composable
fun MarkdownBlocksView(blocks: List<MarkdownBlock>, onOpenLink: (String) -> Unit = {}) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            MarkdownBlockItem(block, onOpenLink)
        }
    }
}

@Composable
internal fun MarkdownBlockItem(block: MarkdownBlock, onOpenLink: (String) -> Unit = {}, component: ComponentKey? = null, settling: Boolean = false) {
    when (block) {
        is MarkdownBlock.Paragraph -> SizedInlineMarkdownText(block.text, onOpenLink)
        is MarkdownBlock.Heading -> {
            val style = when (block.level) {
                1 -> MaterialTheme.typography.headlineSmall
                2 -> MaterialTheme.typography.titleLarge
                else -> MaterialTheme.typography.titleMedium
            }
            SizedInlineMarkdownText(
                raw = block.text,
                onOpenLink = onOpenLink,
                textStyle = style.copy(fontWeight = FontWeight.Bold),
            )
        }

        is MarkdownBlock.Code -> when {
            HtmlFence.isHtml(block.language) -> HtmlFenceCard(block.text, onOpenLink)
            DiagramFence.draws(block) -> DiagramFenceCard(block) { CodeBlock(block) }
            component != null && ComponentFence.runs(block) ->
                ComponentFenceCard(ChatComponents.store, component, block.text, onOpenLink, settling) { CodeBlock(block) }
            else -> CodeBlock(block)
        }

        is MarkdownBlock.BulletList -> {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                block.items.forEachIndexed { idx, item ->
                    Row(modifier = Modifier.padding(start = (item.depth * 14).dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        val prefix = when {
                            item.checked == true -> "☑"
                            item.checked == false -> "☐"
                            block.ordered -> "${block.start + idx}."
                            else -> "•"
                        }
                        Text(prefix, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.Bold)
                        SizedInlineMarkdownText(item.text, onOpenLink)
                    }
                }
            }
        }

        is MarkdownBlock.Quote -> {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceContainerHigh, MaterialTheme.shapes.small)
                    .padding(10.dp),
            ) {
                Box(Modifier.width(3.dp).height(20.dp).background(MaterialTheme.colorScheme.primary))
                Spacer(Modifier.width(10.dp))
                SizedInlineMarkdownText(block.text, onOpenLink)
            }
        }

        is MarkdownBlock.Table -> {
            Surface(
                shape = MaterialTheme.shapes.small,
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
            ) {
                Column(Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        block.header.forEach { cell ->
                            SizedInlineMarkdownText(
                                raw = cell,
                                onOpenLink = onOpenLink,
                                textStyle = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                                modifier = Modifier.width(100.dp),
                            )
                        }
                    }
                    HorizontalDivider()
                    block.rows.forEach { row ->
                        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            row.forEach { cell ->
                                SizedInlineMarkdownText(
                                    raw = cell,
                                    onOpenLink = onOpenLink,
                                    textStyle = MaterialTheme.typography.bodySmall,
                                    modifier = Modifier.width(100.dp),
                                )
                            }
                        }
                    }
                }
            }
        }

        MarkdownBlock.Rule -> HorizontalDivider()
    }
}

@Composable
internal fun CodeBlock(block: MarkdownBlock.Code) {
    Surface(
        color = SheprdColors.TerminalBackground,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(10.dp)) {
            block.language?.let { lang ->
                Text(lang, style = MaterialTheme.typography.labelSmall, color = Color(0xFF8B949E))
                Spacer(Modifier.height(4.dp))
            }
            Text(
                text = block.text,
                color = SheprdColors.TerminalForeground,
                fontFamily = LocalCodeFontFamily.current,
                fontSize = 13.sp,
                modifier = Modifier.horizontalScroll(rememberScrollState()),
            )
        }
    }
}

@Composable
fun SizedInlineMarkdownText(
    raw: String,
    onOpenLink: (String) -> Unit = {},
    textStyle: TextStyle = MaterialTheme.typography.bodyMedium,
    modifier: Modifier = Modifier,
) {
    val baseSize = textStyle.fontSize
    val baseBold = (textStyle.fontWeight?.weight ?: FontWeight.Normal.weight) >= FontWeight.Bold.weight
    val codeBg = MaterialTheme.colorScheme.surfaceVariant
    val primary = MaterialTheme.colorScheme.primary
    val codeFont = LocalCodeFontFamily.current

    val annotated = remember(raw, baseSize, baseBold, codeBg, primary, codeFont, onOpenLink) {
        buildAnnotatedString {
            val sizedSpans = InlineTextSize.parseSpans(raw)
            for (sized in sizedSpans) {
                val sizeHeavy = sized.size?.heavy == true
                val outerStyle = if (sized.size != null) {
                    SpanStyle(
                        fontSize = (baseSize.value * sized.size!!.scale).sp,
                        fontWeight = if (sizeHeavy) FontWeight.Bold else FontWeight.Normal,
                    )
                } else SpanStyle()

                withStyle(outerStyle) {
                    for (run in InlineMarkdown.parse(sized.text)) {
                        val isBold = baseBold || sizeHeavy || run.bold
                        val decoration = when {
                            run.strike && run.link != null -> TextDecoration.combine(listOf(TextDecoration.LineThrough, TextDecoration.Underline))
                            run.strike -> TextDecoration.LineThrough
                            run.link != null -> TextDecoration.Underline
                            else -> null
                        }
                        val runStyle = SpanStyle(
                            fontWeight = when {
                                isBold -> FontWeight.Bold
                                run.link != null -> FontWeight.Medium
                                else -> null
                            },
                            fontStyle = if (run.italic) FontStyle.Italic else null,
                            fontFamily = if (run.code) codeFont else null,
                            background = if (run.code) codeBg else Color.Unspecified,
                            textDecoration = decoration,
                        )
                        val shownText = if (run.code) " ${run.text} " else run.text
                        val target = run.link
                        if (target != null) {
                            val linkStyles = TextLinkStyles(
                                style = SpanStyle(
                                    color = primary,
                                    fontWeight = if (isBold) FontWeight.Bold else FontWeight.Medium,
                                    textDecoration = decoration,
                                ),
                            )
                            withLink(
                                LinkAnnotation.Clickable(
                                    tag = target,
                                    styles = linkStyles,
                                    linkInteractionListener = { onOpenLink(target) },
                                ),
                            ) {
                                withStyle(runStyle) { append(shownText) }
                            }
                        } else {
                            withStyle(runStyle) { append(shownText) }
                        }
                    }
                }
            }
        }
    }
    Text(text = annotated, style = textStyle, modifier = modifier)
}

@Composable
internal fun BubbleEffectView(
    effect: BubbleEffect,
    blocks: List<MarkdownBlock>,
    onOpenLink: (String) -> Unit = {},
) {
    var replayCount by remember { mutableIntStateOf(0) }
    var revealed by remember { mutableStateOf(effect != BubbleEffect.INK) }
    val scale = remember { Animatable(1f) }
    val alpha = remember { Animatable(1f) }

    LaunchedEffect(replayCount) {
        when (effect) {
            BubbleEffect.SLAM -> {
                scale.snapTo(1.32f)
                scale.animateTo(1f, spring(dampingRatio = Spring.DampingRatioMediumBouncy, stiffness = Spring.StiffnessHigh))
            }
            BubbleEffect.LOUD -> {
                scale.snapTo(0.85f)
                scale.animateTo(1.08f, tween(260))
                scale.animateTo(1f, spring(dampingRatio = Spring.DampingRatioLowBouncy))
            }
            BubbleEffect.GENTLE -> {
                alpha.snapTo(0.25f)
                scale.snapTo(0.95f)
                alpha.animateTo(1f, tween(900, easing = FastOutSlowInEasing))
                scale.animateTo(1f, tween(900, easing = FastOutSlowInEasing))
            }
            BubbleEffect.INK -> {}
        }
    }

    Card(
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f)),
        modifier = Modifier
            .fillMaxWidth()
            .scale(scale.value)
            .alpha(alpha.value)
            .clickable {
                if (effect == BubbleEffect.INK) revealed = !revealed else replayCount++
            },
    ) {
        Column(modifier = Modifier.padding(14.dp)) {
            Box(modifier = if (!revealed) Modifier.blur(12.dp) else Modifier) {
                MarkdownBlocksView(blocks, onOpenLink)
            }
            Spacer(Modifier.height(6.dp))
            Text(
                text = if (effect == BubbleEffect.INK && !revealed) "Tap to reveal invisible ink" else "${effect.label} · tap to replay",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AgentInteractionCard(
    interaction: AgentInteraction,
    onQuickReply: (String) -> Unit,
    secretCard: (@Composable (InteractionPayload.Secret) -> Unit)? = null,
) {
    val payload = interaction.payload
    // A `:::secret` block is answered from the phone where the chat knows its computer.
    if (payload is InteractionPayload.Secret && secretCard != null) {
        secretCard(payload)
        return
    }
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.45f)),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.tertiary.copy(alpha = 0.4f)),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(interaction.title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
            if (interaction.body.isNotEmpty()) Text(interaction.body, style = MaterialTheme.typography.bodySmall)

            when (val p = interaction.payload) {
                is InteractionPayload.Progress -> {
                    val pct = p.percent
                    if (pct != null) {
                        LinearProgressIndicator(progress = { pct / 100f }, modifier = Modifier.fillMaxWidth())
                    } else if (!p.done) {
                        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                    }
                    if (p.step.isNotEmpty()) Text(p.step, style = MaterialTheme.typography.labelMedium)
                }

                is InteractionPayload.Runbook -> {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        p.steps.forEach { step ->
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Icon(
                                    if (step.done) Icons.Default.CheckBox else Icons.Default.CheckBoxOutlineBlank,
                                    contentDescription = null,
                                    tint = if (step.done) SheprdColors.StatusDone else MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(18.dp),
                                )
                                Text(
                                    "${if (step.human) "You" else "Agent"}: ${step.label}",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                }

                is InteractionPayload.Modal -> {
                    if (p.choices.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            p.choices.forEach { choice ->
                                FilledTonalButton(onClick = { onQuickReply(choice) }) { Text(choice) }
                            }
                        }
                    }
                }

                is InteractionPayload.OAuth -> {
                    p.code?.let { Text("Code: $it", fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Bold) }
                    if (p.url.isNotEmpty()) Text(p.url, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
                }

                is InteractionPayload.Secret -> {
                    if (p.key.isNotEmpty()) Text("Key: ${p.key}", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
                    if (p.dest.isNotEmpty()) Text("Destination: ${p.dest}", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
                    Text(
                        "Open this chat to answer from the vault.",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                else -> {}
            }
        }
    }
}

/**
 * Full-screen Compose `Canvas` overlay playing Sheprd's 10 chat screen effects
 * (`confetti`, `fireworks`, `lasers`, `balloons`, `love`, `spotlight`, `echo`, `celebration`, `wizz`, `zap`).
 */
@Composable
fun ScreenEffectOverlay(
    effect: ScreenEffect?,
    onFinished: () -> Unit,
) {
    if (effect == null) return
    val progress = remember(effect) { Animatable(0f) }
    val particles = remember(effect) {
        val rng = Random(effect.ordinal * 997 + 42)
        val palette = listOf(Color(0xFFFF595E), Color(0xFFFFCA3A), Color(0xFF8AC926), Color(0xFF1982C4), Color(0xFF6A4C93), Color(0xFFFF85A1))
        List(56) {
            Particle(
                x = rng.nextFloat(),
                y = rng.nextFloat() * 0.4f,
                vx = (rng.nextFloat() - 0.5f) * 0.55f,
                vy = 0.35f + rng.nextFloat() * 0.9f,
                radius = 5f + rng.nextFloat() * 9f,
                color = palette[rng.nextInt(palette.size)],
            )
        }
    }

    LaunchedEffect(effect) {
        progress.snapTo(0f)
        progress.animateTo(1f, tween(effect.durationMs.toInt(), easing = LinearEasing))
        onFinished()
    }

    val t = progress.value
    val fade = (1f - ((t - 0.75f).coerceAtLeast(0f) / 0.25f)).coerceIn(0f, 1f)

    Canvas(modifier = Modifier.fillMaxSize()) {
        when (effect) {
            ScreenEffect.CONFETTI, ScreenEffect.CELEBRATION, ScreenEffect.LOVE -> {
                particles.forEach { p ->
                    val px = (p.x + p.vx * t) * size.width
                    val py = (p.y + p.vy * t) * size.height
                    drawCircle(color = p.color.copy(alpha = fade), radius = p.radius, center = Offset(px, py))
                }
            }
            ScreenEffect.BALLOONS -> {
                particles.take(24).forEach { p ->
                    val px = (p.x + sin(t * 6.0 + p.radius).toFloat() * 0.04f) * size.width
                    val py = size.height * (1.1f - t * (0.8f + p.vy * 0.6f))
                    drawCircle(color = p.color.copy(alpha = fade * 0.85f), radius = p.radius * 2.2f, center = Offset(px, py))
                }
            }
            ScreenEffect.FIREWORKS -> {
                val center = Offset(size.width * 0.5f, size.height * 0.35f)
                particles.forEachIndexed { idx, p ->
                    val angle = (idx / particles.size.toFloat()) * 2f * PI.toFloat()
                    val dist = t * size.minDimension * 0.55f * p.vy
                    val pos = Offset(center.x + cos(angle) * dist, center.y + sin(angle) * dist + t * t * 140f)
                    drawCircle(color = p.color.copy(alpha = fade), radius = p.radius * 0.8f, center = pos)
                }
            }
            ScreenEffect.LASERS, ScreenEffect.ZAP -> {
                val origin = Offset(size.width * 0.5f, 0f)
                for (i in 0..8) {
                    val sweep = (i / 8f - 0.5f) * size.width * 1.4f + sin(t * 10f + i).toFloat() * 120f
                    drawLine(
                        color = (if (effect == ScreenEffect.ZAP) Color(0xFFFFCA3A) else Color(0xFF00E5FF)).copy(alpha = fade * 0.7f),
                        start = origin,
                        end = Offset(size.width * 0.5f + sweep, size.height),
                        strokeWidth = 4.dp.toPx(),
                        cap = StrokeCap.Round,
                    )
                }
            }
            ScreenEffect.SPOTLIGHT, ScreenEffect.ECHO, ScreenEffect.WIZZ -> {
                val center = Offset(size.width * 0.5f, size.height * 0.45f)
                for (ring in 1..4) {
                    val r = ((t + ring * 0.22f) % 1f) * size.maxDimension * 0.65f
                    drawCircle(
                        color = Color(0xFF8AB4F8).copy(alpha = (1f - r / (size.maxDimension * 0.65f)) * fade * 0.45f),
                        radius = r,
                        center = center,
                    )
                }
            }
        }
    }
}

private data class Particle(
    val x: Float,
    val y: Float,
    val vx: Float,
    val vy: Float,
    val radius: Float,
    val color: Color,
)
