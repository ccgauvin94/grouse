// SPDX-License-Identifier: AGPL-3.0-or-later

#include "settingsstore.h"
#include "manager.h"

#include <QDir>
#include <QRegularExpression>

SettingsStore::SettingsStore(Manager &manager)
    : m_manager(manager)
    , m_store(QSettings::UserScope, QStringLiteral("grouse"), QStringLiteral("grouse-desktop"))
{
}

QString SettingsStore::host() const { return m_store.value(QStringLiteral("host"), QStringLiteral("192.168.1.5")).toString(); }
QString SettingsStore::port() const { return m_store.value(QStringLiteral("port"), QStringLiteral("3284")).toString(); }
QString SettingsStore::secretKey() const { return m_store.value(QStringLiteral("secret"), QString()).toString().trimmed(); }
bool SettingsStore::useTls() const { return m_store.value(QStringLiteral("wss"), true).toBool(); }
bool SettingsStore::acceptInvalidCerts() const
{
    // A missing key used to mean trust-all; it now means WebPKI verification.
    // Self-signed hosts need the explicit opt-in from Settings once.
    return m_store.value(QStringLiteral("accept_invalid_certs"), DEFAULT_ACCEPT_INVALID_CERTS).toBool();
}
bool SettingsStore::autoConnectEnabled() const { return m_store.value(QStringLiteral("auto_connect"), true).toBool(); }
bool SettingsStore::notificationsEnabled() const { return m_store.value(QStringLiteral("notify_events"), true).toBool(); }
bool SettingsStore::configuredProvidersOnly() const { return m_store.value(QStringLiteral("configured_providers_only"), true).toBool(); }
bool SettingsStore::runSummaries() const { return m_store.value(QStringLiteral("run_summaries"), true).toBool(); }
bool SettingsStore::rescaleImages() const { return m_store.value(QStringLiteral("image_rescale"), true).toBool(); }
// THE BOUNDARY: everything grouse adds that stock goose does not have
// (docs/NON_STANDARD.md). ON by default so an existing install keeps what it had.
bool SettingsStore::features() const { return m_store.value(QStringLiteral("features"), true).toBool(); }
bool SettingsStore::grouseTools() const { return m_store.value(QStringLiteral("grouse_tools"), true).toBool(); }
bool SettingsStore::projectMemoryEnabled() const { return m_store.value(QStringLiteral("projects"), false).toBool(); }
bool SettingsStore::assistantStack() const { return m_store.value(QStringLiteral("assistant"), true).toBool(); }
bool SettingsStore::advisor() const { return m_store.value(QStringLiteral("advisor"), false).toBool(); }
bool SettingsStore::debugTools() const { return m_store.value(QStringLiteral("debug_tools"), false).toBool(); }
QString SettingsStore::workingDir() const { return m_store.value(QStringLiteral("cwd"), QString()).toString(); }
QString SettingsStore::caCertPath() const { return m_store.value(QStringLiteral("ca_cert_path"), QString()).toString(); }
void SettingsStore::setCaCertPath(const QString &v)
{
    if (caCertPath() == v)
        return;
    m_store.setValue(QStringLiteral("ca_cert_path"), v);
    emit m_manager.settingsChanged();
}
bool SettingsStore::roamEnabled() const { return m_store.value(QStringLiteral("roam_enabled"), false).toBool(); }

void SettingsStore::setHost(const QString &v)
{
    m_store.setValue(QStringLiteral("host"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setPort(const QString &v)
{
    m_store.setValue(QStringLiteral("port"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setSecretKey(const QString &v)
{
    m_store.setValue(QStringLiteral("secret"), v.trimmed());
    emit m_manager.settingsChanged();
}
void SettingsStore::setUseTls(bool v)
{
    m_store.setValue(QStringLiteral("wss"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setAcceptInvalidCerts(bool v)
{
    m_store.setValue(QStringLiteral("accept_invalid_certs"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setAutoConnectEnabled(bool v)
{
    m_store.setValue(QStringLiteral("auto_connect"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setNotificationsEnabled(bool v)
{
    m_store.setValue(QStringLiteral("notify_events"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setConfiguredProvidersOnly(bool v)
{
    m_store.setValue(QStringLiteral("configured_providers_only"), v);
    emit m_manager.settingsChanged();
    emit m_manager.providersChanged();   // the pickers filter on this
}
void SettingsStore::setRunSummaries(bool v)
{
    m_store.setValue(QStringLiteral("run_summaries"), v);
    emit m_manager.settingsChanged();
    m_manager.syncRunSummariesToCore();
}
void SettingsStore::setRescaleImages(bool v)
{
    if (rescaleImages() == v)
        return;
    m_store.setValue(QStringLiteral("image_rescale"), v);
    emit m_manager.settingsChanged();
    m_manager.syncRescaleToCore();
}
void SettingsStore::setDebugTools(bool v)
{
    m_store.setValue(QStringLiteral("debug_tools"), v);
    emit m_manager.settingsChanged();
}
void SettingsStore::setFeatures(bool v)
{
    if (features() == v)
        return;
    m_store.setValue(QStringLiteral("features"), v);
    emit m_manager.settingsChanged();
    m_manager.syncFeaturesToCore();
}
void SettingsStore::setGrouseTools(bool v)
{
    if (grouseTools() == v)
        return;
    m_store.setValue(QStringLiteral("grouse_tools"), v);
    emit m_manager.settingsChanged();
    m_manager.syncGrouseToolsToCore();
}
void SettingsStore::setProjectMemoryEnabled(bool v)
{
    if (projectMemoryEnabled() == v)
        return;
    m_store.setValue(QStringLiteral("projects"), v);
    emit m_manager.settingsChanged();
    m_manager.syncProjectsToCore();
}
void SettingsStore::setAssistantStack(bool v)
{
    if (assistantStack() == v)
        return;
    m_store.setValue(QStringLiteral("assistant"), v);
    emit m_manager.settingsChanged();
    m_manager.syncAssistantStackToCore();
}
void SettingsStore::setAdvisor(bool v)
{
    if (advisor() == v)
        return;
    m_store.setValue(QStringLiteral("advisor"), v);
    emit m_manager.settingsChanged();
    m_manager.syncAdvisorToCore();
}
void SettingsStore::setWorkingDir(const QString &v)
{
    m_store.setValue(QStringLiteral("cwd"), v.trimmed().remove(QRegularExpression(QStringLiteral("/+$"))));
    emit m_manager.settingsChanged();
}
void SettingsStore::setRoamEnabled(bool v)
{
    if (roamEnabled() == v)
        return;
    m_store.setValue(QStringLiteral("roam_enabled"), v);
    emit m_manager.settingsChanged();
    // Enabling mid-session must bring stored peers up without a restart: the
    // Ready hook below only re-arms them once per launch.
    if (v && m_manager.online() && !m_manager.m_roamRestored) {
        m_manager.m_roamRestored = true;
        m_manager.syncRoamIdentityToCore();
        m_manager.restoreRoamPeers();
    }
}

QStringList SettingsStore::sidebarCollapsed() const
{
    return m_store.value(QStringLiteral("sidebar_collapsed")).toStringList();
}
void SettingsStore::setSidebarCollapsed(const QStringList &sections)
{
    m_store.setValue(QStringLiteral("sidebar_collapsed"), sections);
}
int SettingsStore::sidebarWidth() const
{
    const int v = m_store.value(QStringLiteral("sidebar_width"), SIDEBAR_WIDTH_DEFAULT).toInt();
    return qBound(SIDEBAR_WIDTH_MIN, v, SIDEBAR_WIDTH_MAX);
}
void SettingsStore::setSidebarWidth(int width)
{
    m_store.setValue(QStringLiteral("sidebar_width"),
                     qBound(SIDEBAR_WIDTH_MIN, width, SIDEBAR_WIDTH_MAX));
}
int SettingsStore::sidePanelWidth() const
{
    const int v = m_store.value(QStringLiteral("side_panel_width"), SIDE_PANEL_WIDTH_DEFAULT).toInt();
    return qBound(SIDE_PANEL_WIDTH_MIN, v, SIDE_PANEL_WIDTH_MAX);
}
void SettingsStore::setSidePanelWidth(int width)
{
    m_store.setValue(QStringLiteral("side_panel_width"),
                     qBound(SIDE_PANEL_WIDTH_MIN, width, SIDE_PANEL_WIDTH_MAX));
}
QVariantMap SettingsStore::panelSectionWeights() const
{
    const QVariantMap stored = m_store.value(QStringLiteral("panel_section_weights")).toMap();
    auto weight = [&stored](const QString &key) {
        bool ok = false;
        double v = stored.value(key, 1.0).toDouble(&ok);
        if (!ok || v <= 0.0) v = 1.0;
        return qBound(0.05, v, 20.0);
    };
    return {{QStringLiteral("context"), weight(QStringLiteral("context"))},
            {QStringLiteral("tools"), weight(QStringLiteral("tools"))},
            {QStringLiteral("activity"), weight(QStringLiteral("activity"))}};
}
void SettingsStore::setPanelSectionWeights(const QVariantMap &weights)
{
    QVariantMap clean;
    for (const QString &key : {QStringLiteral("context"), QStringLiteral("tools"),
                               QStringLiteral("activity")}) {
        bool ok = false;
        double v = weights.value(key, 1.0).toDouble(&ok);
        if (!ok || v <= 0.0) v = 1.0;
        clean.insert(key, qBound(0.05, v, 20.0));
    }
    m_store.setValue(QStringLiteral("panel_section_weights"), clean);
}
QString SettingsStore::roamIdentity() const
{
    return m_store.value(QStringLiteral("roam_identity")).toString();
}
QString SettingsStore::trimmedRoamIdentity() const
{
    return roamIdentity().trimmed();
}
void SettingsStore::setRoamIdentity(const QString &secret)
{
    m_store.setValue(QStringLiteral("roam_identity"), secret);
}
QVariantMap SettingsStore::roamCards() const
{
    return m_store.value(QStringLiteral("roam_cards")).toMap();
}
void SettingsStore::setRoamCards(const QVariantMap &cards)
{
    m_store.setValue(QStringLiteral("roam_cards"), cards);
}
QString SettingsStore::lastAttachDir() const
{
    return m_store.value(QStringLiteral("last_attach_dir"), QDir::homePath()).toString();
}
void SettingsStore::setLastAttachDir(const QString &dir)
{
    m_store.setValue(QStringLiteral("last_attach_dir"), dir);
}
QByteArray SettingsStore::toolCatalogs() const
{
    return m_store.value(QStringLiteral("tool_catalogs")).toString().toUtf8();
}
void SettingsStore::setToolCatalogs(const QByteArray &json)
{
    m_store.setValue(QStringLiteral("tool_catalogs"), QString::fromUtf8(json));
}
QStringList SettingsStore::visionOkModels() const
{
    return m_store.value(QStringLiteral("vision_ok_models")).toStringList();
}
bool SettingsStore::visionOk(const QString &model) const
{
    // Case-insensitive so a server that changes the id's case does not re-ask.
    const QString want = model.trimmed().toLower();
    for (const QString &m : visionOkModels())
        if (m.trimmed().toLower() == want && !want.isEmpty())
            return true;
    return false;
}
void SettingsStore::setVisionOk(const QString &model)
{
    const QString m = model.trimmed();
    if (m.isEmpty() || visionOk(m))
        return;
    QStringList models = visionOkModels();
    models << m;
    m_store.setValue(QStringLiteral("vision_ok_models"), models);
    emit m_manager.settingsChanged();
}

QVariantMap SettingsStore::cardPinsFor(const QString &sessionId) const
{
    return m_store.value(QStringLiteral("pinned_apps")).toMap().value(sessionId).toMap();
}
void SettingsStore::setCardPinsFor(const QString &sessionId, const QVariantMap &pins)
{
    QVariantMap all = m_store.value(QStringLiteral("pinned_apps")).toMap();
    all.insert(sessionId, pins);
    m_store.setValue(QStringLiteral("pinned_apps"), all);
}
