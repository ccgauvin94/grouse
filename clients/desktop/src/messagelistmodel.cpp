#include "messagelistmodel.h"

#include <QTimer>

MessageListModel::MessageListModel(QObject *parent)
    : QAbstractListModel(parent)
{
    m_deferTimer = new QTimer(this);
    m_deferTimer->setSingleShot(true);
    m_deferTimer->setInterval(120);
    connect(m_deferTimer, &QTimer::timeout, this, &MessageListModel::commitDeferred);
}

int MessageListModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : m_rows.size();
}

QHash<int, QByteArray> MessageListModel::roleNames() const
{
    return {
        {IdRole, "id"},
        {RoleRole, "role"},
        {TextRole, "text"},
        {HtmlRole, "html"},
        {BlocksRole, "blocks"},
        {ThoughtRole, "thought"},
        {TitleRole, "title"},
        {DetailRole, "detail"},
        {OutputRole, "output"},
        {StatusRole, "status"},
        {ToolCallIdRole, "toolCallId"},
        {ImagesRole, "images"},
        {FilesRole, "files"},
        {UsageRole, "usage"},
        {ChartDataRole, "chartData"},
        {AppHtmlRole, "appHtml"},
        {AppKeyRole, "appKey"},
        {CallsRole, "calls"},
        {SummaryRole, "summary"},
        {StepThoughtRole, "stepThought"},
        {StepsRole, "steps"},
        {ExpandedRole, "expanded"},
        {AdvisorSeverityRole, "advisorSeverity"},
    };
}

QVariant MessageListModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() < 0 || index.row() >= m_rows.size())
        return {};
    const QVariantMap m = m_rows.at(index.row());
    switch (role) {
    case IdRole: return m.value("id");
    case RoleRole: return m.value("role");
    case TextRole: return m.value("text");
    case HtmlRole: return m.value("html");
    case BlocksRole: return m.value("blocks");
    case TitleRole: return m.value("title");
    case DetailRole: return m.value("detail");
    case OutputRole: return m.value("output");
    case StatusRole: return m.value("status");
    case ToolCallIdRole: return m.value("toolCallId");
    case ImagesRole: return m.value("images");
    case FilesRole: return m.value("files");
    case UsageRole: return m.value("usage");
    case ChartDataRole: return m.value("chartData");
    case AppHtmlRole: return m.value("appHtml");
    case AppKeyRole: return m.value("appKey");
    case CallsRole: return m.value("calls");
    case AdvisorSeverityRole: return m.value("advisorSeverity");
    case SummaryRole: return m.value("summary");
    case StepThoughtRole: return m.value("stepThought");
    case StepsRole: return m.value("steps");
    // Keyed by a per-row uid, not by the row index and not by the item id: the
    // index is not stable (a load-older prepend, a seq-ordered insert or a
    // removal shifts every row around it, with no dataChanged for the rows that
    // inherited the state), and text bubbles carry string message ids ("" for
    // live ones), so an id.toInt() key collapsed every thought bubble onto one
    // shared entry.
    case ExpandedRole: return m_expanded.value(uidAt(index.row()), false);
    default: return {};
    }
}

QVariantMap MessageListModel::row(int index) const
{
    if (index < 0 || index >= m_rows.size())
        return {};
    return m_rows.at(index);
}

void MessageListModel::clear()
{
    if (m_rows.isEmpty())
        return;
    const QString before = lastSummary();
    beginResetModel();
    m_rows.clear();
    m_uids.clear();
    m_rowById.clear();
    m_dirtyRows.clear();
    m_expanded.clear();
    m_deferTimer->stop();
    endResetModel();
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::replaceAll(const QList<QVariantMap> &rows)
{
    const QString before = lastSummary();
    beginResetModel();
    m_rows = rows;
    m_uids.clear();
    m_uids.reserve(rows.size());
    for (int i = 0; i < rows.size(); ++i)
        m_uids << m_nextUid++;
    m_dirtyRows.clear();
    m_expanded.clear();
    m_deferTimer->stop();
    m_rowById.clear();
    reindex();
    endResetModel();
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::applyRows(const QList<QVariantMap> &rows)
{
    // The paint can move the tail (rows trimmed or appended), so the two tail
    // properties have to be re-emitted here like every other mutator. They were not,
    // and a reload could leave QML holding the previous chat's lastLive/lastSummary.
    const QString before = lastSummary();
    const int oldCount = m_rows.size();
    const int newCount = rows.size();
    if (oldCount > newCount) {
        beginRemoveRows(QModelIndex(), newCount, oldCount - 1);
        m_rows.erase(m_rows.begin() + newCount, m_rows.end());
        m_uids.erase(m_uids.begin() + newCount, m_uids.end());
        endRemoveRows();
    } else if (newCount > oldCount) {
        beginInsertRows(QModelIndex(), oldCount, newCount - 1);
        for (int i = oldCount; i < newCount; ++i) {
            m_rows.append(rows.at(i));
            m_uids.append(m_nextUid++);
        }
        endInsertRows();
    }
    // The shared prefix is new content for the same delegate slots: one range
    // dataChanged (no role list, so every role rebinds). Expanded state is
    // content, not chrome, so a new chat's rows start collapsed.
    m_rows = rows;
    m_dirtyRows.clear();
    m_deferTimer->stop();
    m_expanded.clear();
    reindex();
    if (!m_rows.isEmpty())
        emit dataChanged(index(0, 0), index(m_rows.size() - 1, 0));
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::append(const QVariantMap &message)
{
    const QString before = lastSummary();
    const int at = m_rows.size();
    beginInsertRows(QModelIndex(), at, at);
    m_rows << message;
    m_uids << m_nextUid++;
    const QString id = message.value(QStringLiteral("id")).toString();
    if (!id.isEmpty())
        m_rowById.insert(id, at);
    endInsertRows();
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::prepend(const QList<QVariantMap> &messages)
{
    if (messages.isEmpty())
        return;
    const QString before = lastSummary();
    // Present the rows oldest-first at the front: prepending the tail first
    // leaves `messages` in order.
    beginInsertRows(QModelIndex(), 0, messages.size() - 1);
    for (int i = messages.size() - 1; i >= 0; --i) {
        m_rows.prepend(messages.at(i));
        m_uids.prepend(m_nextUid++);
    }
    endInsertRows();
    reindex();   // every existing row shifted right
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::notifyTailChanged(const QString &before)
{
    if (lastSummary() != before)
        emit lastSummaryChanged();
    // Liveness is not the label: a grouped run keeps its summary once its last call
    // completes, and the footer has to come back while the model is still working.
    const bool live = lastLive();
    if (live != m_lastLive) {
        m_lastLive = live;
        emit lastLiveChanged();
    }
}

void MessageListModel::reindex()
{
    m_rowById.clear();
    for (int i = 0; i < m_rows.size(); ++i) {
        const QString id = m_rows.at(i).value(QStringLiteral("id")).toString();
        if (!id.isEmpty())
            m_rowById.insert(id, i);
    }
}

int MessageListModel::indexForId(const QString &id) const
{
    return id.isEmpty() ? -1 : m_rowById.value(id, -1);
}

void MessageListModel::upsert(const QString &id, const QVariantMap &row)
{
    // The newest row's label decides whether the chat shows its own "working…"
    // footer, and an Upsert is the one op that can both insert (at the tail, by
    // seq) and replace the row a label lives on — so every return point answers.
    const QString before = lastSummary();
    const int existing = indexForId(id);
    if (existing >= 0 && existing < m_rows.size()) {
        updateDeferred(existing, row);
        notifyTailChanged(before);
        return;
    }
    // Position comes from the core's `seq`, never from arrival: a prompt echo can
    // land after the reply it prompted, and a page of replayed rows drains in
    // after newer ones. `seq == 0` is a legitimate position (the first row after
    // a repaint), so the rule is purely ordinal — insert before the first row
    // that outranks this one. A row with no `seq` (a local echo or error banner)
    // reads as 0 and therefore stays wherever it already is.
    const int seq = row.value(QStringLiteral("seq"), 0).toInt();
    int at = m_rows.size();
    for (int i = 0; i < m_rows.size(); ++i) {
        if (m_rows.at(i).value(QStringLiteral("seq"), 0).toInt() > seq) {
            at = i;
            break;
        }
    }
    if (at >= m_rows.size()) {
        append(row);
        // append() already answered for this change.
        return;
    }
    beginInsertRows(QModelIndex(), at, at);
    m_rows.insert(at, row);
    m_uids.insert(at, m_nextUid++);
    endInsertRows();
    reindex();   // every row after the insertion point shifted right
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::removeById(const QString &id)
{
    const QString before = lastSummary();
    const int i = indexForId(id);
    if (i < 0 || i >= m_rows.size())
        return;
    beginRemoveRows(QModelIndex(), i, i);
    m_rows.removeAt(i);
    m_uids.removeAt(i);
    endRemoveRows();
    reindex();
    emit countChanged();
    notifyTailChanged(before);
}

void MessageListModel::appendText(const QString &id, const QString &chunk)
{
    const int i = indexForId(id);
    if (i < 0 || i >= m_rows.size())
        return;
    QVariantMap row = m_rows.at(i);
    row["text"] = row.value(QStringLiteral("text")).toString() + chunk;
    // Clear the rendered html: the delegate falls back to PlainText while the
    // reply streams, and the core's finalizing Upsert restores the markdown.
    row["html"] = QString();
    updateDeferred(i, row);
}

void MessageListModel::appendOutput(const QString &id, const QString &chunk)
{
    const int i = indexForId(id);
    if (i < 0 || i >= m_rows.size())
        return;
    QVariantMap row = m_rows.at(i);
    row["output"] = row.value(QStringLiteral("output")).toString() + chunk;
    updateDeferred(i, row);
}

void MessageListModel::toggleExpanded(int row)
{
    if (row < 0 || row >= m_rows.size())
        return;
    const quint64 uid = uidAt(row);
    m_expanded[uid] = !m_expanded.value(uid, false);
    const QModelIndex idx = index(row);
    emit dataChanged(idx, idx, {ExpandedRole});
}

int MessageListModel::rowForId(const QString &id) const
{
    if (id.isEmpty())
        return -1;
    for (int row = 0; row < m_rows.size(); ++row) {
        const QVariantMap message = m_rows.at(row);
        if (message.value(QStringLiteral("id")).toString() == id)
            return row;
        // A run of tool calls is ONE row whose calls keep their own ids, and an advisor
        // review anchors to whatever the turn ended on — often the last call of a group.
        const QVariantList calls = message.value(QStringLiteral("calls")).toList();
        for (const QVariant &call : calls) {
            if (call.toMap().value(QStringLiteral("id")).toString() == id)
                return row;
        }
    }
    return -1;
}

QString MessageListModel::rowIdAt(int row) const
{
    if (row < 0 || row >= m_rows.size())
        return {};
    return m_rows.at(row).value(QStringLiteral("id")).toString();
}

QString MessageListModel::lastId() const
{
    if (m_rows.isEmpty())
        return {};
    const QVariantMap message = m_rows.constLast();
    const QVariantList calls = message.value(QStringLiteral("calls")).toList();
    if (!calls.isEmpty()) {
        const QString callId = calls.constLast().toMap().value(QStringLiteral("id")).toString();
        if (!callId.isEmpty())
            return callId;
    }
    return message.value(QStringLiteral("id")).toString();
}

QString MessageListModel::lastSummary() const
{
    if (m_rows.isEmpty())
        return QString();
    return m_rows.last().value(QStringLiteral("summary")).toString();
}

bool MessageListModel::lastLive() const
{
    if (m_rows.isEmpty())
        return false;
    const QVariantMap row = m_rows.last();
    if (row.value(QStringLiteral("status")).toString() == QLatin1String("in_progress"))
        return true;
    // A grouped run keeps its label after the call it is named for finished; the
    // run is only over when no call in it still reports in_progress.
    const QVariantList calls = row.value(QStringLiteral("calls")).toList();
    for (const QVariant &call : calls) {
        if (call.toMap().value(QStringLiteral("status")).toString() == QLatin1String("in_progress"))
            return true;
    }
    return false;
}

void MessageListModel::update(int index, const QVariantMap &message)
{
    if (index < 0 || index >= m_rows.size())
        return;
    const QString before = lastSummary();
    m_rows[index] = message;
    const QModelIndex mi = createIndex(index, 0);
    emit dataChanged(mi, mi);
    notifyTailChanged(before);
}

void MessageListModel::updateDeferred(int index, const QVariantMap &message)
{
    if (index < 0 || index >= m_rows.size())
        return;
    const QString before = lastSummary();
    m_rows[index] = message;
    // The row's DATA is deferred (a streamed delta must not re-polish on every
    // chunk), but the label decides whether the "working…" footer is drawn, so
    // it answers now rather than 120 ms later.
    notifyTailChanged(before);
    if (!m_dirtyRows.contains(index))
        m_dirtyRows << index;
    if (!m_deferTimer->isActive())
        m_deferTimer->start();
}

void MessageListModel::commitDeferred()
{
    if (m_dirtyRows.isEmpty())
        return;
    const QList<int> rows = m_dirtyRows;
    m_dirtyRows.clear();
    for (const int index : rows) {
        // The transcript may have been cleared while a commit was pending.
        if (index < 0 || index >= m_rows.size())
            continue;
        const QModelIndex mi = createIndex(index, 0);
        emit dataChanged(mi, mi);
    }
}
