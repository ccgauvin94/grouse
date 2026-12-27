#include "pushclient.h"

#include "corebridge.h"
#include "manager.h"
#include "notifier.h"

#include <QCoreApplication>
#include <QDBusConnection>
#include <QDBusConnectionInterface>
#include <QDBusInterface>
#include <QDBusReply>
#include <QDBusServiceWatcher>
#include <QJsonDocument>
#include <QJsonObject>
#include <QSettings>
#include <QTimer>
#include <QUuid>

namespace {

const char *kBusName = "id.gauvin.Grouse";
const char *kConnectorPath = "/org/unifiedpush/Connector";
const char *kDistributorPath = "/org/unifiedpush/Distributor";
const char *kDistributorIface = "org.unifiedpush.Distributor2";

/// Run id of the last turn this PROCESS announced from a push. The desktop's
/// live path remembers only the announced session and its age
/// (`Manager::announcedTurnSession`), so a cold process has no run id to pass;
/// remembering the sender's run id after we show a turn stops a duplicate
/// delivery of THAT turn from being announced twice without swallowing a
/// genuine second turn in the same chat. D-Bus callbacks are on the Qt main
/// thread, so this needs no atomics.
QString s_announcedRunId;

} // namespace

PushClient::PushClient(Manager *manager, QObject *parent)
    : QObject(parent), m_manager(manager)
{
    QSettings store(QStringLiteral("grouse"), QStringLiteral("grouse-desktop"));
    m_enabled = store.value(QStringLiteral("push_enabled"), true).toBool();
    m_toolsAllowed = !m_manager || (m_manager->features() && m_manager->grouseTools());
    if (m_manager) {
        connect(m_manager, &Manager::settingsChanged, this, [this] {
            const bool allowed = m_manager->features() && m_manager->grouseTools();
            if (allowed == m_toolsAllowed)
                return;
            m_toolsAllowed = allowed;
            if (!allowed)
                unregister();
            else if (m_enabled)
                start();
        });
    }
}

void PushClient::setEnabled(bool on)
{
    if (on && !m_toolsAllowed)
        return;
    if (m_enabled == on)
        return;
    m_enabled = on;
    QSettings(QStringLiteral("grouse"), QStringLiteral("grouse-desktop"))
        .setValue(QStringLiteral("push_enabled"), on);
    emit enabledChanged();
    if (on)
        start();
    else
        unregister();
}

void PushClient::setStatus(const QString &s)
{
    if (m_status == s)
        return;
    m_status = s;
    qInfo("Grouse push: %s", qUtf8Printable(s));
    emit statusChanged();
}

void PushClient::setEndpoint(const QString &url)
{
    if (m_endpoint == url)
        return;
    m_endpoint = url;
    qInfo("Grouse push: endpoint %s", url.isEmpty() ? "(cleared)" : qUtf8Printable(url));
    emit endpointChanged();
}

QString PushClient::token()
{
    QSettings store(QStringLiteral("grouse"), QStringLiteral("grouse-desktop"));
    QString t = store.value(QStringLiteral("push_token")).toString();
    if (t.isEmpty()) {
        t = QUuid::createUuid().toString(QUuid::WithoutBraces);
        store.setValue(QStringLiteral("push_token"), t);
        // Flush NOW. QSettings buffers, and a killed/crashed app never runs the
        // destructor — the token would be lost, the next start would mint another,
        // and the distributor would keep BOTH registrations (a duplicate in its UI,
        // an orphaned endpoint in the push server, and no way to tell which one our
        // token now owns).
        store.sync();
    }
    return t;
}

bool PushClient::exportConnector()
{
    return QDBusConnection::sessionBus().registerObject(QLatin1String(kConnectorPath), this,
                                                        QDBusConnection::ExportAllSlots);
}

QString PushClient::pickDistributor() const
{
    // The spec's order: the environment's choice, then whatever is on the bus.
    const QString fromEnv = qEnvironmentVariable("UNIFIEDPUSH_DISTRIBUTOR");
    if (fromEnv.startsWith(QLatin1String("org.unifiedpush.Distributor.")))
        return fromEnv;
    // Inside the sandbox only names the manifest allows are visible, so the KDE
    // distributor (the one we ship --talk-name for) is tried directly first.
    const QString kde = QStringLiteral("org.unifiedpush.Distributor.kde");
    auto *bus = QDBusConnection::sessionBus().interface();
    if (bus && bus->isServiceRegistered(kde))
        return kde;
    if (bus) {
        const QStringList names = bus->registeredServiceNames().value();
        for (const QString &n : names)
            if (n.startsWith(QLatin1String("org.unifiedpush.Distributor.")))
                return n;
    }
    return {};
}

void PushClient::start()
{
    if (!m_enabled || !m_toolsAllowed)
        return;
    // Registration starts before the wire does (the endpoint can arrive while the app is
    // still connecting), and publishing it is a config write that needs a connection —
    // so republish whenever the connection comes up. Idempotent, and it doubles as the
    // self-heal for a rotation that happened while we were offline.
    if (m_manager && !m_onlineHooked) {
        m_onlineHooked = true;
        connect(m_manager, &Manager::onlineChanged, this, [this] {
            if (m_toolsAllowed && m_manager->online() && !m_endpoint.isEmpty())
                emit endpointRegistered(m_endpoint);
        });
    }
    if (!QDBusConnection::sessionBus().isConnected()) {
        setStatus(QStringLiteral("no session bus"));
        return;
    }
    // Own the name and export the connector BEFORE registering: the distributor may
    // call NewEndpoint the moment Register returns, and a callback with no object
    // would be dropped. A name clash (a second instance) is left to the first.
    QDBusConnection::sessionBus().registerService(QLatin1String(kBusName));
    if (!exportConnector()) {
        setStatus(QStringLiteral("could not export connector"));
        return;
    }
    registerWithDistributor();
}

void PushClient::registerWithDistributor()
{
    const QString distributor = pickDistributor();
    if (distributor.isEmpty()) {
        setStatus(QStringLiteral("no UnifiedPush distributor installed"));
        return;
    }
    QDBusInterface iface(distributor, QLatin1String(kDistributorPath),
                         QLatin1String(kDistributorIface), QDBusConnection::sessionBus());
    if (!iface.isValid()) {
        setStatus(QStringLiteral("distributor unreachable"));
        return;
    }
    QVariantMap args;
    args.insert(QStringLiteral("service"), QLatin1String(kBusName));
    args.insert(QStringLiteral("token"), token());
    args.insert(QStringLiteral("description"), QStringLiteral("Grouse notifications"));
    const QDBusReply<QVariantMap> reply = iface.call(QStringLiteral("Register"), args);
    if (!reply.isValid()) {
        setStatus(QStringLiteral("register failed: %1").arg(reply.error().message()));
        return;
    }
    const QVariantMap res = reply.value();
    if (res.value(QStringLiteral("success")).toString() != QLatin1String("REGISTRATION_SUCCEEDED")) {
        setStatus(QStringLiteral("register failed: %1")
                      .arg(res.value(QStringLiteral("reason")).toString()));
        return;
    }
    // The endpoint itself arrives in NewEndpoint, per the spec.
    setStatus(QStringLiteral("registered with %1").arg(distributor));
}

void PushClient::unregister()
{
    const QString distributor = pickDistributor();
    if (distributor.isEmpty())
        return;
    QDBusInterface iface(distributor, QLatin1String(kDistributorPath),
                         QLatin1String(kDistributorIface), QDBusConnection::sessionBus());
    if (iface.isValid()) {
        QVariantMap args;
        args.insert(QStringLiteral("service"), QLatin1String(kBusName));
        args.insert(QStringLiteral("token"), token());
        iface.call(QStringLiteral("Unregister"), args);
    }
    setEndpoint(QString());
    setStatus(QStringLiteral("push off"));
}

void PushClient::runBackground(int quitAfterMs)
{
    // A push woke us with no window: nothing to show, so there is nothing to keep
    // running for. Quit after the message (Message does it) or after the timeout.
    m_quitCountdown = new QTimer(this);
    m_quitCountdown->setSingleShot(true);
    connect(m_quitCountdown, &QTimer::timeout, qApp, &QCoreApplication::quit);
    m_quitCountdown->start(quitAfterMs);
}

QVariantMap PushClient::NewEndpoint(const QVariantMap &args)
{
    if (!m_toolsAllowed)
        return {};
    const QString url = args.value(QStringLiteral("endpoint")).toString();
    if (!url.isEmpty()) {
        setEndpoint(url);
        setStatus(QStringLiteral("registered"));
        emit endpointRegistered(url);
    }
    return {};
}

QVariantMap PushClient::Unregistered(const QVariantMap &args)
{
    Q_UNUSED(args);
    setEndpoint(QString());
    // The spec: an app that wants to stay registered must register again.
    if (m_enabled && m_toolsAllowed) {
        setStatus(QStringLiteral("unregistered — re-registering"));
        registerWithDistributor();
    } else {
        setStatus(QStringLiteral("unregistered"));
    }
    return {};
}

QVariantMap PushClient::Message(const QVariantMap &args)
{
    const QString raw = QString::fromUtf8(args.value(QStringLiteral("message")).toByteArray()).trimmed();
    if (!raw.isEmpty())
        handlePush(raw);
    if (m_quitCountdown)
        m_quitCountdown->start(150);   // let the notification flush, then quit
    return {};
}

void PushClient::handlePush(const QString &raw)
{
    if (!m_manager || !m_toolsAllowed)
        return;
    // ONE policy, in the core: the same parser and the same show/don't-show rule the
    // phone calls over uniffi. This client contributes only what it knows.
    const QString envelope = m_manager->pushParse(raw);
    if (envelope.isEmpty())
        return;
    qInfo("Grouse push: received %s", qUtf8Printable(raw.left(200)));
    const QJsonObject env = QJsonDocument::fromJson(envelope.toUtf8()).object();
    // The chat on screen is the one this client can vouch for: it is what we arm
    // as `armed_session`, so the core's decision can verify a Reply target. For a
    // roam chat the label in `roam:<label>:<id>` is CLIENT-side and written by the
    // sender too, so we also declare the bare peer label (`armed_owner`); ask the
    // core which peer owns the id, with the namespace only as its own fallback.
    const QString shownSession = m_manager->currentSessionId();
    const QString armedOwner = m_manager->sessionPeerLabel(shownSession);
    // The live path may have announced this very turn seconds ago; the core decides
    // whether this second sighting is a new event.
    const QString announced = m_manager->announcedTurnSession();
    const int announcedAgo = m_manager->announcedTurnSecsAgo();
    const QJsonObject ctx{
        {QStringLiteral("app_visible"), Notifier::appVisible()},
        {QStringLiteral("armed_session"),
         shownSession.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(shownSession)},
        {QStringLiteral("session_title"),
         m_manager->currentSessionTitle().isEmpty()
             ? QJsonValue(QJsonValue::Null) : QJsonValue(m_manager->currentSessionTitle())},
        {QStringLiteral("announced_session"),
         announced.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(announced)},
        {QStringLiteral("announced_secs_ago"),
         announcedAgo < 0 ? QJsonValue(QJsonValue::Null) : QJsonValue(announcedAgo)},
        {QStringLiteral("announce_any_turn"), true},
        {QStringLiteral("armed_owner"),
         armedOwner.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(armedOwner)}};
    const QByteArray eb = envelope.toUtf8();
    const QByteArray cb = QJsonDocument(ctx).toJson(QJsonDocument::Compact);
    const QByteArray run = s_announcedRunId.toUtf8();
    CoreBridge *bridge = CoreBridge::instance();
    QString decision;
    if (bridge && bridge->isAvailable() && bridge->api().grouse_push_decide_run) {
        // The C ABI accepts a plain C string or JSON null here; an empty run id
        // means "this process announced nothing yet" and keeps burst dedupe only.
        decision = bridge->takeString(bridge->api().grouse_push_decide_run(
            eb.constData(), cb.constData(), run.isEmpty() ? nullptr : run.constData()));
    }
    if (decision.isEmpty()) {
        // Legacy fallback for an in-process test bridge (or a Manager still
        // wired to an older core): the ABI-19 gate refuses a real old .so, so
        // this cannot ship a decision without `reply_session`. It only loses
        // run-id dedupe — the show rule itself is the same core function.
        decision = m_manager->pushDecide(envelope, QString::fromUtf8(cb));
    }
    const QJsonObject d = QJsonDocument::fromJson(decision.toUtf8()).object();
    // The ONLY verified destination. The envelope's `session` is sender-supplied
    // and is never a Reply target or a deep link. This client's freedesktop
    // notification has no per-action target yet (it just raises the window), but
    // keep the decision's value as the single candidate for one — no fallback.
    const QString replySession = d.value(QStringLiteral("reply_session")).toString();
    if (!replySession.isEmpty())
        qInfo("Grouse push: verified reply target %s", qUtf8Printable(replySession));
    if (d.value(QStringLiteral("show")).toBool()) {
        Notifier::send(d.value(QStringLiteral("summary")).toString(),
                       d.value(QStringLiteral("body")).toString());
        if (env.value(QStringLiteral("kind")).toString().compare(QLatin1String("Turn"),
                                                                 Qt::CaseInsensitive) == 0)
            s_announcedRunId = env.value(QStringLiteral("run_id")).toString();
    }

    // Handed-over work belongs on My Day, not in a chat: the phone deep-links a
    // `task` push there, and a freedesktop notification has no per-action target, so
    // the page is brought up as the push arrives instead. Only when the window is
    // INACTIVE — that is exactly when a notification is shown (the core's policy), so
    // there is nothing to race with a conversation the user is reading; a push that
    // lands while they are looking at the app just refreshes the lists behind it.
    if (env.value(QStringLiteral("kind")).toString().compare(QLatin1String("Tasks"),
                                                             Qt::CaseInsensitive) == 0) {
        if (Notifier::appVisible())
            m_manager->refreshTasks();
        else
            m_manager->openMyDay();
    }
}
