// Author: Jaco Smit & Google Gemini
// Date: 2026-12-28
// Purpose: Security limits, filename sanitisation, and GFM table formatting for Android.

package za.jacosmit.printtomarkdown

object SecurityUtils {
    const val MAX_INPUT_BYTES: Long = 50L * 1024L * 1024L       // 50 MiB
    const val MAX_OUTPUT_BYTES: Int = 20 * 1024 * 1024          // 20 MiB
    const val MAX_PAGES: Int = 500
    const val MAX_ZIP_ENTRY_BYTES: Long = 20L * 1024L * 1024L   // 20 MiB
    const val MAX_TOTAL_UNZIP_BYTES: Long = 100L * 1024L * 1024L // 100 MiB

    private val RESERVED_NAMES = setOf(
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
    )

    fun sanitiseFilename(raw: String): String {
        val replaced = buildString(raw.length) {
            for (ch in raw) {
                if (ch.code < 32 || ch in "<>:\"/\\|?*") append('_') else append(ch)
            }
        }.trim().trimEnd('.', ' ')

        var result = replaced.ifEmpty { "document" }
        if (result.length > 120) {
            result = result.take(120).trimEnd('.', ' ')
        }
        val base = result.substringBefore('.').uppercase()
        if (base in RESERVED_NAMES) {
            result = "_$result"
        }
        return result
    }

    fun escapeYaml(value: String): String =
        value.replace("\\", "\\\\")
            .replace("\"", "\\\"")
            .replace('\r', ' ')
            .replace('\n', ' ')

    fun escapeMdCell(value: String): String =
        value.replace("|", "\\|")
            .replace('\r', ' ')
            .replace('\n', ' ')
            .trim()

    fun renderGfmTable(rows: List<List<String>>): String {
        if (rows.isEmpty()) return ""
        val cols = rows.maxOfOrNull { it.size } ?: 0
        if (cols == 0) return ""
        val sb = StringBuilder()
        rows.forEachIndexed { rIdx, row ->
            sb.append('|')
            for (c in 0 until cols) {
                val cell = row.getOrNull(c)?.let { escapeMdCell(it) } ?: ""
                sb.append(' ').append(cell).append(" |")
            }
            sb.append('\n')
            if (rIdx == 0) {
                sb.append('|')
                repeat(cols) { sb.append(" --- |") }
                sb.append('\n')
            }
        }
        return sb.toString()
    }
}
