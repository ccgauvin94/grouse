// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

/** One context-report RPC and the conversation generation it was measuring. */
internal data class ContextReportRequest(
    val id: Long,
    val sessionId: String,
    val generation: Long,
    var timedOut: Boolean = false,
)

/**
 * Orders context-report replies and rejects measurements from before a compaction.
 *
 * Grouse's unstable RPCs are synchronous on ONE `grouse-intents` thread, so replies arrive in
 * request order. The queue records that order; a generation is captured when the RPC is enqueued.
 * Compaction advances a session's generation, making every older queued reply stale. The main
 * thread calls [isFresh] again before painting, closing the callback-to-composition race.
 *
 * A timeout only marks the request: it does not dequeue it, because the synchronous RPC may
 * still answer later. [abandon] is for an RPC that returned without a report callback.
 */
internal class ContextReportGate {
    private val generations = mutableMapOf<String, Long>()
    private val pending = ArrayDeque<ContextReportRequest>()
    private var nextRequestId = 1L

    @Synchronized
    fun generation(sessionId: String): Long = generations[sessionId] ?: 0L

    @Synchronized
    fun begin(sessionId: String): ContextReportRequest {
        val request = ContextReportRequest(nextRequestId++, sessionId, generation(sessionId))
        pending.addLast(request)
        return request
    }

    @Synchronized
    fun invalidate(sessionId: String) {
        generations[sessionId] = generation(sessionId) + 1
    }

    /** True only when this request belongs to the session's current conversation generation. */
    @Synchronized
    fun isFresh(request: ContextReportRequest): Boolean =
        request.generation == generation(request.sessionId)

    /** Remove the next ordered reply. A mismatched/unsolicited reply leaves the queue intact. */
    @Synchronized
    fun complete(sessionId: String): ContextReportRequest? {
        val request = pending.firstOrNull() ?: return null
        if (request.sessionId != sessionId) return null
        pending.removeFirst()
        return request
    }

    /** Remove an RPC that returned without producing a report callback. */
    @Synchronized
    fun abandon(request: ContextReportRequest): Boolean = pending.remove(request)

    /** Mark a watchdog expiry without losing the eventual reply. */
    @Synchronized
    fun timeout(request: ContextReportRequest): Boolean {
        if (!pending.contains(request)) return false
        request.timedOut = true
        return true
    }

    /** Whether any request, including a timed-out one, is still outstanding. */
    @Synchronized
    fun hasPending(sessionId: String): Boolean = pending.any { it.sessionId == sessionId }

    /** Whether a non-expired request is still expected for this session. */
    @Synchronized
    fun awaiting(sessionId: String): Boolean =
        pending.any { it.sessionId == sessionId && !it.timedOut }
}
