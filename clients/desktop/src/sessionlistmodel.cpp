#include "sessionlistmodel.h"

#include <algorithm>

SessionListModel::SessionListModel(QObject *parent)
    : QAbstractListModel(parent)
{
}

int SessionListModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : m_rows.size();
}

bool SessionListModel::headerAt(int row) const
{
    if (row < 0 || row >= m_rows.size())
        return true;   // past either end reads as "nothing to land on"
    return m_rows.at(row).value(QStringLiteral("header")).toBool();
}

QString SessionListModel::sessionIdAt(int row) const
{
    if (row < 0 || row >= m_rows.size())
        return {};
    return m_rows.at(row).value(QStringLiteral("sessionId")).toString();
}

QHash<int, QByteArray> SessionListModel::roleNames() const
{
    return {
        {TitleRole, "title"},
        {MessageCountRole, "messagecount"},
        {SessionIdRole, "sessionid"},
        {CwdRole, "cwd"},
        {PeerRole, "peer"},
        {SnippetRole, "snippet"},
        {ProjectIdRole, "projectid"},
        {SectionRole, "section"},
        {HeaderRole, "header"},
        {CollapsedRole, "collapsed"},
        {CountRole, "count"},
        {DevRole, "dev"},
        {ArchivedRole, "archived"},
        {CachedRole, "cached"},
    };
}

QVariant SessionListModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() < 0 || index.row() >= m_rows.size())
        return {};
    const QVariantMap m = m_rows.at(index.row());
    switch (role) {
    case TitleRole: return m.value("title");
    case MessageCountRole: return m.value("messageCount");
    case SessionIdRole: return m.value("sessionId");
    case CwdRole: return m.value("cwd");
    case PeerRole: return m.value("peer");
    case SnippetRole: return m.value("snippet");
    case ProjectIdRole: return m.value("projectId");
    case SectionRole: return m.value("section");
    case HeaderRole: return m.value("header").toBool();
    case CollapsedRole: return m.value("collapsed").toBool();
    case CountRole: return m.value("count").toInt();
    // A dev session, from the core's derived `mode` (`grouse.mode`): the server
    // never returns a tag, so the core asks which sessions match the value and
    // stamps every row with an effective mode ("unknown" when no complete proof exists).
    case DevRole: return m.value("mode").toString() == QLatin1String("dev");
    // The core keeps archived rows in the merged list and stamps the flag; dropping
    // it here is what made the sidebar's Archive a one-way door.
    case ArchivedRole: return m.value("archived").toBool();
    case CachedRole: return m.value("cached").toBool();
    default: return {};
    }
}

void SessionListModel::setProjects(const QVariantList &projects)
{
    QHash<QString, QString> names;
    QStringList order;
    for (const auto &v : projects) {
        const QVariantMap p = v.toMap();
        const QString id = p.value("id").toString();
        if (id.isEmpty())
            continue;
        names.insert(id, p.value("name").toString());
        order << id;
    }
    std::stable_sort(order.begin(), order.end(),
                     [&](const QString &a, const QString &b) { return names[a].toLower() < names[b].toLower(); });
    if (names == m_projectNames)
        return;
    m_projectNames = names;
    m_projectOrder = order;
    applyRows(computeRows());
}

QString SessionListModel::rowKey(const QVariantMap &row)
{
    return row.value(QStringLiteral("header")).toBool()
               ? row.value(QStringLiteral("section")).toString()
               : row.value(QStringLiteral("sessionId")).toString();
}

QList<QVariantMap> SessionListModel::computeRows() const
{
    QList<QVariantMap> rows;

    // Group LOCAL sessions by section, preserving their order (already recency-sorted
    // by the server, but sort again to be safe). Roam peers' sessions ride the core's
    // merged session list but belong to the Roam tab only (grouse#108; Android's drawer
    // filters them the same way) — they must never render in the Main chats list.
    auto sectionOf = [](const QVariant &v) {
        const QVariantMap m = v.toMap();
        const QString proj = m.value("projectId").toString();
        if (!proj.isEmpty())
            return QStringLiteral("proj:") + proj;
        return QStringLiteral("chats");
    };

    auto projectRank = [&](const QString &id) -> int {
        for (int i = 0; i < m_projectOrder.size(); ++i)
            if (m_projectOrder.at(i) == id)
                return i;
        return m_projectOrder.size();   // unknown project sorts after every known one
    };

    // The drawer's search. Applied to the SESSIONS, not the group titles: a query
    // usually names a chat, and a project header matches only because a child did.
    const QString needle = m_filter.trimmed();
    auto matches = [&needle](const QVariant &v) {
        if (needle.isEmpty())
            return true;
        const QVariantMap m = v.toMap();
        return m.value("title").toString().contains(needle, Qt::CaseInsensitive)
            || m.value("snippet").toString().contains(needle, Qt::CaseInsensitive);
    };

    QHash<QString, QList<QVariant>> groups;
    for (const auto &v : std::as_const(m_sessions)) {
        if (!v.toMap().value(QStringLiteral("peer")).toString().isEmpty())
            continue;   // roam peer session: Roam tab's world, not Main's
        const QString key = sectionOf(v);
        if (key.isEmpty() || !matches(v))
            continue;
        groups[key].append(v);
    }
    for (auto &list : groups) {
        std::stable_sort(list.begin(), list.end(),
                         [](const QVariant &a, const QVariant &b) {
                             const QVariantMap am = a.toMap();
                             const QVariantMap bm = b.toMap();
                             const QString at = am.value("lastMessageAt").toString().isEmpty()
                                 ? am.value("updatedAt").toString()
                                 : am.value("lastMessageAt").toString();
                             const QString bt = bm.value("lastMessageAt").toString().isEmpty()
                                 ? bm.value("updatedAt").toString()
                                 : bm.value("lastMessageAt").toString();
                             return at > bt;
                         });
    }

    // A session filed under a project the list does not know (deleted there, or a
    // peer's project this client cannot see) must not vanish, and must not sit under
    // a header named after a raw id: fold it into the unfiled "Chats" group (grouse#45,
    // the desktop half of the phone's fallback group). Guarded on a KNOWN project
    // list: while the list is still empty nothing has arrived yet, and folding then
    // would move every filed chat for a moment on every reconnect.
    if (!m_projectOrder.isEmpty()) {
        const QStringList keys = groups.keys();
        for (const QString &key : keys) {
            if (!key.startsWith(QLatin1String("proj:")))
                continue;
            if (m_projectOrder.contains(key.mid(5)))
                continue;
            groups[QStringLiteral("chats")] += groups.take(key);
        }
    }

    // The sidebar is a tree of collapsible sections, emitted as a flat list:
    // a top-level "Projects" section (always above "Chats") wraps each
    // individual — likewise collapsible — project, which wraps its sessions.
    QStringList projectSections;
    for (auto it = groups.constBegin(); it != groups.constEnd(); ++it)
        if (it.key().startsWith(QLatin1String("proj:")))
            projectSections << it.key();
    std::stable_sort(projectSections.begin(), projectSections.end(),
                     [&](const QString &a, const QString &b) {
                         return projectRank(a.mid(5)) < projectRank(b.mid(5));
                     });

    if (!projectSections.isEmpty()) {
        int projectTotal = 0;
        for (const QString &k : std::as_const(projectSections))
            projectTotal += groups.value(k).size();
        // A filter expands everything: a match inside a collapsed group would otherwise
        // be invisible, which reads as "no results".
        const bool projectsCollapsed = m_filter.isEmpty()
            && m_collapsed.contains(QStringLiteral("projects"));
        rows << QVariantMap{{"header", true}, {"section", QStringLiteral("projects")},
                              {"title", QStringLiteral("Projects")}, {"count", projectTotal},
                              {"collapsed", projectsCollapsed}};
        // Collapsing "Projects" hides every project group and its sessions.
        if (!projectsCollapsed) {
            for (const QString &key : std::as_const(projectSections)) {
                const QList<QVariant> &sess = groups.value(key);
                const bool collapsed = m_filter.isEmpty() && m_collapsed.contains(key);
                const QString id = key.mid(5);
                rows << QVariantMap{{"header", true}, {"section", key},
                                      {"title", m_projectNames.value(id, id)},
                                      {"count", sess.size()}, {"collapsed", collapsed}};
                if (collapsed)
                    continue;
                for (const auto &s : sess) {
                    // A session row keeps the group it is nested under: the
                    // sidebar delegate derives its indent from `section`, and
                    // only headers used to carry it — so project chats drew at
                    // the outermost depth (grouse#115).
                    QVariantMap row = s.toMap();
                    row.insert(QStringLiteral("section"), key);
                    rows << row;
                }
            }
        }
    }

    auto emitSection = [&rows, this](const QString &key, const QString &title,
                                     const QList<QVariant> &sessions) {
        const bool collapsed = m_filter.isEmpty() && m_collapsed.contains(key);
        rows << QVariantMap{{"header", true}, {"section", key}, {"title", title},
                              {"count", sessions.size()}, {"collapsed", collapsed}};
        if (collapsed)
            return;
        for (const auto &s : sessions) {
            QVariantMap row = s.toMap();
            row.insert(QStringLiteral("section"), key);
            rows << row;
        }
    };

    // Unfiled "Chats". Remote peers are deliberately absent (grouse#108).
    if (groups.contains(QStringLiteral("chats")))
        emitSection(QStringLiteral("chats"), QStringLiteral("Chats"),
                    groups.value(QStringLiteral("chats")));

    return rows;
}

void SessionListModel::setFilter(const QString &text)
{
    if (m_filter == text)
        return;
    m_filter = text;
    // A filtered tree also has no "Projects" aggregate worth showing when it is
    // empty; dropping empty groups (above) handles that.
    applyRows(computeRows());
}

void SessionListModel::applyRows(const QList<QVariantMap> &rows)
{
    // Diff the OLD flat rows against the new ones by stable key and apply
    // inserts/moves/removes in place. The old rebuild() began with beginResetModel
    // for ANY change — including one expanded group's children — and every
    // reset re-created the whole ListView and jumped the sidebar back to the
    // top. Keys are unique on both sides (a session id appears once in the
    // merged list; a section key appears once as a header).
    const int oldCount = m_rows.size();
    QHash<QString, int> oldIndex;
    oldIndex.reserve(oldCount * 2);
    for (int i = 0; i < oldCount; ++i)
        oldIndex.insert(rowKey(m_rows.at(i)), i);
    QHash<QString, int> newIndex;
    newIndex.reserve(rows.size() * 2);
    for (int i = 0; i < rows.size(); ++i)
        newIndex.insert(rowKey(rows.at(i)), i);

    // Keys gone from the new list, in OLD order. Removals apply back-to-front so
    // the earlier indexes stay valid.
    QList<int> removals;
    for (int i = 0; i < oldCount; ++i)
        if (!newIndex.contains(rowKey(m_rows.at(i))))
            removals << i;
    for (int i = removals.size() - 1; i >= 0; --i) {
        const int r = removals.at(i);
        beginRemoveRows(QModelIndex(), r, r);
        m_rows.removeAt(r);
        endRemoveRows();
    }

    // Rows the new list gained, inserted at their new positions. Inserting in
    // new order means an insert's "from" index is always the END of the list,
    // which beginInsertRows accepts as an out-of-range source (an append).
    for (int i = 0; i < rows.size(); ++i) {
        if (oldIndex.contains(rowKey(rows.at(i))))
            continue;
        const int at = qMin(i, m_rows.size());
        beginInsertRows(QModelIndex(), at, at);
        m_rows.insert(at, rows.at(i));
        endInsertRows();
    }

    // Moves: walk the new order; whenever a kept row does not sit where it
    // should, relocate it with beginMoveRows. A move's source is always a row
    // that exists (it is already in the list) and its destination is in-range
    // or one-past-the-end.
    for (int i = 0; i < rows.size(); ++i) {
        const QString key = rowKey(rows.at(i));
        if (!oldIndex.contains(key))
            continue;
        // Find the current position of this key.
        int cur = -1;
        for (int j = 0; j < m_rows.size(); ++j) {
            if (rowKey(m_rows.at(j)) == key) {
                cur = j;
                break;
            }
        }
        if (cur < 0)
            continue;   // should not happen: every kept key was placed above
        const int dest = qMin(i, m_rows.size());
        if (cur == dest)
            continue;
        if (!beginMoveRows(QModelIndex(), cur, cur, QModelIndex(), dest)) {
            // Fall back to remove+insert rather than desync the model. The row must
            // be taken INSIDE begin/endRemoveRows: Qt reads the model's row count
            // between them.
            beginRemoveRows(QModelIndex(), cur, cur);
            const QVariantMap row = m_rows.takeAt(cur);
            endRemoveRows();
            const int at = qMin(i, m_rows.size());
            beginInsertRows(QModelIndex(), at, at);
            m_rows.insert(at, row);
            endInsertRows();
            continue;
        }
        m_rows.move(cur, dest);
        endMoveRows();
    }

    // Republish in place: a row whose fields changed (snippet, message count,
    // collapse flag, count) is a dataChanged, never a reset — the diff above
    // already placed every row, so nothing here may move the model's structure.
    QList<int> changed;
    for (int i = 0; i < rows.size() && i < m_rows.size(); ++i)
        if (m_rows.at(i) != rows.at(i))
            changed << i;
    m_rows = rows;
    for (const int i : std::as_const(changed))
        Q_EMIT dataChanged(index(i, 0), index(i, 0));
    Q_EMIT countChanged();
}

void SessionListModel::setSessions(const QVariantList &list)
{
    // An unchanged list must not touch the model: the sidebar's ListView keeps
    // its scroll position and selection. Clicking a session re-lists sessions
    // via onReady -> refreshSessions, so a no-op here is what keeps the scroll
    // position stable across that click.
    bool same = list.size() == m_sessions.size();
    if (same) {
        for (int i = 0; i < list.size(); ++i) {
            const QVariantMap a = list.at(i).toMap();
            const QVariantMap b = m_sessions.at(i).toMap();
            if (a.value("sessionId") != b.value("sessionId")
                || a.value("updatedAt") != b.value("updatedAt")
                || a.value("lastMessageAt") != b.value("lastMessageAt")
                || a.value("title") != b.value("title")
                || a.value("snippet") != b.value("snippet")
                || a.value("messageCount") != b.value("messageCount")
                || a.value("peer") != b.value("peer")
                || a.value("projectId") != b.value("projectId")) {
                same = false;
                break;
            }
        }
    }
    if (same)
        return;
    m_sessions = list;
    applyRows(computeRows());
}

void SessionListModel::toggleSection(const QString &key)
{
    if (key.isEmpty())
        return;
    if (m_collapsed.contains(key))
        m_collapsed.remove(key);
    else
        m_collapsed.insert(key);
    applyRows(computeRows());
    emit collapsedChanged();
}

QStringList SessionListModel::collapsedSections() const
{
    QStringList keys;
    keys.reserve(m_collapsed.size());
    for (const QString &k : m_collapsed)
        keys << k;
    return keys;
}

void SessionListModel::setCollapsedSections(const QStringList &keys)
{
    const QSet<QString> next(keys.constBegin(), keys.constEnd());
    if (next == m_collapsed)
        return;
    m_collapsed = next;
    applyRows(computeRows());
}

QString SessionListModel::cwdFor(const QString &sessionId) const
{
    for (const auto &v : m_sessions) {
        if (v.toMap().value("sessionId").toString() == sessionId)
            return v.toMap().value("cwd").toString();
    }
    return {};
}
