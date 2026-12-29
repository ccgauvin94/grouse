// SPDX-License-Identifier: AGPL-3.0-or-later

#include "catalogcontroller.h"
#include "manager.h"
#include "settingsstore.h"
#include "coreapi.h"

#include <QDebug>
#include <QDir>
#include <QFile>
#include <QJsonArray>
#include <QJsonDocument>
#include <QStandardPaths>
#include <QTimer>

#include <utility>

namespace {
QJsonArray parseArr(const QString &json)
{
    return QJsonDocument::fromJson(json.toUtf8()).array();
}
} // namespace

CatalogController::CatalogController(Manager &manager)
    : m_manager(manager)
    , m_bridge(manager.m_bridge)
    , m_currentSessionId(manager.m_currentSessionId)
    , m_activePeerLabel(manager.m_activePeerLabel)
    , m_pendingRecipeId(manager.m_pendingRecipeId)
    , m_pendingProjectFiling(manager.m_pendingProjectFiling)
    , m_discoveringExt(manager.m_discoveringExt)
    , m_discoveringFull(manager.m_discoveringFull)
    , m_discoveringAttached(manager.m_discoveringAttached)
    , m_tools(manager.m_tools)
    , m_configuredProviders(manager.m_configuredProviders)
    , m_recipes(manager.m_recipes)
    , m_schedules(manager.m_schedules)
    , m_skills(manager.m_skills)
    , m_supportedModels(manager.m_supportedModels)
    , m_serverConfig(manager.m_serverConfig)
    , m_gooseSecretKeys(manager.m_gooseSecretKeys)
    , m_extDefs(manager.m_extDefs)
    , m_catalogDefs(manager.m_catalogDefs)
    , m_sessionExts(manager.m_sessionExts)
    , m_sessionRestricted(manager.m_sessionRestricted)
    , m_peekQueue(manager.m_peekQueue)
    , m_peekFailed(manager.m_peekFailed)
    , m_peekTimer(manager.m_peekTimer)
    , m_toolCatalog(manager.m_toolCatalog)
    , m_prompting(manager.m_prompting)
    , m_compacting(manager.m_compacting)
    , m_activeRunId(manager.m_activeRunId)
{
}

void CatalogController::clearSessionState()
{
    m_tools.clear();
    m_extDefs.clear();
    m_catalogDefs.clear();
    m_sessionExts.clear();
    m_sessionRestricted.clear();
    m_peekQueue.clear();
    m_peekFailed.clear();
}

void CatalogController::timingLog(const QString &line) { CoreApi::timingLog(line); }
void CatalogController::newChat() { m_manager.newChat(); }
QByteArray CatalogController::toolCatalogs() const { return m_manager.m_settings.toolCatalogs(); }
void CatalogController::setToolCatalogs(const QByteArray &json) { m_manager.m_settings.setToolCatalogs(json); }
bool CatalogController::sessionIsOpen() const { return m_manager.sessionIsOpen(); }
bool CatalogController::configuredProvidersOnly() const { return m_manager.configuredProvidersOnly(); }

QVariantList CatalogController::filterProviders(const QVariantList &choices, const QStringList &configured,
                                      bool configuredOnly, const QString &current)
{
    QVariantList keep;
    if (!configuredOnly || configured.isEmpty()) {
        keep = choices;
    } else {
        for (const QVariant &choice : choices) {
            const QString value = choice.toMap().value(QStringLiteral("value")).toString();
            // `current` is kept unconditionally: a disabled/off-catalog pick still has to
            // show in its own combo, or it looks like the app switched provider by itself.
            if (value == current || configured.contains(value))
                keep.append(choice);
        }
        // Never hand back an empty model: a stale inventory that matches nothing (or an
        // all-unconfigured server) degrades to the full list instead of a blank combo.
        if (keep.isEmpty())
            keep = choices;
    }
    // Two choices can carry the SAME display label. An exact (name, value) pair is
    // nothing but a duplicate — it picks the same provider twice — so it is dropped;
    // a shared label with DIFFERENT values (a CLI-detected entry beside its API
    // twin) keeps both, because dropping either would make one unreachable, and the
    // later ones carry their id so they can be told apart.
    QVariantList unique;
    QHash<QString, int> labelAt;
    for (const QVariant &choice : keep) {
        QVariantMap entry = choice.toMap();
        const QString label = entry.value(QStringLiteral("name")).toString();
        if (label.isEmpty()) {
            unique.append(entry);
            continue;
        }
        const QString value = entry.value(QStringLiteral("value")).toString();
        const QString exactKey = label + QLatin1Char('\n') + value;
        if (labelAt.contains(exactKey))
            continue;   // same label AND same value: a true duplicate
        if (labelAt.contains(label)) {
            entry[QStringLiteral("name")] = value.isEmpty()
                                                ? label
                                                : label + QStringLiteral(" (") + value + QLatin1Char(')');
            labelAt.insert(label + QLatin1Char('\n') + value, unique.size());
        } else {
            labelAt.insert(label, unique.size());
            labelAt.insert(exactKey, unique.size());
        }
        unique.append(entry);
    }
    return unique;
}

QStringList CatalogController::configuredProvidersFromJson(const QString &json)
{
    // goose's inventory of providers. `configured` alone is too broad: goose also marks
    // local endpoints and detected CLIs usable with nothing set. `hasCredentials` (the
    // core's stricter signal — a provider config field is actually set) keeps only the
    // providers the user actually set up. When the core doesn't send it (older .so) fall
    // back to `configured` so nothing regresses.
    QStringList configured;
    for (const auto &el : parseArr(json)) {
        const QJsonObject o = el.toObject();
        const QString id = o.value("providerId").toString();
        if (id.isEmpty() || !o.value("configured").toBool())
            continue;
        const bool hasCredentials = o.contains("hasCredentials")
                                        ? o.value("hasCredentials").toBool()
                                        : true;
        if (hasCredentials)
            configured << id;
    }
    return configured;
}

void CatalogController::onProviders(const QString &json)
{
    // A valid inventory array is authoritative — including an empty one, which now
    // clears the configured list (grouse#93). A malformed/missing reply (an older
    // server's `Value::Null`) is not an answer and keeps the previous state.
    const QJsonDocument doc = QJsonDocument::fromJson(json.toUtf8());
    if (!doc.isArray())
        return;
    m_configuredProviders = configuredProvidersFromJson(json);
    emit m_manager.providersChanged();
}

bool CatalogController::gooseSupported() const
{
    return m_manager.gooseSupportedForCurrentChat();
}

bool CatalogController::mainGooseSupported() const
{
    return m_manager.mainGooseSupported();
}

void CatalogController::refreshProviders()
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    // ASK goose to refresh each provider's saved model inventory from its live API
    // before reading the list. `providers/list` alone only reads the saved snapshot,
    // which goose updates on session init / config changes, not when a picker opens.
    const bool hasRefresh = api.grouse_unstable_providers_refresh != nullptr;
    m_manager.runUnstableOnCore(QString(), [api, h, hasRefresh] {
        if (hasRefresh)
            api.grouse_unstable_providers_refresh(h);
        else if (api.grouse_unstable_providers_list)
            api.grouse_unstable_providers_list(h);
    });
}

QVariantList CatalogController::filterConfiguredProviders(const QVariantList &choices, const QString &current) const
{
    return filterProviders(choices, m_configuredProviders, configuredProvidersOnly(), current);
}

void CatalogController::refreshRecipes()
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    // Unstable-list calls are synchronous RPCs in the core: keep them off the
    // Qt main thread so opening a dialog never freezes the window (grouse#112).
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h] {
        api.grouse_unstable_recipes_list(h);
        api.grouse_unstable_schedules_list(h);
    });
}

void CatalogController::runRecipe(const QString &id)
{
    if (!id.isEmpty() && !mainGooseSupported())
        return;
    m_pendingRecipeId = id;
    m_pendingProjectFiling.clear();
    newChat();
}

void CatalogController::scheduleRecipe(const QString &id, const QString &cron)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray rid = id.toUtf8();
    const QByteArray c = cron.toUtf8();
    const bool hasCron = !cron.isEmpty();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, rid, c, hasCron] {
        api.grouse_unstable_recipes_schedule(h, rid.constData(),
                                             hasCron ? c.constData() : nullptr);
    });
}

void CatalogController::deleteRecipe(const QString &id)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray rid = id.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, rid] {
        api.grouse_unstable_recipes_delete(h, rid.constData());
    });
}

// recipes/save replaces the WHOLE recipe: the DTO must be the complete listed
// object with only the edited keys changed (mirrors Android's recipeWith).

void CatalogController::saveRecipe(const QString &id, const QString &recipeJson)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray rid = id.toUtf8();
    const QByteArray rj = recipeJson.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, rid, rj] {
        api.grouse_unstable_recipes_save(h, rid.constData(), rj.constData());
    });
}

void CatalogController::setSchedulePaused(const QString &scheduleId, bool paused)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray s = scheduleId.toUtf8();
    auto f = paused ? m_bridge->api().grouse_unstable_schedules_pause
                    : m_bridge->api().grouse_unstable_schedules_unpause;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [f, h, s] { f(h, s.constData()); });
}

void CatalogController::runScheduleNow(const QString &scheduleId)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray s = scheduleId.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    // `schedules/run-now` blocks server-side for the whole run; never on the UI
    // thread (the core's own warning on schedules_run_now).
    m_manager.runUnstableOnCore(QString(), [api, h, s] {
        api.grouse_unstable_schedules_run_now(h, s.constData());
    });
}

void CatalogController::refreshSkills()
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    const QByteArray type = QByteArrayLiteral("skill");
    m_manager.runUnstableOnCore(QString(), [api, h, type] {
        api.grouse_unstable_sources_list(h, type.constData());
    });
}

void CatalogController::saveSkill(const QString &path, const QString &name,
                        const QString &description, const QString &content)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable() || path.isEmpty())
        return;
    const QByteArray type = QByteArrayLiteral("skill");
    const QByteArray p = path.toUtf8();
    const QByteArray nm = name.toUtf8();
    const QByteArray d = description.toUtf8();
    const QByteArray c = content.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, type, p, nm, d, c] {
        api.grouse_unstable_sources_update(h, type.constData(), p.constData(),
                                          nm.constData(), d.constData(), c.constData());
    });
}

// The project's whole source is replaced (the same sources/update the skills
// use, type "project"); the core re-lists projects on the reply, so open
// views refresh on their own.

void CatalogController::deleteSkill(const QString &path)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable() || path.isEmpty())
        return;
    const QByteArray type = QByteArrayLiteral("skill");
    const QByteArray p = path.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, type, p] {
        api.grouse_unstable_sources_delete(h, type.constData(), p.constData());
    });
}

// ---- server config (providers) ---------------------------------------------

void CatalogController::setServerConfig(const QString &key, const QString &value)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray k = key.toUtf8();
    const QByteArray v = value.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, k, v] {
        api.grouse_unstable_config_upsert(h, k.constData(), v.constData());
        api.grouse_unstable_config_read(h, k.constData());
    });
}

void CatalogController::readServerConfig(const QString &key)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const QByteArray k = key.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, k] {
        api.grouse_unstable_config_read(h, k.constData());
    });
}

void CatalogController::refreshGooseConfig()
{
    // read-all emits one on_config_value per NON-secret key. Clear the local
    // cache even when there is no negotiated endpoint: this is local state, not
    // an RPC, and the editor must not show stale rows after a downgrade.
    m_serverConfig.clear();
    emit m_manager.serverConfigChanged();
    if (m_bridge && m_bridge->isAvailable() && !mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable() || !m_bridge->api().grouse_unstable_config_read_all)
        return;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h] {
        api.grouse_unstable_config_read_all(h);
    });
}

void CatalogController::readGooseConfig(const QString &key, bool isSecret)
{
    if (key.isEmpty() || !mainGooseSupported())
        return;
    if (isSecret)
        m_gooseSecretKeys.insert(key);
    if (!m_bridge || !m_bridge->isAvailable() || !m_bridge->api().grouse_unstable_config_read_ex)
        return;
    const QByteArray k = key.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    const int secret = isSecret ? 1 : 0;
    m_manager.runUnstableOnCore(QString(), [api, h, k, secret] {
        api.grouse_unstable_config_read_ex(h, k.constData(), secret);
    });
}

void CatalogController::setGooseConfig(const QString &key, const QString &value, bool isSecret)
{
    if (key.isEmpty() || !mainGooseSupported())
        return;
    // The flag is recorded before the intent so the read-back (which arrives on
    // on_config_value with no secret marker) can be masked immediately.
    if (isSecret)
        m_gooseSecretKeys.insert(key);
    else
        m_gooseSecretKeys.remove(key);
    if (!m_bridge || !m_bridge->isAvailable() || !m_bridge->api().grouse_unstable_config_upsert_ex)
        return;
    const QByteArray k = key.toUtf8();
    const QByteArray v = value.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    const int secret = isSecret ? 1 : 0;
    m_manager.runUnstableOnCore(QString(), [api, h, k, v, secret] {
        api.grouse_unstable_config_upsert_ex(h, k.constData(), v.constData(), secret);
    });
    // Queued behind the upsert (one worker, FIFO): the read-back reflects it.
    readGooseConfig(key, isSecret);
}

void CatalogController::removeGooseConfig(const QString &key, bool isSecret)
{
    if (key.isEmpty() || !mainGooseSupported())
        return;
    if (m_bridge && m_bridge->isAvailable() && m_bridge->api().grouse_unstable_config_remove) {
        const QByteArray k = key.toUtf8();
        const CoreBridge::AimsApi api = m_bridge->api();
        void *h = m_bridge->handle();
        const int secret = isSecret ? 1 : 0;
        m_manager.runUnstableOnCore(QString(), [api, h, k, secret] {
            api.grouse_unstable_config_remove(h, k.constData(), secret);
        });
    }
    // Deleted secrets must not come back as a masked row that can never be
    // re-read by read-all. A non-secret key is forgotten by the refresh too.
    m_gooseSecretKeys.remove(key);
    refreshGooseConfig();
}

void CatalogController::refreshSupportedModels(const QString &providerId)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable() || providerId.isEmpty()
        || !m_bridge->api().grouse_unstable_supported_models)
        return;
    const QByteArray p = providerId.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h, p] {
        api.grouse_unstable_supported_models(h, p.constData());
    });
}

// ---- per-session tool management ------------------------------------------

void CatalogController::refreshToolGroups()
{
    if ((m_currentSessionId.isEmpty() && !m_activePeerLabel.isEmpty())
        || (m_currentSessionId.isEmpty() ? !mainGooseSupported() : !gooseSupported()))
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    if (m_toolGroupsRefreshQueued)
        return;
    m_toolGroupsRefreshQueued = true;
    // Showing the panel, switching chats and expanding Tools all ask in one
    // burst; collapse them into a single worker pass that reads the latest
    // session id (grouse#112). The 25 ms is below perception and lets the
    // caller finish updating m_currentSessionId first.
    QTimer::singleShot(25, &m_manager, [this] {
        m_toolGroupsRefreshQueued = false;
        refreshToolGroupsNow();
    });
}

void CatalogController::refreshToolGroupsNow()
{
    if ((m_currentSessionId.isEmpty() && !m_activePeerLabel.isEmpty())
        || (m_currentSessionId.isEmpty() ? !mainGooseSupported() : !gooseSupported()))
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    // The row catalog is the GLOBAL extension list; the switches are the CURRENT
    // session's attached set; the tool checkboxes are the session's active tools.
    // All three, every time — the switches used to refresh only as a side effect
    // of an add's re-list, so opening a chat showed everything OFF until the user
    // toggled one thing (which "fixed" the rest).
    const QByteArray sid = m_currentSessionId.toUtf8();
    const bool hasSession = !sid.isEmpty();
    // These are synchronous RPCs (`config/extensions/list`, `tools/list`,
    // `session/extensions/list`): on the UI thread opening the Tools panel froze
    // the whole window for seconds (grouse#112). Run them on the core worker.
    m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, hasSession] {
        if (!api.grouse_ready(h))
            return;
        if (!hasSession) {
            // No chat open: the rows still have to come from somewhere, and with no
            // session to route on that is the main server's config.yaml.
            api.grouse_unstable_list_global_extensions(h);
            return;
        }
        // The CATALOG for this chat (its own server — the peer's, for a roam chat).
        // Asking the main connection instead is what made a peer chat's sheet list
        // the local server's rows while offering nothing the chat actually lacked.
        api.grouse_unstable_extension_catalog(h, sid.constData());
        api.grouse_unstable_list_tools(h, sid.constData());
        api.grouse_unstable_session_extensions_list(h, sid.constData());
    });
}

void CatalogController::discoverToolGroup(const QString &extName)
{
    const ExtDef *d = extDef(extName);
    if (!d || m_toolCatalog.contains(extName) || !gooseSupported()
        || !m_bridge || !m_bridge->isAvailable()
        || m_currentSessionId.isEmpty())   // a peek without an open session can never be confirmed
        return;
    QJsonObject unfiltered = d->raw;
    unfiltered.insert("available_tools", QJsonArray());
    m_discoveringExt = extName;
    // Peek works for DETACHED rows too (that's the point: read the tool list
    // without paying its context cost). goose only enumerates tools of a
    // RUNNING extension, so the peek attaches it for one list round-trip —
    // and detaches it again unless it was already in the session. A leading
    // remove is only sent for an attached row (remove of a never-attached one
    // is a server-side "not found" error).
    m_discoveringAttached = m_sessionExts.contains(extName);
    const QByteArray sid = m_currentSessionId.toUtf8();
    const QByteArray ext = QJsonDocument(unfiltered).toJson(QJsonDocument::Compact);
    const QByteArray extKey = d->key.toUtf8();
    const bool attached = m_discoveringAttached;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, ext, extKey, attached] {
        if (attached)
            api.grouse_unstable_session_extensions_remove(h, sid.constData(), extKey.constData());
        api.grouse_unstable_session_extensions_add(h, sid.constData(), ext.constData());
    });
}

void CatalogController::setSessionExtensionEnabled(const QString &extName, bool enabled)
{
    if (!gooseSupported() || m_currentSessionId.isEmpty()
        || !m_bridge || !m_bridge->isAvailable())
        return;
    const ExtDef *d = extDef(extName);
    if (!d)
        return;
    const QByteArray sid = m_currentSessionId.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    if (enabled) {
        if (!m_sessionExts.contains(extName))
            m_sessionExts << extName;
        // The optimistic attach carries whatever allowlist the global profile
        // has, so the restriction set must match until the server re-lists.
        if (d->raw.value(QStringLiteral("available_tools")).toArray().isEmpty())
            m_sessionRestricted.remove(extName);
        else
            m_sessionRestricted.insert(extName);
        const QByteArray addJson = QJsonDocument(d->raw).toJson(QJsonDocument::Compact);
        m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, addJson] {
            api.grouse_unstable_session_extensions_add(h, sid.constData(), addJson.constData());
        });
    } else {
        m_sessionExts.removeAll(extName);
        m_sessionRestricted.remove(extName);
        const QByteArray extKey = d->key.toUtf8();
        m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, extKey] {
            api.grouse_unstable_session_extensions_remove(h, sid.constData(), extKey.constData());
        });
    }
    publishToolGroups();
    saveToolCache(m_currentSessionId);
}

void CatalogController::setSessionToolEnabled(const QString &extName, const QString &toolName, bool on)
{
    const ExtDef *d = extDef(extName);
    if (!d)
        return;
    // Acting on a session needs one open: these RPCs carry the session id, and
    // goose answers every one it cannot resolve with its own error — three of
    // them for one toggle, on a chat whose transcript is still on screen from
    // the cache (grouse#20). Browsing the catalog stays fine; only acting needs
    // a chat. Android has guarded all of these with `activeSessionId() ?: return`
    // from the start.
    if (!sessionIsOpen() || !gooseSupported())
        return;
    const QString prefix = d->key + QStringLiteral("__");
    if (!m_sessionExts.contains(extName)) {
        // Ticking a tool on a DETACHED row attaches the extension restricted
        // to exactly that tool — the whole point of letting you browse lists
        // without attaching: you enable one tool, not all of them.
        if (!on || !m_bridge || !m_bridge->isAvailable())
            return;
        QJsonObject scoped = d->raw;
        scoped.insert("available_tools", QJsonArray{toolName});   // BARE name
        const QByteArray sid = m_currentSessionId.toUtf8();
        const QByteArray addJson = QJsonDocument(scoped).toJson(QJsonDocument::Compact);
        const CoreBridge::AimsApi api = m_bridge->api();
        void *h = m_bridge->handle();
        m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, addJson] {
            api.grouse_unstable_session_extensions_add(h, sid.constData(), addJson.constData());
        });
        m_sessionExts << extName;
        m_sessionRestricted.insert(extName);   // restricted to that one tool
        publishToolGroups();
        saveToolCache(m_currentSessionId);
        return;
    }
    QSet<QString> current;
    for (const auto &t : m_tools)
        if (t.startsWith(prefix))
            current << t;
    if (on == current.contains(prefix + toolName))
        return;
    if (on) current << (prefix + toolName);
    else current.remove(prefix + toolName);
    setSessionTools(extName, current.values());
}

// ---- global (config.yaml) extensions ----------------------------------------

void CatalogController::refreshGlobalExtensions()
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString(), [api, h] {
        api.grouse_unstable_list_global_extensions(h);
    });
}

void CatalogController::setGlobalExtensionEnabled(const QString &extKey, bool enabled)
{
    if (!mainGooseSupported())
        return;
    if (!m_bridge || !m_bridge->isAvailable())
        return;
    // GLOBAL means the main server's config.yaml: a row that exists only in the chat's
    // catalog (a peer's extension) must not be written here, or a peer-only key would
    // land in this box's config as a phantom.
    const ExtDef *d = globalExtDef(extKey);
    if (!d)
        return;
    const QByteArray key = d->key.toUtf8();
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    const int on = enabled ? 1 : 0;
    m_manager.runUnstableOnCore(QString(), [api, h, key, on] {
        api.grouse_unstable_set_extension_enabled(h, key.constData(), on);
    });
}

void CatalogController::setGlobalToolEnabled(const QString &extName, const QString &toolName, bool on)
{
    if (!mainGooseSupported())
        return;
    const ExtDef *d = globalExtDef(extName);
    if (!d)
        return;
    QSet<QString> current(d->availableTools.constBegin(), d->availableTools.constEnd());
    // available_tools is a list of BARE tool names (server-verified), both read and written.
    if (on == current.contains(toolName))
        return;
    if (on) current << toolName;
    else current.remove(toolName);
    QJsonObject scoped = d->raw;
    QJsonArray arr;
    for (const auto &t : std::as_const(current))
        arr.append(t);
    scoped.insert("available_tools", arr);
    const QByteArray addJson = QJsonDocument(scoped).toJson(QJsonDocument::Compact);
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    const int enabled = d->enabled ? 1 : 0;
    m_manager.runUnstableOnCore(QString(), [api, h, addJson, enabled] {
        api.grouse_unstable_add_extension(h, addJson.constData(), enabled);
    });
}

// ---- tool-group plumbing ---------------------------------------------------

QVariant CatalogController::globalExtensions() const
{
    QVariantList out;
    for (const auto &d : m_extDefs) {
        QVariantMap group;
        group["name"] = d.name;   // display
        group["key"] = d.key;     // identity: toggles + tool prefixes are keyed by configKey
        group["type"] = d.type;
        group["attrib"] = d.attrib;
        group["enabled"] = d.enabled;
        QVariantList tools;
        const QString prefix = d.key + QStringLiteral("__");
        const QSet<QString> allowed(d.availableTools.constBegin(), d.availableTools.constEnd());
        if (allowed.isEmpty()) {
            const QStringList full = m_toolCatalog.value(d.key);
            for (const auto &t : full)
                tools << QVariantMap{{"name", t.mid(prefix.length())}, {"on", true}};
        } else {
            // available_tools entries are BARE tool names (verified live: a prefixed
            // allowlist matches nothing and silently disables the whole extension).
            for (const auto &t : d.availableTools)
                tools << QVariantMap{{"name", t}, {"on", true}};
        }
        group["tools"] = tools;
        out << group;
    }
    return out;
}

QVariant CatalogController::toolGroups() const
{
    QVariantList out;
    const QSet<QString> active(m_tools.constBegin(), m_tools.constEnd());
    const QSet<QString> enabled(m_sessionExts.constBegin(), m_sessionExts.constEnd());
    // Every identity here is the extension KEY; `name` is carried per group for display.
    QStringList allKeys;
    for (const auto &d : (m_catalogDefs.isEmpty() ? m_extDefs : m_catalogDefs))
        allKeys << d.key;
    for (const auto &n : m_sessionExts)
        if (!allKeys.contains(n))
            allKeys << n;

    // Some goose versions expose tools before extension profiles: group the
    // active names directly so the panel stays useful.
    if (allKeys.isEmpty() && !m_tools.isEmpty()) {
        QHash<QString, QVariantList> grouped;
        QStringList groupNames;
        for (const auto &tool : m_tools) {
            const int sep = tool.indexOf(QStringLiteral("__"));
            const QString group = sep > 0 ? tool.left(sep) : QStringLiteral("Built-in");
            const QString child = sep > 0 ? tool.mid(sep + 2) : tool;
            if (!grouped.contains(group))
                groupNames << group;
            grouped[group] << QVariantMap{{"name", child}, {"on", true}};
        }
        for (const auto &groupName : std::as_const(groupNames)) {
            out << QVariantMap{{"name", groupName},
                               {"key", groupName},
                               {"attrib", groupName != QStringLiteral("Built-in")},
                               {"enabled", true},
                               {"known", true},
                               {"expandable", grouped.value(groupName).size() >= 2},
                               {"tools", grouped.value(groupName)}};
        }
        return out;
    }

    for (const auto &key : std::as_const(allKeys)) {
        QVariantMap group;
        const ExtDef *d = extDef(key);
        group["name"] = d ? d->name : key;
        group["key"] = key;
        const bool attrib = d && d->attrib;
        group["attrib"] = attrib;
        const bool attached = enabled.contains(key);
        group["enabled"] = attached;
        const QString prefix = key + QStringLiteral("__");
        QVariantList tools;
        const bool cached = m_toolCatalog.contains(key);
        QStringList pool = cached ? m_toolCatalog.value(key) : QStringList();
        if (pool.isEmpty()) {
            for (const auto &t : m_tools)
                if (t.startsWith(prefix))
                    pool << t;
        }
        // Is the sub-tool LIST fully known without a peek? Either yes (cached
        // from a discovery this run — the catalog is kept across chats) or by
        // derivation: an attached row with NO session allowlist runs
        // unfiltered, so its active namespaced tools are the whole list. A
        // zero-active derivation is only trusted for non-mcp rows — an mcp
        // that has not finished starting also lists zero, and demoting it to
        // "no sub-tools" would hide a real arrow.
        const bool derivedComplete =
            attached && !m_sessionRestricted.contains(key);
        const bool derivedZeroUntrusted =
            pool.isEmpty() && d && d->type == QLatin1String("mcp");
        const bool known = cached || (derivedComplete && !derivedZeroUntrusted);
        group["known"] = known;
        // The expander is about SUB-TOOLS, not attachment: unknown rows get the
        // arrow as a PEEK (list without keeping it attached); known rows keep it
        // only at >=2 sub-tools — one-tool and bare-named rows have nothing to
        // expand.
        group["expandable"] = known ? (pool.size() >= 2) : true;
        for (const auto &t : pool) {
            tools << QVariantMap{{"name", t.mid(prefix.length())},
                                 {"on", active.contains(t)}};
        }
        group["tools"] = tools;
        out << group;
    }
    return out;
}

QList<CatalogController::ExtDef> CatalogController::parseExtDefs(const QString &json)
{
    QList<ExtDef> out;
    for (const auto &el : parseArr(json)) {
        const QVariantMap m = el.toObject().toVariantMap();
        // The server nests the definition: {"extension": {...}, "enabled": bool,
        // "configKey": "..."}. Read the nested object (with a flat fallback) so
        // names/types aren't blank — the old code read the top level, where
        // those fields don't exist, producing empty-named groups that all
        // shared one enabled state.
        QVariantMap e = m.value("extension").toMap();
        if (e.isEmpty())
            e = m;
        // Server-backed/custom extensions (mcp, bundled:false) carry their
        // identifier in configKey / server.name, not extension.name — only
        // bundled platform/builtin ones expose `name`. Resolve in that order so
        // the panel isn't full of empty-named groups that share one state.
        QString extName = e.value("name").toString();
        if (extName.isEmpty())
            extName = m.value("configKey").toString();
        if (extName.isEmpty())
            extName = e.value("server").toMap().value("name").toString();
        ExtDef d;
        d.name = extName;
        // Identity is the KEY (session list calls it extensionKey, global list
        // configKey). The display name can differ: "Extension Manager" is keyed
        // "extensionmanager", and remove/toggles only accept the key.
        d.key = m.value("configKey").toString().isEmpty() ? extName
                                                         : m.value("configKey").toString();
        d.type = e.value("type").toString();
        // mcp-backed extensions namespace their tools; mark them addable so the
        // panel offers the per-tool toggle the server's add/remove expects.
        d.attrib = e.value("attrib").toBool() || d.type == QLatin1String("mcp");
        d.enabled = m.contains("enabled")
            ? m.value("enabled").toBool()
            : e.value("enabled").toBool();
        d.raw = QJsonObject::fromVariantMap(e);
        // session/extensions/add needs a top-level `name` to identify the
        // extension; server-backed (mcp) defs carry it only in server.name, so
        // inject the resolved id — otherwise the server silently ignores the
        // add and the session-extensions re-list reverts the toggle.
        if (d.raw.value("name").toString().isEmpty() && !d.name.isEmpty())
            d.raw.insert(QStringLiteral("name"), d.name);
        const QVariantList at = m.value("availableTools").toList();
        for (const auto &a : at)
            d.availableTools << a.toString();
        out << d;
    }
    return out;
}

const CatalogController::ExtDef *CatalogController::extDef(const QString &key) const
{
    // The CHAT's server first: for a roam chat that is the peer's definition, and it is
    // the one its session/extensions/add accepts. A key only the main server knows still
    // resolves for the tool grouping and for the settings screen's rows.
    for (const auto &d : m_catalogDefs)
        if (d.key == key)
            return &d;
    return globalExtDef(key);
}

const CatalogController::ExtDef *CatalogController::globalExtDef(const QString &key) const
{
    for (const auto &d : m_extDefs)
        if (d.key == key)
            return &d;
    return nullptr;
}

void CatalogController::setSessionTools(const QString &extName, const QStringList &allowed)
{
    const ExtDef *d = extDef(extName);
    if (!d)
        return;
    if (!sessionIsOpen() || !gooseSupported())
        return;
    const QStringList full = m_toolCatalog.value(extName);
    const QStringList list =
        (!full.isEmpty() && allowed.size() >= full.size()) ? QStringList() : allowed;
    QJsonObject scoped = d->raw;
    QJsonArray arr;
    // The caller passes fully-qualified `key__tool` names (they come from the session's
    // tool list); the server's available_tools matches on BARE names — a prefixed entry
    // silently filters out every tool (verified live). Strip on the way out.
    const QString strip = d->key + QStringLiteral("__");
    for (const auto &t : list)
        arr.append(t.startsWith(strip) ? t.mid(strip.length()) : t);
    scoped.insert("available_tools", arr);
    if (arr.isEmpty())
        m_sessionRestricted.remove(extName);   // empty allowlist = unfiltered
    else
        m_sessionRestricted.insert(extName);
    m_discoveringExt.clear();
    const QByteArray sid = m_currentSessionId.toUtf8();
    const QByteArray extKey = d->key.toUtf8();
    const QByteArray addJson = QJsonDocument(scoped).toJson(QJsonDocument::Compact);
    const CoreBridge::AimsApi api = m_bridge->api();
    void *h = m_bridge->handle();
    m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, extKey, addJson] {
        api.grouse_unstable_session_extensions_remove(h, sid.constData(), extKey.constData());
        api.grouse_unstable_session_extensions_add(h, sid.constData(), addJson.constData());
    });
}

void CatalogController::publishToolGroups()
{
    emit m_manager.toolGroupsChanged();
}

void CatalogController::loadToolCache(const QString &sessionId)
{
    // The catalogue is extension knowledge, not session state: reading it back
    // is what lets "does this row have >=2 sub-tools?" survive a restart
    // instead of re-arrowing every row on first open. Only keys not already
    // learned this run are merged (live truth wins over memory).
    // Global memory first: one server-wide sweep result shared by every chat.
    const QByteArray persisted =
        toolCatalogs();
    if (!persisted.isEmpty()) {
        const QJsonObject cats = QJsonDocument::fromJson(persisted).object();
        for (auto it = cats.constBegin(); it != cats.constEnd(); ++it) {
            if (m_toolCatalog.contains(it.key()))
                continue;
            QStringList tools;
            for (const auto &v : it.value().toArray())
                tools << v.toString();
            m_toolCatalog.insert(it.key(), tools);
        }
    }
    if (sessionId.isEmpty())
        return;
    QString safe = sessionId;
    safe.replace(QLatin1Char('/'), QLatin1Char('_'));
    const QString base = QStandardPaths::writableLocation(QStandardPaths::CacheLocation);
    QFile f(base + QStringLiteral("/") + safe + QStringLiteral("-tools.json"));
    if (!f.open(QIODevice::ReadOnly))
        return;
    const QJsonObject catalogs = QJsonDocument::fromJson(f.readAll()).object()
                                   .value(QStringLiteral("catalog")).toObject();
    for (auto it = catalogs.constBegin(); it != catalogs.constEnd(); ++it) {
        if (m_toolCatalog.contains(it.key()))
            continue;
        QStringList tools;
        for (const auto &v : it.value().toArray())
            tools << v.toString();
        m_toolCatalog.insert(it.key(), tools);   // an empty list is real knowledge too
    }
}

void CatalogController::saveToolCache(const QString &sessionId) const
{
    if (sessionId.isEmpty())
        return;
    QJsonObject root;
    QJsonArray tools;
    for (const auto &tool : m_tools)
        tools.append(tool);
    root.insert("tools", tools);

    QJsonArray sessionExtensions;
    for (const auto &name : m_sessionExts)
        sessionExtensions.append(name);
    root.insert("sessionExtensions", sessionExtensions);

    QJsonArray extensions;
    for (const auto &d : m_extDefs) {
        QJsonArray availableTools;
        for (const auto &tool : d.availableTools)
            availableTools.append(tool);
        extensions.append(QJsonObject{
            {"name", d.name},
            {"type", d.type},
            {"attrib", d.attrib},
            {"availableTools", availableTools},
            {"raw", d.raw},
        });
    }
    root.insert("extensions", extensions);

    QJsonObject catalogs;
    for (auto it = m_toolCatalog.constBegin(); it != m_toolCatalog.constEnd(); ++it) {
        QJsonArray toolsForExtension;
        for (const auto &tool : it.value())
            toolsForExtension.append(tool);
        catalogs.insert(it.key(), toolsForExtension);
    }
    root.insert("catalog", catalogs);

    QString safe = sessionId;
    safe.replace(QLatin1Char('/'), QLatin1Char('_'));
    const QString base = QStandardPaths::writableLocation(QStandardPaths::CacheLocation);
    QDir().mkpath(base);
    QFile f(base + QStringLiteral("/") + safe + QStringLiteral("-tools.json"));
    if (f.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        f.write(QJsonDocument(root).toJson(QJsonDocument::Compact));
        f.close();
    }
}

void CatalogController::onSessionExtensions(const QStringList &names, const QSet<QString> &restricted)
{
    m_sessionExts = names;
    m_sessionRestricted = restricted;
    // Deferred peek commit (see onTools): the re-list that always follows a
    // session/extensions/add decides whether the peeked row really attached.
    if (!m_discoveringExt.isEmpty()) {
        const QString target = m_discoveringExt;
        const bool attachedNow = names.contains(target);
        const bool wasAttached = m_discoveringAttached;
        m_discoveringExt.clear();
        m_peekQueue.removeAll(target);       // this row is handled (or was repaired)
        if (!m_peekQueue.isEmpty())
            m_peekTimer->start(400);
        if (attachedNow) {
            m_toolCatalog[target] = m_discoveringFull;
            if (wasAttached) {
                // Put the session's real restriction back (empty allowlist = all).
                const ExtDef *d = extDef(target);
                const QStringList allowed = d ? d->availableTools : QStringList();
                setSessionTools(target, allowed.isEmpty() ? m_discoveringFull : allowed);
            } else {
                // It was detached before the peek — detach it again; its tool
                // list is now known without having paid the context cost.
                m_sessionExts.removeAll(target);
                m_sessionRestricted.remove(target);
                if (m_bridge && m_bridge->isAvailable()) {
                    const QByteArray sid = m_currentSessionId.toUtf8();
                    const QByteArray extKey = target.toUtf8();
                    const CoreBridge::AimsApi api = m_bridge->api();
                    void *h = m_bridge->handle();
                    m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, extKey] {
                        api.grouse_unstable_session_extensions_remove(
                            h, sid.constData(), extKey.constData());
                        // The peek's tools reply left the unfiltered set in m_tools
                        // and remove re-lists nothing — re-pull the truth.
                        api.grouse_unstable_list_tools(h, sid.constData());
                    });
                }
            }
        } else if (wasAttached) {
            // The peek's add failed (extension won't start here) but the peek
            // had to remove it first — repair by re-adding the real profile.
            const ExtDef *d = extDef(target);
            if (d && m_bridge && m_bridge->isAvailable()) {
                const QByteArray sid = m_currentSessionId.toUtf8();
                const QByteArray addJson = QJsonDocument(d->raw).toJson(QJsonDocument::Compact);
                const CoreBridge::AimsApi api = m_bridge->api();
                void *h = m_bridge->handle();
                m_manager.runUnstableOnCore(QString::fromUtf8(sid), [api, h, sid, addJson] {
                    api.grouse_unstable_session_extensions_add(
                        h, sid.constData(), addJson.constData());
                });
            }
        }
        if (!attachedNow) {
            // A peek that never attached means the extension would not start —
            // stop THIS session's sweep from re-dialing a dead endpoint every
            // pass (one failed client-init per chat was the error-bubble bug).
            // Manual clicks bypass the memo; a fresh chat gets one retry.
            m_peekFailed.insert(target);
        }
        m_discoveringFull.clear();
        m_discoveringAttached = false;
        persistCatalogs();
    }
    buildPeekQueue();
    publishToolGroups();
    saveToolCache(m_currentSessionId);
}

void CatalogController::buildPeekQueue()
{
    if (!gooseSupported())
        return;
    if (!m_peekQueue.isEmpty() || !m_discoveringExt.isEmpty())
        return;                              // a sweep or a manual peek is running
    if (m_currentSessionId.isEmpty() || !m_activePeerLabel.isEmpty())
        return;                              // only the local chat can host a peek
    for (const auto &d : (m_catalogDefs.isEmpty() ? m_extDefs : m_catalogDefs))
        // Only rows the server actually runs: a peek is a real session attach, so a
        // GLOBALLY DISABLED extension (kwin's dead tailnet URI, say) must never be
        // dialed just to learn its tool count — the server's failed client-init
        // surfaces as an error bubble in the live chat (every chat, once per
        // unknown disabled row). Manual arrow clicks still peek anything: that is
        // an explicit request, and its failure is the user's to see.
        if (d.enabled && !m_toolCatalog.contains(d.key) && !m_sessionExts.contains(d.key)
            && !m_peekFailed.contains(d.key))
            m_peekQueue << d.key;
    if (!m_peekQueue.isEmpty())
        m_peekTimer->start(1500);
}

void CatalogController::doPeekStep()
{
    GROUSE_PHASE("phase peek");
    if (m_peekQueue.isEmpty())
        return;
    if (!gooseSupported()) {
        m_peekQueue.clear();
        return;
    }
    // Never interfere with an active turn — INCLUDING one started elsewhere
    // (m_activeRunId is the server's own echo, so scheduled runs steering into
    // this chat gate the sweep too), compaction, a manual peek, or a lost wire.
    if (m_prompting || m_compacting || !m_activeRunId.isEmpty()
        || !m_discoveringExt.isEmpty()
        || !m_bridge || !m_bridge->isAvailable()
        || !m_bridge->api().grouse_ready(m_bridge->handle())
        || m_currentSessionId.isEmpty() || !m_activePeerLabel.isEmpty()) {
        m_peekTimer->start(2500);            // retry when the chat goes quiet
        return;
    }
    while (!m_peekQueue.isEmpty()) {
        const QString key = m_peekQueue.takeFirst();
        if (m_toolCatalog.contains(key) || m_sessionExts.contains(key) || !extDef(key))
            continue;                        // state moved on; skip stale queue item
        discoverToolGroup(key);
        break;                               // the commit in onSessionExtensions re-arms
    }
    if (!m_peekQueue.isEmpty() && m_discoveringExt.isEmpty())
        m_peekTimer->start(700);             // safety re-arm if the peek never lands
}

void CatalogController::persistCatalogs()
{
    QJsonObject o;
    for (auto it = m_toolCatalog.constBegin(); it != m_toolCatalog.constEnd(); ++it) {
        QJsonArray a;
        for (const auto &t : it.value())
            a.append(t);
        o.insert(it.key(), a);
    }
    setToolCatalogs(QJsonDocument(o).toJson(QJsonDocument::Compact));
}

void CatalogController::onRecipes(const QVariantList &recipes)
{
    m_recipes = recipes;
    emit m_manager.recipesChanged();
}

void CatalogController::onSchedules(const QVariantList &schedules)
{
    m_schedules = schedules;
    emit m_manager.schedulesChanged();
}

void CatalogController::onSkills(const QVariantList &skills)
{
    m_skills = skills;
    emit m_manager.skillsChanged();
}

void CatalogController::onTools(const QVariantList &tools)
{
    QStringList names;
    for (const auto &v : tools)
        names << v.toString();
    m_tools = names;
    if (!m_discoveringExt.isEmpty()) {
        // Stash only. The catalog commit + the restore/detach happen when the
        // session-extensions re-list (which the core always sends after the
        // peek's add, and always second) confirms whether the peeked extension
        // is REALLY attached — a transient add that failed to start the
        // extension lists nothing, indistinguishable from a genuinely
        // tool-less/bare-named one except by the attach state.
        const QString prefix = m_discoveringExt + QStringLiteral("__");
        for (const auto &n : std::as_const(names))
            if (n.startsWith(prefix))
                m_discoveringFull << n;
    } else {
        publishToolGroups();
    }
    saveToolCache(m_currentSessionId);
    emit m_manager.toolsChanged();
}

/// Parse a `config/extensions/list` payload (`session/extensions/list` carries the same
/// extension objects, keyed `extensionKey` instead of `configKey`). One parser for both
/// lists: the settings screen's defaults and the chat's own server catalog are answered
/// by the same method on different connections, and they must read identically.

void CatalogController::onExtensions(const QVariantList &extensions)
{
    QJsonArray arr;
    for (const auto &v : extensions)
        arr.append(QJsonValue::fromVariant(v));
    m_extDefs = parseExtDefs(QString::fromUtf8(QJsonDocument(arr).toJson(QJsonDocument::Compact)));
    publishToolGroups();
    saveToolCache(m_currentSessionId);
    emit m_manager.globalExtensionsChanged();
    emit m_manager.toolsChanged();
}

void CatalogController::onExtensionCatalog(const QString &sid, const QString &json)
{
    // Stale replies from a chat the user already left must not become this
    // sheet's rows (same guard as the session list).
    if (!m_currentSessionId.isEmpty() && sid != m_currentSessionId)
        return;
    m_catalogDefs = parseExtDefs(json);
    buildPeekQueue();
    publishToolGroups();
}

void CatalogController::onServerConfigValue(const QString &key, const QString &value)
{
    m_serverConfig[key] = value;
    emit m_manager.serverConfigChanged();
}

void CatalogController::onSupportedModels(const QString &providerId, const QStringList &models)
{
    // Only a reply for the provider still on screen may replace the list: a slow
    // reply for the provider the user just switched away from used to repaint the
    // new provider's picker with the old one's models (grouse#93).
    if (providerId != m_manager.currentConfigValue(QStringLiteral("provider")))
        return;
    m_supportedModels.clear();
    for (const auto &m : models)
        m_supportedModels << m;
    emit m_manager.supportedModelsChanged();
}
