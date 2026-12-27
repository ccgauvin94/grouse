// SPDX-License-Identifier: AGPL-3.0-or-later
// The chat page's scroll policy, exercised over the REAL ChatPage.qml with a
// stub Mgr and the real MessageListModel.
//
// The views whose scrolling was wrong 2026-12-19 were ListView geometry and the
// follow flag:
//  - a ListView that estimates uncreated rows from the visible average left
//    contentY tens of thousands of pixels past contentHeight (and atYEnd stale
//    true while the view was short of the end), so the pin fought the wheel;
//  - the new shell model realizes every row (so contentHeight is exact) but
//    builds each bubble only near the viewport.
// This pins the observable rules that follow from it: a chat opens at the end, a
// growing reply keeps the end, scrolling up turns following off, content growing
// below does not drag the reader, and a prepended page / a return to a chat
// holds the row the reader was on.
#include <QtTest>
#include <QElapsedTimer>
#include <QFile>
#include <QJSValue>
#include <QQmlContext>
#include <QQmlEngine>
#include <QQuickItem>
#include <QQuickView>
#include <QtQml>

#include <cmath>
#include <functional>

#include "messagelistmodel.h"

class ChatMgrStub : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QObject *messageModel READ messageModel CONSTANT)
    Q_PROPERTY(QString currentSessionId READ currentSessionId NOTIFY currentSessionChanged)
    Q_PROPERTY(QString currentSessionTitle READ currentSessionTitle NOTIFY currentSessionChanged)
    Q_PROPERTY(QString currentThreadLabel READ currentThreadLabel NOTIFY currentThreadLabelChanged)
    Q_PROPERTY(QString activeRunId READ activeRunId NOTIFY changed)
    Q_PROPERTY(QString compactionStatus READ compactionStatus NOTIFY changed)
    Q_PROPERTY(QString status READ status NOTIFY changed)
    Q_PROPERTY(bool compacting READ compacting NOTIFY changed)
    Q_PROPERTY(bool debugTools READ debugTools NOTIFY changed)
    Q_PROPERTY(bool itemHasOlder READ itemHasOlder NOTIFY itemWindowChanged)
    Q_PROPERTY(bool onAssistant READ onAssistant NOTIFY changed)
    Q_PROPERTY(bool online READ online NOTIFY onlineChanged)
    Q_PROPERTY(bool prompting READ prompting NOTIFY promptingChanged)
    Q_PROPERTY(bool reloading READ reloading NOTIFY changed)
    Q_PROPERTY(bool wireUpForCurrentChat READ wireUpForCurrentChat NOTIFY changed)
    Q_PROPERTY(int contextSize READ contextSize NOTIFY changed)
    Q_PROPERTY(int contextUsed READ contextUsed NOTIFY changed)
    Q_PROPERTY(int replayLoaded READ replayLoaded NOTIFY changed)
    Q_PROPERTY(int replayTotal READ replayTotal NOTIFY changed)
    Q_PROPERTY(QVariantList availableCommands READ availableCommands NOTIFY changed)
    Q_PROPERTY(QVariantList config READ config NOTIFY configChanged)
    Q_PROPERTY(QVariantList myDayHanded READ myDayHanded NOTIFY changed)
    Q_PROPERTY(QVariantList myDayOpen READ myDayOpen NOTIFY changed)
    Q_PROPERTY(bool tasksLoaded READ tasksLoaded NOTIFY changed)
    Q_PROPERTY(QVariantList queuedSends READ queuedSends NOTIFY changed)
    Q_PROPERTY(QVariantList tools READ tools NOTIFY changed)
    Q_PROPERTY(QVariantMap pinnedApps READ pinnedApps NOTIFY changed)
    Q_PROPERTY(QVariantMap roamPinRefusal READ roamPinRefusal NOTIFY roamPinRefusalChanged)
    Q_PROPERTY(QVariantList activity READ activity NOTIFY changed)
    Q_PROPERTY(QVariantList toolGroups READ toolGroups NOTIFY changed)
    Q_PROPERTY(QVariantList contextReport READ contextReport NOTIFY changed)
    Q_PROPERTY(QVariantMap contextReportTotal READ contextReportTotal NOTIFY changed)
    Q_PROPERTY(bool contextReportPending READ contextReportPending NOTIFY changed)
public:
    explicit ChatMgrStub(QObject *parent = nullptr)
        : QObject(parent)
        , m_model(new MessageListModel(this))
    {
    }

    QObject *messageModel() const { return m_model; }
    MessageListModel *model() const { return m_model; }

    QString currentSessionId() const { return m_currentSessionId; }
    QString currentSessionTitle() const { return m_currentSessionTitle; }
    QString currentThreadLabel() const { return {}; }
    QString activeRunId() const { return {}; }
    QString compactionStatus() const { return {}; }
    QString status() const { return m_status; }
    bool compacting() const { return false; }
    bool debugTools() const { return false; }
    bool itemHasOlder() const { return m_itemHasOlder; }
    bool onAssistant() const { return false; }
    bool online() const { return m_online; }
    bool prompting() const { return m_prompting; }
    bool reloading() const { return false; }
    bool wireUpForCurrentChat() const { return m_online; }
    int contextSize() const { return 0; }
    int contextUsed() const { return 0; }
    int replayLoaded() const { return 0; }
    int replayTotal() const { return 0; }
    QVariantList availableCommands() const { return {}; }
    QVariantList config() const { return {}; }
    QVariantList myDayHanded() const { return {}; }
    QVariantList myDayOpen() const { return {}; }
    bool tasksLoaded() const { return false; }
    QVariantList queuedSends() const { return {}; }
    QVariantList tools() const { return {}; }
    QVariantMap pinnedApps() const { return {}; }
    QVariantMap roamPinRefusal() const { return {}; }
    QVariantList activity() const { return {}; }
    QVariantList toolGroups() const { return {}; }
    QVariantList contextReport() const { return {}; }
    QVariantMap contextReportTotal() const { return {}; }
    bool contextReportPending() const { return false; }

    // ---- test control ----------------------------------------------------
    /// Mirror an open as the controller + core paint do: the session id changes
    /// first (ChatPage starts waiting for the paint), then the paint lands
    /// (applyRows + transcriptPainted), then the coalesced messagesChanged.
    void openChat(const QString &id, const QString &stamp, const QList<QVariantMap> &rows)
    {
        m_currentSessionId = id;
        m_currentSessionTitle = id;
        m_stamps.insert(id, stamp);
        emit currentSessionChanged();
        // Mirror TranscriptProjection::flushPaint: a paint for another chat (or
        // one that drops rows) resets the model, because applyRows' tail removal
        // corrupts the ListView layout while scrolled.
        if (id != m_paintedChat || rows.size() < m_model->count())
            m_model->replaceAll(rows);
        else
            m_model->applyRows(rows);
        m_paintedChat = id;
        emit transcriptPainted();
        emit messagesChanged();
    }
    void pushOlder(const QList<QVariantMap> &rows)
    {
        m_model->prepend(rows);
        emit olderRowsPrepended(rows.size());
    }
    void setStamp(const QString &id, const QString &stamp) { m_stamps.insert(id, stamp); }
    void setOnline(bool on)
    {
        if (m_online == on)
            return;
        m_online = on;
        emit onlineChanged();
    }
    void setPrompting(bool on)
    {
        if (m_prompting == on)
            return;
        m_prompting = on;
        emit promptingChanged();
    }
    void setItemHasOlder(bool on)
    {
        if (m_itemHasOlder == on)
            return;
        m_itemHasOlder = on;
        emit itemWindowChanged();
    }

    // ---- Mgr invokables ChatPage may call ---------------------------------
    Q_INVOKABLE QString sessionStamp(const QString &id) const { return m_stamps.value(id); }
    Q_INVOKABLE void timingMark(const QString &text) { m_marks << text; }
    Q_INVOKABLE void loadOlder(int count) { m_loadOlderCalls << count; }
    Q_INVOKABLE QVariantList filterConfiguredProviders(const QVariantList &choices, const QString &)
    {
        return choices;
    }
    Q_INVOKABLE bool inlineAppsEnabled() const { return false; }
    Q_INVOKABLE bool linkAllowed(const QString &) const { return false; }
    Q_INVOKABLE bool visionOk(const QString &) const { return true; }
    Q_INVOKABLE bool appPinned(const QString &) const { return false; }
    Q_INVOKABLE QString issueLabel(const QString &) const { return {}; }
    Q_INVOKABLE QString threadName(const QString &label) const { return label; }
    Q_INVOKABLE QString turnDiag(const QString &) const { return {}; }
    Q_INVOKABLE QString fileCardKey(const QString &sid, const QString &path) const
    {
        return sid + QLatin1Char('\n') + path;
    }
    Q_INVOKABLE QString highlightCode(const QString &code, const QString &, const QString &,
                                      const QString &, const QString &, const QString &) const
    {
        return code;
    }
    Q_INVOKABLE QString rowMeta(const QVariant &, bool) const { return {}; }
    Q_INVOKABLE QVariantMap attachmentCard(const QVariant &) const { return {}; }
    Q_INVOKABLE QVariantMap serverFileCard(const QString &name, const QString &mime, int) const
    {
        return QVariantMap{{QStringLiteral("name"), name}, {QStringLiteral("mime"), mime}};
    }
    Q_INVOKABLE QVariantList roamCardPins() const { return m_pins; }
    void setPinnedCards(const QVariantList &rows) { m_pins = rows; }
    Q_INVOKABLE QVariantList clipboardAttachmentFiles() const { return {}; }
    Q_INVOKABLE QVariantList pickAttachmentFiles() const { return {}; }
    Q_INVOKABLE void allowImagesForModel(const QString &) {}
    Q_INVOKABLE void cancelQueued(const QString &) {}
    Q_INVOKABLE void cancelTurn() {}
    Q_INVOKABLE void clearRoamCardPin(const QString &, const QString &) {}
    Q_INVOKABLE void copyToClipboard(const QString &) {}
    Q_INVOKABLE void dismissRoamPinRefusal() {}
    Q_INVOKABLE void fetchFile(const QString &, const QString &, const QString &, const QString &,
                               const QString &) {}
    Q_INVOKABLE void newChat() {}
    Q_INVOKABLE void openAppInHtml(const QString &) {}
    Q_INVOKABLE void openLocalFile(const QString &) {}
    Q_INVOKABLE void pinApp(const QString &, const QString &) {}
    Q_INVOKABLE void redialRoamPeer(const QString &) {}
    Q_INVOKABLE void refreshSession() {}
    Q_INVOKABLE void refreshTasks() {}
    Q_INVOKABLE void reloadSessionFromStart() {}
    Q_INVOKABLE void sendPrompt(const QString &, const QVariantList &) {}
    Q_INVOKABLE void setConfigOption(const QString &, const QString &) {}
    Q_INVOKABLE void setPinRatio(const QString &, double) {}
    Q_INVOKABLE int sidebarWidth() const { return 320; }
    Q_INVOKABLE void setSidebarWidth(int) {}
    Q_INVOKABLE int sidePanelWidth() const { return 340; }
    Q_INVOKABLE void setSidePanelWidth(int) {}
    Q_INVOKABLE QVariantMap panelSectionWeights() const
    {
        return {{QStringLiteral("context"), 1.0}, {QStringLiteral("tools"), 1.0},
                {QStringLiteral("activity"), 1.0}};
    }
    Q_INVOKABLE void setPanelSectionWeights(const QVariantMap &) {}
    Q_INVOKABLE void steerQueued(const QString &) {}
    Q_INVOKABLE void unpinApp(const QString &) {}
    // ChatSidePanel / ContextBreakdown / AssistantBoard read these at load.
    Q_INVOKABLE void setActivityVisible(bool) {}
    Q_INVOKABLE void refreshActivity() {}
    Q_INVOKABLE void refreshToolGroups() {}
    Q_INVOKABLE void compactConversation() {}
    Q_INVOKABLE void requestContextReport() {}
    Q_INVOKABLE void refreshContextReport() {}
    Q_INVOKABLE void discoverToolGroup(const QString &) {}
    Q_INVOKABLE void setSessionExtensionEnabled(const QString &, bool) {}
    Q_INVOKABLE void setSessionToolEnabled(const QString &, const QString &, bool) {}
    Q_INVOKABLE void discussItem(const QString &, const QString &, const QString &) {}
    Q_INVOKABLE void openMyDay() {}
    Q_INVOKABLE void rowSnoozed(const QVariantMap &) {}

    QStringList marks() const { return m_marks; }
    QList<int> loadOlderCalls() const { return m_loadOlderCalls; }

signals:
    void currentSessionChanged();
    void currentThreadLabelChanged();
    void configChanged();
    void providersChanged();
    void messagesChanged();
    void transcriptPainted();
    void olderRowsPrepended(int count);
    void onlineChanged();
    void roamPinRefusalChanged();
    void promptingChanged();
    void draftRequested(const QString &text);
    void fileEvent(const QString &json);
    void itemWindowChanged();
    void changed();

private:
    MessageListModel *m_model = nullptr;
    QString m_currentSessionId;
    QString m_paintedChat;
    QString m_currentSessionTitle;
    QString m_status;
    bool m_online = true;
    bool m_prompting = false;
    bool m_itemHasOlder = false;
    QHash<QString, QString> m_stamps;
    QStringList m_marks;
    QList<int> m_loadOlderCalls;
    QVariantList m_pins;
};

namespace {

QVariantMap textRow(const QString &id, const QString &role, int seq, int lines,
                    const QString &extra = QString())
{
    QStringList parts;
    for (int i = 0; i < lines; ++i)
        parts << QStringLiteral("row %1 line %2").arg(id).arg(i);
    if (!extra.isEmpty())
        parts << extra;
    QVariantMap row;
    row[QStringLiteral("id")] = id;
    row[QStringLiteral("role")] = role;
    row[QStringLiteral("text")] = parts.join(QLatin1Char('\n'));
    row[QStringLiteral("html")] = QString();
    row[QStringLiteral("seq")] = seq;
    return row;
}

QList<QVariantMap> tallChat(int count, const QString &prefix = QStringLiteral("r"))
{
    QList<QVariantMap> rows;
    for (int i = 0; i < count; ++i) {
        const QString role = (i % 2 == 0) ? QStringLiteral("user") : QStringLiteral("agent");
        const int lines = 12 + (i * 7) % 18;
        rows << textRow(QStringLiteral("%1%2").arg(prefix).arg(i), role, i + 1, lines);
    }
    return rows;
}

double num(QObject *o, const char *prop) { return o->property(prop).toDouble(); }
bool flag(QObject *o, const char *prop) { return o->property(prop).toBool(); }
QString text(QObject *o, const char *prop) { return o->property(prop).toString(); }

double maxY(QQuickItem *list)
{
    return std::max(0.0, num(list, "contentHeight") - list->height());
}

/// The row SHELLS in layout order (the shells inside the transcript's Column;
/// the waiting footer is not one — it has no rowKey).
QList<QQuickItem *> rowShells(QQuickItem *list)
{
    QList<QQuickItem *> out;
    QQuickItem *content = list->property("contentItem").value<QQuickItem *>();
    if (!content)
        return out;
    for (QQuickItem *child : content->childItems()) {
        if (child->property("rowKey").isValid()) {
            out << child;
            continue;
        }
        for (QQuickItem *gc : child->childItems())
            if (gc->property("rowKey").isValid())
                out << gc;
    }
    return out;
}

QVariantMap rowHeights(QObject *page)
{
    const QVariant v = page->property("rowHeights");
    if (v.userType() == qMetaTypeId<QJSValue>())
        return v.value<QJSValue>().toVariant().toMap();
    return v.toMap();
}

double heightFor(QObject *page, const QString &id)
{
    QVariant out;
    if (!QMetaObject::invokeMethod(page, "rowHeightFor", Q_RETURN_ARG(QVariant, out),
                                   Q_ARG(QVariant, QVariant(id))))
        return -1;
    return out.toDouble();
}

QQuickItem *findTranscript(QObject *page, QObject *model)
{
    Q_UNUSED(model);
    return page->findChild<QQuickItem *>(QStringLiteral("transcriptView"));
}

bool waitUntil(const std::function<bool()> &pred, int timeoutMs = 6000)
{
    QElapsedTimer t;
    t.start();
    while (t.elapsed() < timeoutMs) {
        if (pred())
            return true;
        QTest::qWait(20);
    }
    return pred();
}

bool waitStable(QQuickItem *list, int settleMs = 250, int timeoutMs = 6000)
{
    QElapsedTimer t;
    t.start();
    double lastH = -1, lastY = -1;
    int stable = 0;
    while (t.elapsed() < timeoutMs) {
        const double h = num(list, "contentHeight");
        const double y = num(list, "contentY");
        if (std::abs(h - lastH) < 0.5 && std::abs(y - lastY) < 0.5)
            ++stable;
        else
            stable = 0;
        lastH = h;
        lastY = y;
        if (stable * 25 >= settleMs)
            return true;
        QTest::qWait(25);
    }
    return false;
}

bool waitIdle(QObject *page, QQuickItem *list)
{
    const bool idle = waitUntil([&] {
        return !flag(page, "awaitingTranscriptPaint") && !flag(page, "pendingFirstScroll")
               && !flag(page, "pendingRestore");
    });
    if (!idle)
        return false;
    return waitStable(list);
}

/// A real user drag on the transcript (pointer press, move, pause, release):
/// Flickable raises dragging/moving, which is what the page treats as a scroll.
bool dragList(QQuickView &view, QQuickItem *list, int dy)
{
    QWindow *win = &view;
    // Press on the empty strip left of the bubbles, inside BOTH the list and the
    // window (a standalone ChatPage can lay out taller than a small window).
    const QRectF listInScene = list->mapRectToScene(QRectF(0, 0, list->width(), list->height()));
    const QRectF visible = listInScene.intersected(QRectF(0, 0, view.width(), view.height()));
    if (visible.height() < 160)
        return false;
    const int startY = int(std::clamp(visible.center().y(), visible.top() + 60.0,
                                      visible.bottom() - 60.0));
    const int endY = std::clamp(startY + dy, int(visible.top()) + 4,
                                int(visible.bottom()) - 4);
    const QPoint start(int(visible.left()) + 6, startY);
    const QPoint end(start.x(), endY);
    QTest::mousePress(win, Qt::LeftButton, Qt::NoModifier, start);
    const int steps = 8;
    for (int i = 1; i <= steps; ++i) {
        QTest::mouseMove(win, start + (end - start) * i / steps);
        QTest::qWait(12);
    }
    QTest::qWait(150);      // settle the pointer first: no flick after release
    QTest::mouseRelease(win, Qt::LeftButton, Qt::NoModifier, end);
    QTest::qWait(80);
    return true;
}

bool setupView(QQuickView &view, ChatMgrStub &stub)
{
    static bool singletonRegistered = false;
    if (!singletonRegistered) {
        qmlRegisterSingletonType(QUrl::fromLocalFile(QStringLiteral(GROUSE_UI_DIR)
                                                     + QStringLiteral("/GrouseTheme.qml")),
                                 "Grouse", 1, 0, "Theme");
        singletonRegistered = true;
    }
    view.engine()->rootContext()->setContextProperty(QStringLiteral("Mgr"), &stub);
    view.setResizeMode(QQuickView::SizeRootObjectToView);
    view.resize(1000, 1000);
    view.setSource(QUrl::fromLocalFile(QStringLiteral(GROUSE_UI_DIR)
                                       + QStringLiteral("/ChatPage.qml")));
    if (view.status() != QQuickView::Ready) {
        qWarning() << view.errors();
        return false;
    }
    view.show();
    return waitUntil([&] { return view.isExposed(); }, 3000);
}

} // namespace

class TstChatPage : public QObject
{
    Q_OBJECT

private slots:
    void openAtEndAndFollowsGrowth();
    void scrollingUpStopsFollowing();
    void contentAboveKeepsViewportSteady();
    void prependWhileAwayHoldsRow();
    void returningToChatRestoresAnchor();
    void composerOmitsPresetsAndTopLevelRoamPins();
    void roamCardDialogScopesToEndpoint();
};

void TstChatPage::openAtEndAndFollowsGrowth()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QQuickItem *list = findTranscript(page, stub.model());
    QVERIFY2(list, "ChatPage's transcript view was not found");

    auto rows = tallChat(12);
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rows);
    QVERIFY(waitIdle(page, list));
    QVERIFY2(flag(page, "bodiesEnabled"), "row bodies never re-enabled after the landing");
    QVERIFY2(flag(page, "pinnedToEnd"),
             qPrintable(QStringLiteral("opening a chat did not pin to the end: y=%1 max=%2 ch=%3 h=%4 bodies=%5 marks=[%6]")
                            .arg(num(list, "contentY")).arg(maxY(list))
                            .arg(num(list, "contentHeight")).arg(list->height())
                            .arg(flag(page, "bodiesEnabled"))
                            .arg(stub.marks().join(QStringLiteral(" | ")))));
    QVERIFY2(std::abs(num(list, "contentY") - maxY(list)) <= 2.0,
             qPrintable(QStringLiteral("not at the bottom after open: y=%1 max=%2")
                            .arg(num(list, "contentY")).arg(maxY(list))));
    QVERIFY2(flag(page, "atEndOfList"), "the jump-to-bottom arrow is up at the end");
    // The layout is exact from y=0 and the newest row sits on the viewport's
    // bottom edge (a ListView whose delegate heights changed while scrolled left
    // every row shifted and the last row below the fold).
    const QList<QQuickItem *> sh = rowShells(list);
    QCOMPARE(sh.size(), rows.size());
    QVERIFY2(std::abs(sh.first()->y()) <= 1.0,
             qPrintable(QStringLiteral("the row layout origin drifted: first y=%1")
                            .arg(sh.first()->y())));
    QVERIFY2(std::abs((sh.last()->y() + sh.last()->height())
                          - (num(list, "contentY") + list->height())) <= 2.0,
             qPrintable(QStringLiteral("the newest row is not at the viewport bottom: rowBottom=%1 viewBottom=%2")
                            .arg(sh.last()->y() + sh.last()->height())
                            .arg(num(list, "contentY") + list->height())));

    // The body of the newest row is built and measured; the top of a tall chat is
    // not (the shell budget for unmeasured rows + the loaded band hold it out).
    const double fallback = num(page, "rowFallbackHeight");
    QVERIFY2(heightFor(page, QStringLiteral("r11")) != fallback,
             "the newest row's body was never built");
    QVERIFY2(heightFor(page, QStringLiteral("r0")) == fallback,
             "the top row's body was built while the view sits at the end");

    // A streaming reply grows the newest row: the end stays pinned.
    const QVariantMap grown = textRow(QStringLiteral("r11"), QStringLiteral("agent"), 12, 40);
    const double y0 = num(list, "contentY");
    stub.model()->update(11, grown);
    QVERIFY(waitUntil([&] { return num(list, "contentY") > y0 + 20; }));
    QVERIFY(waitIdle(page, list));
    QVERIFY2(flag(page, "pinnedToEnd"), "growth unpinned the follow");
    QVERIFY2(std::abs(num(list, "contentY") - maxY(list)) <= 2.0,
             qPrintable(QStringLiteral("growth left the view short of the end: y=%1 max=%2")
                            .arg(num(list, "contentY")).arg(maxY(list))));
    QVERIFY(flag(page, "atEndOfList"));
    const QList<QQuickItem *> shGrown = rowShells(list);
    QVERIFY(!shGrown.isEmpty());
    QVERIFY2(std::abs((shGrown.last()->y() + shGrown.last()->height())
                          - (num(list, "contentY") + list->height())) <= 2.0,
             qPrintable(QStringLiteral("growth left the newest row off the viewport bottom: rowBottom=%1 viewBottom=%2")
                            .arg(shGrown.last()->y() + shGrown.last()->height())
                            .arg(num(list, "contentY") + list->height())));

    // The pin is recorded in the page's own timing log.
    QVERIFY2(stub.marks().join(QLatin1Char('\n')).contains(QStringLiteral("opened chat-a at the end")),
             qPrintable(stub.marks().join(QLatin1Char('\n'))));
}

void TstChatPage::scrollingUpStopsFollowing()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QQuickItem *list = findTranscript(page, stub.model());
    QVERIFY(list);

    auto rows = tallChat(14);
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rows);
    QVERIFY(waitIdle(page, list));
    QVERIFY(flag(page, "pinnedToEnd"));

    // A user scroll up (a real drag; wheel and the scrollbar land the same way).
    QVERIFY(dragList(view, list, +320));
    QVERIFY(waitStable(list, 200));
    QVERIFY2(!flag(page, "pinnedToEnd"), "scrolling up did not stop following");
    QVERIFY2(!flag(page, "atEndOfList"), "the jump-to-bottom arrow stayed hidden while scrolled up");
    const double awayY = num(list, "contentY");
    QVERIFY2(awayY < maxY(list) - 100.0, "the view did not stay away from the end");

    // Content growing while away (the last row, below the viewport) must not
    // drag the reader: no pin, no jump.
    stub.model()->update(13, textRow(QStringLiteral("r13"), QStringLiteral("agent"), 14, 44));
    QVERIFY(waitStable(list, 200));
    QVERIFY2(!flag(page, "pinnedToEnd"), "growth below re-pinned the view");
    QVERIFY2(std::abs(num(list, "contentY") - awayY) <= 2.0,
             qPrintable(QStringLiteral("growth below moved the viewport: y=%1 was %2")
                            .arg(num(list, "contentY")).arg(awayY)));

    // Reaching the end again turns following back on, and growth pins.
    QVERIFY(dragList(view, list, -600));
    QVERIFY(waitUntil([&] { return flag(page, "pinnedToEnd"); }));
    QVERIFY(waitStable(list, 200));
    QVERIFY(flag(page, "atEndOfList"));
    const double y1 = num(list, "contentY");
    stub.model()->update(13, textRow(QStringLiteral("r13"), QStringLiteral("agent"), 14, 60));
    QVERIFY(waitUntil([&] { return num(list, "contentY") > y1 + 20; }));
    QVERIFY(waitStable(list));
    QVERIFY(flag(page, "pinnedToEnd"));
    QVERIFY2(std::abs(num(list, "contentY") - maxY(list)) <= 2.0,
             "following did not resume at the end");
}

void TstChatPage::contentAboveKeepsViewportSteady()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QQuickItem *list = findTranscript(page, stub.model());
    QVERIFY(list);

    auto rows = tallChat(16);
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rows);
    QVERIFY(waitIdle(page, list));

    // Scroll into the middle so rows live both above and below the viewport.
    int anchorRow = -1;
    for (int i = 0; i < 8 && anchorRow < 2; ++i) {
        QVERIFY(dragList(view, list, +280));
        QVERIFY(waitStable(list, 200));
        anchorRow = stub.model()->rowForId(text(page, "topRowId"));
    }
    QVERIFY(!flag(page, "pinnedToEnd"));
    const QString anchorId = text(page, "topRowId");
    const double anchorOffset = num(page, "topRowOffset");
    QVERIFY2(anchorRow >= 2,
             qPrintable(QStringLiteral("expected rows above the viewport, anchor=%1 row=%2")
                            .arg(anchorId).arg(anchorRow)));

    // Grow a row ABOVE the viewport: its new height shifts everything below it,
    // and the page must compensate so the reader's row stays where it was.
    const int aboveRow = anchorRow - 1;
    const QVariantMap before = stub.model()->row(aboveRow);
    const QString aboveId = before.value(QStringLiteral("id")).toString();
    stub.model()->update(aboveRow, textRow(aboveId, before.value(QStringLiteral("role")).toString(),
                                           before.value(QStringLiteral("seq")).toInt(),
                                           before.value(QStringLiteral("text")).toString()
                                               .count(QLatin1Char('\n')) + 1 + 14));
    QVERIFY(waitStable(list, 250));
    QVERIFY2(!flag(page, "pinnedToEnd"), "growing a row above re-pinned the view");
    QCOMPARE(text(page, "topRowId"), anchorId);
    QVERIFY2(std::abs(num(page, "topRowOffset") - anchorOffset) <= 2.0,
             qPrintable(QStringLiteral("the row at the top moved: offset=%1 was %2")
                            .arg(num(page, "topRowOffset")).arg(anchorOffset)));
}

void TstChatPage::prependWhileAwayHoldsRow()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QQuickItem *list = findTranscript(page, stub.model());
    QVERIFY(list);

    auto rows = tallChat(12);
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rows);
    QVERIFY(waitIdle(page, list));

    // Scroll away from the end (a real drag turns follow off), then place the view
    // near the top where loadOlder fires and capture the row at its top edge.
    QVERIFY(dragList(view, list, +340));
    QVERIFY(waitStable(list, 200));
    QVERIFY(!flag(page, "pinnedToEnd"));
    list->setProperty("contentY", 60.0);
    QVERIFY(waitStable(list, 150));
    QVERIFY(!flag(page, "pinnedToEnd"));
    const QString anchorId = text(page, "topRowId");
    const double anchorOffset = num(page, "topRowOffset");
    QVERIFY(!anchorId.isEmpty());
    QVERIFY2(stub.model()->rowForId(anchorId) < 4,
             qPrintable(QStringLiteral("expected to be near the top, anchor=%1 row=%2 y=%3")
                            .arg(anchorId).arg(stub.model()->rowForId(anchorId))
                            .arg(num(list, "contentY"))));
    const double beforeY = num(list, "contentY");

    QList<QVariantMap> older;
    for (int i = 0; i < 5; ++i)
        older << textRow(QStringLiteral("old-%1").arg(i), i % 2 ? QStringLiteral("user")
                                                                : QStringLiteral("agent"),
                         -(i + 1), 10 + i);
    stub.pushOlder(older);
    QVERIFY(waitStable(list, 300));
    QVERIFY2(!flag(page, "pinnedToEnd"), "a prepend while away re-pinned the view");
    QVERIFY2(num(list, "contentY") > beforeY,
             qPrintable(QStringLiteral("prepend did not move the view: y=%1 was %2 max=%3 ch=%4 top=%5 off=%6 was %7 marks=[%8]")
                            .arg(num(list, "contentY")).arg(beforeY).arg(maxY(list))
                            .arg(num(list, "contentHeight")).arg(text(page, "topRowId"))
                            .arg(num(page, "topRowOffset")).arg(anchorOffset)
                            .arg(stub.marks().join(QStringLiteral(" | ")))));
    QVERIFY2(text(page, "topRowId") == anchorId,
             qPrintable(QStringLiteral("prepend changed the top row: top=%1 row=%2 off=%3 y=%4 ch=%5 marks=[%6]")
                            .arg(text(page, "topRowId"))
                            .arg(stub.model()->rowForId(text(page, "topRowId")))
                            .arg(num(page, "topRowOffset")).arg(num(list, "contentY"))
                            .arg(num(list, "contentHeight"))
                            .arg(stub.marks().join(QStringLiteral(" | ")))));
    QVERIFY2(std::abs(num(page, "topRowOffset") - anchorOffset) <= 2.0,
             qPrintable(QStringLiteral("the anchor row moved within the viewport: offset=%1 was %2")
                            .arg(num(page, "topRowOffset")).arg(anchorOffset)));
    QVERIFY2(std::abs(rowShells(list).first()->y()) <= 1.0,
             "the prepended rows do not start at y=0");

    // A reader AT THE END stays there across a prepend.
    for (int i = 0; i < 12 && !flag(page, "pinnedToEnd"); ++i) {
        QVERIFY(dragList(view, list, -900));
        QVERIFY(waitStable(list, 120));
    }
    QVERIFY(waitUntil([&] { return flag(page, "pinnedToEnd"); }));
    QVERIFY(waitStable(list));
    QList<QVariantMap> more;
    for (int i = 0; i < 4; ++i)
        more << textRow(QStringLiteral("older-%1").arg(i), QStringLiteral("agent"), -(i + 10), 8);
    stub.pushOlder(more);
    QVERIFY(waitIdle(page, list));
    QVERIFY2(flag(page, "pinnedToEnd"), "a prepend at the end unpinned the view");
    QVERIFY2(std::abs(num(list, "contentY") - maxY(list)) <= 2.0,
             "a prepend at the end left the view short of the bottom");
}

void TstChatPage::returningToChatRestoresAnchor()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QQuickItem *list = findTranscript(page, stub.model());
    QVERIFY(list);

    auto rowsA = tallChat(14, QStringLiteral("a"));
    auto rowsB = tallChat(8, QStringLiteral("b"));
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rowsA);
    QVERIFY(waitIdle(page, list));

    // Leave chat A scrolled into its middle.
    QVERIFY(dragList(view, list, +300));
    QVERIFY(dragList(view, list, +240));
    QVERIFY(waitStable(list, 250));
    QVERIFY(!flag(page, "pinnedToEnd"));
    const QString anchorId = text(page, "topRowId");
    const double anchorOffset = num(page, "topRowOffset");
    QVERIFY(!anchorId.isEmpty());

    // To chat B: an unvisited chat opens at its end.
    stub.openChat(QStringLiteral("chat-b"), QStringLiteral("stamp-b"), rowsB);
    QVERIFY(waitIdle(page, list));
    QVERIFY2(flag(page, "pinnedToEnd"), "a first open of another chat did not land at the end");
    QVERIFY(std::abs(num(list, "contentY") - maxY(list)) <= 2.0);

    // Back to chat A with the same stamp: the saved anchor is restored — the same
    // row at the same offset from the viewport's top edge.
    stub.openChat(QStringLiteral("chat-a"), QStringLiteral("stamp-a"), rowsA);
    QVERIFY(waitIdle(page, list));
    QVERIFY2(!flag(page, "pinnedToEnd"), "returning to a scrolled-up chat re-pinned it");
    QCOMPARE(text(page, "topRowId"), anchorId);
    QVERIFY2(std::abs(num(page, "topRowOffset") - anchorOffset) <= 2.0,
             qPrintable(QStringLiteral("restored offset=%1 want %2 (y=%3 max=%4 ch=%5 top=%6 row=%7 marks=[%8])")
                            .arg(num(page, "topRowOffset")).arg(anchorOffset)
                            .arg(num(list, "contentY")).arg(maxY(list))
                            .arg(num(list, "contentHeight")).arg(text(page, "topRowId"))
                            .arg(stub.model()->rowForId(text(page, "topRowId")))
                            .arg(stub.marks().join(QStringLiteral(" | ")))));

    // Chat B remembered as "at the end" returns to the end.
    stub.openChat(QStringLiteral("chat-b"), QStringLiteral("stamp-b"), rowsB);
    QVERIFY(waitIdle(page, list));
    QVERIFY(flag(page, "pinnedToEnd"));
    QVERIFY2(std::abs(num(list, "contentY") - maxY(list)) <= 2.0,
             qPrintable(QStringLiteral("restored-at-end chat short of the bottom: y=%1 max=%2 ch=%3 listH=%4 top=%5 off=%6 marks=[%7]")
                            .arg(num(list, "contentY")).arg(maxY(list))
                            .arg(num(list, "contentHeight")).arg(num(list, "height"))
                            .arg(text(page, "topRowId")).arg(num(page, "topRowOffset"))
                            .arg(stub.marks().join(QStringLiteral(" | ")))));
}

void TstChatPage::composerOmitsPresetsAndTopLevelRoamPins()
{
    ChatMgrStub stub;
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();

    QFile qml(QStringLiteral(GROUSE_UI_DIR) + QStringLiteral("/ChatPage.qml"));
    QVERIFY(qml.open(QIODevice::ReadOnly));
    const QString source = QString::fromUtf8(qml.readAll());
    QVERIFY(!source.contains(QStringLiteral("id: pinsPill")));
    QVERIFY(!source.contains(QStringLiteral("id: presetsButton")));
    QVERIFY(!source.contains(QStringLiteral("PresetsDialog")));
    // The rest of the header and the per-endpoint pin recovery path stay put.
    QVERIFY(source.contains(QStringLiteral("id: toolsPill")));
    QVERIFY(source.contains(QStringLiteral("id: artifactsPill")));
    QVERIFY(source.contains(QStringLiteral("function openRoamPins(peer)")));
    QVERIFY(page->findChild<QObject *>(QStringLiteral("roamPinDialog")));
    QVERIFY(QMetaObject::invokeMethod(page, "openRoamPins",
                                      Q_ARG(QVariant, QVariant(QStringLiteral("Phaethon")))));
}

QTEST_MAIN(TstChatPage)
#include "tst_chatpage.moc"

/*
 * The Roam row's "Roam card…" entry opens the pin dialog scoped to THAT peer.
 * The no-argument form still opens the complete list for existing callers; clearing
 * the filter must not leave the previous endpoint's row on screen.
 */
void TstChatPage::roamCardDialogScopesToEndpoint()
{
    ChatMgrStub stub;
    stub.setPinnedCards({
        QVariantMap{{QStringLiteral("peer"), QStringLiteral("Phaethon")},
                    {QStringLiteral("fingerprint"), QStringLiteral("fp-phaethon")},
                    {QStringLiteral("short"), QStringLiteral("fp-pha…")}},
        QVariantMap{{QStringLiteral("peer"), QStringLiteral("Amphion")},
                    {QStringLiteral("fingerprint"), QStringLiteral("fp-amphion")},
                    {QStringLiteral("short"), QStringLiteral("fp-amph…")}},
    });
    QQuickView view;
    QVERIFY(setupView(view, stub));
    QObject *page = view.rootObject();
    QObject *dialog = page->findChild<QObject *>(QStringLiteral("roamPinDialog"));
    QVERIFY2(dialog, "the roam card pin dialog was not found");

    auto shown = [&]() {
        const QVariant v = page->property("shownRoamPinRows");
        if (v.userType() == qMetaTypeId<QJSValue>())
            return v.value<QJSValue>().toVariant().toList();
        return v.toList();
    };
    QVERIFY(QMetaObject::invokeMethod(page, "openRoamPins",
                                      Q_ARG(QVariant, QVariant(QStringLiteral("Phaethon")))));
    QCOMPARE(dialog->property("title").toString(), QStringLiteral("Roam card — Phaethon"));
    QCOMPARE(shown().size(), 1);
    QCOMPARE(shown().first().toMap().value(QStringLiteral("peer")).toString(),
             QStringLiteral("Phaethon"));

    QVERIFY(QMetaObject::invokeMethod(page, "openRoamPins", Q_ARG(QVariant, QVariant())));
    QCOMPARE(dialog->property("title").toString(), QStringLiteral("Pinned roam cards"));
    QCOMPARE(shown().size(), 2);
}
