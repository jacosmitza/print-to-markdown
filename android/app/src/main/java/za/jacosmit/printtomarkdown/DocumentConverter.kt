// Author: Jaco Smit & Google Gemini
// Date: 2026-12-28
// Purpose: Local-first Android document converters for PDF (with password decryption),
//          DOCX, XLSX/XLSM, PPTX, EML, and common images (offline ML Kit OCR).

package za.jacosmit.printtomarkdown

import android.content.Context
import android.net.Uri
import android.util.Xml
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.latin.TextRecognizerOptions
import com.tom_roush.pdfbox.android.PDFBoxResourceLoader
import com.tom_roush.pdfbox.pdmodel.PDDocument
import com.tom_roush.pdfbox.pdmodel.encryption.InvalidPasswordException
import com.tom_roush.pdfbox.text.PDFTextStripper
import kotlinx.coroutines.suspendCancellableCoroutine
import org.xmlpull.v1.XmlPullParser
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.StringReader
import java.time.Instant
import java.util.zip.ZipInputStream
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

sealed class ConversionOutcome {
    data class Success(
        val title: String,
        val markdown: String,
        val pages: Int,
        val elapsedMs: Long,
        val scannedWarning: Boolean = false
    ) : ConversionOutcome()

    data class PasswordRequired(val invalidRetry: Boolean) : ConversionOutcome()
    data class Failure(val reason: String) : ConversionOutcome()
}

object DocumentConverter {
    private val IMAGE_EXTS = setOf("png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff")

    fun initPdfBox(context: Context) {
        PDFBoxResourceLoader.init(context.applicationContext)
    }

    suspend fun convert(
        context: Context,
        uri: Uri,
        displayName: String,
        pdfPassword: String? = null
    ): ConversionOutcome {
        val start = System.currentTimeMillis()
        val ext = displayName.substringAfterLast('.', "").lowercase()
        val stem = displayName.substringBeforeLast('.', displayName)

        return try {
            val extracted = when (ext) {
                "pdf" -> {
                    val bytes = readBytesBounded(context, uri)
                    extractPdf(bytes, pdfPassword)
                }
                "docx" -> {
                    val bytes = readBytesBounded(context, uri)
                    extractDocx(bytes, stem)
                }
                "xlsx", "xlsm" -> {
                    val bytes = readBytesBounded(context, uri)
                    extractXlsx(bytes, stem)
                }
                "pptx" -> {
                    val bytes = readBytesBounded(context, uri)
                    extractPptx(bytes, stem)
                }
                "eml" -> {
                    val bytes = readBytesBounded(context, uri)
                    extractEml(bytes, stem)
                }
                in IMAGE_EXTS -> extractImageOcr(context, uri, stem)
                else -> return ConversionOutcome.Failure(
                    "Unsupported file format: .$ext (use PDF, DOCX, XLSX, PPTX, EML, or images)."
                )
            }

            if (extracted.pages > SecurityUtils.MAX_PAGES) {
                return ConversionOutcome.Failure(
                    "Document exceeds maximum ${SecurityUtils.MAX_PAGES} page/slide/sheet limit."
                )
            }

            val fm = buildString {
                append("---\n")
                append("title: \"${SecurityUtils.escapeYaml(extracted.title)}\"\n")
                append("source: \"${SecurityUtils.escapeYaml(displayName)}\"\n")
                append("format: \"${extracted.formatLabel}\"\n")
                append("generated_utc: \"${Instant.now()}\"\n")
                append("pages: ${extracted.pages}\n")
                append("---\n\n")
                append(extracted.body.trim())
                append('\n')
            }

            val utf8Size = fm.toByteArray(Charsets.UTF_8).size
            if (utf8Size > SecurityUtils.MAX_OUTPUT_BYTES) {
                return ConversionOutcome.Failure(
                    "Converted Markdown exceeds maximum 20 MiB limit."
                )
            }

            ConversionOutcome.Success(
                title = extracted.title,
                markdown = fm,
                pages = extracted.pages,
                elapsedMs = System.currentTimeMillis() - start,
                scannedWarning = extracted.scannedWarning
            )
        } catch (_: InvalidPasswordException) {
            ConversionOutcome.PasswordRequired(invalidRetry = pdfPassword != null)
        } catch (e: Exception) {
            ConversionOutcome.Failure(e.message ?: "Failed to convert $displayName")
        }
    }

    private data class RawDoc(
        val title: String,
        val formatLabel: String,
        val body: String,
        val pages: Int,
        val scannedWarning: Boolean = false
    )

    private fun readBytesBounded(context: Context, uri: Uri): ByteArray {
        val input = context.contentResolver.openInputStream(uri)
            ?: throw IllegalStateException("Could not open selected file.")
        input.use { stream ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(16 * 1024)
            var total = 0L
            while (true) {
                val read = stream.read(buf)
                if (read <= 0) break
                total += read
                if (total > SecurityUtils.MAX_INPUT_BYTES) {
                    throw IllegalArgumentException("File exceeds maximum 50 MiB limit.")
                }
                out.write(buf, 0, read)
            }
            return out.toByteArray()
        }
    }

    private fun readZipEntriesBounded(bytes: ByteArray, wanted: (String) -> Boolean): Map<String, String> {
        val result = linkedMapOf<String, String>()
        var cumulative = 0L
        ZipInputStream(ByteArrayInputStream(bytes)).use { zis ->
            val buf = ByteArray(8 * 1024)
            while (true) {
                val entry = zis.nextEntry ?: break
                val name = entry.name
                if (!entry.isDirectory && wanted(name)) {
                    val out = ByteArrayOutputStream()
                    var entryTotal = 0L
                    while (true) {
                        val read = zis.read(buf)
                        if (read <= 0) break
                        entryTotal += read
                        cumulative += read
                        if (entryTotal > SecurityUtils.MAX_ZIP_ENTRY_BYTES ||
                            cumulative > SecurityUtils.MAX_TOTAL_UNZIP_BYTES
                        ) {
                            throw IllegalArgumentException("ZIP entry exceeds safe decompression limit.")
                        }
                        out.write(buf, 0, read)
                    }
                    result[name] = out.toString(Charsets.UTF_8.name())
                }
                zis.closeEntry()
            }
        }
        return result
    }

    private fun extractPdf(bytes: ByteArray, password: String?): RawDoc {
        val doc = if (password != null) {
            PDDocument.load(ByteArrayInputStream(bytes), password)
        } else {
            PDDocument.load(ByteArrayInputStream(bytes))
        }
        doc.use { pd ->
            val pages = pd.numberOfPages.coerceAtLeast(1)
            if (pages > SecurityUtils.MAX_PAGES) {
                throw IllegalArgumentException("PDF exceeds maximum ${SecurityUtils.MAX_PAGES} pages.")
            }
            val stripper = PDFTextStripper()
            val text = stripper.getText(pd).trim()
            val scanned = text.isEmpty()
            val body = if (scanned) {
                "> _Note: This PDF appears to contain scanned/image-only content or no extractable text._"
            } else {
                text
            }
            val title = pd.documentInformation?.title?.takeIf { it.isNotBlank() } ?: "PDF Document"
            return RawDoc(title, "PDF", body, pages, scannedWarning = scanned)
        }
    }

    private fun extractDocx(bytes: ByteArray, stem: String): RawDoc {
        val entries = readZipEntriesBounded(bytes) { it == "word/document.xml" }
        val xml = entries["word/document.xml"]
            ?: throw IllegalArgumentException("Invalid DOCX: missing word/document.xml.")
        val parser = Xml.newPullParser()
        parser.setInput(StringReader(xml))

        val out = StringBuilder()
        var inPara = false
        var inText = false
        var headingLevel: Int? = null
        var isList = false
        val paraBuf = StringBuilder()
        var title: String? = null

        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name.substringAfter(':')) {
                    "p" -> {
                        inPara = true
                        paraBuf.clear()
                        headingLevel = null
                        isList = false
                    }
                    "t" -> if (inPara) inText = true
                    "pStyle" -> if (inPara) {
                        val style = parser.getAttributeValue(null, "w:val")
                            ?: parser.getAttributeValue(null, "val")
                            ?: ""
                        val lower = style.lowercase()
                        headingLevel = when {
                            lower == "title" -> 1
                            lower == "subtitle" -> 2
                            lower.startsWith("heading") -> lower.removePrefix("heading").trim().toIntOrNull()?.coerceIn(1, 6)
                            else -> null
                        }
                    }
                    "numPr", "ilvl" -> if (inPara) isList = true
                    "br" -> if (inPara) paraBuf.append('\n')
                    "tab" -> if (inPara) paraBuf.append('\t')
                }
                XmlPullParser.TEXT -> if (inText) paraBuf.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name.substringAfter(':')) {
                    "t" -> inText = false
                    "p" -> if (inPara) {
                        inPara = false
                        val text = paraBuf.toString().trim()
                        if (text.isNotEmpty()) {
                            when {
                                headingLevel != null -> {
                                    if (title == null && headingLevel == 1) title = text
                                    out.append("#".repeat(headingLevel!!)).append(' ').append(text).append("\n\n")
                                }
                                isList -> out.append("- ").append(text).append('\n')
                                else -> out.append(text).append("\n\n")
                            }
                        }
                    }
                }
            }
            event = parser.next()
        }
        return RawDoc(title ?: stem, "Word (.docx)", out.toString(), 1)
    }

    private fun extractXlsx(bytes: ByteArray, stem: String): RawDoc {
        val entries = readZipEntriesBounded(bytes) {
            it == "xl/sharedStrings.xml" || (it.startsWith("xl/worksheets/sheet") && it.endsWith(".xml"))
        }
        val shared = entries["xl/sharedStrings.xml"]?.let { parseSharedStrings(it) } ?: emptyList()
        val sheets = entries.keys
            .filter { it.startsWith("xl/worksheets/sheet") }
            .sortedBy { it.removePrefix("xl/worksheets/sheet").removeSuffix(".xml").toIntOrNull() ?: Int.MAX_VALUE }

        if (sheets.size > SecurityUtils.MAX_PAGES) {
            throw IllegalArgumentException("Workbook exceeds maximum ${SecurityUtils.MAX_PAGES} sheets.")
        }

        val sections = sheets.mapIndexed { idx, path ->
            val rows = parseWorksheetRows(entries[path] ?: "", shared)
            val md = if (rows.isEmpty()) "_Empty worksheet._" else SecurityUtils.renderGfmTable(rows)
            "## Sheet ${idx + 1}\n\n$md"
        }
        return RawDoc(stem, "Excel (.xlsx)", sections.joinToString("\n\n---\n\n"), sheets.size.coerceAtLeast(1))
    }

    private fun parseSharedStrings(xml: String): List<String> {
        val parser = Xml.newPullParser()
        parser.setInput(StringReader(xml))
        val list = mutableListOf<String>()
        var inSi = false
        var inT = false
        val buf = StringBuilder()
        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name.substringAfter(':')) {
                    "si" -> { inSi = true; buf.clear() }
                    "t" -> if (inSi) inT = true
                }
                XmlPullParser.TEXT -> if (inT) buf.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name.substringAfter(':')) {
                    "t" -> inT = false
                    "si" -> { inSi = false; list.add(buf.toString()) }
                }
            }
            event = parser.next()
        }
        return list
    }

    private fun parseWorksheetRows(xml: String, shared: List<String>): List<List<String>> {
        val parser = Xml.newPullParser()
        parser.setInput(StringReader(xml))
        val rows = mutableListOf<List<String>>()
        var currentRow = mutableListOf<String>()
        var cellType = ""
        var inVal = false
        val valBuf = StringBuilder()
        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name.substringAfter(':')) {
                    "row" -> currentRow = mutableListOf()
                    "c" -> cellType = parser.getAttributeValue(null, "t") ?: ""
                    "v", "t" -> { inVal = true; valBuf.clear() }
                }
                XmlPullParser.TEXT -> if (inVal) valBuf.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name.substringAfter(':')) {
                    "v", "t" -> if (inVal) {
                        inVal = false
                        val raw = valBuf.toString()
                        val resolved = if (cellType == "s") {
                            raw.toIntOrNull()?.let { shared.getOrNull(it) } ?: ""
                        } else {
                            raw
                        }
                        if (currentRow.size < 100) currentRow.add(resolved)
                    }
                    "row" -> if (currentRow.any { it.isNotBlank() } && rows.size < 5000) {
                        rows.add(currentRow)
                    }
                }
            }
            event = parser.next()
        }
        return rows
    }

    private fun extractPptx(bytes: ByteArray, stem: String): RawDoc {
        val entries = readZipEntriesBounded(bytes) {
            it.startsWith("ppt/slides/slide") && it.endsWith(".xml")
        }
        val slides = entries.keys.sortedBy {
            it.removePrefix("ppt/slides/slide").removeSuffix(".xml").toIntOrNull() ?: Int.MAX_VALUE
        }
        if (slides.size > SecurityUtils.MAX_PAGES) {
            throw IllegalArgumentException("Presentation exceeds maximum ${SecurityUtils.MAX_PAGES} slides.")
        }
        val blocks = slides.mapIndexed { idx, path ->
            val lines = parsePptxSlideLines(entries[path] ?: "")
            if (lines.isEmpty()) {
                "## Slide ${idx + 1}\n\n_No readable text._"
            } else {
                val heading = lines.first()
                val bullets = lines.drop(1).joinToString("\n") { "- $it" }
                if (bullets.isBlank()) "## Slide ${idx + 1}: $heading" else "## Slide ${idx + 1}: $heading\n\n$bullets"
            }
        }
        return RawDoc(stem, "PowerPoint (.pptx)", blocks.joinToString("\n\n---\n\n"), slides.size.coerceAtLeast(1))
    }

    private fun parsePptxSlideLines(xml: String): List<String> {
        val parser = Xml.newPullParser()
        parser.setInput(StringReader(xml))
        val lines = mutableListOf<String>()
        var inP = false
        var inT = false
        val buf = StringBuilder()
        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name.substringAfter(':')) {
                    "p" -> { inP = true; buf.clear() }
                    "t" -> if (inP) inT = true
                }
                XmlPullParser.TEXT -> if (inT) buf.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name.substringAfter(':')) {
                    "t" -> inT = false
                    "p" -> if (inP) {
                        inP = false
                        val text = buf.toString().trim()
                        if (text.isNotEmpty()) lines.add(text)
                    }
                }
            }
            event = parser.next()
        }
        return lines
    }

    private fun extractEml(bytes: ByteArray, stem: String): RawDoc {
        val raw = bytes.toString(Charsets.UTF_8).replace("\r\n", "\n")
        val splitIdx = raw.indexOf("\n\n")
        val headerBlock = if (splitIdx >= 0) raw.substring(0, splitIdx) else raw
        val bodyBlock = if (splitIdx >= 0) raw.substring(splitIdx + 2) else ""

        val headers = linkedMapOf<String, String>()
        var lastKey = ""
        for (line in headerBlock.lines()) {
            if ((line.startsWith(' ') || line.startsWith('\t')) && lastKey.isNotEmpty()) {
                headers[lastKey] = "${headers[lastKey]} ${line.trim()}"
            } else {
                val colon = line.indexOf(':')
                if (colon > 0) {
                    lastKey = line.substring(0, colon).trim().lowercase()
                    headers[lastKey] = line.substring(colon + 1).trim()
                }
            }
        }

        val subject = headers["subject"] ?: stem
        val md = buildString {
            append("# ").append(subject).append("\n\n")
            headers["from"]?.let { append("- **From:** ").append(it).append('\n') }
            headers["to"]?.let { append("- **To:** ").append(it).append('\n') }
            headers["cc"]?.let { append("- **Cc:** ").append(it).append('\n') }
            headers["date"]?.let { append("- **Date:** ").append(it).append('\n') }
            append('\n')
            val cleanBody = bodyBlock
                .replace(Regex("<(script|style)[^>]*>.*?</(script|style)>", setOf(RegexOption.DOT_MATCHES_ALL, RegexOption.IGNORE_CASE)), "")
                .replace(Regex("<[^>]+>"), " ")
                .trim()
            append(cleanBody.ifEmpty { "_No readable message body found._" })
        }
        return RawDoc(subject, "Email (.eml)", md, 1)
    }

    private suspend fun extractImageOcr(context: Context, uri: Uri, stem: String): RawDoc {
        val image = InputImage.fromFilePath(context, uri)
        val recognizer = TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS)
        val result = suspendCancellableCoroutine { cont ->
            recognizer.process(image)
                .addOnSuccessListener { cont.resume(it) }
                .addOnFailureListener { cont.resumeWithException(it) }
        }
        recognizer.close()
        val text = result.text.trim()
        val scanned = text.isEmpty()
        val body = if (scanned) {
            "> _Note: OCR completed, but no readable text was detected in this image._"
        } else {
            text
        }
        return RawDoc(stem, "Image (OCR)", body, 1, scannedWarning = scanned)
    }
}
