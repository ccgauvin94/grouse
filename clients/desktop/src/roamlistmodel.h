#ifndef ROAMLISTMODEL_H
#define ROAMLISTMODEL_H

#include <QAbstractListModel>
#include <QVariantList>

/** Sidebar model for the Roam tab: one header row per active roam endpoint
 *  with its sessions beneath it (drop-down style, mirroring the main
 *  SessionListModel's header/session rows). Sessions carry their peer's label
 *  so opening one can route to the right connection.
 *
 *  Updates are INCREMENTAL: a status flip or a toggle emits dataChanged over the
 *  affected peer's row slice, insert/remove rows carry structural changes, and
 *  only clear() resets. A reset rebuilt every sidebar delegate — measured as a
 *  visible stall for a single chevron click.
 */
class RoamListModel : public QAbstractListModel
{
    Q_OBJECT
public:
    enum Roles {
        RowTypeRole = Qt::UserRole + 1,   // "header" | "session"
        LabelRole,                        // peer label (header + session rows)
        StatusRole,                       // header: connection status text
        ConnectedRole,                    // header: bool
        SessionIdRole,                    // session rows
        TitleRole,
        SnippetRole,
        MessageCountRole,
        CwdRole,
        ExpandedRole,                     // header: drop-down open?
        DevRole,                          // session: started in `dev` mode
        CachedRole,                       // session: paint-only directory cache
    };

    struct Peer {
        QString label;
        QString status;
        bool connected = false;
        bool expanded = false;
        QVariantList sessions;   // session maps (sessionId/title/snippet/messageCount)
    };

    explicit RoamListModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = QModelIndex()) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    // ---- peer lifecycle ----------------------------------------------------
    void addPeer(const QString &label);
    void setPeerStatus(const QString &label, const QString &status, bool connected);
    void setPeerSessions(const QString &label, const QVariantList &sessions);
    void removePeer(const QString &label);
    void clear();
    /** Row index of a peer's header row, or -1. */
    int headerRow(const QString &label) const;
    /** Is this peer's wire up? Answers "is there a wire for the chat on screen?"
     *  for a peer-owned session, where the main connection's `online` is not. */
    bool peerConnected(const QString &label) const;
    /** Toggle a peer's drop-down. */
    void togglePeer(const QString &label);

private:
    /// First flat row index of the peer at `peerIndex`.
    int peerFirstRow(int peerIndex) const;
    /// Rows the peer occupies: its header plus its sessions when expanded.
    int peerRowCount(int peerIndex) const;

    QList<Peer> m_peers;
};

#endif // ROAMLISTMODEL_H
