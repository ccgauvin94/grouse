#include "roamlistmodel.h"

RoamListModel::RoamListModel(QObject *parent)
    : QAbstractListModel(parent)
{
}

int RoamListModel::rowCount(const QModelIndex &parent) const
{
    if (parent.isValid())
        return 0;
    int rows = 0;
    for (const Peer &p : m_peers)
        rows += 1 + (p.expanded ? p.sessions.size() : 0);
    return rows;
}

QHash<int, QByteArray> RoamListModel::roleNames() const
{
    return {
        {RowTypeRole, "rowType"},
        {LabelRole, "label"},
        {StatusRole, "status"},
        {ConnectedRole, "connected"},
        {SessionIdRole, "sessionId"},
        {TitleRole, "title"},
        {SnippetRole, "snippet"},
        {MessageCountRole, "messageCount"},
        {CwdRole, "cwd"},
        {ExpandedRole, "expanded"},
        {DevRole, "dev"},
        {CachedRole, "cached"},
    };
}

QVariant RoamListModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid())
        return QVariant();
    int row = index.row();
    for (const Peer &p : m_peers) {
        if (row == 0) {
            // header row
            switch (role) {
            case RowTypeRole: return QStringLiteral("header");
            case LabelRole: return p.label;
            case StatusRole: return p.status;
            case ConnectedRole: return p.connected;
            case ExpandedRole: return p.expanded;
            // The delegate is ONE Item hosting both branches; the hidden branch still
            // evaluates its bindings, so a header row reads the session column's roles.
            // Returning QVariant() there made QML warn "Unable to assign [undefined]"
            // for every header and buried real binding failures in that noise.
            case TitleRole: return p.label;
            case SnippetRole: return QString();
            case MessageCountRole: return p.sessions.size();
            case CwdRole: return QString();
            case DevRole: return false;             // a peer is not a mode
            case CachedRole: return false;
            case SessionIdRole: return QString();   // a header is a peer, not a chat
            default: return QVariant();
            }
        }
        --row;
        if (p.expanded && row < p.sessions.size()) {
            const QVariantMap s = p.sessions.at(row).toMap();
            switch (role) {
            case RowTypeRole: return QStringLiteral("session");
            case LabelRole: return p.label;
            // Coerced, not passed through: a peer's session map may simply not carry a
            // key (an older core, a chat with no snippet yet), and raw s.value() then
            // hands QML an invalid QVariant — the same "undefined" leak as the roles
            // above, just from the data side.
            case SessionIdRole: return s.value(QStringLiteral("sessionId")).toString();
            case TitleRole: return s.value(QStringLiteral("title")).toString();
            case SnippetRole: return s.value(QStringLiteral("snippet")).toString();
            case MessageCountRole: return s.value(QStringLiteral("messageCount")).toInt();
            case CwdRole: return s.value(QStringLiteral("cwd")).toString();
            // A dev session, from the core's derived `mode` (the `grouse.mode` tag).
            // The peer never returns a tag on a row, so the core learns it by asking
            // which sessions match, and stamps an effective mode on every row.
            case DevRole:
                return s.value(QStringLiteral("mode")).toString() == QLatin1String("dev");
            case CachedRole: return s.value(QStringLiteral("cached")).toBool();
            // Same reason as the header branch: a session row still evaluates the
            // hidden header's `status` bindings, so these must be defined too.
            case StatusRole: return p.status;
            case ConnectedRole: return p.connected;
            case ExpandedRole: return false;   // only a peer header expands
            default: return QVariant();
            }
        }
        row -= p.expanded ? p.sessions.size() : 0;
    }
    return QVariant();
}

int RoamListModel::peerFirstRow(int peerIndex) const
{
    int row = 0;
    for (int i = 0; i < peerIndex && i < m_peers.size(); ++i)
        row += peerRowCount(i);
    return row;
}

int RoamListModel::peerRowCount(int peerIndex) const
{
    if (peerIndex < 0 || peerIndex >= m_peers.size())
        return 0;
    const Peer &p = m_peers.at(peerIndex);
    return 1 + (p.expanded ? p.sessions.size() : 0);
}

void RoamListModel::addPeer(const QString &label)
{
    for (const Peer &p : m_peers)
        if (p.label == label)
            return;
    Peer p;
    p.label = label;
    p.status = QStringLiteral("connecting…");
    const int at = rowCount();
    beginInsertRows(QModelIndex(), at, at);
    m_peers.append(p);
    endInsertRows();
}

void RoamListModel::setPeerStatus(const QString &label, const QString &status, bool connected)
{
    for (int i = 0; i < m_peers.size(); ++i) {
        Peer &p = m_peers[i];
        if (p.label != label)
            continue;
        p.status = status;
        p.connected = connected;
        const int first = peerFirstRow(i);
        // Both the header and every session row read the peer's status.
        emit dataChanged(index(first), index(first + peerRowCount(i) - 1),
                         {StatusRole, ConnectedRole});
        return;
    }
}

bool RoamListModel::peerConnected(const QString &label) const
{
    for (const Peer &p : m_peers)
        if (p.label == label)
            return p.connected;
    return false;
}

void RoamListModel::setPeerSessions(const QString &label, const QVariantList &sessions)
{
    for (int i = 0; i < m_peers.size(); ++i) {
        Peer &p = m_peers[i];
        if (p.label != label)
            continue;
        const int header = peerFirstRow(i);
        const int oldChildren = p.expanded ? p.sessions.size() : 0;
        if (oldChildren > 0) {
            beginRemoveRows(QModelIndex(), header + 1, header + oldChildren);
            p.sessions.clear();
            endRemoveRows();
        }
        p.sessions = sessions;
        if (p.expanded && !sessions.isEmpty()) {
            beginInsertRows(QModelIndex(), header + 1, header + sessions.size());
            endInsertRows();
        }
        emit dataChanged(index(header), index(header), {MessageCountRole});
        return;
    }
}

void RoamListModel::removePeer(const QString &label)
{
    for (int i = 0; i < m_peers.size(); ++i) {
        if (m_peers.at(i).label != label)
            continue;
        const int first = peerFirstRow(i);
        const int count = peerRowCount(i);
        beginRemoveRows(QModelIndex(), first, first + count - 1);
        m_peers.removeAt(i);
        endRemoveRows();
        return;
    }
}

void RoamListModel::clear()
{
    if (m_peers.isEmpty())
        return;
    beginResetModel();
    m_peers.clear();
    endResetModel();
}

int RoamListModel::headerRow(const QString &label) const
{
    for (int i = 0; i < m_peers.size(); ++i)
        if (m_peers.at(i).label == label)
            return peerFirstRow(i);
    return -1;
}

void RoamListModel::togglePeer(const QString &label)
{
    for (int i = 0; i < m_peers.size(); ++i) {
        Peer &p = m_peers[i];
        if (p.label != label)
            continue;
        const int header = peerFirstRow(i);
        const int n = p.sessions.size();
        if (p.expanded) {
            if (n > 0) {
                beginRemoveRows(QModelIndex(), header + 1, header + n);
                p.expanded = false;
                endRemoveRows();
            } else {
                p.expanded = false;
            }
        } else if (n > 0) {
            beginInsertRows(QModelIndex(), header + 1, header + n);
            p.expanded = true;
            endInsertRows();
        } else {
            p.expanded = true;
        }
        // The chevron flips on the header row only.
        emit dataChanged(index(header), index(header), {ExpandedRole});
        return;
    }
}
