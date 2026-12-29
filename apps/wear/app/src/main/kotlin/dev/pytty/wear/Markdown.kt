package dev.pytty.wear

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle

private val INLINE = Regex("""\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)]\([^)]*\)|(?<![\w*])\*([^*\s][^*]*)\*""")
private val HEADING = Regex("""^#{1,6}\s+""")
private val BULLET = Regex("""^(\s*)[-*]\s+""")
private val TABLE_RULE = Regex("""^\s*\|?[\s:|-]+\|[\s:|-]*$""")

/** Markdown as a small round screen can show it: no tables and no boxes, only text with marks. */
fun markdown(text: String): AnnotatedString = buildAnnotatedString {
    var code = false
    var first = true
    for (line in text.trim().lines()) {
        if (line.trimStart().startsWith("```")) {
            code = !code
            continue
        }
        if (!code && TABLE_RULE.matches(line)) continue
        if (!first) append('\n')
        first = false
        when {
            code -> withStyle(CODE) { append(line) }
            HEADING.containsMatchIn(line) ->
                withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { inline(line.replace(HEADING, "")) }
            line.trimStart().startsWith("|") ->
                inline(line.trim().trim('|').split("|").joinToString(" · ") { it.trim() })
            else -> inline(line.replace(BULLET, "$1• "))
        }
    }
}

private val CODE = SpanStyle(fontFamily = FontFamily.Monospace, color = Color(0xFFB8D4F0))

private fun AnnotatedString.Builder.inline(line: String) {
    var at = 0
    for (found in INLINE.findAll(line)) {
        append(line.substring(at, found.range.first))
        val (bold, code, link, italic) = found.destructured
        when {
            bold.isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(bold) }
            code.isNotEmpty() -> withStyle(CODE) { append(code) }
            link.isNotEmpty() -> withStyle(SpanStyle(color = Color(0xFF8AB4F8))) { append(link) }
            else -> append(italic)
        }
        at = found.range.last + 1
    }
    append(line.substring(at))
}

/** The parts of a text between its empty lines; code stays in one part. */
fun blocks(text: String): List<String> {
    val all = mutableListOf(StringBuilder())
    var code = false
    for (line in text.trim().lines()) {
        if (line.trimStart().startsWith("```")) code = !code
        if (line.isBlank() && !code) all += StringBuilder() else all.last().appendLine(line)
    }
    return all.map { it.toString().trimEnd() }.filter(String::isNotEmpty)
}

/** The words to say: code is not for the ear. */
fun plain(text: String): String =
    markdown(text.replace(Regex("""```.*?(```|$)""", RegexOption.DOT_MATCHES_ALL), "")).text
