// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Article
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.FolderZip
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.PictureAsPdf
import androidx.compose.material.icons.filled.Slideshow
import androidx.compose.material.icons.filled.TableChart
import androidx.compose.material.icons.filled.VideoFile
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.util.Locale

/**
 * What a chat bubble or a composer chip shows for one attached file.
 *
 * Deliberately NOT [FileBlock]: that one is a transport record (a `content://`
 * URI the core streams from) and it only exists before the send. After the send
 * the row carries the core's own record — name, MIME and byte count — which is
 * what survives a replayed transcript, so the display type is built from that.
 */
data class AttachedFile(
    val name: String,
    val mime: String,
    /** -1 when the provider would not report a size (the label then omits it). */
    val bytes: Long,
    /**
     * SERVER-side path, for a file the server shared ([ItemKind.FILE]); empty for
     * a file this device attached. It is the fetch key: `ConnectionManager.fetchFile`
     * sends it back and the core streams the bytes.
     */
    val path: String = "",
    /** Content digest, when the server reported one. Makes a re-fetch free. */
    val sha256: String = "",
)

/**
 * One server-shared file's download: idle (absent from the map) → downloading →
 * saved, or failed with the server's own message. Keyed by the SERVER path, which
 * is what the core reports on.
 */
data class FileDownload(
    /** downloading | saved | failed */
    val state: String,
    val received: Long,
    val total: Long,
    /** Where it landed locally (saved only). */
    val localPath: String,
    val message: String,
)

/** A send-time pick, as the card the composer and the bubble both draw. */
fun FileBlock.toAttachedFile(): AttachedFile = AttachedFile(name, mimeType, bytes)

/**
 * The largest server-shared image this app fetches on its own, without a tap.
 *
 * A picture in a reply is part of the reply, so it should be there when the
 * reply lands. A 40 MB photograph is not: it would arrive before the user asked
 * for anything, on a metered connection, to fill a preview box. Above this the
 * row stays an ordinary download card and the bytes move on tap.
 */
const val INLINE_IMAGE_MAX_BYTES: Long = 8L * 1024 * 1024

/** The raster types both toolkits decode without extra machinery. */
private val INLINE_IMAGE_MIMES = setOf(
    "image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp", "image/bmp",
    "image/heic", "image/heif", "image/avif",
)

private val INLINE_IMAGE_EXTS = setOf(
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "avif",
)

/**
 * Whether a server-shared file should paint INLINE in the transcript instead of
 * arriving as a download chip.
 *
 * Deliberately a raster allowlist rather than every `image/…` type: SVG has no
 * decoder on this platform (and the desktop's would need QtSvg linked), so
 * accepting it would render an empty box — which reads as a bug, not as a file. `bytes <= 0`
 * means the server did not report a size, which is not a reason to hide an image;
 * only a size we KNOW is too large is.
 *
 * The same rule lives in `clients/desktop/ui/ImageCard.qml` (`inlineImage`),
 * because the two clients share no code and both must agree about what "an image"
 * means. Change one, change the other (docs/PARITY.md `ui.fileInlineImage`).
 */
fun isInlineImage(mime: String, name: String, bytes: Long): Boolean {
    if (bytes > INLINE_IMAGE_MAX_BYTES) return false
    val m = mime.lowercase(Locale.US).substringBefore(';').trim()
    if (m in INLINE_IMAGE_MIMES) return true
    // Any other `image/…` we did not list: try it rather than hiding a picture
    // behind a download chip. The two exceptions are the ones no decoder here can
    // read — SVG (no raster loader) and TIFF (device-dependent).
    if (m.startsWith("image/") && m != "image/svg+xml" && m != "image/tiff") return true
    // No MIME at all, or the generic one a relay falls back to: the SUFFIX is the
    // only evidence left, and dropping the preview on "application/octet-stream"
    // is exactly how a picture became a chip with no explanation.
    if (m.isEmpty() || m == "application/octet-stream" || m == "binary/octet-stream") {
        return name.substringAfterLast('.', "").lowercase(Locale.US) in INLINE_IMAGE_EXTS
    }
    return false
}

/** The icon for a file, chosen by MIME and falling back to the name's suffix. */
fun attachmentIcon(mime: String, name: String): ImageVector {
    val m = mime.lowercase(Locale.US)
    val ext = name.substringAfterLast('.', "").lowercase(Locale.US)
    return when {
        m == "application/pdf" || ext == "pdf" -> Icons.Filled.PictureAsPdf
        m.contains("wordprocessingml") || m == "application/msword" ||
            m.contains("opendocument.text") || ext in setOf("doc", "docx", "odt", "rtf", "pages") ->
            Icons.Filled.Description
        m.contains("spreadsheetml") || m == "application/vnd.ms-excel" ||
            m.contains("opendocument.spreadsheet") || m == "text/csv" ||
            ext in setOf("xls", "xlsx", "ods", "csv", "numbers") -> Icons.Filled.TableChart
        m.contains("presentationml") || m == "application/vnd.ms-powerpoint" ||
            m.contains("opendocument.presentation") || ext in setOf("ppt", "pptx", "odp", "key") ->
            Icons.Filled.Slideshow
        m.startsWith("image/") -> Icons.Filled.Image
        m.startsWith("audio/") -> Icons.Filled.AudioFile
        m.startsWith("video/") -> Icons.Filled.VideoFile
        m.contains("zip") || m.contains("gzip") || m.contains("tar") || m.contains("7z") ||
            ext in setOf("zip", "gz", "tar", "7z", "rar", "bz2", "xz") -> Icons.Filled.FolderZip
        m.contains("json") || m.contains("javascript") || m.contains("xml") || m.contains("html") ||
            ext in setOf("json", "js", "ts", "xml", "html", "css", "py", "rs", "kt", "sh", "yaml", "yml") ->
            Icons.Filled.Code
        m.startsWith("text/") || ext in setOf("txt", "md", "log") -> Icons.AutoMirrored.Filled.Article
        else -> Icons.AutoMirrored.Filled.InsertDriveFile
    }
}

/** `PDF`, `Word`, `Excel`, `Text`… — the kind, for the second line of a chip. */
fun attachmentKind(mime: String, name: String): String = when (attachmentIcon(mime, name)) {
    Icons.Filled.PictureAsPdf -> "PDF"
    Icons.Filled.Description -> "Document"
    Icons.Filled.TableChart -> "Spreadsheet"
    Icons.Filled.Slideshow -> "Presentation"
    Icons.Filled.Image -> "Image"
    Icons.Filled.AudioFile -> "Audio"
    Icons.Filled.VideoFile -> "Video"
    Icons.Filled.FolderZip -> "Archive"
    Icons.Filled.Code -> "Code"
    Icons.AutoMirrored.Filled.Article -> "Text"
    else -> "File"
}

/**
 * 812 B / 108 KB / 25.3 MB / 1.2 GB.
 *
 * One decimal only where it carries information (10 KB, not 10.0 KB), because a
 * chip is small and the number is a hint, not a measurement. `-1` means the
 * provider would not say, and renders as nothing at all rather than "0 B".
 */
fun formatBytes(bytes: Long): String {
    if (bytes < 0) return ""
    if (bytes < 1024) return "$bytes B"
    val units = listOf("KB", "MB", "GB", "TB")
    var value = bytes / 1024.0
    var unit = 0
    while (value >= 1024 && unit < units.lastIndex) {
        value /= 1024
        unit++
    }
    val pattern = if (value >= 100 || value == value.toLong().toDouble()) "%.0f" else "%.1f"
    return String.format(Locale.getDefault(), "$pattern %s", value, units[unit])
}

/** The second line of a chip: `PDF · 25.3 MB`, or just the kind when unsized. */
fun attachmentSubtitle(file: AttachedFile): String {
    val kind = attachmentKind(file.mime, file.name)
    val size = formatBytes(file.bytes)
    // "Image 1" already says what it is; do not repeat it in the subtitle.
    val showKind = !file.name.startsWith(kind, ignoreCase = true)
    return when {
        !showKind -> size
        size.isEmpty() -> kind
        else -> "$kind · $size"
    }
}

/**
 * One attached file, as a card: icon, name, kind and size.
 *
 * The same composable is the composer's chip (`onRemove` given, so it can be
 * taken back before sending) and the bubble's record of what went with a
 * message (`onRemove` null — nothing to undo once it is on the server). One
 * shape for both is the point: the thing you picked is the thing you see after
 * you send it.
 */
@Composable
fun AttachmentCard(
    file: AttachedFile,
    modifier: Modifier = Modifier,
    container: Color = MaterialTheme.colorScheme.surfaceVariant,
    content: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onRemove: (() -> Unit)? = null,
) {
    Row(
        modifier = modifier
            .background(container, RoundedCornerShape(10.dp))
            .padding(start = 10.dp, end = if (onRemove != null) 2.dp else 10.dp, top = 7.dp, bottom = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(attachmentIcon(file.mime, file.name), contentDescription = null,
            tint = content, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(9.dp))
        Column(Modifier.weight(1f, fill = false)) {
            Text(file.name, style = MaterialTheme.typography.labelLarge, color = content,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(attachmentSubtitle(file), style = MaterialTheme.typography.labelSmall,
                color = content.copy(alpha = 0.68f), maxLines = 1)
        }
        if (onRemove != null) {
            IconButton(onClick = onRemove, modifier = Modifier.size(32.dp)) {
                Icon(Icons.Filled.Close, contentDescription = "remove ${file.name}",
                    tint = content, modifier = Modifier.size(16.dp))
            }
        }
    }
}

/**
 * The composer's preview of one image that is about to be sent: the photo
 * ITSELF, not a card.
 *
 * A card could only ever say "image 1 · image/png · 1.2 MB", so with two photos
 * picked you could not tell which was which — and the ✕ is the only way back, so
 * picking the wrong one had no confirmation at all. The Sent bubble already
 * renders thumbnails; the draft was the one place a picked photo was invisible.
 *
 * Decoding is cached per payload: [remember] keys on the base64 string, so a
 * recomposition (typing, the send button lighting) never re-decodes. No Coil or
 * Glide here — the app has no image loader, and [BitmapFactory] with an
 * `inSampleSize` is all a 72 dp square needs.
 */
@Composable
fun ImageDraftCard(
    block: ImageBlock,
    modifier: Modifier = Modifier,
    size: Dp = 72.dp,
    onRemove: (() -> Unit)? = null,
) {
    // A thumbnail only ever fills `size`, but decoding an 8 MP capture at full
    // resolution would allocate ~32 MB for it; ask for twice the card so it stays
    // crisp on any density without the OOM risk.
    val minEdgePx = with(LocalDensity.current) { (size * 2).roundToPx() }
    val bitmap = remember(block.dataB64, minEdgePx) { decodeDraftThumbnail(block.dataB64, minEdgePx) }

    if (bitmap == null) {
        // Undecodable (not really an image, or an OOM while decoding): still show
        // something removable rather than a hole in the row.
        AttachmentCard(
            AttachedFile("image", block.mimeType, -1),
            modifier = modifier,
            onRemove = onRemove,
        )
        return
    }

    Box(
        modifier
            .size(size)
            .clip(RoundedCornerShape(10.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant),
    ) {
        Image(
            bitmap = bitmap,
            contentDescription = null, // decorative: the ✕ below is the control
            contentScale = ContentScale.Crop,
            modifier = Modifier.fillMaxSize(),
        )
        if (onRemove != null) {
            // A plain clickable Box, not an IconButton: M3 enforces a 48 dp
            // minimum touch target, i.e. two thirds of a 72 dp thumbnail. The
            // dark disc is what keeps the ✕ legible on a white photo.
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(3.dp)
                    .size(26.dp)
                    .clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.45f))
                    .clickable(onClick = onRemove),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Filled.Close, contentDescription = "remove image",
                    tint = Color.White, modifier = Modifier.size(15.dp),
                )
            }
        }
    }
}

/**
 * Decode a base64 image payload into a bitmap no smaller than [minEdgePx] on its
 * long edge (or the original, if it is smaller already).
 *
 * Two passes: bounds first (`inJustDecodeBounds` reads only the header), then the
 * real decode with a power-of-two `inSampleSize` — BitmapFactory rounds anything
 * else down, so computing it that way is what actually survives to the decoder.
 * `runCatching` because bad base64 and OOM are both "draw the fallback instead",
 * not "crash the composer".
 */
private fun decodeDraftThumbnail(b64: String, minEdgePx: Int): ImageBitmap? = runCatching {
    val bytes = android.util.Base64.decode(b64, android.util.Base64.DEFAULT)
    if (bytes.isEmpty()) return@runCatching null
    val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
    android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    val longest = maxOf(bounds.outWidth, bounds.outHeight)
    if (longest <= 0) return@runCatching null
    val want = minEdgePx.coerceAtLeast(1)
    var sample = 1
    while (longest / (sample * 2) >= want) sample *= 2
    val opts = android.graphics.BitmapFactory.Options().apply { inSampleSize = sample }
    android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)?.asImageBitmap()
}.getOrNull()
