// Author: Jaco Smit & Google Gemini
// Date: 2026-12-28
// Purpose: Local-first daily log writer with automatic 2-day retention pruning.
//          Never logs document contents or PDF passwords.

package za.jacosmit.printtomarkdown

import android.content.Context
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

class AppLogger(context: Context) {
    private val logDir = File(context.filesDir, "logs").apply { mkdirs() }
    private val dateFmt = DateTimeFormatter.ISO_LOCAL_DATE

    init {
        pruneOldLogs(retentionDays = 2)
    }

    fun log(level: String, stage: String, message: String) {
        val today = LocalDate.now(ZoneOffset.UTC).format(dateFmt)
        val file = File(logDir, "print-to-markdown-$today.log")
        val clean = message.replace('\r', ' ').replace('\n', ' ')
        val line = "${Instant.now()} [$level] [$stage] $clean\n"
        runCatching { file.appendText(line, Charsets.UTF_8) }
    }

    private fun pruneOldLogs(retentionDays: Long) {
        val cutoff = LocalDate.now(ZoneOffset.UTC).minusDays(retentionDays)
        logDir.listFiles()?.forEach { f ->
            val name = f.name
            if (name.startsWith("print-to-markdown-") && name.endsWith(".log")) {
                val datePart = name.removePrefix("print-to-markdown-").removeSuffix(".log")
                val parsed = runCatching { LocalDate.parse(datePart, dateFmt) }.getOrNull()
                if (parsed != null && parsed.isBefore(cutoff)) {
                    runCatching { f.delete() }
                }
            }
        }
    }
}
