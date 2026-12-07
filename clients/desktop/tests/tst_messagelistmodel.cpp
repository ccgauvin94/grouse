// MessageListModel: the transcript model. The behaviors that matter:
// incremental appends, immediate-but-coalesced deferred updates (the per-token
// streaming path), and a clear() that must not crash a pending commit.

#include <QtTest>
#include <QSignalSpy>

#include "messagelistmodel.h"

class TstMessageListModel : public QObject
{
    Q_OBJECT

private slots:
    void roleNamesAreExplicit();
    void appendGrowsAndSignals();
    void updateReplacesRow();
    void updateDeferredIsImmediateButCoalesces();
    void updateDeferredSeparateRowsNotifySeparately();
    void clearDuringPendingDeferredIsSafe();
    void rowAndRowsAccessors();
    void expandedStartsCollapsedAndToggles();
    void expandedFollowsTheMessageAcrossPrepend();
    void expandedFollowsTheMessageAcrossInsertAndRemove();
    void applyRowsNeverResets();
    void lastLiveFollowsTheNewestCall();
};

QVariantMap message(int id, const QString &role, const QString &text)
{
    return {{"id", id}, {"role", role}, {"text", text}};
}

void TstMessageListModel::roleNamesAreExplicit()
{
    MessageListModel model;
    const QHash<int, QByteArray> names = model.roleNames();
    // QML delegates read model.text / model.html / model.chartData ... — the
    // exact role names are part of the contract.
    QVERIFY2(names.key("text") != 0, "text role");
    QVERIFY2(names.key("role") != 0, "role role");
    QVERIFY2(names.key("html") != 0, "html role");
    QVERIFY2(names.key("thought") != 0, "thought role");
    QVERIFY2(names.key("chartData") != 0, "chartData role");
    QVERIFY2(names.key("toolCallId") != 0, "toolCallId role");
    QVERIFY2(names.key("calls") != 0, "calls role");
    QVERIFY2(names.key("summary") != 0, "summary role");
    QVERIFY2(names.key("stepThought") != 0, "stepThought role");
    QVERIFY2(names.key("expanded") != 0, "expanded role");
    // The rest of the set, named rather than counted: a numeric pin on the
    // total (it used to be 19) said nothing about WHICH name was missing and
    // went stale the moment a role was added.
    QVERIFY2(names.key("id") != 0, "id role");
    QVERIFY2(names.key("title") != 0, "title role");
    QVERIFY2(names.key("detail") != 0, "detail role");
    QVERIFY2(names.key("output") != 0, "output role");
    QVERIFY2(names.key("status") != 0, "status role");
    QVERIFY2(names.key("images") != 0, "images role");
    QVERIFY2(names.key("usage") != 0, "usage role");
    QVERIFY2(names.key("appHtml") != 0, "appHtml role");
    QVERIFY2(names.key("appKey") != 0, "appKey role");
    QVERIFY2(names.key("steps") != 0, "steps role");
}

void TstMessageListModel::appendGrowsAndSignals()
{
    MessageListModel model;
    QSignalSpy countSpy(&model, &MessageListModel::countChanged);
    model.append(message(1, QStringLiteral("user"), QStringLiteral("hi")));
    QCOMPARE(model.rowCount(), 1);
    QCOMPARE(countSpy.count(), 1);
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("hi"));
    model.append(message(2, QStringLiteral("agent"), QStringLiteral("yo")));
    QCOMPARE(model.rowCount(), 2);
    QCOMPARE(model.data(model.index(1, 0), MessageListModel::RoleRole).toString(),
             QStringLiteral("agent"));
}

void TstMessageListModel::updateReplacesRow()
{
    MessageListModel model;
    model.append(message(1, QStringLiteral("agent"), QStringLiteral("a")));
    QSignalSpy changedSpy(&model, &QAbstractItemModel::dataChanged);
    model.update(0, message(1, QStringLiteral("agent"), QStringLiteral("ab")));
    QCOMPARE(changedSpy.count(), 1);
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("ab"));
}

void TstMessageListModel::updateDeferredIsImmediateButCoalesces()
{
    MessageListModel model;
    model.append(message(1, QStringLiteral("agent"), QString()));
    QSignalSpy changedSpy(&model, &QAbstractItemModel::dataChanged);
    // Streaming: many updates per turn; each must land in the row immediately...
    model.updateDeferred(0, message(1, QStringLiteral("agent"), QStringLiteral("a")));
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("a"));
    model.updateDeferred(0, message(1, QStringLiteral("agent"), QStringLiteral("ab")));
    model.updateDeferred(0, message(1, QStringLiteral("agent"), QStringLiteral("abc")));
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("abc"));
    // ...but QML only gets ONE coalesced dataChanged for the burst.
    QCOMPARE(changedSpy.count(), 0);
    QTRY_COMPARE(changedSpy.count(), 1);
    // A subsequent burst coalesces into a second single emission.
    model.updateDeferred(0, message(1, QStringLiteral("agent"), QStringLiteral("abcd")));
    QTRY_COMPARE(changedSpy.count(), 2);
}

void TstMessageListModel::updateDeferredSeparateRowsNotifySeparately()
{
    MessageListModel model;
    model.append(message(1, QStringLiteral("user"), QStringLiteral("q")));
    model.append(message(2, QStringLiteral("agent"), QString()));
    QSignalSpy changedSpy(&model, &QAbstractItemModel::dataChanged);
    model.updateDeferred(0, message(1, QStringLiteral("user"), QStringLiteral("q!")));
    model.updateDeferred(1, message(2, QStringLiteral("agent"), QStringLiteral("a")));
    QTRY_COMPARE(changedSpy.count(), 2);
}

void TstMessageListModel::clearDuringPendingDeferredIsSafe()
{
    MessageListModel model;
    model.append(message(1, QStringLiteral("agent"), QString()));
    QSignalSpy changedSpy(&model, &QAbstractItemModel::dataChanged);
    model.updateDeferred(0, message(1, QStringLiteral("agent"), QStringLiteral("x")));
    model.clear();   // timer stopped, dirty rows dropped — must not crash or notify
    QTest::qWait(300);
    QCOMPARE(changedSpy.count(), 0);
    QCOMPARE(model.rowCount(), 0);
}

void TstMessageListModel::rowAndRowsAccessors()
{
    MessageListModel model;
    QCOMPARE(model.row(0), QVariantMap());
    model.append(message(1, QStringLiteral("user"), QStringLiteral("hi")));
    QCOMPARE(model.rows().size(), 1);
    QCOMPARE(model.row(0).value("id").toInt(), 1);
    QCOMPARE(model.row(99), QVariantMap());
}

void TstMessageListModel::expandedStartsCollapsedAndToggles()
{
    MessageListModel model;
    model.append(message(7, QStringLiteral("thought"), QStringLiteral("hmm")));
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), false);
    QSignalSpy spy(&model, &QAbstractItemModel::dataChanged);
    model.toggleExpanded(0);
    QCOMPARE(spy.size(), 1);
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), true);
    model.toggleExpanded(0);
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), false);
    // Unknown row index is a no-op, not a crash.
    model.toggleExpanded(999);
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), false);
    // clear() resets the state.
    model.toggleExpanded(0);
    model.clear();
    model.append(message(7, QStringLiteral("thought"), QStringLiteral("hmm")));
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), false);
}

void TstMessageListModel::expandedFollowsTheMessageAcrossPrepend()
{
    MessageListModel model;
    model.append(message(10, QStringLiteral("thought"), QStringLiteral("first")));
    model.append(message(11, QStringLiteral("thought"), QStringLiteral("second")));
    model.toggleExpanded(1);   // open the SECOND bubble
    QCOMPARE(model.data(model.index(1), MessageListModel::ExpandedRole).toBool(), true);

    // A load-older batch always arrives at the front. The open state must travel
    // with its message: keying it by row index left it on row 1, so a different
    // bubble came back expanded after every scroll-up (and nothing re-notified
    // the rows that had inherited it).
    QList<QVariantMap> older;
    for (int i = 1; i <= 3; ++i)
        older << message(100 + i, QStringLiteral("thought"), QStringLiteral("older"));
    model.prepend(older);

    QCOMPARE(model.rowCount(), 5);
    QCOMPARE(model.row(4).value("id").toInt(), 11);   // the open one, now shifted down
    QCOMPARE(model.data(model.index(4), MessageListModel::ExpandedRole).toBool(), true);
    for (int i = 0; i < 4; ++i)
        QCOMPARE(model.data(model.index(i), MessageListModel::ExpandedRole).toBool(), false);
}

void TstMessageListModel::expandedFollowsTheMessageAcrossInsertAndRemove()
{
    MessageListModel model;
    model.append({{"id", "a"}, {"role", "thought"}, {"seq", 10}});
    model.append({{"id", "b"}, {"role", "thought"}, {"seq", 20}});
    model.toggleExpanded(1);   // open "b"

    // A row that outranks "b" is inserted before it from `seq`, not appended:
    // the open state stays with "b" (now row 2) rather than with row 1.
    model.upsert("c", {{"id", "c"}, {"role", "thought"}, {"seq", 15}});
    QCOMPARE(model.rowCount(), 3);
    QCOMPARE(model.row(2).value("id").toString(), QStringLiteral("b"));
    QCOMPARE(model.data(model.index(2), MessageListModel::ExpandedRole).toBool(), true);
    QCOMPARE(model.data(model.index(1), MessageListModel::ExpandedRole).toBool(), false);

    // Removing a neighbour shifts "b" back up; the state comes with it.
    model.removeById("c");
    QCOMPARE(model.row(1).value("id").toString(), QStringLiteral("b"));
    QCOMPARE(model.data(model.index(1), MessageListModel::ExpandedRole).toBool(), true);
    QCOMPARE(model.data(model.index(0), MessageListModel::ExpandedRole).toBool(), false);
}

/**
 * A paint replaces the transcript window, and it must never be a model reset:
 * a reset destroys and rebuilds every delegate (measured 440-670 ms for 60 rows,
 * 2026-12-05). Same size rebinds in place; a smaller window removes the tail; a
 * larger one inserts it. Structural signals are the only ones that may fire.
 */
void TstMessageListModel::applyRowsNeverResets()
{
    MessageListModel model;
    QSignalSpy resetSpy(&model, &QAbstractItemModel::modelReset);

    QList<QVariantMap> three{message(1, QStringLiteral("agent"), QStringLiteral("a")),
                             message(2, QStringLiteral("agent"), QStringLiteral("b")),
                             message(3, QStringLiteral("agent"), QStringLiteral("c"))};
    QSignalSpy insertSpy(&model, &QAbstractItemModel::rowsInserted);
    QSignalSpy changedSpy(&model, &QAbstractItemModel::dataChanged);
    model.applyRows(three);
    QCOMPARE(model.count(), 3);
    QCOMPARE(insertSpy.count(), 1);
    QCOMPARE(changedSpy.count(), 1);
    QCOMPARE(resetSpy.count(), 0);

    // Same size: one dataChanged range, no structural signal.
    const int insertsAfterFirst = insertSpy.count();
    const int changedAfterFirst = changedSpy.count();
    model.applyRows(QList<QVariantMap>{message(1, QStringLiteral("agent"), QStringLiteral("A")),
                                       message(2, QStringLiteral("agent"), QStringLiteral("B")),
                                       message(3, QStringLiteral("agent"), QStringLiteral("C"))});
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("A"));
    QCOMPARE(insertSpy.count(), insertsAfterFirst);
    QCOMPARE(changedSpy.count(), changedAfterFirst + 1);
    QCOMPARE(resetSpy.count(), 0);

    // Fewer rows: the tail goes, the survivors stay.
    QSignalSpy removeSpy(&model, &QAbstractItemModel::rowsRemoved);
    model.applyRows(QList<QVariantMap>{message(1, QStringLiteral("agent"), QStringLiteral("only"))});
    QCOMPARE(model.count(), 1);
    QCOMPARE(model.row(0).value("text").toString(), QStringLiteral("only"));
    QCOMPARE(removeSpy.count(), 1);
    QCOMPARE(resetSpy.count(), 0);

    // More rows: the tail arrives, the prefix rebinds.
    model.applyRows(QList<QVariantMap>{message(1, QStringLiteral("agent"), QStringLiteral("one")),
                                       message(2, QStringLiteral("agent"), QStringLiteral("two")),
                                       message(3, QStringLiteral("agent"), QStringLiteral("three")),
                                       message(4, QStringLiteral("agent"), QStringLiteral("four"))});
    QCOMPARE(model.count(), 4);
    QCOMPARE(model.row(3).value("text").toString(), QStringLiteral("four"));
    QCOMPARE(resetSpy.count(), 0);
}

void TstMessageListModel::lastLiveFollowsTheNewestCall()
{
    MessageListModel model;
    QSignalSpy live(&model, &MessageListModel::lastLiveChanged);
    QVERIFY2(!model.lastLive(), "an empty model is not live");

    // The label and the liveness are different facts: this run is named AND running.
    model.append({{"id", 1}, {"role", "toolgroup"}, {"summary", "reading files"},
                  {"status", "in_progress"},
                  {"calls", QVariantList{QVariantMap{{"status", "in_progress"}}}}});
    QVERIFY2(model.lastLive(), "a call still in_progress is live");
    QCOMPARE(live.count(), 1);

    // The call completes and the run keeps its label. The footer must come back,
    // or a turn that is waiting on the model looks finished (grouse#62's adopted
    // turns made this visible: no local send, just a named chip that had stopped).
    model.update(0, {{"id", 1}, {"role", "toolgroup"}, {"summary", "reading files"},
                     {"status", "completed"},
                     {"calls", QVariantList{QVariantMap{{"status", "completed"}}}}});
    QVERIFY2(!model.lastLive(), "a completed call under a kept label is not live");
    QCOMPARE(model.lastSummary(), QStringLiteral("reading files"));
    QCOMPARE(live.count(), 2);

    // A row with no status (the model thinking in text) is not "live" either: the
    // footer is the indicator there, which is the only thing this property gates.
    model.append(message(2, QStringLiteral("agent"), QStringLiteral("thinking")));
    QVERIFY(!model.lastLive());
    QCOMPARE(live.count(), 2);

    // A paint (reload/merge) replaces the tail wholesale, and applyRows used to skip
    // the tail notification entirely — a reload would leave QML bound to the previous
    // chat's lastLive/lastSummary with no signal.
    int heard = live.count();
    QVariantMap painted;
    painted.insert(QStringLiteral("id"), 4);
    painted.insert(QStringLiteral("role"), QStringLiteral("toolgroup"));
    painted.insert(QStringLiteral("summary"), QStringLiteral("running a test"));
    painted.insert(QStringLiteral("status"), QStringLiteral("in_progress"));
    painted.insert(QStringLiteral("calls"),
                   QVariantList{QVariantMap{{"status", "in_progress"}}});
    model.applyRows(QList<QVariantMap>{message(3, QStringLiteral("agent"), QStringLiteral("older")),
                                       painted});
    QVERIFY2(model.lastLive(), "the painted tail is live");
    QCOMPARE(live.count(), heard + 1);
}

QTEST_MAIN(TstMessageListModel)
#include "tst_messagelistmodel.moc"
