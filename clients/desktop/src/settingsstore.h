// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QSettings>
#include <QString>
#include <QStringList>
#include <QVariantMap>

class Manager;

/** Every QSettings key and default the desktop client uses.
 *
 *  Extracted from Manager so a key is spelled in exactly one place. The setters
 *  only persist; the Manager's forwarding slot emits settingsChanged (and any
 *  core sync) so the QML surface is untouched.
 */
class SettingsStore
{
public:
    static constexpr bool DEFAULT_ACCEPT_INVALID_CERTS = false;

    explicit SettingsStore(Manager &manager);

    QString host() const;
    QString port() const;
    QString secretKey() const;
    bool useTls() const;
    bool acceptInvalidCerts() const;
    bool autoConnectEnabled() const;
    bool notificationsEnabled() const;
    bool configuredProvidersOnly() const;
    bool runSummaries() const;
    bool rescaleImages() const;
    bool features() const;
    bool grouseTools() const;
    bool projectMemoryEnabled() const;
    bool assistantStack() const;
    bool advisor() const;
    bool debugTools() const;
    QString workingDir() const;
    /// A PEM file for a private CA (self-signed tailnet hosts with their own trust
    /// root). Empty means "no custom CA" — WebPKI or the trust-all opt-out applies.
    QString caCertPath() const;
    bool roamEnabled() const;

    void setHost(const QString &v);
    void setPort(const QString &v);
    void setSecretKey(const QString &v);
    void setUseTls(bool v);
    void setAcceptInvalidCerts(bool v);
    void setAutoConnectEnabled(bool v);
    void setNotificationsEnabled(bool v);
    void setConfiguredProvidersOnly(bool v);
    void setRunSummaries(bool v);
    void setRescaleImages(bool v);
    void setFeatures(bool v);
    void setGrouseTools(bool v);
    void setProjectMemoryEnabled(bool v);
    void setAssistantStack(bool v);
    void setAdvisor(bool v);
    void setDebugTools(bool v);
    void setWorkingDir(const QString &v);
    void setCaCertPath(const QString &v);
    void setRoamEnabled(bool v);

    // Non-property state kept in the same store (sidebar, roam, caches, pins).
    QStringList sidebarCollapsed() const;
    void setSidebarCollapsed(const QStringList &sections);
    // Pane widths and side-panel section weights (grouse#106/#107): layout state the
    // user dragged into place, remembered across restarts and clamped on read so a
    // corrupt or stale value cannot strand a pane.
    static constexpr int SIDEBAR_WIDTH_DEFAULT = 320;
    static constexpr int SIDEBAR_WIDTH_MIN = 240;
    static constexpr int SIDEBAR_WIDTH_MAX = 520;
    static constexpr int SIDE_PANEL_WIDTH_DEFAULT = 340;
    static constexpr int SIDE_PANEL_WIDTH_MIN = 260;
    static constexpr int SIDE_PANEL_WIDTH_MAX = 560;
    int sidebarWidth() const;
    void setSidebarWidth(int width);
    int sidePanelWidth() const;
    void setSidePanelWidth(int width);
    QVariantMap panelSectionWeights() const;
    void setPanelSectionWeights(const QVariantMap &weights);
    QString roamIdentity() const;                 // verbatim, as generated/stored
    QString trimmedRoamIdentity() const;           // used when dialing the core
    void setRoamIdentity(const QString &secret);
    QVariantMap roamCards() const;
    void setRoamCards(const QVariantMap &cards);
    QString lastAttachDir() const;
    void setLastAttachDir(const QString &dir);
    QByteArray toolCatalogs() const;
    void setToolCatalogs(const QByteArray &json);
    QVariantMap cardPinsFor(const QString &sessionId) const;
    void setCardPinsFor(const QString &sessionId, const QVariantMap &pins);
    /// Models the user has confirmed DO accept images. The vision pre-check is a
    /// name heuristic and gets a model wrong in both directions; the user's own past
    /// answer for that exact model wins, and it is remembered per model (Android's
    /// `store.visionOk` is the twin).
    QStringList visionOkModels() const;
    bool visionOk(const QString &model) const;
    void setVisionOk(const QString &model);

private:
    Manager &m_manager;
    QSettings m_store;
};
