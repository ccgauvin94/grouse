// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import id.gauvin.grouse.ui.theme.GrouseShapes
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Delete
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.InsertDriveFile
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.*
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.ui.composed
import androidx.compose.ui.input.pointer.pointerInput
import android.widget.Toast
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.NavController
import com.halilibo.richtext.markdown.Markdown
import com.halilibo.richtext.ui.CodeBlockStyle
import com.halilibo.richtext.ui.RichTextStyle
import com.halilibo.richtext.ui.material3.RichText
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.contentOrNull

@Composable
fun MessageBubble(
    m: ChatMessage,
    streaming: Boolean = false,
    // The text to draw for a STREAMING row instead of the message's own: the reader took the
    // list and the row is held still (ChatTranscript.heldStream), because a row
    // that grows is a row that drags a reading position with it. Null = draw the live text.
    heldText: String? = null,
    usage: AcpEvent.MessageUsage? = null,
    pinned: Boolean = false,
    live: Boolean = false,
    onPin: (() -> Unit)? = null,
    onUnpin: (() -> Unit)? = null,
) {
    when (m.role) {
        "user" -> UserBubble(m)
        "thought" -> ThoughtBubble(m.text, live = live)
        "tool" -> ToolChip(m, live = live)
        "error" -> ErrorBubble(m.text)
        "chart" -> ChartView(m.text)
        "mcpapp" -> McpAppView(m, pinned, onPin, onUnpin)
        else -> AssistantBubble(heldText ?: m.text, streaming, usage)
    }
}

/**
 * Renders a server-hosted MCP-App template (autovisualiser chart/sankey/radar/donut/treemap/
 * chord/map/mermaid — anything whose tool_call carries _meta.goose.mcpApp).
 *
 * The template expects to live in an IFRAME and speak JSON-RPC over postMessage to its parent
 * (see goose's mcp-app-bridge.js): it requests `ui/initialize`, announces `initialized`, then
 * waits for a `ui/notifications/tool-input` carrying the tool's arguments, and reports its
 * rendered height via `ui/notifications/size-changed`. A bare WebView can't be that parent —
 * window.parent === window at the top level, so the guest's messages would loop back to
 * itself. Hence the tiny HOST page: it iframes the guest via srcdoc (same-origin, so
 * contentWindow is reachable), relays the protocol, and forwards height changes to Compose
 * through a JS interface so the bubble grows to fit. goose's own /mcp-app-proxy route is
 * loopback-only and can never serve a phone, which is why this is done client-side at all.
 */
@android.annotation.SuppressLint("SetJavaScriptEnabled")
@Composable
private fun McpAppWeb(m: ChatMessage, fill: Boolean = false, scrollable: Boolean = false) {
    // Keyed on the appKey, not the message id: a pinned pane re-resolves its backing message
    // every recomposition (the synthetic one gets a fresh id each time), and an id key would
    // reset the height state and rebuild the WebView on every frame.
    val heightDp = remember(m.appKey.ifEmpty { m.id.toString() }) { androidx.compose.runtime.mutableIntStateOf(240) }
    val dark = androidx.compose.foundation.isSystemInDarkTheme()
    // The JS bridge closes over the FIRST m; read the latest through a stable holder so a
    // newer tool call for the same template updates toolInput without recreating the view.
    val current = rememberUpdatedState(m)
    AndroidView(
        factory = { ctx ->
            android.webkit.WebView(ctx).apply {
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                setBackgroundColor(android.graphics.Color.TRANSPARENT)
                // A docked pane fills its slot and scrolls internally only if the app is
                // taller than the screen; a transcript bubble grows to the reported height.
                isVerticalScrollBarEnabled = scrollable
                addJavascriptInterface(object {
                    @android.webkit.JavascriptInterface fun guestHtml() = current.value.appHtml
                    @android.webkit.JavascriptInterface fun toolInput() = current.value.detail.ifBlank { "{}" }
                    @android.webkit.JavascriptInterface fun theme() = if (dark) "dark" else "light"
                    @android.webkit.JavascriptInterface fun sizeChanged(h: Int) {
                        if (fill) return   // the pane owns its height; ignore the guest's report
                        android.os.Handler(android.os.Looper.getMainLooper()).post {
                            heightDp.intValue = h.coerceIn(120, 640)
                        }
                    }
                    @android.webkit.JavascriptInterface fun log(msg: String) {
                        android.util.Log.w("McpApp", msg)
                    }
                }, "GrouseHost")
                // Guest console (iframe included) lands in logcat under "McpApp" too:
                // adb logcat -s McpApp
                webChromeClient = object : android.webkit.WebChromeClient() {
                    override fun onConsoleMessage(c: android.webkit.ConsoleMessage): Boolean {
                        android.util.Log.w("McpApp", "${c.messageLevel()} ${c.message()}")
                        return true
                    }
                }
                loadDataWithBaseURL(null, MCP_APP_HOST, "text/html", "utf-8", null)
            }
        },
        modifier = if (fill) Modifier.fillMaxWidth().fillMaxHeight().padding(8.dp)
                   else Modifier.fillMaxWidth().height(heightDp.intValue.dp).padding(8.dp)
    )
}

@Composable
internal fun McpAppView(
    m: ChatMessage,
    pinned: Boolean = false,
    onPin: (() -> Unit)? = null,
    onUnpin: (() -> Unit)? = null,
) {
    if (m.appHtml.isEmpty()) { ToolChip(m); return }   // fetch in flight, or failed: stay a tool row
    // Pinned: the docked pane owns the one live view, so the transcript keeps a slim bar
    // instead of a second WebView rendering the same template (two live views per app is
    // real memory on a phone).
    if (pinned && onUnpin != null) { PinnedAppBar(m, onUnpin); return }
    Surface(
        color = MaterialTheme.colorScheme.surface,
        shape = RoundedCornerShape(10.dp),
        border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)
    ) {
        Column {
            McpAppHeader(m, pinned, onPin, onUnpin)
            McpAppWeb(m)
        }
    }
}

/** Slim title row + pin toggle above a rendered app. */
@Composable
private fun McpAppHeader(
    m: ChatMessage,
    pinned: Boolean,
    onPin: (() -> Unit)?,
    onUnpin: (() -> Unit)?,
) {
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 2.dp, top = 2.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text(m.text.ifBlank { "MCP app" }, style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Box {
            IconButton(onClick = { menu = true }, modifier = Modifier.size(34.dp)) {
                Icon(Icons.Filled.PushPin, contentDescription = "pin app",
                    tint = if (pinned) MaterialTheme.colorScheme.primary
                           else MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(17.dp))
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                if (pinned) {
                    DropdownMenuItem(text = { Text("Unpin") },
                        onClick = { menu = false; onUnpin?.invoke() })
                } else {
                    DropdownMenuItem(text = { Text("Pin") },
                        onClick = { menu = false; onPin?.invoke() })
                }
            }
        }
    }
}

/** Transcript stand-in for an app that lives in the dock: one line, not a second live view. */
@Composable
private fun PinnedAppBar(m: ChatMessage, onUnpin: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
        shape = RoundedCornerShape(10.dp),
        border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)
    ) {
        Row(Modifier.padding(start = 12.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.PushPin, contentDescription = null,
                tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Column(Modifier.weight(1f)) {
                Text(m.text.ifBlank { "MCP app" }, style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("Pinned", style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline)
            }
            TextButton(onClick = onUnpin) { Text("Unpin") }
        }
    }
}

/** The docked app: fills the drawer's body so a dashboard shows without the drawer scrolling,
 *  with internal scrolling only when the template is taller than the screen. */
@Composable
internal fun ColumnScope.PinnedAppPane(m: ChatMessage, onUnpin: () -> Unit) {
    Column(Modifier.fillMaxWidth().weight(1f)) {
        Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(m.text.ifBlank { "Pinned app" }, style = MaterialTheme.typography.titleSmall,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            TextButton(onClick = onUnpin) { Text("Unpin") }
        }
        if (m.appHtml.isEmpty()) {
            Text("Loading template…", style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline)
        } else {
            Surface(color = MaterialTheme.colorScheme.surface, shape = RoundedCornerShape(10.dp),
                border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().weight(1f)) { McpAppWeb(m, fill = true, scrollable = true) }
        }
    }
}

/** Host page for MCP-App guests: iframe + postMessage relay. See McpAppView. */
private val MCP_APP_HOST = """
<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'">
<style>html,body{margin:0;padding:0;background:transparent}iframe{border:0;width:100%;display:block;height:224px}</style>
</head><body><iframe id="f" sandbox="allow-scripts"></iframe><script>
(function(){
  var f = document.getElementById('f');
  function reply(msg){ if (f.contentWindow) f.contentWindow.postMessage(msg, '*'); }
  window.addEventListener('message', function(ev){
    var m = ev.data || {};
    if (m.method === 'ui/initialize' && m.id != null) {
      reply({jsonrpc:'2.0', id:m.id,
             result:{hostContext:{theme:GrouseHost.theme(), displayMode:'inline'}}});
    } else if (m.method === 'ui/notifications/initialized') {
      var input; try { input = JSON.parse(GrouseHost.toolInput()); } catch(e) { input = {}; }
      reply({jsonrpc:'2.0', method:'ui/notifications/tool-input', params:{arguments:input}});
    } else if (m.method === 'ui/notifications/size-changed') {
      var h = (m.params && m.params.height) || 0;
      if (h > 0) { f.style.height = h + 'px'; GrouseHost.sizeChanged(Math.round(h)); }
    } else if (m.id != null && m.method) {
      // Answer anything else (display-mode requests etc.) with an empty result so no
      // guest awaits a reply forever.
      reply({jsonrpc:'2.0', id:m.id, result:{}});
    }
  });
  f.addEventListener('load', function(){
    try {
      var w = f.contentWindow;
      // Surface guest failures — an iframe error is otherwise a silent blank chart.
      w.addEventListener('error', function(e){ GrouseHost.log('guest: ' + e.message); });
      // Animations run on rAF, and rAF inside a nested srcdoc iframe stalls on some
      // Android WebViews — Chart.js then paints axes/legend but freezes the data
      // elements at t=0, i.e. a fully-drawn EMPTY chart. Static render sidesteps it.
      if (w.Chart && w.Chart.defaults) w.Chart.defaults.animation = false;
    } catch(e) { GrouseHost.log('hook: ' + e); }
  });
  // Guest gets sandbox="allow-scripts" (no allow-same-origin): scripts + postMessage
  // work, but the guest has an opaque origin — no parent-DOM access, no localStorage,
  // no cookies. The host CSP (above) blocks any exfil/navigation the bridge grows into.
  f.srcdoc = GrouseHost.guestHtml();
})();
</script></body></html>
""".trimIndent()

/** Renders an autovisualiser chart spec (Chart.js JSON) in a WebView with bundled Chart.js. */
@android.annotation.SuppressLint("SetJavaScriptEnabled")
@Composable
private fun ChartView(spec: String) {
    Surface(
        color = MaterialTheme.colorScheme.surface,
        shape = RoundedCornerShape(10.dp),
        border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)
    ) {
        AndroidView(
            factory = { ctx ->
                android.webkit.WebView(ctx).apply {
                    settings.javaScriptEnabled = true
                    // The page needs file:// access only to load the bundled chart.min.js.
                    // Never give guest-origin JS a path back into our files.
                    settings.allowFileAccessFromFileURLs = false
                    settings.allowUniversalAccessFromFileURLs = false
                    setBackgroundColor(android.graphics.Color.TRANSPARENT)
                    isVerticalScrollBarEnabled = false
                    isHorizontalScrollBarEnabled = false
                    // The spec is server content. Even with the CSP below, a WebView must not
                    // navigate away from the chart: no link, redirect or script can turn this
                    // embedded visual into a browser page inside the chat.
                    webViewClient = object : android.webkit.WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: android.webkit.WebView?,
                            request: android.webkit.WebResourceRequest?,
                        ): Boolean = true
                    }
                    loadDataWithBaseURL("file:///android_asset/", chartHtml(spec), "text/html", "utf-8", null)
                }
            },
            modifier = Modifier.fillMaxWidth().height(240.dp).padding(8.dp)
        )
    }
}

internal fun chartHtml(spec: String): String =
    CHART_TEMPLATE.replace(
        "__SPEC__",
        org.json.JSONObject.quote(spec)
            .replace("<", "\\u003c") // JSON-encode + neutralize `<` so a spec embedding `</script>` can't
                                     // terminate the template's script element (S-A-4).
    )

private val CHART_TEMPLATE = """
<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; object-src 'none'; frame-src 'none'">
<script src="chart.min.js"></script>
<style>html,body{margin:0;padding:0;background:transparent}.wrap{position:relative;height:224px}#err{color:#c0392b;font:12px sans-serif;white-space:pre-wrap;padding:8px}</style></head>
<body><div class="wrap" id="wrap"><canvas id="c"></canvas></div><script>
function chartError(e) {
  // The exception text comes from a server-controlled spec. textContent is data, not
  // markup: the old HTML sink here was exploitable with JS on and a file:// origin.
  var wrap = document.getElementById('wrap');
  if (wrap) wrap.style.display = 'none';
  var pre = document.createElement('pre');
  pre.id = 'err';
  pre.textContent = 'chart error: ' + String(e && e.message ? e.message : e);
  document.body.appendChild(pre);
}
try {
  // chartHtml embeds the spec as a JSON string (JSONObject.quote, `<` neutralised) so
  // no data can close this script block. It has to be PARSED back: reading spec.type
  // off the string was always undefined, so every chart drew an empty canvas (gh#134).
  const raw = __SPEC__;
  const spec = (typeof raw === 'string') ? JSON.parse(raw) : raw;
  if (!spec || typeof spec !== 'object' || Array.isArray(spec)) throw new Error('invalid chart spec');
  // goose's flat ChartData puts labels/datasets beside type; a Chart.js config nests
  // them under data. Accept both.
  const inner = (spec.data && typeof spec.data === 'object' && !Array.isArray(spec.data)) ? spec.data : spec;
  const labels = Array.isArray(inner.labels) ? inner.labels : (Array.isArray(spec.labels) ? spec.labels : []);
  const datasets = Array.isArray(inner.datasets) ? inner.datasets : (Array.isArray(spec.datasets) ? spec.datasets : []);
  if (datasets.length === 0) throw new Error('the chart has no datasets');
  const title = spec.title || '';
  const subtitle = spec.subtitle || '';
  const dark = matchMedia('(prefers-color-scheme: dark)').matches;
  Chart.defaults.color = dark ? '#e2e2e2' : '#303030';
  Chart.defaults.borderColor = dark ? '#404040' : '#e2e2e2';
  const isPie = (spec.type === 'pie' || spec.type === 'doughnut');
  new Chart(document.getElementById('c'), {
    type: spec.type || 'bar',
    data: { labels: labels, datasets: datasets },
    options: { responsive: true, maintainAspectRatio: false,
      plugins: { title: { display: !!title, text: title },
                 subtitle: { display: !!subtitle, text: subtitle },
                 legend: { display: datasets.length > 1 } },
      scales: isPie ? undefined : {
        x: { title: { display: !!spec.xAxisLabel, text: spec.xAxisLabel || '' } },
        y: { title: { display: !!spec.yAxisLabel, text: spec.yAxisLabel || '' } }
      }
    }
  });
} catch(e) {
  chartError(e);
}
</script></body></html>
""".trimIndent()

/** Allocation-free blank-line check for the streaming scan. */
private fun isBlankRange(text: String, start: Int, end: Int): Boolean {
    for (i in start until end) if (!text[i].isWhitespace()) return false
    return true
}

/** How much of a streaming reply is SETTLED: the offset just past its last blank line, or 0
 *  when it has not finished a paragraph yet.
 *
 *  Markdown arrives in blocks, and a block is never finished until a blank line closes it —
 *  so everything before that point can be parsed once and left alone, while the paragraph
 *  being written stays plain text. Fenced code is the exception that matters: a blank line
 *  inside an open fence is code, not a paragraph break, so the scan tracks the fences and
 *  refuses to settle in the middle of one (which would re-parse the block on every following
 *  token). Allocation-free on purpose — this runs for every token of a long reply.
 */
internal fun settledParagraphEnd(text: String): Int {
    var fence: Fence? = null
    var cut = 0
    var pos = 0
    while (pos < text.length) {
        val nl = text.indexOf('\n', pos)
        val end = if (nl < 0) text.length else nl
        // Same matcher as splitFencedCode: both ``` and ~~~, same indentation rule, same
        // close rule. A scanner that only knew backticks settled inside an open tilde
        // fence, which re-parsed the block on every following token. Inside a fence only
        // the SAME marker closes it — a `~~~` line inside ``` is code, not a close.
        val open = MarkdownFences.open(text, pos, end)
        if (fence == null) {
            if (open != null) fence = open
            else if (nl >= 0 && isBlankRange(text, pos, end)) cut = nl + 1
        } else if (MarkdownFences.closes(text, fence!!, pos, end)) {
            fence = null
        }
        pos = if (nl < 0) text.length else nl + 1
    }
    return cut
}

@Composable
internal fun Markdownish(text: String) {
    // Fenced blocks are split out before the library sees the text: 0.20.0's
    // Markdown has no code-block renderer slot, so per-token colouring cannot be
    // threaded through it (CodeBlockStyle colours the block as one run). Everything
    // outside the fences — images, tables, lists — still renders via the library.
    // wordWrap=false also makes the library's own indented code blocks flick
    // horizontally like the fenced ones.
    val style = RichTextStyle(codeBlockStyle = CodeBlockStyle(wordWrap = false))
    val segments = remember(text) { splitFencedCode(text) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (seg in segments) {
            when (seg) {
                // The caller decides how much of a streaming reply reaches this: only
                // its settled paragraphs, so this split runs once per paragraph (and once
                // per finalized message) rather than once per token.
                is Segment.Code -> HighlightedCodeBlock(seg.code, seg.tag)
                is Segment.Text ->
                    RichText(modifier = Modifier.fillMaxWidth(), style = style) {
                        Markdown(seg.text)
                    }
            }
        }
    }
}

/** Runs [onTap] on a short tap only; a long press is left to the inner SelectionContainer
 *  (which selects text). A custom detector rather than `clickable`: `clickable` keeps waiting
 *  for the up even while an inner selection has started, so a long press would both select and
 *  fire the tap. This consumes nothing, so the selection gesture is unaffected. */
private fun Modifier.tapOnly(onTap: () -> Unit): Modifier = composed {
    val cb = rememberUpdatedState(onTap)
    pointerInput(Unit) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false)
            val up = waitForUpOrCancellation()
            if (up != null && up.uptimeMillis - down.uptimeMillis < viewConfiguration.longPressTimeoutMillis) {
                cb.value()
            }
        }
    }
}

/** Tap to copy the message text; long-press selects it. Used by USER bubbles, which have no
 *  generation stats -- an assistant bubble opens a menu instead, because there is something to
 *  show alongside copy. A menu whose only item is Copy would be strictly worse than copying. */
@Composable
private fun Modifier.copyOnTap(text: String): Modifier {
    val clip = LocalClipboardManager.current
    val ctx = LocalContext.current
    return tapOnly {
        clip.setText(AnnotatedString(text)); Toast.makeText(ctx, "Copied", Toast.LENGTH_SHORT).show()
    }
}

@Composable
private fun UserBubble(m: ChatMessage) {
    // Tap-to-expand: which image (by base64 payload) is fullscreen right now, if any.
    var zoomed by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<String?>(null) }
    if (zoomed != null) FullscreenImage(zoomed!!) { zoomed = null }
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.End) {
        Surface(
            color = MaterialTheme.colorScheme.primaryContainer,
            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
            shape = GrouseShapes.userBubble,
            modifier = Modifier.widthIn(max = 320.dp)
        ) {
            Column(Modifier.copyOnTap(m.text).padding(horizontal = 6.dp, vertical = 6.dp)) {
                m.images.forEach { img ->
                    val decoded by androidx.compose.runtime.produceState<androidx.compose.ui.graphics.ImageBitmap?>(
                        imageDecodeCache[img.dataB64], img.dataB64
                    ) {
                        // Decode off the main thread; never decode the same payload twice.
                        if (value == null) {
                            value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) {
                                cachedDecodeImage(img.dataB64)
                            }
                        }
                    }
                    val bmp = decoded
                    if (bmp != null) Image(
                        bitmap = bmp, contentDescription = "attached image",
                        contentScale = ContentScale.Fit,
                        // Tap expands to fullscreen. `clickable` consumes the gesture so the
                        // bubble's copyOnTap does not also fire a "Copied" toast.
                        modifier = Modifier.padding(bottom = if (m.text.isNotBlank()) 6.dp else 0.dp)
                            .heightIn(max = 220.dp).clip(RoundedCornerShape(10.dp))
                            .clickable(
                                interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                                indication = null,
                            ) { zoomed = img.dataB64 })
                }
                // What rode this prompt, as cards: name, kind and size. Drawn
                // above the text because a message that is nothing but an
                // attachment should still read as something, and the bubble used
                // to carry a bare count that said "1 attachment" whether or not
                // anything actually reached the server.
                if (m.files.isNotEmpty()) Column(Modifier.padding(horizontal = 2.dp, vertical = 2.dp)) {
                    m.files.forEach { f ->
                        AttachmentCard(
                            f,
                            modifier = Modifier.padding(bottom = 4.dp),
                            container = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.10f),
                            content = MaterialTheme.colorScheme.onPrimaryContainer,
                        )
                    }
                }
                if (m.text.isNotBlank())
                    Box(Modifier.padding(horizontal = 6.dp, vertical = 2.dp)) {
                        // Long-press selects; tap copies the whole message.
                        SelectionContainer { Markdownish(m.text) }
                    }
            }
        }
    }
}

/** Fullscreen tap-to-expand view of an attached image; tap anywhere (or back) to dismiss. */
@Composable
private fun FullscreenImage(b64: String, onDismiss: () -> Unit) {
    androidx.compose.ui.window.Dialog(
        onDismissRequest = onDismiss,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false)
    ) {
        val bmp by androidx.compose.runtime.produceState<androidx.compose.ui.graphics.ImageBitmap?>(
            imageDecodeCache[b64], b64
        ) {
            if (value == null) {
                value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) {
                    cachedDecodeImage(b64)
                }
            }
        }
        Box(Modifier.fillMaxSize().background(Color.Black)
            .clickable(interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                indication = null) { onDismiss() },
            contentAlignment = Alignment.Center) {
            bmp?.let {
                Image(bitmap = it, contentDescription = "expanded image",
                    contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize())
            }
            Text("Tap to close", color = Color.White.copy(alpha = 0.5f),
                style = MaterialTheme.typography.labelSmall,
                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 24.dp))
        }
    }
}

/**
 * Bounded in-memory cache for decoded chat images (A-9). Content-addressed by the
 * base64 payload so identical images across messages decode once. A simple cap
 * evicts everything when full — decoding is cheap and correct; the cap only bounds
 * memory. java.util.concurrent.ConcurrentHashMap (no new dependency).
 */
private const val IMAGE_DECODE_CACHE_MAX = 16
private val imageDecodeCache =
    java.util.concurrent.ConcurrentHashMap<String, androidx.compose.ui.graphics.ImageBitmap>()

/** Decode an ImageBlock's base64 (NO_WRAP) payload to an ImageBitmap for the chat bubble. */
private fun decodeImageBlock(b64: String): androidx.compose.ui.graphics.ImageBitmap? = try {
    val bytes = android.util.Base64.decode(b64, android.util.Base64.DEFAULT)
    android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
} catch (e: Exception) { null }

/** decodeImageBlock + content-addressed cache (main-thread safe; call from a background dispatcher). */
private fun cachedDecodeImage(b64: String): androidx.compose.ui.graphics.ImageBitmap? {
    imageDecodeCache[b64]?.let { return it }
    val bmp = decodeImageBlock(b64) ?: return null
    if (imageDecodeCache.size >= IMAGE_DECODE_CACHE_MAX) imageDecodeCache.clear()
    imageDecodeCache[b64] = bmp
    return bmp
}

/** tok/s, TTFT and cost for one reply, or null if none were recorded. */
internal fun usageLine(u: AcpEvent.MessageUsage): String {
    val bits = mutableListOf<String>()
    // elapsedMs covers the whole request, including the wait for the first token; the
    // rate describes generation, so divide by the remaining time (fallback: elapsed
    // when TTFT is missing or bogus).
    val generationMs = if (u.ttftMs > 0 && u.ttftMs < u.elapsedMs) u.elapsedMs - u.ttftMs else u.elapsedMs
    if (generationMs > 0) bits += "%.1f tok/s".format(u.outputTokens * 1000.0 / generationMs)
    bits += "${u.outputTokens} tokens"
    if (u.ttftMs > 0) bits += "TTFT ${u.ttftMs}ms"
    u.cost?.let { if (it > 0) bits += "$" + "%.4f".format(it) }
    return bits.joinToString("  ·  ")
}

@Composable
private fun AssistantBubble(text: String, streaming: Boolean = false, usage: AcpEvent.MessageUsage? = null) {
    // Stats used to sit permanently under the newest reply. They are diagnostics -- interesting
    // when you are asking "why was that slow", noise the rest of the time, and they moved the
    // conversation around as they appeared. Tapping the reply surfaces them; long-press selects
    // text (SelectionContainer), so the two no longer compete for the same gesture.
    var menu by remember { mutableStateOf(false) }
    val clip = LocalClipboardManager.current
    val ctx = LocalContext.current
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Box {
            Box(
                Modifier
                    .tapOnly { menu = true }
                    .padding(horizontal = 2.dp, vertical = 4.dp)
            ) {
                // Long-press selects the text; a tap opens the menu above.
                //
                // While streaming, Markdown is applied to PARAGRAPHS, not per token. The part
                // of the reply up to its last blank line is settled, so it is parsed once and
                // skipped from then on (Markdownish is keyed on its own text); the paragraph
                // still being written stays plain, which makes a token cost one short layout
                // instead of a re-parse of the whole reply. That is the middle ground between
                // re-parsing everything per token (O(n²), and it made streaming stutter) and
                // plain text until the turn ends (nothing formatted while you read it).
                SelectionContainer {
                    if (streaming) {
                        val cut = settledParagraphEnd(text)
                        Column {
                            if (cut > 0) Markdownish(text.substring(0, cut))
                            if (cut < text.length) Text(text.substring(cut))
                        }
                    } else Markdownish(text)
                }
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                Text(
                    usage?.let(::usageLine) ?: "No stats recorded for this message",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
                HorizontalDivider()
                DropdownMenuItem(text = { Text(stringResource(R.string.copy_text)) }, onClick = {
                    menu = false
                    clip.setText(AnnotatedString(text))
                    Toast.makeText(ctx, "Copied", Toast.LENGTH_SHORT).show()
                })
            }
        }
    }
}

@Composable
private fun ThoughtBubble(text: String, live: Boolean = false) {
    var expanded by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(vertical = 2.dp)) {
        Row(
            Modifier.clickable { expanded = !expanded }.padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(
                if (expanded) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
                contentDescription = null, modifier = Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.outline
            )
            Icon(Icons.Filled.Psychology, contentDescription = null, modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.outline)
            Spacer(Modifier.width(6.dp))
            // The step in flight is the model THINKING, so that is where the pulse
            // belongs once a chip is no longer running: a chip only exists after
            // its call lands, and a fast tool finishes before a pulse would show.
            val thinking = stringResource(R.string.thinking)
            Text(labelled(thinking, liveDots(live)),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.outline,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        AnimatedVisibility(expanded) {
            Text(text, style = MaterialTheme.typography.bodySmall.copy(fontStyle = FontStyle.Italic),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 24.dp, bottom = 4.dp))
        }
    }
}

/** A run of consecutive same-role messages for display: a lone message, or 2+ consecutive tool
 *  calls collapsed into one dropdown (goose often fires 5-10 shell/read calls back to back — a
 *  wall of individual chips otherwise, see the "grouping" ask). */
internal sealed interface ChatItem {
    val firstId: Long
    data class Msg(val m: ChatMessage) : ChatItem { override val firstId get() = m.id }
    data class Tools(val items: List<ChatMessage>) : ChatItem { override val firstId get() = items.first().id }
}

/** Walk messages in chronological order, merging a run of tool rows into one ChatItem.Tools;
 *  everything else (including a lone tool call) stays a ChatItem.Msg.
 *
 *  The run is the CORE's step (`stepId`), not merely consecutive tool rows: the core opens a new
 *  step wherever a visible message framed one (the model's narration, or the call cap), and
 *  grouping by role alone would merge those phases back into the one meaningless wall this all
 *  exists to replace. */
internal fun groupChatItems(messages: List<ChatMessage>): List<ChatItem> {
    val out = mutableListOf<ChatItem>()
    var i = 0
    while (i < messages.size) {
        val m = messages[i]
        if (m.role == "tool") {
            var j = i + 1
            while (j < messages.size && messages[j].role == "tool" && messages[j].stepId == m.stepId) j++
            out += if (j - i > 1) ChatItem.Tools(messages.subList(i, j).toList()) else ChatItem.Msg(m)
            i = j
        } else {
            out += ChatItem.Msg(m); i++
        }
    }
    return out
}

/** A trailing "." → ".." → "..." that ticks while a step is RUNNING, so a live chip
 *  reads as "Looking up the game time…". It animates only while this chat's turn is
 *  live: a replayed row whose completion the server never re-sent keeps
 *  `in_progress` forever, and a chip pulsing in a finished chat would claim work
 *  that is not happening. */
internal fun dotsText(shown: Int): AnnotatedString = buildAnnotatedString {
    repeat(3) { i ->
        if (i < shown) append('.')
        else withStyle(SpanStyle(color = Color.Transparent)) { append('.') }
    }
}

/** The animated ellipsis as an AnnotatedString of FIXED width: always three dot cells,
 *  `shown` of them painted and the rest transparent. The width matters — appending
 *  "." / ".." / "..." inside the label made a chip label near the wrap boundary flip
 *  between one and two lines every 900 ms tick and bounce the whole chip (gh#144).
 *  Empty (and no animation) when [live] is false. */
@Composable
private fun liveDots(live: Boolean): AnnotatedString {
    if (!live) return AnnotatedString("")
    val pulse = rememberInfiniteTransition(label = "step-pulse")
    // A float ramp wrapped to 1..3 dots: the typed Int overload is not available
    // on this Compose version's InfiniteTransition.
    val ramp by pulse.animateFloat(
        initialValue = 0f, targetValue = 3f,
        animationSpec = infiniteRepeatable(tween(durationMillis = 900, easing = LinearEasing)),
        label = "step-dots",
    )
    val shown = 1 + (ramp.toInt() % 3)
    return remember(shown) { dotsText(shown) }
}

/** `text` followed by the fixed-width live dots, as one styled string. */
private fun labelled(text: String, dots: AnnotatedString): AnnotatedString =
    buildAnnotatedString { append(text); append(dots) }

/** ACP tool titles look like "shell · ls -laR /some/long/path". Split into a short badge label
 *  and the (often long) detail, so a collapsed group header can show just the label. */
private fun splitToolTitle(title: String): Pair<String, String> {
    val idx = title.indexOf(" · ")
    return if (idx >= 0) title.take(idx) to title.substring(idx + 3) else title to ""
}

/** Collapsed: one chip per STEP — a burst of thinking and the calls it ran — labelled with what
 *  the step set out to do (the core names that phase while the turn runs, and writes the final
 *  line at the end; until it lands the provisional label stands), or "N× <tool>" / "N tool calls"
 *  when there is nothing to draw on. Once this chip carries a label it is the progress indicator:
 *  the typing line underneath it is suppressed (decided in ChatTranscript). Tap to expand into the
 *  step: each call preceded by the thinking the core absorbed for it, oldest first. */
@Composable
internal fun ToolChipGroup(items: List<ChatMessage>, live: Boolean = false, active: Boolean = false) {
    var expanded by remember { mutableStateOf(false) }
    val names = items.map { splitToolTitle(it.text).first }.distinct()
    // The label rides on the first row: the core anchors a run on its first call.
    val summary = items.firstOrNull()?.summary.orEmpty()
    val label = summary.ifBlank {
        if (names.size == 1) "${items.size}× ${names[0]}" else "${items.size} tool calls"
    }
    // The step is still working while any of its calls is: same pulse the single
    // call shows, so a multi-call step does not look finished between calls.
    // `active` marks the newest group while its turn is live: the phase is still
    // open between calls (the next one has not landed yet), so it keeps pulsing
    // even when no individual call reports in_progress.
    val running = live && (active || items.any { it.status == "in_progress" })
    Column(Modifier.fillMaxWidth().padding(vertical = 3.dp)) {
        Surface(
            color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f),
            contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            shape = GrouseShapes.toolChip,
            modifier = Modifier.clickable { expanded = !expanded }
        ) {
            Row(Modifier.padding(horizontal = 12.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    if (expanded) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null, modifier = Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.outline
                )
                Spacer(Modifier.width(2.dp))
                if (running) {
                    CircularProgressIndicator(Modifier.size(13.dp), strokeWidth = 1.5.dp)
                } else {
                    Icon(Icons.Filled.Build, contentDescription = null, modifier = Modifier.size(13.dp),
                        tint = MaterialTheme.colorScheme.primary)
                }
                Spacer(Modifier.width(8.dp))
                Text(labelled(label.replace('_', ' '), liveDots(running)),
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        AnimatedVisibility(expanded) {
            Column(Modifier.padding(start = 20.dp, top = 2.dp)) {
                items.forEach { m ->
                    // Each call's own thinking sits directly above it, so the run
                    // expands as the loop the model actually ran.
                    if (m.stepThought.isNotBlank()) {
                        Text(m.stepThought, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(bottom = 2.dp))
                    }
                    ToolChip(m, showThought = false)
                }
            }
        }
    }
}

/** Tap to expand and see the tool's rawInput (command/args) — Desktop shows this inline; here it's
 *  collapsed by default (matches ThoughtBubble's pattern) so a wall of tool calls stays scannable.
 *  `showThought` is off inside a run: the run already prints each call's thinking above it. */
@Composable
private fun ToolChip(m: ChatMessage, showThought: Boolean = true, live: Boolean = false) {
    val title = m.text; val detail = m.detail
    var expanded by remember { mutableStateOf(false) }
    val (name, inlineDetail) = splitToolTitle(title)
    // A lone call framed by the model's thinking reads as that framing rather
    // than as a bare tool name — now the step's intention label, so a one-call
    // step still reads as what it was for.
    val label = m.summary.ifBlank { name.replace('_', ' ') }
    val thought = if (showThought) m.stepThought else ""
    val hasBody = detail.isNotBlank() || m.output.isNotBlank() || thought.isNotBlank() ||
        m.steps.isNotEmpty()
    Column(Modifier.fillMaxWidth().padding(vertical = 3.dp)) {
        Surface(color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f),
            contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            shape = GrouseShapes.toolChip,
            modifier = Modifier.let { if (hasBody) it.clickable { expanded = !expanded } else it }) {
            Row(Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically) {
                when (m.status) {
                    // Live lifecycle from tool_call_update: spinner while running, error tint on
                    // failure, plain wrench once done (or for replayed history, which has no status).
                    "in_progress" -> CircularProgressIndicator(Modifier.size(13.dp), strokeWidth = 1.5.dp)
                    "failed" -> Icon(Icons.Filled.Close, contentDescription = "failed",
                        modifier = Modifier.size(13.dp), tint = MaterialTheme.colorScheme.error)
                    else -> Icon(Icons.Filled.Build, contentDescription = null,
                        modifier = Modifier.size(13.dp), tint = MaterialTheme.colorScheme.primary)
                }
                Spacer(Modifier.width(8.dp))
                Text(labelled(label, liveDots(live && m.status == "in_progress")),
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (inlineDetail.isNotBlank()) {
                    Spacer(Modifier.width(8.dp))
                    Text(inlineDetail, style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.6f),
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                } else Spacer(Modifier.weight(1f))
                if (m.steps.isNotEmpty()) {
                    Spacer(Modifier.width(8.dp))
                    Text("${m.steps.size} steps", style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.6f))
                }
                if (hasBody) Icon(
                    if (expanded) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null, modifier = Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.outline)
            }
        }
        if (hasBody) AnimatedVisibility(expanded) {
            Surface(color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.padding(start = 16.dp, top = 3.dp, bottom = 2.dp).fillMaxWidth()) {
                Column(Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                    val mono = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace)
                    if (thought.isNotBlank()) {
                        Text(thought, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        if (detail.isNotBlank() || m.output.isNotBlank()) Spacer(Modifier.height(6.dp))
                    }
                    if (m.steps.isNotEmpty()) {
                        // What the SUBAGENT did, live. The server forwards each of
                        // its tool calls onto this row and keeps the child session
                        // off ACP, so this list IS the delegate's visible work.
                        Text("subagent", style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary)
                        Column(Modifier.padding(top = 2.dp, bottom = 2.dp)) {
                            m.steps.forEach { step ->
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text("· ", style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.outline)
                                    Text(step.name.replace('_', ' '),
                                        style = MaterialTheme.typography.labelMedium)
                                    if (step.detail.isNotBlank()) {
                                        Spacer(Modifier.width(6.dp))
                                        Text(step.detail, style = mono,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                            }
                        }
                        if (detail.isNotBlank() || m.output.isNotBlank()) Spacer(Modifier.height(6.dp))
                    }
                    if (detail.isNotBlank()) {
                        Text("input", style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary)
                        Text(detail, style = mono, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    if (m.output.isNotBlank()) {
                        if (detail.isNotBlank()) Spacer(Modifier.height(6.dp))
                        Text("output", style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary)
                        // Cap the rendered output — tool results can be enormous.
                        Text(m.output.take(4000), style = mono,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        if (m.output.length > 4000) Text("… (${m.output.length} chars total)",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.outline)
                    }
                }
            }
        }
    }
}

@Composable
private fun ErrorBubble(text: String) {
    Surface(color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer, shape = RoundedCornerShape(8.dp),
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Text(text, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(10.dp))
    }
}

@Composable
internal fun TypingIndicator(diag: String = "") {
    // Text-only: the spinner read as a stuck progress bar and the user wanted
    // the working message alone while a turn runs. The loading indicator is
    // reserved for opening a session and waiting for its replay.
    // Shown only until the newest tool chip has a label — from then on the chip's
    // own pulse is the progress indicator (see ChatTranscript's liveSummary).
    // `diag` is the stuck-turn readout: empty while the turn is ticking along.
    val working = stringResource(R.string.grouse_is_working)
    val dots = liveDots(true)
    Text(buildAnnotatedString { append(working); append(dots); append(diag) },
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.outline,
        modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp))
}

// ---- Schedules and recipes ------------------------------------------------------------------
//
// These two screens are one feature seen from both ends. A SCHEDULE is a cron entry; a RECIPE is
// what it runs. goose keeps them separately and links them only by file path, so the list screen
// shows jobs and the detail screen edits the recipe behind one -- editing a recipe changes what
// the job does on its next run, with nothing to re-register.
//
// Goose Desktop deliberately does less than this: its schedule detail view prints the recipe's
// PATH and stops, because Desktop can open the file with a native picker and Grouse cannot. A
// phone has no filesystem in common with the server, which is why the recipe library API
// (recipes/list returns whole recipes) is the only workable way to show any of this here.
