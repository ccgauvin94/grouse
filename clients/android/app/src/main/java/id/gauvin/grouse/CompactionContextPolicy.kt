// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

/** Per-session compaction markers; unlike the displayed-chat Boolean, these survive switches. */
internal class CompactionSessionTracker {
    private val sessions = mutableSetOf<String>()

    fun start(sessionId: String?) {
        sessionId?.let { sessions.add(it) }
    }

    fun contains(sessionId: String?): Boolean = sessionId?.let { sessions.contains(it) } == true

    /** True only for the first completion of this session's compaction. */
    fun finish(sessionId: String?): Boolean = sessionId?.let { sessions.remove(it) } == true
}

/** Whether invalidation should also buy a fresh, potentially expensive report tokenization. */
internal fun shouldRefreshContextReport(
    sessionId: String,
    activeSessionId: String?,
    hasVisibleReport: Boolean,
    hasCache: Boolean,
    hasPending: Boolean,
): Boolean = (hasVisibleReport || hasCache || hasPending) &&
    sessionId == activeSessionId

/** The report to paint for a destination chat, independent of core bind timing. */
internal fun <T> contextReportForDestination(
    sessionId: String?,
    reportSessionId: String?,
    currentReport: T?,
    cache: Map<String, T>,
): T? {
    if (sessionId == null) return null
    return if (reportSessionId == sessionId && currentReport != null) currentReport
    else cache[sessionId]
}
