#pragma once

#include <QAbstractListModel>
#include <QHash>
#include <QSet>
#include <QStringList>
#include <QVariantList>

/**
 * The sidebar's session list as a proper QAbstractListModel with explicit role
 * names. Feeding a raw QVariantList straight to a ListView leaves role names at
 * the mercy of QML's case handling (lowercasing), which is how `messageCount`
 * silently read as undefined. Explicit roles remove that ambiguity.
 *
 * The model emits a FLAT display list: one header row per group (project /
 * unfiled "Chats" / remote peer), each followed by its sessions unless that
 * group is collapsed. Headers carry `header=true` plus `title`/`count`/
 * `collapsed`; session rows carry the session fields.
 */
class SessionListModel : public QAbstractListModel
{
    Q_OBJECT
public:
    enum Role {
        TitleRole = Qt::UserRole + 1,
        MessageCountRole,
        SessionIdRole,
        CwdRole,
        PeerRole,
        SnippetRole,
        ProjectIdRole,
        SectionRole,
        HeaderRole,       // true for group header rows
        CollapsedRole,    // header rows: is this group collapsed?
        CountRole,        // header rows: number of sessions in the group
        DevRole,          // `grouse.mode` is dev: the "<>" marker in the drawer
        ArchivedRole,     // the server archived it: the row dims, the menu restores
        CachedRole,       // paint-only directory cache, not a fresh server row
    };

    /** Display-row count. QAbstractItemModel::rowCount is not callable from QML,
     *  and the sidebar's arrow keys need the bounds of the flat row list. */
    Q_PROPERTY(int count READ count NOTIFY countChanged)

    explicit SessionListModel(QObject *parent = nullptr);

    int count() const { return m_rows.size(); }

    int rowCount(const QModelIndex &parent = QModelIndex()) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    /** Replace the whole list (thin client: the server is the source of truth). */
    void setSessions(const QVariantList &list);

    /** Project list used to order/name the sidebar's project groups. */
    void setProjects(const QVariantList &projects);

    /** cwd of a session id, for session/load (never guess it). Fallback via search. */
    Q_INVOKABLE QString cwdFor(const QString &sessionId) const;

    /** Keyboard navigation reads the FLAT display list: is this row a group header,
     *  and which session does it stand for. Roles are not addressable from QML, so
     *  the two questions the arrow keys ask are answered here. */
    Q_INVOKABLE bool headerAt(int row) const;
    Q_INVOKABLE QString sessionIdAt(int row) const;

    /** Collapse/expand the group with the given section key ("proj:x", "chats", "peer:y"). */
    Q_INVOKABLE void toggleSection(const QString &key);

    /** Filter the drawer by title/snippet (case-insensitive). While a filter is set,
     *  groups with no match are dropped and collapse is ignored — the matches are the
     *  point, and a collapsed group would hide them. Empty restores the tree. */
    Q_INVOKABLE void setFilter(const QString &text);
    QString filter() const { return m_filter; }

    /** Every section key the user has collapsed — the sidebar state Manager
     *  persists across launches so the tree opens the way it was left. */
    QStringList collapsedSections() const;
    /** Restore a previously persisted set of collapsed keys (no signal — this is
     *  the restore, not a user change). */
    void setCollapsedSections(const QStringList &keys);

signals:
    /** The collapsed set changed, so the owner can persist it. */
    void collapsedChanged();
    void countChanged();

private:
    /** Compute the flat display rows (group headers + sessions) WITHOUT touching
     *  the model, so callers can diff against what is published. */
    QList<QVariantMap> computeRows() const;
    /** Land `rows` incrementally (inserts/moves/removes + dataChanged). The only
     *  route from new data to the view: a reset here is what made the sidebar
     *  jump to the top on every session-list refresh. */
    void applyRows(const QList<QVariantMap> &rows);
    /** A stable identity for a flat row: header rows are their section key,
     *  session rows their sessionId (unique in the merged list). */
    static QString rowKey(const QVariantMap &row);

    QVariantList m_sessions;
    // projectId -> display name; order of projects by name for stable grouping.
    QHash<QString, QString> m_projectNames;
    QStringList m_projectOrder;
    // Section keys the user collapsed; their sessions are hidden until expanded.
    QSet<QString> m_collapsed;
    // The drawer's search text; empty is the whole tree.
    QString m_filter;
    // Flat display rows (group headers interleaved with session rows).
    QList<QVariantMap> m_rows;
};
