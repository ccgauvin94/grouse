#pragma once

#include <QAbstractListModel>
#include <QHash>
#include <QList>
#include <QVariantMap>

class QTimer;

/**
 * The chat transcript as a real QAbstractListModel, updated incrementally with
 * insertRows/dataChanged — never a full reset. The old approach republished a
 * QVariantList on every streamed chunk, which made the ListView treat each
 * update as a brand-new model: full reset, scroll position jumped to the top,
 * and the transcript got slower as it grew. Rows are keyed by role names so a
 * QML delegate reads `model.text`, `model.role`, etc.
 */
class MessageListModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    Q_PROPERTY(QString lastSummary READ lastSummary NOTIFY lastSummaryChanged)
    Q_PROPERTY(bool lastLive READ lastLive NOTIFY lastLiveChanged)
public:
    enum Role {
        IdRole = Qt::UserRole + 1,
        RoleRole,          // "role"
        TextRole,          // "text"
        HtmlRole,          // "html"
        BlocksRole,        // "blocks" — markdownBlocks() output when the text
                           //              has fenced code; the delegate renders
                           //              each chunk separately (html prose /
                           //              code in its own horizontal scroller)
        ThoughtRole,       // "thought"
        TitleRole,         // "title"
        DetailRole,        // "detail"
        OutputRole,        // "output"
        StatusRole,        // "status"
        ToolCallIdRole,    // "toolCallId"
        ImagesRole,        // "images"   — local thumbnail URLs for a sent image attachment
        FilesRole,         // "files"    — non-image attachments: {name, kind, size} for the
                           //              bubble's file cards (the core's own record, so a
                           //              replayed row still shows them)
        UsageRole,         // "usage"    — per-message tok/s + cost label (message_usage)
        ChartDataRole,     // "chartData" — Chart.js-style spec JSON for a chart bubble
        AppHtmlRole,       // "appHtml"  — fetched MCP-App template HTML
        AppKeyRole,        // "appKey"   — "$ext|$uri" cache key for an MCP-App bubble
        CallsRole,         // "calls"    — grouped consecutive tool-call maps
        SummaryRole,       // "summary"  — a tool run's one-line label (issue #13)
        StepThoughtRole,   // "stepThought" — the thinking a tool run absorbed; shown
                           //              when the chip opens
        StepsRole,         // "steps"    — a delegate's subagent tool calls [{name,detail}]
        ExpandedRole,      // "expanded" — per-row UI state kept in the model so it
                           //              survives delegate recycling AND the row
                           //              shifting (thinking bubble, tool chip)
        AdvisorSeverityRole, // "advisorSeverity" — `blocker`/`concern`/`nit` on an advisor row
                           //              (`role == "advisor"`), empty everywhere else. Appended
                           //              LAST: the enum's order is part of the vtable the
                           //              delegate reads.
    };

    explicit MessageListModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = QModelIndex()) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    int count() const { return m_rows.size(); }
    const QList<QVariantMap> &rows() const { return m_rows; }
    QVariantMap row(int index) const;

    void clear();
    /// Replace every row in ONE model reset.
    ///
    /// A paint arrives as `Reset` + one `Upsert` per row (docs/TRANSCRIPT_MODEL.md),
    /// and applying it row by row made the chat go blank and then rebuild in front of
    /// the user — the "it loads something, then jumps" on every merge. The Manager
    /// buffers a paint between those two events and lands it here in one go.
    void replaceAll(const QList<QVariantMap> &rows);
    /** Land a paint of ANY size without a model reset: trim/extend the tail with
     *  insert/remove rows, then rebind the shared rows with one dataChanged.
     *  A reset destroys and rebuilds every delegate (measured 440-670ms on a
     *  60-row window); this keeps the ones that survive and only pays for the
     *  rows that actually appeared or went away. */
    void applyRows(const QList<QVariantMap> &rows);
    void append(const QVariantMap &message);
    /** Insert `messages` (oldest first) at the front, in one begin/endInsertRows. */
    void prepend(const QList<QVariantMap> &messages);

    // -- item-stream API (docs/TRANSCRIPT_MODEL.md) -------------------------
    // The model is the client's item store: rows are keyed by the core's item
    // id, so a re-delivered item updates in place instead of appending.
    /** Index of the row whose `id` is `id`, or -1. */
    int indexForId(const QString &id) const;
    /** Insert or replace by item id (the authoritative `Upsert`). */
    void upsert(const QString &id, const QVariantMap &row);
    void removeById(const QString &id);
    /** Append a live text delta to an item's row (renders plain until finalized). */
    void appendText(const QString &id, const QString &chunk);
    /** Append a live tool-output delta to an item's row. */
    void appendOutput(const QString &id, const QString &chunk);
    /** Replace row `index`'s data and notify QML of every role. */
    void update(int index, const QVariantMap &message);
    /** Flip a row's ExpandedRole (thinking bubble / tool chip open-closed). Takes
     *  a row index but stores by the row's stable uid, so the state follows the
     *  message when a load-older prepend shifts it down. */
    Q_INVOKABLE void toggleExpanded(int row);

    /// The row that carries `id` (−1 when it is not in the window). A grouped tool run
    /// answers for any of its calls, because the id an advisor review anchors to can be
    /// a call inside a group.
    Q_INVOKABLE int rowForId(const QString &id) const;
    /// The id of the LAST row — what a turn ended on, so an advisor review can point
    /// back at that turn instead of describing it.
    Q_INVOKABLE QString lastId() const;

    /** The newest row's tool-run label, or "" when it is not a labelled tool
     *  chip (an assistant reply, an unlabelled call, an empty list). The chat
     *  view's chip is the progress line only while this is non-empty AND the
     *  run behind it is still live (see lastLive) — a label outlives its call. */
    QString lastSummary() const;

    /** True while the newest row is ITSELF in progress: a call still `in_progress`,
     *  whether on the row or inside a grouped run. Together with lastSummary this
     *  decides the chat view's "working…" footer: the chip stands in for the footer
     *  only while it is BOTH labelled and running. Hiding the footer on the label
     *  alone made a turn that was waiting on the model look finished — which is also
     *  why a chat adopted mid-turn (grouse#62) read as idle the moment its chip got
     *  a name.
     *
     *  A row status is a SNAPSHOT. A dropped turn can leave one reading `in_progress`
     *  forever — the hazard `buildActivityLanes` dodges by trusting the core's own
     *  `running` — so the footer is also gated on `Mgr.prompting`. This property may
     *  suppress the footer only while the client still believes a turn is running;
     *  it is never the sole liveness test. */
    bool lastLive() const;

    /** The row's item id, or "" for an out-of-range index (see idAt). */
    QString rowIdAt(int row) const;

    /** Anchoring the viewport across a prepend must name a ROW: an index depends on
     *  when the view relaid out relative to the model insert, which is an internal
     *  detail of the view and differs between the prepend and live-upsert paths. */
    Q_INVOKABLE QString idAt(int row) const { return rowIdAt(row); }
    /**
     * Like update(), but the dataChanged notification is deferred and coalesced
     * onto a short timer. Streaming appendChunk accumulates the whole reply into
     * one row, and an immediate dataChanged per token made the delegate relayout
     * the full bubble (HTML re-parse + text shaping) on every chunk — quadratic
     * in the reply length. The row's data is correct right away (caches read
     * rows() directly); only the QML repaint is paced. Call update() when the
     * row is final so the last frame paints immediately.
     */
    void updateDeferred(int index, const QVariantMap &message);

signals:
    void countChanged();
    void lastSummaryChanged();
    void lastLiveChanged();

private:
    void commitDeferred();

    void reindex();

    /** Re-emit the tail-derived properties (lastSummary, lastLive) after a mutation.
     *  `before` is the previous lastSummary, so the label signal only fires on a change;
     *  liveness is compared with m_lastLive for the same reason. */
    void notifyTailChanged(const QString &before);

    /** Stable identity of a row, or 0 when the index is out of range. */
    quint64 uidAt(int row) const
    {
        return (row >= 0 && row < m_uids.size()) ? m_uids.at(row) : 0;
    }

    QList<QVariantMap> m_rows;
    // Parallel to m_rows. A row's *index* moves whenever rows are inserted or
    // removed around it, so per-row UI state is keyed by this uid instead;
    // starting at 1 keeps 0 free as the "no such row" value.
    QList<quint64> m_uids;
    quint64 m_nextUid = 1;
    QHash<QString, int> m_rowById;   // item id -> row index (non-empty ids only)
    QList<int> m_dirtyRows;
    QHash<quint64, bool> m_expanded;   // row uid -> user-expanded (thinking bubble)
    /// The last value emitted on lastLiveChanged(), so the notification fires on a
    /// flip rather than on every delta while a call streams its output.
    bool m_lastLive = false;
    QTimer *m_deferTimer = nullptr;
};
