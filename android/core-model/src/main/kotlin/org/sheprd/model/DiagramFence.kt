package org.sheprd.model

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put

/**
 * An agent's ```` ```mermaid ```` or Graphviz DOT fence, drawn as the desktop
 * draws it: the Rust library's `diagram` call (`crates/sheprd-fleet-ffi`)
 * answers an SVG made by the same Moonframe crate. One that does not parse,
 * is still streaming, or is past the caps stays code.
 */
object DiagramFence {
    /** Bytes of a fence drawn, as on the desktop; a longer one stays code. */
    const val MAX_SOURCE: Int = 16 * 1024

    private val languages = setOf("mermaid", "dot", "graphviz", "gv")

    fun isDiagram(language: String?): Boolean = language != null && language.lowercase() in languages

    /** Whether [block] is asked to draw: one still streaming stays code until its fence closes. */
    fun draws(block: MarkdownBlock.Code): Boolean =
        block.closed && isDiagram(block.language) && block.text.isNotBlank() &&
            block.text.toByteArray(Charsets.UTF_8).size <= MAX_SOURCE

    /** The library call for [block], in the [dark] or light palette. */
    fun request(block: MarkdownBlock.Code, dark: Boolean): String = buildJsonObject {
        put("call", "diagram")
        put("language", block.language.orEmpty())
        put("source", block.text)
        put("dark", dark)
    }.toString()

    /** An SVG drawn at [width] by [height] diagram pixels. */
    data class Drawn(val svg: String, val width: Float, val height: Float)

    /** The drawing in the library's [answer], or null when it refused (the fence stays code). */
    fun drawn(answer: String): Drawn? = runCatching {
        val ok = SheprdJson.parseToJsonElement(answer).jsonObject["ok"] as? JsonObject ?: return null
        val svg = (ok["svg"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
        val width = (ok["width"] as? JsonPrimitive)?.doubleOrNull?.toFloat() ?: return null
        val height = (ok["height"] as? JsonPrimitive)?.doubleOrNull?.toFloat() ?: return null
        Drawn(svg, width, height).takeIf { svg.startsWith("<svg") && width > 0f && height > 0f }
    }.getOrNull()

    /**
     * [drawn] as a page with no scripts or network that scales the picture
     * to the view's width, so a WebView shows it the way an image would.
     */
    fun page(drawn: Drawn): String =
        "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">" +
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">" +
            "<style>html,body{margin:0;padding:0;background:transparent}svg{display:block;width:100%;height:auto}</style>" +
            "</head><body>${drawn.svg}</body></html>"
}
