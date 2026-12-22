package app.aitvaras.android.device

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import java.io.File
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Files that come from other apps or go to them, always as a copy in the cache. */
class SharedFiles(private val context: Context) {
    private val incoming = File(context.cacheDir, "incoming")
    private val opened = File(context.cacheDir, "open")
    private val camera = File(context.cacheDir, "camera")

    /** Copies left over from an earlier run. */
    fun clear() {
        for (folder in listOf(incoming, opened)) folder.deleteRecursively()
        // Android may end the app while the camera is in front, and a new run gets the picture.
        val old = System.currentTimeMillis() - CAMERA_MS
        for (folder in camera.listFiles().orEmpty()) if (folder.lastModified() < old) folder.deleteRecursively()
    }

    fun name(uri: Uri): String {
        val shown = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst() && !it.isNull(0)) it.getString(0) else null
        }
        return safeName(shown ?: uri.lastPathSegment)
    }

    /**
     * Runs [use] with a copy of [uri], which is gone afterwards. Phones take
     * HEIC pictures, which agents don't read: they become JPEG.
     */
    suspend fun <Result> withCopy(uri: Uri, name: String, limit: Long = MAX_BYTES, use: suspend (File) -> Result): Result {
        val folder = File(incoming, UUID.randomUUID().toString())
        try {
            val file = withContext(Dispatchers.IO) {
                folder.mkdirs()
                if (context.contentResolver.getType(uri) in HEIC) jpeg(uri, File(folder, name.substringBeforeLast('.') + ".jpg"))
                else copy(uri, File(folder, name), limit)
            }
            return use(file)
        } finally {
            withContext(Dispatchers.IO + kotlinx.coroutines.NonCancellable) { folder.deleteRecursively() }
        }
    }

    private fun copy(uri: Uri, file: File, limit: Long): File {
        val input = context.contentResolver.openInputStream(uri) ?: throw IOException("The other app didn't hand over the file")
        input.use {
            file.outputStream().use { output ->
                val part = ByteArray(1 shl 16)
                var total = 0L
                while (true) {
                    val count = it.read(part)
                    if (count < 0) break
                    total += count
                    // What the other app says about the size may be wrong, so it counts.
                    if (total > limit) throw IOException("It is larger than ${limit / (1024 * 1024)} MB")
                    output.write(part, 0, count)
                }
            }
        }
        return file
    }

    private fun jpeg(uri: Uri, file: File): File {
        val picture = ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            // Agents scale pictures down far below this; a full 200 MP one doesn't fit in memory.
            val longest = maxOf(info.size.width, info.size.height)
            if (longest > MAX_SIDE) decoder.setTargetSampleSize((longest + MAX_SIDE - 1) / MAX_SIDE)
        }
        file.outputStream().use { picture.compress(Bitmap.CompressFormat.JPEG, 90, it) }
        return file
    }

    /** Where the camera app writes the picture. */
    fun forCamera(): Uri {
        val file = File(File(camera, UUID.randomUUID().toString()).apply { mkdirs() }, "Photo.jpg")
        return uri(file)
    }

    /** Shows a copy of the file at [path] in the app the user has for it. False when there is none. */
    suspend fun open(path: String, name: String, type: String): Boolean {
        val copy = withContext(Dispatchers.IO) {
            val folder = File(opened, UUID.randomUUID().toString()).apply { mkdirs() }
            File(path).copyTo(File(folder, safeName(name)))
        }
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri(copy), type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        return try {
            context.startActivity(view)
            true
        } catch (_: ActivityNotFoundException) {
            false
        }
    }

    private fun uri(file: File): Uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)

    companion object {
        /** The core's own limit for a file. */
        const val MAX_BYTES = 100L * 1024 * 1024
        private const val MAX_SIDE = 8192
        private const val CAMERA_MS = 60L * 60 * 1000
        private val HEIC = setOf("image/heic", "image/heif", "image/heic-sequence", "image/heif-sequence", "image/avif")

        /** Another app or device chose the name: only its last part counts, and it can't point elsewhere. */
        fun safeName(name: String?): String {
            val last = name.orEmpty().substringAfterLast('/').substringAfterLast('\\').filterNot { it.isISOControl() }.trim().takeLast(120)
            return if (last.isEmpty() || last.all { it == '.' }) "File" else last
        }
    }
}
