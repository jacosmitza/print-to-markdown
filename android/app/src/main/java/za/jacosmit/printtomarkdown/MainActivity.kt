// Author: Jaco Smit & Google Gemini
// Date: 2026-12-28
// Purpose: Main Android Activity — supports Share Sheet, Open With, Document Picker,
//          encrypted PDF password prompt, Downloads / remembered custom folder save,
//          clear status/error log, and local-only privacy/disclaimer footer.

package za.jacosmit.printtomarkdown

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.text.InputType
import android.view.Gravity
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.documentfile.provider.DocumentFile
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : AppCompatActivity() {
    private val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private lateinit var logger: AppLogger
    private lateinit var statusView: TextView
    private lateinit var folderLabel: TextView
    private val statusLines = ArrayDeque<String>()

    private val prefs by lazy { getSharedPreferences("print_to_md_prefs", Context.MODE_PRIVATE) }

    private val pickFileLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) handleIncomingUri(uri, password = null)
    }

    private val pickFolderLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { treeUri ->
        if (treeUri != null) {
            contentResolver.takePersistableUriPermission(
                treeUri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            )
            prefs.edit().putString("custom_folder_uri", treeUri.toString()).apply()
            updateFolderLabel()
            appendStatus("Remembered custom output folder.")
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        logger = AppLogger(this)
        DocumentConverter.initPdfBox(this)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(40, 48, 40, 32)
        }

        root.addView(TextView(this).apply {
            text = "Print to Markdown"
            textSize = 22f
            setTypeface(typeface, android.graphics.Typeface.BOLD)
        })

        root.addView(TextView(this).apply {
            text = "Convert PDF, Word (.docx), Excel (.xlsx), PowerPoint (.pptx), Email (.eml), and images (offline OCR) locally on your phone."
            textSize = 13f
            setPadding(0, 8, 0, 20)
        })

        root.addView(Button(this).apply {
            text = "Pick File to Convert"
            setOnClickListener {
                pickFileLauncher.launch(arrayOf("*/*"))
            }
        })

        val folderRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, 12, 0, 4)
        }
        folderRow.addView(Button(this).apply {
            text = "Remember Custom Folder"
            setOnClickListener { pickFolderLauncher.launch(null) }
        })
        folderRow.addView(Button(this).apply {
            text = "Use Downloads"
            setOnClickListener {
                prefs.edit().remove("custom_folder_uri").apply()
                updateFolderLabel()
                appendStatus("Output reset to Downloads/PrintToMarkdown.")
            }
        })
        root.addView(folderRow)

        folderLabel = TextView(this).apply {
            textSize = 12f
            setPadding(0, 4, 0, 16)
        }
        root.addView(folderLabel)
        updateFolderLabel()

        root.addView(TextView(this).apply {
            text = "Status & Errors"
            setTypeface(typeface, android.graphics.Typeface.BOLD)
            setPadding(0, 8, 0, 6)
        })

        statusView = TextView(this).apply {
            textSize = 12f
            text = "Ready — pick a file or share one to Print to Markdown."
        }
        val scroll = ScrollView(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
            addView(statusView)
        }
        root.addView(scroll)

        val donateLink = android.text.SpannableString("Local-only processing · No internet permission · Assisted with Google Gemini · Donate")
        val donateStart = donateLink.indexOf("Donate")
        donateLink.setSpan(
            android.text.style.URLSpan("https://ko-fi.com/mrdiealotza"),
            donateStart,
            donateLink.length,
            android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
        )
        root.addView(TextView(this).apply {
            text = donateLink
            movementMethod = android.text.method.LinkMovementMethod.getInstance()
            textSize = 10f
            gravity = Gravity.CENTER
            setPadding(0, 16, 0, 0)
        })

        setContentView(root)
        handleShareIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShareIntent(intent)
    }

    override fun onDestroy() {
        uiScope.cancel()
        super.onDestroy()
    }

    private fun handleShareIntent(intent: Intent?) {
        if (intent == null) return
        val uris = mutableListOf<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                val streamUri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (streamUri != null) {
                    uris.add(streamUri)
                } else {
                    intent.clipData?.let { clip ->
                        for (i in 0 until clip.itemCount) {
                            clip.getItemAt(i)?.uri?.let { uris.add(it) }
                        }
                    }
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val list = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (!list.isNullOrEmpty()) {
                    uris.addAll(list)
                } else {
                    intent.clipData?.let { clip ->
                        for (i in 0 until clip.itemCount) {
                            clip.getItemAt(i)?.uri?.let { uris.add(it) }
                        }
                    }
                }
            }
            Intent.ACTION_VIEW -> intent.data?.let { uris.add(it) }
        }
        uris.forEach { uri -> handleIncomingUri(uri, password = null) }
    }

    private fun handleIncomingUri(uri: Uri, password: String?) {
        val displayName = queryDisplayName(uri) ?: "document"
        appendStatus("Converting $displayName...")
        uiScope.launch {
            val outcome = withContext(Dispatchers.IO) {
                DocumentConverter.convert(this@MainActivity, uri, displayName, password)
            }
            when (outcome) {
                is ConversionOutcome.Success -> {
                    val originalStem = displayName.substringBeforeLast('.', displayName)
                    val safeName = "${SecurityUtils.sanitiseFilename(originalStem)}.md"
                    val savedDesc = withContext(Dispatchers.IO) {
                        saveMarkdown(safeName, outcome.markdown)
                    }
                    val warn = if (outcome.scannedWarning) " (no readable text / scanned)" else ""
                    val msg = "Saved $safeName (${outcome.pages} page(s), ${outcome.elapsedMs} ms)$warn -> $savedDesc"
                    logger.log("INFO", "convert", msg)
                    appendStatus(msg)
                }
                is ConversionOutcome.PasswordRequired -> {
                    showPasswordDialog(uri, displayName, outcome.invalidRetry)
                }
                is ConversionOutcome.Failure -> {
                    val msg = "Error ($displayName): ${outcome.reason}"
                    logger.log("ERROR", "convert", msg)
                    appendStatus(msg)
                }
            }
        }
    }

    private fun showPasswordDialog(uri: Uri, displayName: String, invalidRetry: Boolean) {
        val input = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            hint = "PDF password"
        }
        val title = if (invalidRetry) "Incorrect Password — Try Again" else "Password-Protected PDF"
        AlertDialog.Builder(this)
            .setTitle(title)
            .setMessage("Enter password for $displayName:")
            .setView(input)
            .setPositiveButton("Unlock & Convert") { _, _ ->
                handleIncomingUri(uri, input.text.toString())
            }
            .setNegativeButton("Cancel") { _, _ ->
                appendStatus("Password prompt cancelled for $displayName.")
            }
            .show()
    }

    private fun saveMarkdown(fileName: String, content: String): String {
        val customUriStr = prefs.getString("custom_folder_uri", null)
        if (!customUriStr.isNullOrBlank()) {
            val tree = DocumentFile.fromTreeUri(this, Uri.parse(customUriStr))
            if (tree != null && tree.canWrite()) {
                val created = tree.createFile("text/markdown", fileName)
                if (created != null) {
                    contentResolver.openOutputStream(created.uri)?.use { out ->
                        out.write(content.toByteArray(Charsets.UTF_8))
                    }
                    return "Custom folder/$fileName"
                }
            }
        }

        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, fileName)
            put(MediaStore.Downloads.MIME_TYPE, "text/markdown")
            put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/PrintToMarkdown")
        }
        val target = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
            ?: throw IllegalStateException("Could not create file in Downloads.")
        contentResolver.openOutputStream(target)?.use { out ->
            out.write(content.toByteArray(Charsets.UTF_8))
        } ?: throw IllegalStateException("Could not write to Downloads file.")
        return "Downloads/PrintToMarkdown/$fileName"
    }

    private fun queryDisplayName(uri: Uri): String? =
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }

    private fun updateFolderLabel() {
        val custom = prefs.getString("custom_folder_uri", null)
        folderLabel.text = if (custom.isNullOrBlank()) {
            "Saving to: Downloads/PrintToMarkdown"
        } else {
            "Saving to: Remembered custom folder"
        }
    }

    private fun appendStatus(line: String) {
        statusLines.addFirst(line)
        while (statusLines.size > 25) statusLines.removeLast()
        statusView.text = statusLines.joinToString("\n\n")
    }
}
