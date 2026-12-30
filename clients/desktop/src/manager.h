#pragma once

#include <QObject>
#include <QHash>
#include <QElapsedTimer>
#include <functional>
#include <QSet>
#include <QJsonArray>
#include <QJsonObject>
#include <QSettings>
#include <QVariant>
#include <QVariantList>
#include <QVariantMap>
#include <QVector>
#include <QPair>

#include "catalogcontroller.h"
#include "chatcontroller.h"
#include "coreapi.h"
#include "settingsstore.h"
#include "transcriptprojection.h"

class CoreBridge;
class AppBridgeServer;
class RoamListModel;
class SessionListModel;
class MessageListModel;
class QTimer;
class QThreadPool;

/**
 * Process-scoped owner of the chat state, exposed to QML as a context property
 * named `Mgr`. THE THIN CLIENT: the grouse-core library owns the connection,
 * the transcript, streaming and reconnect; this object keeps no wire client.
 * Every Q_INVOKABLE / Q_PROPERTY keeps its exact QML-visible name and
 * semantics; its body is now a call into the corresponding `grouse_*` intent
 * bridged through CoreBridge (dlopen'ed libgrouse_core.so). Core events arrive
 * via the listener table, are marshalled onto the Qt main thread, and drive the
 * models with identical observable behavior to the old local ACP client.
 */
/** May the wire carrying `lostSessionId` release the in-flight turn?
 *
 *  Only the wire that OWNS the turn may: a drop in another chat, or on the main
 *  socket while a peer owns the turn, must leave it alone. With no recorded owner
 *  (the prompt was armed but its session was not stamped), ownership falls back to
 *  the chat on screen — the one whose composer is stuck. Android parity:
 *  `ConnectionManager.Companion.turnOwnerMatches`.
 */
inline bool turnOwnerMatches(const QString &promptingSessionId,
                             const QString &currentSessionId,
                             const QString &lostSessionId)
{
    const QString owner = promptingSessionId.isEmpty() ? currentSessionId
                                                       : promptingSessionId;
    return owner == lostSessionId;
}

/** Shape the core's activity getter into what the panel paints: running lanes first,
 *  then finished lanes, each NEWEST FIRST (the core hands them over oldest first).
 *  Every lane gets `section` ("running" | "finished") for the ListView's sections and
 *  `finished` for the dimmed rows. `running` is the CORE's verdict: a stale
 *  `status: "in_progress"` from a stopped turn is history, not live work. */
QVariantList buildActivityLanes(const QJsonArray &lanes);

class Manager : public QObject
{
    Q_OBJECT
    // The extracted units reach the shared QML-facing state by reference; the
    // facade still owns the properties, signals and coreOn* dispatcher.
    friend class SettingsStore;
    friend class CoreApi;
    friend class TranscriptProjection;
    friend class CatalogController;
    friend class ChatController;
    friend class PushClient;
    friend class TstManager;
    Q_PROPERTY(QString host READ host WRITE setHost NOTIFY settingsChanged)
    Q_PROPERTY(QString port READ port WRITE setPort NOTIFY settingsChanged)
    Q_PROPERTY(QString secretKey READ secretKey WRITE setSecretKey NOTIFY settingsChanged)
    Q_PROPERTY(bool useTls READ useTls WRITE setUseTls NOTIFY settingsChanged)
    /** Trust-all TLS escape hatch for self-signed tailnet hosts. Off means WebPKI
     *  verification; turning it on accepts any certificate for this host. */
    Q_PROPERTY(bool acceptInvalidCerts READ acceptInvalidCerts WRITE setAcceptInvalidCerts NOTIFY settingsChanged)
    Q_PROPERTY(bool autoConnectEnabled READ autoConnectEnabled WRITE setAutoConnectEnabled NOTIFY settingsChanged)
    /** Desktop notifications for events the client already knows from its own
     *  connection (turn finished, approval needed, a session touched elsewhere). */
    Q_PROPERTY(bool notificationsEnabled READ notificationsEnabled WRITE setNotificationsEnabled NOTIFY settingsChanged)
    /** Filter the provider pickers to the ones the server reports as configured. The
     *  inventory is goose's own (`providers/list`, `configured` flag); the current pick is
     *  always kept so the combo can't appear to switch provider on its own. */
    Q_PROPERTY(bool configuredProvidersOnly READ configuredProvidersOnly WRITE setConfiguredProvidersOnly NOTIFY settingsChanged)
    Q_PROPERTY(QStringList configuredProviders READ configuredProviders NOTIFY providersChanged)
    /** Rewrite each tool run's label with a short model-written line (issue #13).
     *  Costs one small inference per turn, on a hidden session. */
    Q_PROPERTY(bool runSummaries READ runSummaries WRITE setRunSummaries NOTIFY settingsChanged)
    /// Review every dev-session turn on a hidden session (Settings → Dev). Off by
    /// default: each review is a real model call.
    // THE BOUNDARY (docs/NON_STANDARD.md): everything grouse adds that stock goose does not
    // have. Off is a plain goose client, and the CORE enforces it; the QML only hides the
    // entry points. Sub-switch: the assistant stack (My Day, threads, the Assistant chat).
    Q_PROPERTY(bool features READ features WRITE setFeatures NOTIFY settingsChanged)
    Q_PROPERTY(bool grouseTools READ grouseTools WRITE setGrouseTools NOTIFY settingsChanged)
    Q_PROPERTY(bool projectMemoryEnabled READ projectMemoryEnabled WRITE setProjectMemoryEnabled NOTIFY settingsChanged)
    Q_PROPERTY(bool assistantStack READ assistantStack WRITE setAssistantStack NOTIFY settingsChanged)
    Q_PROPERTY(bool advisor READ advisor WRITE setAdvisor NOTIFY settingsChanged)
    /// Reviews held for the CURRENT chat, newest first: [{text, anchor, at}]. A REVIEW is
    /// not transcript — a second opinion about a turn, shown beside it, never replayed into
    /// the conversation. Held per chat and never cleared by a new turn: a review takes 10–40 s
    /// to arrive, so a send used to delete the review the turn had just earned (2026-11-30).
    // Advisor notes are ROWS in the transcript (docs/ADVISOR.md): the core emits them as
    // `ItemKind::Advisor` items, so there is no list to publish here and no band to draw.
    // Outbound image rescale (CONTRACT §8.1). Default ON; persisted in QSettings
    // and pushed into the core on Ready + on toggle.
    Q_PROPERTY(bool rescaleImages READ rescaleImages WRITE setRescaleImages NOTIFY settingsChanged)
    /** Developer diagnostics: the core's turn log and per-chat turn state.
     *  DEFAULT OFF. The log is unescaped internal state (thread ids, wire
     *  stages, panic text) that means nothing to a normal user, so it is
     *  reachable only behind this switch — the Android client gates the same
     *  surface the same way. */
    Q_PROPERTY(bool debugTools READ debugTools WRITE setDebugTools NOTIFY settingsChanged)
    Q_PROPERTY(QString workingDir READ workingDir WRITE setWorkingDir NOTIFY settingsChanged)
    /** PEM file for a private CA. Read at connect time and handed to the core as
     *  `ca_cert_pem`; the phone takes the PEM text directly, the desktop a path
     *  because certificates are files here. */
    Q_PROPERTY(QString caCertPath READ caCertPath WRITE setCaCertPath NOTIFY settingsChanged)
    /** Roam (iroh peer transport) is opt-in: its sidebar tab and stored peers
     *  stay dormant until the user enables it in Settings. */
    Q_PROPERTY(bool roamEnabled READ roamEnabled WRITE setRoamEnabled NOTIFY settingsChanged)
    Q_PROPERTY(QString status READ status NOTIFY statusChanged)
    Q_PROPERTY(bool online READ online NOTIFY onlineChanged)
    /** Is a live wire carrying the chat ON SCREEN? For a peer-owned chat the main
     *  socket's `online` is the wrong question — it rides its own roam connection. */
    Q_PROPERTY(bool wireUpForCurrentChat READ wireUpForCurrentChat NOTIFY wireUpChanged)
    Q_PROPERTY(bool prompting READ prompting NOTIFY promptingChanged)
    Q_PROPERTY(QObject* messageModel READ messageModel CONSTANT)
    Q_PROPERTY(QObject* roamModel READ roamModel CONSTANT)
    Q_PROPERTY(QVariant sessions READ sessions NOTIFY sessionsChanged)
    Q_PROPERTY(QVariant projects READ projects NOTIFY projectsChanged)
    Q_PROPERTY(QVariantMap projectInstructions READ projectInstructions NOTIFY projectInstructionsChanged)
    Q_PROPERTY(QVariantMap projectMemory READ projectMemory NOTIFY projectMemoryChanged)
    Q_PROPERTY(QString projectToolError READ projectToolError NOTIFY projectToolErrorChanged)
    Q_PROPERTY(QVariant recipes READ recipes NOTIFY recipesChanged)
    Q_PROPERTY(QVariant schedules READ schedules NOTIFY schedulesChanged)
    Q_PROPERTY(QObject* sessionsModel READ sessionsModel CONSTANT)
    Q_PROPERTY(QVariant config READ config NOTIFY configChanged)
    Q_PROPERTY(QVariant tools READ tools NOTIFY toolsChanged)
    Q_PROPERTY(QVariant toolGroups READ toolGroups NOTIFY toolGroupsChanged)
    Q_PROPERTY(QVariant globalExtensions READ globalExtensions NOTIFY globalExtensionsChanged)
    Q_PROPERTY(QString currentSessionTitle READ currentSessionTitle NOTIFY currentSessionChanged)
    Q_PROPERTY(QString currentSessionId READ currentSessionId NOTIFY currentSessionChanged)
    /// The chat on screen is the Assistant thread (the board is pinned above it).
    Q_PROPERTY(bool onAssistant READ onAssistant NOTIFY currentSessionChanged)
    /** True while the chat area shows the landing page (no conversation committed). */
    Q_PROPERTY(bool landingPage READ landingPage NOTIFY landingChanged)
    // --- chat parity state (mirrors the Android client's ConnectionManager) ---
    Q_PROPERTY(int queuedCount READ queuedCount NOTIFY queuedChanged)
    /** THIS chat's parked messages, oldest first: [{id, text, attachments}]. The
     *  composer renders one card per entry, with a Steer button that promotes the
     *  message into the running turn. */
    Q_PROPERTY(QVariant queuedSends READ queuedSends NOTIFY queuedChanged)
    /** The running turn's run id for THIS session (the steer key), empty when
     *  no turn is live or the live run belongs to another session. */
    Q_PROPERTY(QString activeRunId READ activeRunId NOTIFY activeRunIdChanged)
    Q_PROPERTY(bool compacting READ compacting NOTIFY compactingChanged)
    /** The goose status line that ARMED the spinner ("Exceeded auto-compact
     *  threshold of 70%...", "goose is compacting the conversation..."), or its
     *  completion text. Empty when idle. */
    Q_PROPERTY(QString compactionStatus READ compactionStatus NOTIFY compactingChanged)
    /// True when the open chat is a dev chat (`grouse.mode=dev`, derived by the core).
    Q_PROPERTY(bool devChat READ devChat NOTIFY currentSessionChanged)
    /// Plan mode for the open chat. Temporary shape: the model's flag is server-side,
    /// ours is a local mirror (no getter exists), so this can be stale after a switch.
    Q_PROPERTY(int contextUsed READ contextUsed NOTIFY contextChanged)
    Q_PROPERTY(int contextSize READ contextSize NOTIFY contextChanged)
    Q_PROPERTY(QVariant availableCommands READ availableCommands NOTIFY commandsChanged)
    Q_PROPERTY(QVariant serverConfig READ serverConfig NOTIFY serverConfigChanged)
    /** The raw config editor's rows: [{key, value, secret}], sorted by key.
     *  A secret's `value` is ALWAYS a fixed mask, never the wire value, so the
     *  editor can render it without ever holding a secret it did not just type. */
    Q_PROPERTY(QVariantList gooseConfig READ gooseConfigRows NOTIFY serverConfigChanged)
    /** The server's provider inventory WITH names and models:
     *  [{id, name, configured, hasCredentials, models:[...]}]. `configuredProviders`
     *  stays the ids-only view the chat strip filters on; this is what a picker needs
     *  to list a provider's models (the advisor's, grouse#49), so the two are parsed
     *  from one `providers/list` answer and cannot disagree. */
    Q_PROPERTY(QVariantList providerInventory READ providerInventory NOTIFY providersChanged)
    Q_PROPERTY(QVariant supportedModels READ supportedModels NOTIFY supportedModelsChanged)
    /** The current session endpoint's negotiated capabilities snapshot:
     *  {goose_support, session_list, load_session, session_delete,
     *   protocol_version, agent_name, agent_version}. EMPTY before the first
     *  handshake. QML hides/disables Goose-only and history/list/delete
     *  controls the endpoint does not advertise (L0 portable foundation). */
    Q_PROPERTY(QVariantMap endpointCapabilities READ endpointCapabilities NOTIFY endpointCapabilitiesChanged)
    Q_PROPERTY(QVariant skills READ skills NOTIFY skillsChanged)
    /** The FIRST pending structured-input form (MCP elicitation, ACP form mode,
     *  or a recipe's declared parameters) — an EMPTY map when nothing is waiting.
     *  Keys: title, message, recipeParams (bool), owner, requestId, fields
     *  (list of {name,type,title,description,options:[{value,label}],required}).
     *  Requests are a QUEUE keyed by request id: a second form does not replace
     *  the first. Answer it with answerForm()/answerFormFor(); the dialog cannot
     *  be dismissed without an answer, because a parked server request would
     *  hang the turn. */
    Q_PROPERTY(QVariant pendingForm READ pendingForm NOTIFY pendingFormChanged)
    /** A core-reported roam card-pin mismatch, or an empty map. The dialog in
     *  ChatPage acts on it: clear the pin only after an OUT-OF-BAND check of the
     *  new card, then reconnect. {message, peer, pinned, got}. */
    Q_PROPERTY(QVariantMap roamPinRefusal READ roamPinRefusal NOTIFY roamPinRefusalChanged)

public:
    /** The ONE place the TLS trust-all default lives. Off means WebPKI
     *  verification, matching the core and Android. MIGRATION: installs with no
     *  stored value now verify; users of self-signed hosts must tick Settings >
     *  Skip TLS certificate verification once. An explicit stored true is kept. */
    static constexpr bool DEFAULT_ACCEPT_INVALID_CERTS = SettingsStore::DEFAULT_ACCEPT_INVALID_CERTS;

    /** Namespace-only FALLBACK for the peer of a `roam:<label>:<id>` display id.
     *  Routing asks the core (`sessionPeerLabel`); this only keeps an older/absent
     *  core library — and the pure unit test — working. */
    static QString roamPeerForSession(const QString &sessionId);

    // Pure, UI-free helpers for the two parked-request queues and the pin
    // status. They exist as statics so tst_manager can pin the policy without a
    // core loaded (no dlopen, no listener table).
    /** Parse a core `PermissionRequest` (bare or serde-externally-tagged) into
     *  {requestId, toolCallId, sessionId, owner, ownerLabel, title, detail,
     *  options}. A legacy request without request_id falls back to tool_call_id. */
    static QVariantMap parsePermissionRequest(const QString &json);
    /** Index of `requestId` in a queue of maps keyed by requestId (or, for a
     *  legacy entry, toolCallId). -1 when it is not queued. */
    static int requestQueueIndex(const QVariantList &queue, const QString &requestId);
    /** Which chat/wire a request belongs to: the core's owner record when it
     *  has one, else the roam id namespace, else the bare session id. */
    static QString requestOwnerLabel(const QVariant &owner, const QString &sessionId);
    /** Core pin map {label: fingerprint} -> row maps {peer, fingerprint, short}. */
    static QVariantList formatCardPins(const QVariantMap &pins);
    /** Parse a core "roam card pin refused: ..." status into
     *  {message, peer, pinned, got}; empty when the status is unrelated. */
    static QVariantMap parseCardPinRefusal(const QString &status,
                                          const QString &peerLabel = QString());
    /** Only the wire that owns the turn may clear its state on a main-wire Ready. */
    static bool mainWireOwnsTurnState(const QString &activePeerLabel) { return activePeerLabel.isEmpty(); }

    /// Compiled-in QtWebEngine availability (main() sets it before the QML
    /// engine loads; the UI reads it via Q_INVOKABLE inlineAppsEnabled()).
    static void setInlineAppsSupported(bool on);
    static bool inlineAppsSupported();
    explicit Manager(QObject *parent = nullptr);
    ~Manager() override;

    QString host() const;
    QString port() const;
    QString secretKey() const;
    bool useTls() const;
    bool acceptInvalidCerts() const;
    bool autoConnectEnabled() const;
    bool notificationsEnabled() const;
    bool configuredProvidersOnly() const;
    QStringList configuredProviders() const { return m_configuredProviders; }
    bool runSummaries() const;
    bool features() const;
    bool grouseTools() const;
    bool projectMemoryEnabled() const;
    bool assistantStack() const;
    bool advisor() const;
    void setFeatures(bool v);
    void setGrouseTools(bool v);
    void setProjectMemoryEnabled(bool v);
    void setAssistantStack(bool v);
    void setAdvisor(bool v);

    bool rescaleImages() const;
    bool debugTools() const;
    QString workingDir() const;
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
    void syncRescaleToCore();
    void setDebugTools(bool v);
    void setWorkingDir(const QString &v);
    void setCaCertPath(const QString &v);
    void setRoamEnabled(bool v);
    /** Push the stored run-summary preference into the core (it defaults ON, so
     *  an OFF setting has to reach it explicitly). */
    void syncRunSummariesToCore();
    void syncFeaturesToCore();
    void syncGrouseToolsToCore();
    void syncProjectsToCore();
    void syncAssistantStackToCore();
    Q_INVOKABLE void installGrouseToolsStdio();
    void syncAdvisorToCore();
    /** The ACP endpoint URL the configured host/port/key map to ("wss://host:port/acp"). */
    QString wsUrl() const;
    QString status() const { return m_status; }
    bool online() const { return m_online; }
    bool wireUpForCurrentChat() const;
    /** Endpoint capabilities snapshot (see Q_PROPERTY above). Empty map until
     *  the first Ready; refreshed on Ready and session open. */
    QVariantMap endpointCapabilities() const;
    /** Read the negotiated capabilities for a session, or for the main wire when
     *  sessionId is empty. A synthetic roam:<peer>: id is accepted for peer-only
     *  settings; it resolves the existing peer without opening a session. */
    Q_INVOKABLE QVariantMap capabilitiesForSession(const QString &sessionId) const;
    bool gooseSupportedForSession(const QString &sessionId) const;
    bool gooseSupportedForPeer(const QString &peer) const;
    bool gooseSupportedForCurrentChat() const;
    bool mainGooseSupported() const;
    bool prompting() const { return m_prompting; }
    QObject* messageModel() const;
    QVariant sessions() const { return m_sessions; }
    QVariant projects() const { return m_projects; }
    QVariant recipes() const { return m_recipes; }
    QVariant schedules() const { return m_schedules; }
    QObject* sessionsModel() const;
    QVariant config() const { return m_config; }
    /** The current value of one config option in the displayed session's options ("" if
     *  absent). Shared by the supported-models reply filter and the model catalog refresh. */
    QString currentConfigValue(const QString &id) const;
    QVariant tools() const { return m_tools; }
    /** Grouped per-session tool view for the tools panel: ext -> [{name,on}] with enable state. */
    QVariant toolGroups() const;
    QVariant globalExtensions() const;
    QString currentSessionTitle() const;
    QString currentSessionId() const { return m_currentSessionId; }
    bool onAssistant() const
    {
        const QString a = assistantSessionId();
        return !a.isEmpty() && a == m_currentSessionId;
    }
    /** The session's "last activity" stamp as the server last reported it (the
     *  row's lastMessageAt, falling back to updatedAt). Empty when the session is
     *  not in the list at all — a thread chat, which session/list never returns.
     *
     *  The chat page uses it to tell a REOPEN with something new in it (land at
     *  the end) from a reopen of a chat you left scrolled up (restore that
     *  position). Without it, every reopen restored a stale reading position and
     *  hid whatever had arrived since. */
    Q_INVOKABLE QString sessionStamp(const QString &sessionId) const;
    /// A session's display title from the current lists (falling back to the roam
    /// title cache), so a banner can name the chat a request belongs to. Empty when
    /// the chat is not in either list.
    Q_INVOKABLE QString sessionTitleFor(const QString &sessionId) const;
    /// Layout the user dragged into place, persisted across restarts (grouse#106/#107).
    Q_INVOKABLE int sidebarWidth() const;
    Q_INVOKABLE void setSidebarWidth(int width);
    Q_INVOKABLE int sidePanelWidth() const;
    Q_INVOKABLE void setSidePanelWidth(int width);
    Q_INVOKABLE QVariantMap panelSectionWeights() const;
    Q_INVOKABLE void setPanelSectionWeights(const QVariantMap &weights);
    /** Append one line of QML-side timing to the same file the open timings go to.
     *
     *  PUBLIC on purpose: a Q_INVOKABLE declared in the private section is registered
     *  with QMC::AccessPrivate, and QML refuses to call it — the app then logs
     *  `TypeError: Property 'timingMark' ... is not a function` on every switch while
     *  looking perfectly fine from C++. The scroll/pin work lives in QML, and a stall
     *  on the main thread is only attributable if that side can mark its own phases. */
    Q_INVOKABLE void timingMark(const QString &text) { timingLog(text); }
    bool landingPage() const { return m_landing; }

    Q_INVOKABLE void connectToServer();
    Q_INVOKABLE void autoConnect();
    Q_INVOKABLE void disconnect();
    /** Connect over an iroh roam stream (direct peer, no host/port). The
     *  device identity is generated and stored on first use. The peer is
     *  ADDED alongside the main connection (both stay live); sessions appear
     *  under the peer's label in the Roam sidebar tab. */
    Q_INVOKABLE void connectRoam(const QString &card, const QString &label);
    Q_INVOKABLE void disconnectRoam(const QString &label);
    /** Re-dial + re-list every persisted roam peer (stored cards survive restart). */
    void restoreRoamPeers();
    void persistRoamCard(const QString &label, const QString &card);
    void forgetRoamCard(const QString &label);
    /** Push the advertised (QSettings) identity into the core so dials use the accepted key. */
    void syncRoamIdentityToCore();
    /** Open a session on a roam peer; the peer becomes the active connection
     *  for chat (prompt/tools/extensions route to it until a Main session is
     *  opened). */
    Q_INVOKABLE void openRoamSession(const QString &label, const QString &sessionId, const QString &cwd);
    /** Create a new chat on a roam peer (uses a cwd known on that peer). */
    Q_INVOKABLE void newRoamSession(const QString &label);
    /** Create a new chat on a roam peer in a caller-chosen dir; blank uses only
     *  a cwd known on that peer, never the Main config working dir. */
    Q_INVOKABLE void newRoamSessionIn(const QString &label, const QString &cwd);
    /// A peer's new chat in a mode (`grouse.mode`: dev); empty = ordinary chat.
    Q_INVOKABLE void newRoamSessionWithMode(const QString &label, const QString &cwd,
                                           const QString &mode);
    Q_INVOKABLE void toggleRoamPeer(const QString &label);
    /** The device's iroh identity (base64 secret), generated + persisted. */
    Q_INVOKABLE QString roamIdentity();
    /** Hex public key of the stored identity — what a host sees in peers list. */
    Q_INVOKABLE QString roamPublicKey() const;
    /** This device's shareable roam connection card (`goose+roam://` + base64url
     *  JSON: version 1, endpoint = this public key, no relay URLs — LAN-direct).
     *  A host pastes this to `roam peers accept` to reach and dial this device. */
    Q_INVOKABLE QString roamCard() const;
    /** True when the active session lives on a roam peer. */
    Q_INVOKABLE bool onRoamSession() const { return !m_activePeerLabel.isEmpty(); }
    /** Copy text to the system clipboard (QML has no OS clipboard access). */
    Q_INVOKABLE void copyToClipboard(const QString &s);
    /** Syntax-highlight a fenced code block into RichText HTML. The delegate
     *  supplies the theme colors (Theme.semantic.*.code in GrouseTheme.qml):
     *  the highlighter runs in C++, where the palette does not reach. */
    Q_INVOKABLE QString highlightCode(const QString &code, const QString &lang,
                                      const QString &keywordColor,
                                      const QString &stringColor,
                                      const QString &commentColor,
                                      const QString &numberColor);
    Q_INVOKABLE void setActiveTab(const QString &tab);
    /** Sidebar model for the Roam tab (endpoint headers + sessions). */
    QObject *roamModel() const;
    /**
     * Probe the configured endpoint WITHOUT disturbing the live chat: drives a
     * real connect through the core and reports the resulting reachability +
     * secret-key auth + ACP handshake via the connectionTested signal.
     */
    Q_INVOKABLE void testConnection();
    /** Send a message. `files` is a list of LOCAL file paths; they are read, base64-encoded,
     *  and attached as content blocks (images as image blocks, everything else as embedded
     *  resources). The Prompt is built here (pure UI) and handed to grouse_send_prompt. */
    Q_INVOKABLE void sendPrompt(const QString &text, const QVariantList &files = QVariantList());
    /** Open the native KDE file picker (any file type, multi-select) and return chosen paths. */
    Q_INVOKABLE QStringList pickAttachmentFiles();
    /** Attachment paths for whatever is on the CLIPBOARD, or an empty list when it carries
     *  nothing attachable (a plain text copy — the caller then pastes text normally).
     *  A copied file (a screenshot in Spectacle, an image in Dolphin) yields its local path;
     *  raw image data with no file behind it (a copied screenshot from a browser) is written
     *  to a temp PNG first, because an attachment is a file path end to end. */
    Q_INVOKABLE QStringList clipboardAttachmentFiles();
    /** One attached file as the card a composer chip or a bubble draws:
     *  {name, kind, icon, size, subtitle}. The classification lives in C++ so
     *  the composer and the transcript cannot disagree, and so a QML delegate
     *  never formats a byte count. */
    Q_INVOKABLE QVariantMap attachmentCard(const QString &path) const;
    /// The same {name, kind, icon, size, subtitle} for a file that lives on the
    /// SERVER (a shared file's card, before it is downloaded). One source for
    /// icon and size formatting, so a downloaded file and a local one cannot
    /// disagree about what they are.
    Q_INVOKABLE QVariantMap serverFileCard(const QString &name, const QString &mime,
                                           qint64 bytes) const;
    Q_INVOKABLE void cancelTurn();
    /** Compact the conversation history (goose /compact command). */
    Q_INVOKABLE void compactConversation();
    /** Serialize a session and write it to `filePath` (JSON). */
    Q_INVOKABLE void exportSessionTo(const QString &sessionId, const QString &filePath);
    /** Answer ONE parked permission request by its (core) request id. The id is
     *  taken from `permissionRequestId()` for the visible dialog; an id that is
     *  no longer queued is ignored so a late dialog answer cannot deny the NEXT
     *  request. */
    Q_INVOKABLE void respondPermission(const QString &requestId, const QString &optionId);
    Q_INVOKABLE void setConfigOption(const QString &id, const QString &value);
    Q_INVOKABLE void refreshSessions();
    Q_INVOKABLE void openSession(const QString &sessionId);
    Q_INVOKABLE void refreshSession();
    /** Replay the whole session, ignoring cache freshness (grouse#18's FULL
     *  reload; `refreshSession` is the quick one). */
    Q_INVOKABLE void reloadSessionFromStart();
    Q_INVOKABLE void newChat();
    /// A new chat in a mode (`grouse.mode`: dev); empty = ordinary chat.
    Q_INVOKABLE void newChatInMode(const QString &mode);
    /** Step off the landing page into the staging chat (provider/model already chosen there). */
    Q_INVOKABLE void beginChat();
    Q_INVOKABLE void renameSession(const QString &sessionId, const QString &title);
    Q_INVOKABLE void archiveSession(const QString &sessionId);
    Q_INVOKABLE void unarchiveSession(const QString &sessionId);
    Q_INVOKABLE void deleteSession(const QString &sessionId);
    // --- projects -------------------------------------------------------------
    Q_INVOKABLE void refreshProjects();
    /** Ask the server for its provider inventory (which are configured, and their models). */
    Q_INVOKABLE void refreshProviders();
    /** Opening a model picker: refresh the provider inventory AND the displayed
     *  provider's live model list (grouse#93). */
    Q_INVOKABLE void refreshModelCatalog();
    /** Filter a provider-choice list down to goose's configured inventory (`providers/list`
     *  `configured` flag), keeping `current` and falling back to the full list when the
     *  inventory is unknown — a combo must never drop its own value or go blank. Shared by
     *  every provider picker (chat strip, landing page, recipe editor) so the rule can't
     *  drift between surfaces. */
    Q_INVOKABLE QVariantList filterConfiguredProviders(const QVariantList &choices,
                                                       const QString &current) const;
    /** Pure half of filterConfiguredProviders: no settings, no members, so the rule is
     *  unit-testable (the Android client's providerChoices() is the twin). */
    static QVariantList filterProviders(const QVariantList &choices,
                                        const QStringList &configured,
                                        bool configuredOnly, const QString &current);
    /** Derive the configured-provider ids from a `providers/list` payload: `configured`
     *  AND `hasCredentials` (missing `hasCredentials` falls back to `configured`, for an
     *  older core). Pure so the parse is unit-testable. */
    static QStringList configuredProvidersFromJson(const QString &json);
    Q_INVOKABLE void createProject(const QString &name);
    Q_INVOKABLE void deleteProject(const QString &nameOrPath);
    Q_INVOKABLE void moveSessionToProject(const QString &sessionId, const QString &projectId);
    Q_INVOKABLE void newChatInProject(const QString &projectId);
    Q_INVOKABLE void applyProjectInstructions(const QString &sessionId, const QString &projectId);
    Q_INVOKABLE QString projectSessions(const QString &projectId) const;
    Q_INVOKABLE void applyProjectInstructionsToProject(const QString &projectId);
    QVariantMap projectInstructions() const { return m_projectInstructions; }
    QVariantMap projectMemory() const { return m_projectMemory; }
    QString projectToolError() const { return m_projectToolError; }
    Q_INVOKABLE void readProjectInstructionsForEditor(const QString &projectId);
    Q_INVOKABLE void updateProjectInstructions(const QString &projectId, const QString &content);
    Q_INVOKABLE void readProjectMemoryForEditor(const QString &projectId, const QString &key);
    Q_INVOKABLE void updateProjectMemoryForEditor(
        const QString &projectId, const QString &key, const QString &value);
    // --- recipes & schedules --------------------------------------------------
    Q_INVOKABLE void refreshRecipes();
    Q_INVOKABLE void runRecipe(const QString &id);
    Q_INVOKABLE void scheduleRecipe(const QString &id, const QString &cron);
    Q_INVOKABLE void deleteRecipe(const QString &id);
    Q_INVOKABLE void saveRecipe(const QString &id, const QString &recipeJson);
    Q_INVOKABLE void setSchedulePaused(const QString &scheduleId, bool paused);
    Q_INVOKABLE void runScheduleNow(const QString &scheduleId);
    // --- per-session tool management ------------------------------------------
    Q_INVOKABLE void refreshToolGroups();
    Q_INVOKABLE void discoverToolGroup(const QString &extName);
    Q_INVOKABLE void setSessionExtensionEnabled(const QString &extName, bool enabled);
    Q_INVOKABLE void setSessionToolEnabled(const QString &extName, const QString &toolName, bool on);
    // --- global (config.yaml) extensions — defaults for NEW sessions --------------
    Q_INVOKABLE void refreshGlobalExtensions();
    Q_INVOKABLE void setGlobalExtensionEnabled(const QString &extName, bool enabled);
    Q_INVOKABLE void setGlobalToolEnabled(const QString &extName, const QString &toolName, bool on);
    // --- skills ---------------------------------------------------------------
    Q_INVOKABLE void refreshSkills();
    Q_INVOKABLE void saveSkill(const QString &path, const QString &name,
                               const QString &description, const QString &content);
    Q_INVOKABLE void deleteSkill(const QString &path);
    // --- projects -------------------------------------------------------------
    // Edit a project's instructions (its projects/<name>.md content). Whole
    // source replace via sources/update; the core re-lists on the reply.
    Q_INVOKABLE void saveProject(const QString &path, const QString &name,
                                 const QString &description, const QString &content);
    // --- server config (providers) --------------------------------------------
    Q_INVOKABLE void setServerConfig(const QString &key, const QString &value);
    // Raw goose config.yaml editor (Settings > Goose config). The map is shared
    // with serverConfig; is_secret is a client-side flag because read-all only
    // lists non-secret keys and on_config_value carries no secret marker.
    Q_INVOKABLE void refreshGooseConfig();
    Q_INVOKABLE void readGooseConfig(const QString &key, bool isSecret);
    Q_INVOKABLE void setGooseConfig(const QString &key, const QString &value, bool isSecret);
    Q_INVOKABLE void removeGooseConfig(const QString &key, bool isSecret);
    // --- one endpoint's config and inventory (grouse#49, desktop half) ---------
    // The advisor pin is SERVER config, so an endpoint's picker must read and write
    // THAT endpoint (`config_read_for`/`upsert_for`/`remove_for`). Replies arrive on the
    // ordinary `on_config_value` callback, which carries no peer identity; the read
    // marker below is what files one. All core calls run on the single worker thread,
    // so replies arrive in issue order and a marker cannot be overtaken.
    Q_INVOKABLE void refreshPeerProviders(const QString &peer);
    Q_INVOKABLE void readPeerConfig(const QString &peer, const QString &key, bool isSecret);
    Q_INVOKABLE void setPeerConfig(const QString &peer, const QString &key,
                                   const QString &value, bool isSecret);
    Q_INVOKABLE void removePeerConfig(const QString &peer, const QString &key, bool isSecret);
    /** The last value read for one endpoint's key ("" until a read lands). */
    Q_INVOKABLE QString peerConfigValue(const QString &peer, const QString &key) const;
    /** One endpoint's inventory rows; empty until `refreshPeerProviders` answers. */
    Q_INVOKABLE QVariantList peerProviderInventory(const QString &peer) const;
    QVariantList providerInventory() const { return m_providerInventory; }
    /** Parse a `providers/list` answer into picker rows. Pure, so the shape is
     *  unit-testable and both inventories (main and per-endpoint) go through it. */
    static QVariantList providerInventoryFromJson(const QString &json);
    /** A user row landed in the transcript: a steer whose text this is has landed
     *  (grouse#54). The queue lives in ChatController, so this is only the signal. */
    void noteUserRowLanded(const QString &text);
    Q_INVOKABLE QVariantList gooseConfigRows() const;
    /** Write this client's UnifiedPush endpoint where an operator's own sender can find
     *  it. Deliberately outside the client contract: nothing in Grouse assumes a server
     *  sender exists, and a stock goose server never pushes (docs/NOTIFICATIONS.md). */
    Q_INVOKABLE void publishPushEndpoint(const QString &url);
    /** The shared notification policy, in the core (`notify.rs`): decode a push payload,
     *  and decide whether it warrants a notification given what this client knows. JSON
     *  in, JSON out — literally the same functions the Android client calls over uniffi,
     *  so the two can't disagree about what a payload means or when to interrupt. */
    /** The last turn this client announced, so the same event arriving as a push moments
     *  later is not announced twice (core notify.rs dedupes on it). Empty when nothing was
     *  announced — a process that just started has announced nothing. */
    QString announcedTurnSession() const { return m_announcedTurnSession; }
    int announcedTurnSecsAgo() const;
    Q_INVOKABLE QString pushParse(const QString &raw) const;
    Q_INVOKABLE QString pushDecide(const QString &envelopeJson,
                                   const QString &contextJson) const;
    /** Same core policy with the run id the live path already announced, so the
     *  push that arrives seconds later can be suppressed. */
    QString pushDecideRun(const QString &envelopeJson, const QString &contextJson,
                          const QString &announcedRunId) const;
    // --- debug surface (behind `debugTools`, default OFF) ---------------------
    /** The core's turn log: one line per lifecycle event, newest last, panics
     *  appended. Plain text — display it verbatim, never as HTML. */
    Q_INVOKABLE QString turnLog() const;
    /** One chat's turn state for a UI that has gone quiet: whose turn is live,
     *  the run id, and how long the wire has been idle. */
    Q_INVOKABLE QString turnDiag(const QString &sessionId) const;
    Q_INVOKABLE void readServerConfig(const QString &key);
    Q_INVOKABLE void refreshSupportedModels(const QString &providerId);
    /** The current request's id. The old name is kept for main.qml, which copies
     *  it into PermissionDialog; the value is the core's id for THIS request
     *  (tool_call_id until PermissionRequest gains a request_id), so one turn
     *  parking several prompts can answer them one at a time. */
    Q_INVOKABLE QString permissionToolCallId() const;
    Q_INVOKABLE QString permissionRequestId() const { return permissionToolCallId(); }
    Q_INVOKABLE QString permissionOwner() const;
    /// The display chat id the front permission belongs to (empty when unscoped).
    Q_INVOKABLE QString permissionSessionId() const;
    Q_INVOKABLE int permissionCount() const;
    Q_INVOKABLE QString permissionTitle() const { return m_permTitle; }
    Q_INVOKABLE QVariantList permissionOptions() const { return m_permOptions; }

    // ---- roam card pins (core's dial-time trust anchor) ----------------------
    /** {peer, fingerprint, short} per pinned roam peer, from the core's pin
     *  store (never from the cards this app happens to have saved). */
    Q_INVOKABLE QVariantList roamCardPins();
    /** `confirmation` must be the peer label typed by the user: the core
     *  re-enrolls whatever card dials next, so this is deliberately not a
     *  one-click action. Returns false for a blank/mismatched confirmation. */
    Q_INVOKABLE bool clearRoamCardPin(const QString &peer, const QString &confirmation);
    Q_INVOKABLE QVariantMap roamPinRefusal() const { return m_roamPinRefusal; }
    Q_INVOKABLE void dismissRoamPinRefusal();
    /** Re-dial a persisted peer after its pin was cleared (the card is already
     *  stored locally; no secret is shown in the dialog). */
    Q_INVOKABLE bool redialRoamPeer(const QString &label);

    /// MCP-App surface. These MUST be public: QML only resolves a context-property
    /// method when the meta-object marks it public. All three were originally under
    /// `private:`, so QML reported "Property 'inlineAppsEnabled' … is not a function"
    /// (and appViewUrl/openAppInHtml silently failed) and every MCP App fell back to
    /// the browser-handoff chip.
    Q_INVOKABLE void openAppInHtml(const QString &appKey);
    Q_INVOKABLE QString appViewUrl(const QString &appKey);
    Q_INVOKABLE bool inlineAppsEnabled() const;
    /// Loopback port of the app bridge, or 0 when no app has registered yet.
    /// AppView.qml uses it to pin navigation to the ACTUAL bridge origin: any
    /// other 127.0.0.1 port is a different service and must be refused.
    Q_INVOKABLE int appBridgePort() const;

    /// The shared http/https/mailto allowlist, exposed so every
    /// Text.onLinkActivated in ChatPage.qml uses the same rule as the markdown
    /// renderer (which removes disallowed hrefs from the rendered HTML).
    Q_INVOKABLE bool linkAllowed(const QString &url) const;
    /// Open a file the CORE downloaded to disk. Validated as an existing local
    /// regular file; server-supplied URLs never take this path. Returns false
    /// when the path is relative, a directory or a symlink.
    Q_INVOKABLE bool openLocalFile(const QString &localPath);

    /// Per-session MCP-App dock for the CURRENT chat: a map with keys
    /// "top"/"bottom" (appKey, empty when the slot is free) and
    /// "topRatio"/"bottomRatio" (pane height as a fraction of the chat column).
    /// Persisted per session in QSettings; the UI re-reads it whenever the
    /// session changes (the binding also depends on currentSessionId).
    Q_PROPERTY(QVariant pinnedApps READ pinnedApps NOTIFY pinnedAppsChanged)
    QVariant pinnedApps() const;
    /// Dock `appKey` in `slot` ("top"/"bottom"), replacing the occupant.
    Q_INVOKABLE void pinApp(const QString &appKey, const QString &slot);
    Q_INVOKABLE void unpinApp(const QString &slot);
    Q_INVOKABLE void setPinRatio(const QString &slot, qreal ratio);
    /// Is `appKey` docked (in either slot) for the current session?
    Q_INVOKABLE bool appPinned(const QString &appKey) const;
    /// "top" | "bottom" | "" — which slot holds `appKey` for the current session.
    Q_INVOKABLE QString pinnedSlot(const QString &appKey) const;

    /// The item window's pagination cursor (docs/TRANSCRIPT_MODEL.md): the id of
    /// the oldest item the core has emitted, and whether it can produce older
    /// ones. Phase 2 drives "load earlier"; the property exists so the UI can
    /// already bind to it.
    Q_PROPERTY(bool itemHasOlder READ itemHasOlder NOTIFY itemWindowChanged)
    bool itemHasOlder() const { return m_itemHasOlder; }
    /// True while the visible transcript is a disk-cache paint awaiting settlement.
    Q_PROPERTY(bool itemCached READ itemCached NOTIFY itemWindowChanged)
    bool itemCached() const { return m_itemCached; }

    /// Ask the core for older items (docs/TRANSCRIPT_MODEL.md). Outcomes arrive
    /// as `on_item` Upserts + a refreshed `Window`; there is no client buffer.
    Q_INVOKABLE void loadOlder(int count);
    /// Fetch a file the SERVER shared (an ItemKind::File row) into this client's
    /// cache. The core pulls it in chunks and reports on `fileEvent`; the local
    /// path is what the card opens. Idempotent by digest, so a second tap or a
    /// reopened chat costs no round trip.
    Q_INVOKABLE void fetchFile(const QString &sessionId, const QString &path,
                               const QString &name, const QString &mime,
                               const QString &sha256);
    /// The current chat's artifacts shelf (gh#123): files and images the
    /// transcript carries, as a JSON array read synchronously from the core.
    Q_INVOKABLE QVariantList artifacts();
    /** The key a download card is stored under: the OWNING session's display id
     *  plus the server-side path. `on_file` used to be keyed by path alone, so two
     *  chats (or two roam peers) fetching the same server path shared one progress
     *  state and the last event painted the wrong card. QML asks for this helper so
     *  the row lookup and the event key are literally the same string. */
    Q_INVOKABLE QString fileCardKey(const QString &sessionId, const QString &path) const;

    /** The displayed chat's parked-message count (NOT every chat's: the queue is
     *  per-chat, and a card for another conversation's message would be a lie). */
    int queuedCount() const;
    /** The same queue as records, for the composer's queued cards. */
    QVariant queuedSends() const;
    /** Promote one parked message into the running turn ("steer"). Text only —
     *  a steer carries no blocks, so an attachment keeps waiting. */
    Q_INVOKABLE void steerQueued(int id);
    /** Drop one parked message without sending it. */
    Q_INVOKABLE void cancelQueued(int id);
    QString activeRunId() const { return m_activeRunId; }
    bool compacting() const { return m_compacting; }
    QString compactionStatus() const { return m_compactionStatus; }
    bool devChat() const;

    int contextUsed() const { return m_contextUsed; }
    int contextSize() const { return m_contextSize; }
    QVariant availableCommands() const { return m_availableCommands; }
    QVariant serverConfig() const { return m_serverConfig; }
    QVariant supportedModels() const { return m_supportedModels; }
    QVariant skills() const { return m_skills; }
    /** My Day's last `on_tasks` document, verbatim — the three decoded lists are
     *  the surface to bind (see myDayOpen/myDayHanded/myDayDone); this stays for
     *  debugging, so a page that renders nothing can be compared with the wire. */
    QString tasksJson() const { return m_tasksJson; }

    // ---- structured input (elicitations + recipe parameters) ------------------
    QVariant pendingForm() const;
    // ---- My Day (CONTRACT §3.6) --------------------------------------------
    // assistant-state's own working state over a deterministic tools/call — no
    // model turn, so the page opens in milliseconds instead of pre-filling 60k
    // tokens to answer "what is open". The core owns the call, the hidden
    // auto-mode session it runs on, and the three-section envelope; this side
    // decodes it (myday.cpp) and sends the four intents the server acts on.
    // A reload is rebuilding this chat from the server: the bar is up and the
    // Reload button is refusing further presses (ONE reload at a time).
    Q_PROPERTY(bool reloading READ reloading NOTIFY reloadProgressChanged)
    Q_PROPERTY(int replayLoaded READ replayLoaded NOTIFY reloadProgressChanged)
    Q_PROPERTY(int replayTotal READ replayTotal NOTIFY reloadProgressChanged)
    Q_PROPERTY(bool myDayVisible READ myDayVisible NOTIFY myDayVisibleChanged)
    bool reloading() const { return m_reloading; }
    int replayLoaded() const { return m_replayLoaded; }
    int replayTotal() const { return m_replayTotal; }

    /** True while the chat area shows My Day instead of a conversation. */
    bool myDayVisible() const { return m_myDayVisible; }
    /** Open items — snoozed ones included: server-side a snoozed item is still
     *  open, only quiet until `snoozeUntil`, so the page splits them itself. */
    Q_PROPERTY(QVariantList myDayOpen READ myDayOpen NOTIFY tasksChanged)
    QVariantList myDayOpen() const { return m_myDayOpen; }
    /** The closed tail, newest first. */
    Q_PROPERTY(QVariantList myDayDone READ myDayDone NOTIFY tasksChanged)
    QVariantList myDayDone() const { return m_myDayDone; }
    /** Work handed over: assistant-state `task` rows in `running` or `review`. */
    Q_PROPERTY(QVariantList myDayHanded READ myDayHanded NOTIFY tasksChanged)
    QVariantList myDayHanded() const { return m_myDayHanded; }
    /** Per-section failure text from the last refresh (empty when it worked):
     *  "nothing to do" and "could not ask" must not look alike. */
    Q_PROPERTY(QString tasksError READ tasksError NOTIFY tasksChanged)
    QString tasksError() const { return m_tasksError; }
    Q_PROPERTY(bool tasksLoading READ tasksLoading NOTIFY tasksChanged)
    bool tasksLoading() const { return m_tasksLoading; }
    /** True only when `myDayOpen` came from a complete, live board (not a cache paint, not
     *  a partial/failed envelope): chat cards must not read an unloaded list as all closed. */
    Q_PROPERTY(bool tasksLoaded READ tasksLoaded NOTIFY tasksChanged)
    bool tasksLoaded() const { return m_tasksLoaded; }
    /** Show My Day and re-read its lists (a second press just refreshes). */
    Q_INVOKABLE void openMyDay();
    /** Back to the conversation (or the landing page) without touching the wire. */
    Q_INVOKABLE void closeMyDay();
    Q_INVOKABLE void refreshTasks();
    /** The active chat's WORK LANES (CONTRACT §3.7): delegate/sub-agent runs and every
     *  call still in flight. A getter over the core's own transcript, so it holds for a
     *  roam chat and for a replayed one alike; the panel calls `refreshActivity()` when
     *  it is visible and the core's item stream nudges it. */
    Q_PROPERTY(QVariantList activity READ activity NOTIFY activityChanged)
    QVariantList activity() const { return m_activity; }
    // What fills the context window if the chat were prompted now — the server's own
    // attribution (`_goose/unstable/context/report`), or empty when this server does not
    // have the method (goose <1.58) or nothing has been asked yet. A list of
    // {category, label, tokens, preview, parts}, in REQUEST order.
    Q_PROPERTY(QVariantList contextReport READ contextReport NOTIFY contextReportChanged)
    QVariantList contextReport() const { return m_contextReport; }
    // {total, limit, pending} — goose's local estimate for the next request, the model's
    // limit, and whether the next turn compacts first.
    Q_PROPERTY(QVariantMap contextReportTotal READ contextReportTotal NOTIFY contextReportChanged)
    QVariantMap contextReportTotal() const { return m_contextReportTotal; }
    /** A context report request is in flight (grouse#112): the server tokenizes
     *  the next request, which can take seconds, so nothing waits on it. */
    Q_PROPERTY(bool contextReportPending READ contextReportPending NOTIFY contextReportChanged)
    bool contextReportPending() const { return m_contextReportPending; }
    Q_INVOKABLE void refreshActivity();
    /** The activity panel calls this when it shows/hides: while hidden the panel
     *  paints nothing, so the per-tool-item refreshes are skipped entirely; the
     *  next refreshActivity() (on show/expand, or the next lane change) still
     *  lands. */
    Q_INVOKABLE void setActivityVisible(bool visible);
    // Ask for the breakdown LAZILY: the answer arrives on on_context_report, and a
    // server without the method simply never answers (quiet in the core by design).
    // Panel opens/expands call this, so it is a no-op once this chat is already
    // measured or a measurement is in flight (grouse#112 — the tokenizer call used
    // to run on the UI thread and froze the window).
    Q_INVOKABLE void requestContextReport();
    /** Measure again even when a report is cached (the refresh button). Runs on
     *  the core worker; the UI returns immediately and `contextReportPending`
     *  says the result is still coming. */
    Q_INVOKABLE void refreshContextReport();
    /// Paint the cached board (the core's `my-day.json`), marked `cached`. Called
    /// on open before the refresh; a no-op on a core that has no such symbol.
    void paintCachedTasks();
    /** Close an item: `done` (it happened) / `dropped` (it never mattered) /
     *  `expired`. `resolution` is the one line that stops the next briefing from
     *  raising it again, which is why the page refuses an empty one. */
    Q_INVOKABLE void closeTask(const QString &id, const QString &state, const QString &resolution);
    Q_INVOKABLE void snoozeTask(const QString &id, const QString &until, const QString &reason);
    /** Quiet until the next 05:00 — back before the 06:00 digest, unlike "+24h". */
    Q_INVOKABLE void snoozeTaskToMorning(const QString &id);
    /** Wake early: a snooze into the past, which the server's own wake pass flips. */
    Q_INVOKABLE void wakeTask(const QString &id);
    Q_INVOKABLE void reactTask(const QString &id, const QString &reaction);
    /** Answer a decision card: the option IS the action (assistant-state `state_answer`),
     *  so this is how a question on My Day closes — the core refreshes the board. */
    Q_INVOKABLE void answerDecision(const QString &id, const QString &option);
    /** What the user did with a row's prepared work: `used` or `dismissed`, quoting the
     *  hash of the text the card showed (assistant-state `state_prepared`). The row
     *  stays open; the core refreshes the board. */
    /// The Send tap on a drafted reply (after the UI's confirmation): the core checks
    /// with assistant-state, runs the one mail action and reports back.
    Q_INVOKABLE void sendPrepared(const QString &id, const QString &hash, const QString &to,
                                  const QString &cc);
    Q_INVOKABLE void decidePrepared(const QString &id, const QString &hash,
                                    const QString &verdict);
    /** Whether the user has already confirmed images are OK for this model (the
     *  vision pre-check is a name guess; this is the remembered human answer). */
    Q_INVOKABLE bool visionOk(const QString &model) const { return m_settings.visionOk(model); }
    Q_INVOKABLE void allowImagesForModel(const QString &model) { m_settings.setVisionOk(model); }
    /// Formatting for the page. The date maths lives in myday.cpp (and its unit
    /// test) rather than in QML, because the sign of a day difference is exactly
    /// what a UI language gets wrong once per port.
    Q_INVOKABLE QString dueLabel(const QString &iso) const;
    Q_INVOKABLE QString wakeLabel(const QString &iso) const;
    Q_INVOKABLE QString threadName(const QString &label) const;
    Q_INVOKABLE QString artifactsLabel(const QStringList &paths) const;
    Q_INVOKABLE bool rowSnoozed(const QVariantMap &row) const;
    Q_INVOKABLE QString rowMeta(const QVariantMap &row, bool snoozed) const;
    /// "added 17:36" / "closed yesterday" / "started Mon" — the timeline anchor for a
    /// row, given the raw stamp and the verb the row wants. Empty when there is no
    /// stamp, so a caller can just concatenate it.
    Q_INVOKABLE QString stampLabel(const QString &iso, const QString &prefix) const;

    // ---- thread chats (§3.6) ------------------------------------------------
    /** The thread label of the conversation on screen, when it IS a thread chat.
     *  Empty otherwise — the chat page paints its thread panel only for this. */
    Q_PROPERTY(QString currentThreadLabel READ currentThreadLabel NOTIFY currentThreadLabelChanged)
    QString currentThreadLabel() const;
    /** Open `label`'s conversation, creating it the first time: a real session
     *  filed under the assistant PROJECT, so goose injects the persona the
     *  assistant answers with. Also seeds the composer with the thread's name. */
    Q_INVOKABLE void openThreadChat(const QString &label);
    /** A handed-over task's tap-through: the session that did the work, falling
     *  back to its thread chat when that session is gone. */
    Q_INVOKABLE void openTaskSession(const QString &sessionId, const QString &thread);
    /** The always-on assistant thread (a normal chat titled "Assistant"). */
    Q_INVOKABLE void openAssistant();
    /** Send a line into the assistant thread from My Day's composer. */
    Q_INVOKABLE void askAssistant(const QString &text);
    /** Put `text` in the composer of whatever chat is now on screen — the one-way
     *  push into ChatPage's field (an item named from My Day, or "" to clear). */
    Q_INVOKABLE void setDraft(const QString &text);
    /// Open the conversation about one board row: a labelled loop opens its THREAD
    /// chat (which carries its own opening line, so the composer stays empty); an
    /// unlabelled one goes to the assistant with the item named, because that line is
    /// the only thing telling the model which loop is meant.
    Q_INVOKABLE void discussItem(const QString &id, const QString &title, const QString &thread);
    /// The + box: the core creates a board item from `text` and opens its issue chat;
    /// `text` then goes in as that chat's first message (coreOnThreadReady).
    Q_INVOKABLE void newIssue(const QString &text);
    /// One item's issue-chat label, spelled as the core spells it (`issue-` + the id
    /// lowercased, every run of other characters one `-`).
    Q_INVOKABLE QString issueLabel(const QString &itemId) const;
    /** The project slug thread chats are filed under — read from the CORE, never
     *  hardcoded: the filing and the list filter that hides them are one rule. */
    Q_INVOKABLE QString assistantProject() const;

    /** Answer the pending form. `values` maps field name → value (a bool for a
     *  boolean field, a number for number/integer, a string otherwise).
     *  `action` is "accept"/"decline"/"cancel" — a recipe's parameters only
     *  understand submit/cancel, so decline is sent as cancel there. */
    Q_INVOKABLE void answerForm(const QVariantMap &values, const QString &action);
    /** Answer a specific parked form by request id; an id that is not queued is
     *  ignored (a stale dialog cannot answer the form that followed it). */
    Q_INVOKABLE void answerFormFor(const QString &requestId,
                                   const QVariantMap &values, const QString &action);

    // ---- CoreBridge event entry points ---------------------------------------
    // Invoked (on the main thread) by the CoreBridge listener table. They are
    // the ONLY route from the wire into the Manager/models.
    void coreOnStatus(const QString &json);
    void coreOnSessions(const QString &json);
    /** Decode and publish one session-list JSON array (the merged core view when available). */
    void applySessionsJson(const QString &json);
    void coreOnItem(const QString &json);
    void coreOnUsage(qint64 used, qint64 size, double cost, const QString &currency);
    void coreOnRunEnded(const QString &sessionId, const QString &stopReason);
    void coreOnConfig(const QString &json);
    /** ABI 20 sends the request as JSON; some C ABI spellings also pass owner
     *  and request id as explicit arguments. Both forms fold into one queue. */
    void coreOnPermission(const QString &json, const QString &owner,
                          const QString &requestId);
    void coreOnPermission(const QString &json) {
        coreOnPermission(json, QString(), QString());
    }
    void coreOnSessionTouched(const QString &sid, const QString &title, const QString &u);
    void coreOnProjects(const QString &json);
    void coreOnRoamPeerStatus(const QString &label, const QString &status);
    void coreOnRoamSessions(const QString &label, const QString &json);
    void coreOnPeerNewSession(const QString &label, const QString &sid);
    void coreOnActiveRun(const QString &sid, const QString &runId);
    void coreOnCommands(const QString &json);
    /** An open/resume succeeded and the session is bound/displayed. The core's
     *  positive answer — neither a painted Window nor a wire Ready is an open
     *  result, because background fills and reconnects emit those too. */
    void coreOnSessionOpened(const QString &sessionId);
    /** A successful server-side deletion; clear only the matching local chat. */
    void coreOnSessionDeleted(const QString &sessionId);
    /** An open/resume failed and nothing was substituted (grouse#19). */
    void coreOnSessionOpenFailed(const QString &sessionId, const QString &message);
    void coreOnExport(const QString &data);
    /** The My Day lists arrived (both sections in one JSON document). */
    void coreOnTasks(const QString &json);
    /// `open_thread`'s answer: the conversation for that label, which the CLIENT
    /// opens — the core does not, so that a thread chat arrives through the same
    /// path as every other chat (turn state, tools, title).
    void coreOnThreadReady(const QString &label, const QString &sessionId);
    /// A shared file's download event, as the core's `FileEvent` JSON.
    void coreOnFile(const QString &json);

public slots:
    /// A full replay's progress (`on_replay_progress`): the Reload bar's numbers
    /// and the flag that says one is running. `done` ends it.
    void coreOnReplayProgress(const QString &sessionId, int loaded, int total, bool done);

public:
    /** ABI 20 server-request events carry (owner, request_id, payload). The
     *  one-argument overloads remain for an older bridge/test stub. */
    void coreOnRecipeParams(const QString &owner, const QString &requestId,
                            const QString &parameters);
    void coreOnRecipeParams(const QString &parameters) {
        coreOnRecipeParams(QString(), QString(), parameters);
    }
    void coreOnElicitation(const QString &owner, const QString &requestId,
                           const QString &schema, const QString &sessionId = QString(),
                           bool portable = false);
    void coreOnCoreElicitationRequest(const QString &json);
    void coreOnElicitation(const QString &schema) {
        coreOnElicitation(QString(), QString(), schema);
    }
    void coreOnCompactionStatus(const QString &message);
    void coreOnMessageUsage(std::uint64_t outTok, std::uint64_t elapsedMs,
                            std::uint64_t ttftMs, double cost);
    void coreOnAppResource(const QString &key, const QString &html);
    void coreOnRecipes(const QString &json);
    void coreOnSchedules(const QString &json);
    void coreOnUnstableProjects(const QString &json);
    void coreOnSkills(const QString &json);
    void coreOnTools(const QString &sid, const QString &json);
    void coreOnExtensions(const QString &json);
    void coreOnSessionExtensions(const QString &sid, const QString &json);
    /// The extension catalog of the server that OWNS this chat (the peer's, for a roam
    /// chat) — the rows the sheet can offer beyond the chat's own lease.
    void coreOnExtensionCatalog(const QString &sid, const QString &json);
    void coreOnContextReport(const QString &sid, const QString &json);
    void coreOnAdvisorReport(const QString &sid, const QString &text);
    void coreOnConfigValue(const QString &key, const QString &value);
    void coreOnSupportedModels(const QString &provider, const QString &json);
    void coreOnProviders(const QString &json);
    /** One endpoint's `providers_list_for` answer: (peer label, entries JSON). */
    void coreOnPeerProviders(const QString &peer, const QString &json);
    void coreOnSessionProbe(const QString &sid, const QString &u, qint64 n);
    void coreOnToolResult(const QString &text, int isError);
    void coreOnError(const QString &method, const QString &message);

signals:
    void settingsChanged();
    void statusChanged();
    void onlineChanged();
    void wireUpChanged();
    /** The endpoint capabilities snapshot changed (Ready or session open). */
    void endpointCapabilitiesChanged();
    void promptingChanged();
    void messagesChanged();
    /** A transcript paint landed in the model (flushPaint -> applyRows), or the
     *  model was cleared because an open failed. The chat view waits for this
     *  before restoring a saved reading position, so it never anchors into the
     *  previous chat's rows. */
    void transcriptPainted();
    void sessionsChanged();
    void projectsChanged();
    void projectInstructionsChanged();
    void projectMemoryChanged();
    void projectToolErrorChanged();
    void recipesChanged();
    void schedulesChanged();
    void configChanged();
    void toolsChanged();
    void toolGroupsChanged();
    void activityChanged();
    void contextReportChanged();
    void globalExtensionsChanged();
    void currentSessionChanged();
    /** The current session's pinned MCP-App dock changed (pin/unpin/resize). */
    void pinnedAppsChanged();
    /** The item window's cursor changed (oldest id / has_older). */
    void itemWindowChanged();
    /** `count` older rows were prepended to the model; the view re-anchors. */
    void olderRowsPrepended(int count);

    void permissionRequested();
    void landingChanged();
    void queuedChanged();
    void activeRunIdChanged();
    /** The provider inventory arrived (or changed): pickers filter on it. */
    void providersChanged();
    /** One roam endpoint's inventory arrived (or the map was reset). */
    void peerProvidersChanged();
    /** One endpoint's config was read back (the advisor pin's confirm). */
    void peerConfigChanged();
    void compactingChanged();
    void contextChanged();
    void commandsChanged();
    void serverConfigChanged();
    void supportedModelsChanged();
    void skillsChanged();
    /** The My Day lists (or their error/loading state) changed. */
    void tasksChanged();
    /** A shared file's download progressed or finished (`FileEvent` JSON). */
    void fileEvent(const QString &json);
    /** My Day took the chat area, or gave it back. */
    void myDayVisibleChanged();
    /** The on-screen chat became (or stopped being) a thread chat. */
    void currentThreadLabelChanged();
    void reloadProgressChanged();
    /** Put `text` in the composer: a thread chat's opening line, or "" to clear
     *  it when a new conversation starts. A draft belongs to the chat it was
     *  typed in, and ChatPage's input outlives a `newChat()` — so the page clears
     *  it from here rather than each caller remembering to. */
    void draftRequested(const QString &text);
    /** Result of testConnection(): reachability + secret-key auth + ACP handshake. */
    void connectionTested(bool ok, const QString &message);
    /** The pending structured-input form arrived, changed, or was answered. */
    void pendingFormChanged();
    /** A roam peer's card pin was refused (or the refusal was dismissed). */
    void roamPinRefusalChanged();
    void roamCardPinsChanged();
private:
    /** Session-scoped key for client-side queues (attachment thumbnails). Two
     *  chats can send the identical prompt text; without the owner in the key the
     *  second chat's row consumed the first chat's pixels. */
    static QString scopedKey(const QString &sessionId, const QString &localKey);
    /** Which peer owns a display id, according to the CORE (grouse_session_owner).
     *  Empty for the main wire. Falls back to the id namespace only when the core
     *  cannot answer — routing itself is never inferred from a prefix. */
    QString sessionPeerLabel(const QString &sessionId) const;
    /** The CORE's owner answer for one session id, cached: the sidebar lists
     *  every session and used to ask the core once PER ROW per refresh (a JSON
     *  getter each, 82ms per list). Roam connect/disconnect/peer-status events
     *  invalidate the whole cache — ownership changes with the wire set. */
    QString sessionPeerLabelCached(const QString &sessionId) const;
    void invalidatePeerCache();
    /// The one activity read: debounced by refreshActivity() so a burst of tool
    /// items costs one core getter, not one per item.
    void refreshActivityNow();
    void setStatus(const QString &s);
    void setOnline(bool o);
    /** The one refresh implementation: `full == 0` is the quick refresh, nonzero
     *  replays the session from the start (grouse#18). */
    void refreshSessionWith(int full);
    /** Whether the session the UI is acting on is the one the CORE has bound —
     *  the precondition for every session-scoped RPC (grouse#20). */
    bool sessionIsOpen() const;
    /** The final assistant text in the transcript, elided — the body of the
     *  "turn finished" notification (the phone's nudge can't carry this). */
    QString lastAssistantText() const;
    /** Ask the shared policy (core notify.rs) whether this finished turn warrants a
     *  notification, and show it. The desktop announces any turn — it is the only client
     *  here — and contributes the session title, which a push to a sleeping phone cannot. */
    void notifyTurnFinished();

    /// Give the rows a finished turn left unrendered their markdown.
    ///
    /// The core seals a turn with an authoritative `Upsert` carrying the whole
    /// bubble, and THAT is what fills `html`/`blocks` — the streamed deltas
    /// deliberately leave them empty so a bubble renders as plain text while it
    /// grows. If that seal does not land (a client that attached mid-turn, a
    /// turn whose stream index was already cleared), the row keeps its text and
    /// no html, and a bubble renders the raw source forever: `**` and fences and
    /// `#` visible, which reads as "markdown is broken" in exactly one chat.
    /// Rendering the tail here is idempotent (rows that already have html or
    /// blocks are skipped) and bounded to the last few rows, so it costs
    /// nothing on the normal path.
    void finishTail(int lookback = 4);

    /// Render the tail once it stops growing. `finishTail` needs a turn-end event,
    /// so a lost or late seal (a dropped run_ended, a roam peer, a replay) leaves
    /// the newest bubble raw until the next message arrives and re-seals it —
    /// which is what "markdown works in every chat except the last message" is.
    /// Idempotent and skipped unless the tail actually changed since the last
    /// render, so it costs one parse per quiet period, never one per chunk.
    void renderTail();

    /// Drop the reload bar (session switch, new chat). Emits only on a change.
    void resetReloadProgress();

    /// Forget the context-window reading on a session switch.
    ///
    /// goose sends `usage_update` only DURING a turn, so a chat that has not had one yet
    /// has no reading of its own and the previous chat's survived — a freshly opened
    /// thread (one seeded line, no turns) showed the near-full context of the long
    /// conversation just left. No donut is honest; the wrong donut is not.
    void resetContextUsage();
    /// Clear the measured breakdown on a session switch (not on a refresh: the old
    /// report stays visible while the new measurement runs).
    void resetContextReport();
    /// Kick off one non-blocking measurement for `sessionId` on the core worker.
    void startContextReport(const QString &sessionId);
    QStringList m_configuredProviders;
    QVariantList m_providerInventory;                 // rows for the advisor pickers
    QHash<QString, QVariantList> m_peerProviders;     // label -> inventory rows
    QHash<QString, QVariantMap> m_peerConfig;         // label -> key/value read back
    /** The endpoint a config read in flight belongs to, and the keys still expected
     *  from it. `readPeerConfig` arms both BEFORE the read; a read for an offline
     *  endpoint answers on_error("peer:<label>") and clears them (see coreOnError). */
    QString m_pendingPeerConfigRead;
    QSet<QString> m_pendingPeerConfigKeys;
    QString m_announcedTurnSession;
    qint64 m_announcedTurnAtMs = 0;
    void onSessionTouched(const QString &sid, const QString &title, const QString &updatedAt);
    void onAppResource(const QString &appKey, const QString &html);
    /** The attachments for a user item, gated by the core's count: a text-only
     *  prompt can share its text with an earlier attachment prompt and must not
     *  inherit its pixels. */
    QVariantList attachmentsForItem(const QString &id, const QString &text, int count);
    /// One rich item (docs/TRANSCRIPT_MODEL.md) as a model row. Kinds become the
    /// delegate's roles; a text row's html is computed once, when the core's
    /// finalizing Upsert arrives.
    QVariantMap rowFromItem(const QJsonObject &item);
    /// A ui/message arrived from an app tab: post it into the chat the app came from.
    void onAppMessage(const QString &sessionId, const QString &text);
    void onReady(const QString &sessionId);
    void onSessions(const QVariantList &sessions);
    void onProjects(const QVariantList &projects);
    void onRecipes(const QVariantList &recipes);
    void onSchedules(const QVariantList &schedules);
    void onConfig(const QVariantList &config);
    void onTools(const QVariantList &tools);
    void onExtensions(const QVariantList &extensions);
    /// restricted = attached keys carrying a session-scoped available_tools
    /// allowlist (their active tool set is NOT the full catalogue).
    void onSessionExtensions(const QStringList &names, const QSet<QString> &restricted = {});
    /// Merge a cached catalogue for this session's extensions into m_toolCatalog
    /// (keys already known this run win — the file is best-effort memory).
    void loadToolCache(const QString &sessionId);
    void onPermission(const QString &toolCallId, const QString &title,
                      const QString &detail, const QVariantList &options);
    void onError(const QString &text, bool background);
    void onSkills(const QVariantList &skills);
    void onServerConfigValue(const QString &key, const QString &value);
    void onSupportedModels(const QString &providerId, const QStringList &models);
    void onExportResult(const QString &data);
    void onCompactionStatus(const QString &message);
    /** Queue a parsed structured-input form keyed by its core request id. */
    void queueForm(const QVariantMap &form);
    /** Fold a core status into the actionable card-pin refusal (once per message). */
    void maybeShowCardPinRefusal(const QString &status, const QString &peerLabel);
    /** Republish the queue's front to the dialog's accessors. `notify` is false
     *  when a request arrives while the dialog is already showing: re-raising
     *  it would swap the id out from under the click answering the FIRST one. */
    void syncPermissionFront(bool notify = true);
    /** Defer pendingFormChanged one tick: the dialog closes on the same click
     *  that answers a form, and a synchronous change makes its onClosed deny
     *  the NEXT form in the queue. */
    void notifyFormQueue();
    void onMessageUsage(const QVariantMap &usage);
    void onCommands(const QVariantList &commands);
    void onModeChanged(const QString &modeId);
    void onActiveRunChanged(const QString &sessionId, const QString &runId);
    void onUsage(int used, int size, double cost, const QString &currency);
    QString formatUsage(const QVariantMap &usage) const;

    // queued-send / steering
    /// A message that must wait: for the running turn to end, or for a session bound.
    /// `sessionId` is the chat it was TYPED in — draining it into whatever chat happens
    /// to be on screen is how a reply once streamed into the wrong conversation.
    using PendingSend = ChatController::PendingSend;
    void dispatchSend(const QString &text, const QStringList &files = {});
    void enqueue(const PendingSend &p);
    void flushQueue();
    /// Point the displayed-chat turn state at `sessionId` (busy + steer key).
    void restoreTurnState(const QString &sessionId);
    /** Assign the steer key, emitting activeRunIdChanged only on a real change. */
    void setActiveRunId(const QString &runId);
    /** The wire that owns the in-flight turn is gone for good: release it so the
     *  send queue can drain and the UI stops claiming a turn is running (Android
     *  parity, ConnectionManager.releaseTurnForLostWire). */
    void releaseTurnForLostWire(const QString &lostSessionId);
    /** Turn local file paths into ACP prompt content blocks (image vs embedded resource). */
    QVariantList buildAttachmentBlocks(const QVariantList &paths);
    /// Paths that must be UPLOADED rather than inlined: everything that is
    /// not an image. goose drops a `resource` block carrying a blob.
    QStringList attachmentPaths(const QVariantList &paths);
    /** Coalesce messagesChanged emissions while a turn streams (see m_updateTimer). */
    void requestMessagesUpdate();
    QString activeSessionId() const;
    /** The MAIN wire's transport-level state (`grouse_connected`), which stays
     *  true on an attach that bound no session — unlike `grouse_ready`. */
    bool mainWireConnected() const;
    /** Bind the chat already on screen after an attach (no UI reset, no new session). */
    void bindSessionAfterAttach();
    /** Build the ServerConfig JSON `grouse_connect` consumes (consumes m_pendingRecipeId). */
    QString serverConfigJson();
    /** Build the serde Prompt JSON `grouse_send_prompt` consumes from text + ACP blocks. */
    QString promptJson(const QString &text, const QVariantList &blocks) const;
    /** Persist tool/extension catalog state for a session (best-effort UI mirror). */
    void saveToolCache(const QString &sessionId) const;

    // streaming bubble tracker
    QString m_streamRole;
    QString m_streamMsgId;
    int m_currentIndex = -1;

    CoreBridge *m_bridge = nullptr;
    QString m_activePeerLabel;      // empty = main connection owns the active session
    RoamListModel *m_roamModel = nullptr;
    SessionListModel *m_sessionsModel = nullptr;
    MessageListModel *m_messageModel = nullptr;

    // testConnection state (core-driven; never touches the live chat's models)
    bool m_testPending = false;
    QString m_testSid;

    QString m_status = QStringLiteral("not connected");
    bool m_online = false;
    bool m_prompting = false;
    /// Which session owns the in-flight prompt. A wire may only release the turn it
    /// owns; empty falls back to the session on screen (the stuck composer).
    QString m_promptingSessionId;
    /// Every chat with a turn on the wire. A completion clears only its own, and
    /// opening a chat restores that chat's busy/steer state instead of forgetting it.
    QSet<QString> m_inFlight;
    /// The live run id per session (the steer key), so a turn survives a switch.
    QHash<QString, QString> m_activeRunIds;

    QVariantList m_sessions;
    QVariantList m_projects;
    QVariantMap m_projectInstructions;
    QVariantMap m_projectInstructionVersions;
    QVariantMap m_projectMemory;
    QVariantMap m_projectMemoryVersions;
    QString m_projectToolError;
    /// Roam session id -> the title the peer's session/list carries. The peer
    /// list is the ONLY place a roam session's human title arrives (there is no
    /// session/info for a peer on this side), so opening a chat reads it from
    /// here instead of leaving the raw `roam:<peer>:<id>` handle on screen.
    QHash<QString, QString> m_roamTitles;
    QVariantList m_recipes;
    QVariantList m_schedules;
    QVariantList m_config;    /// Tool names active in the current session (`extension__tool`, per-conversation).
    QStringList m_tools;
    /// projectId to file the next freshly-created session into (newChatInProject).
    QString m_pendingProjectFiling;
    /// Recipe id for the next fresh session (runRecipe); consumed by newChat().
    QString m_pendingRecipeId;
    /// Monotonic id counter for locally-created bubbles (the core supplies its
    /// own ids for committed transcript rows; these are for UI-only rows).
    int m_seq = 0;
    /// Name of the extension whose full tool catalog is currently being discovered.
    QString m_discoveringExt;
    /// Catalog captured during a tool-group peek; committed only once the
    /// session-extensions re-list proves the transient add actually attached
    /// (a failed-to-start extension lists zero tools just like a bare-named
    /// one does — the difference is whether it is in the session).
    QStringList m_discoveringFull;
    bool m_discoveringAttached = false;

    /// One configured extension's profile, as goose listed it (raw is the add-accept input).
    using ExtDef = CatalogController::ExtDef;
    QList<ExtDef> m_extDefs;
    /// The CURRENT chat's own server catalog (`config/extensions/list` on the chat's
    /// connection). `m_extDefs` above is the MAIN server's config.yaml — the settings
    /// screen's defaults — and using it for the sheet is why a roam chat offered the
    /// local server's rows and none of the peer's. Empty until the first reply.
    QList<ExtDef> m_catalogDefs;
    /// Parse a `config/extensions/list` payload into rows (shared by both lists).
    static QList<ExtDef> parseExtDefs(const QString &json);
    const ExtDef *globalExtDef(const QString &key) const;
    /// Extensions enabled in the CURRENT session (KEYS — extensionKey/configKey, not
    /// display names: "Extension Manager" is keyed "extensionmanager").
    QStringList m_sessionExts;
    /// Keys of the attached rows that carry a session-scoped available_tools
    /// ALLOWLIST. An attached row WITHOUT one runs its extension unfiltered, so
    /// the session's active namespaced tools ARE its full catalogue — the
    /// expander gate can then answer ">=2?" without a peek at all.
    QSet<QString> m_sessionRestricted;
    /// Background catalogue sweep: keys of detached rows never peeked yet. One
    /// transient attach→list→detach at a time, only while the chat is idle;
    /// results persist (QSettings + the per-session tool cache), so each
    /// extension's full list is learned essentially once ever. This is what
    /// replaces the permanent "…" with a real "# tools" on every row.
    QStringList m_peekQueue;
    /// Rows whose peek failed within the CURRENT session (extension would not
    /// start) — the sweep stops hammering a down server every queue pass. Reset
    /// with the session (a later chat may find it back up); a manual arrow click
    /// always retries.
    QSet<QString> m_peekFailed;
    QTimer *m_peekTimer = nullptr;
    void buildPeekQueue();
    void doPeekStep();
    void persistCatalogs();
    /// Full tool catalog per discovered extension (extName -> tool names).
    QHash<QString, QStringList> m_toolCatalog;
    /// Fetched MCP-App templates, keyed appKey ("<ext>|<uri>"), for openAppInHtml.
    QHash<QString, QString> m_appHtml;
    /// Loopback host for apps opened in the browser (see appbridge.h).
    AppBridgeServer *m_appBridge = nullptr;
    /// (appKey, session) -> bridge URL/token. The session is part of the key:
    /// the same app open in two chats gets two tokens, so a ui/message from one
    /// cannot be posted into the other. A template refetch revokes every token
    /// for that app and clears the cached URLs.
    QHash<QString, QString> m_appUrls;
    QHash<QString, QString> m_appTokens;

    /// Lookup by extension KEY (configKey/extensionKey), not display name.
    const ExtDef *extDef(const QString &key) const;
    void setSessionTools(const QString &extName, const QStringList &allowed);
    void publishToolGroups();

    QString m_currentSessionId;
    QString m_currentSessionTitle;
    /// True while the chat area shows the landing page (no conversation committed).
    bool m_landing = true;
    bool m_roamRestored = false;   // persisted roam peers re-armed only once (at Ready)
    /// cwd of the freshly-opened chat, remembered so auto-connect can resume it.
    QString m_lastCwd;
    /// The last connect was wire-only (attach): on Ready, bind whatever MAIN chat
    /// is on screen rather than leaving every intent queued against no session.
    bool m_wireOnlyConnect = false;
    /// When the last `openSession` started. Reported once per open, together with
    /// the first painted window, so "the client hangs on a chat switch" can be
    /// split into client prep vs. load-without-a-paint instead of guessed at.
    QElapsedTimer m_openClock;
    QString m_openFor;
    /// The one thread the core's BLOCKING intents run on (open a chat, create one).
    /// A cache read and a session/load on the UI thread is what froze the window on
    /// every switch; the core is built to be called off-main (Android always has),
    /// and CoreBridge marshals every event it emits back onto the main thread.
    QThreadPool *m_io = nullptr;
    /// Run `work` on the core worker (in click order — the pool is single-threaded).
    void runOnCore(std::function<void()> work);
    /// Goose-only work must be checked again on the worker: a session switch or
    /// reconnect may have changed the endpoint since the UI queued the call.
    void runUnstableOnCore(const QString &sessionId, std::function<void()> work);
    void callProjectTool(
        const QString &tool,
        const QVariantMap &arguments,
        std::function<void(const QString &, bool)> callback);
    /// A second single worker for long, order-independent probes (the context
    /// report tokenizes the next request and can run for minutes): queued behind
    /// an open on `m_io` it would stall every later chat switch (grouse#112).
    QThreadPool *m_probes = nullptr;
    void runOnProbe(std::function<void()> work);
    // --- paint batching -----------------------------------------------------
    /// A transcript paint is `Reset` + one `Upsert` per row + `Window`. Applying it
    /// row by row blanked the chat and then rebuilt it in front of the user, which is
    /// the visible jump on every reopen of a chat that merged a tail. The rows are
    /// buffered between those two events and landed in ONE model reset, so the screen
    /// goes cached rows → (loading) → settled rows, with nothing in between.
    bool m_painting = false;
    QList<QVariantMap> m_paintRows;
    QTimer *m_paintTimer = nullptr;
    /// Land the buffered paint (also the safety valve when a paint never ends).
    void flushPaint();
    // --- open/timing diagnostics -------------------------------------------
    /// Where the open timings are appended, printed at startup. A file, not just
    /// stderr: a flatpak launched from the desktop menu has no terminal, and a
    /// timing that only exists in a log nobody can open measures nothing.
    static QString timingLogPath();
    /// Append one line to that file and mirror it to qInfo.
    static void timingLog(const QString &line);
    /// A stalled main thread, logged with the session on screen. "It locks" and
    /// "it is empty for a moment" look identical from the outside and want opposite
    /// fixes; this is the difference. A 100ms tick that arrives late IS the stall.
    QTimer *m_stallTimer = nullptr;
    QElapsedTimer m_stallClock;
    /// Time since the previous paint, so a window that arrives seconds later can be
    /// named as the background history fill rather than guessed at.
    QElapsedTimer m_paintGap;
    /// Coalesces messagesChanged while chunks stream (see requestMessagesUpdate).
    QTimer *m_updateTimer = nullptr;
    /// Fires when the tail has stopped receiving chunks; renders it without
    /// waiting for the turn-end seal (see renderTail).
    QTimer *m_tailTimer = nullptr;
    /// "<item id>:<text length>" of the last tail render, so a quiet period that
    /// changed nothing does not re-parse the markdown.
    QString m_tailRendered;

    // chat parity state
    QList<PendingSend> m_pendingQueue;      // sends that must wait for the current turn / a session
    /// Source of PendingSend::id (assigned in enqueue), so the QML cards can name one.
    int m_sendSeq = 0;
    QString m_activeRunId;                  // live run id from session_info_update (steering)
    bool m_compacting = false;
    QString m_compactionStatus;
    int m_contextUsed = 0, m_contextSize = 0;
    QVariantList m_availableCommands;
    QVariantMap m_serverConfig;             // global config.yaml values (providers + raw editor)
    /// Keys the config editor has seen with is_secret=1. Read-all never names
    /// them, so without this flag a masked reply could be mistaken for a value.
    QSet<QString> m_gooseSecretKeys;
    QVariantList m_supportedModels;
    QVariantList m_skills;
    /// My Day's last `on_tasks` document, verbatim (see `tasksJson()`).
    QString m_tasksJson;
    // ---- My Day + thread chats -------------------------------------------
    bool m_reloading = false;   // a full replay is rebuilding this chat
    int m_replayLoaded = 0;     // messages ingested so far
    int m_replayTotal = 0;      // the server's message count (0 = unknown)
    bool m_myDayVisible = false;
    bool m_tasksLoading = false;
    bool m_tasksLoaded = false;
    /// Decoded `grouse_activity` lanes: running first, then finished, each newest
    /// first, with `section` / `finished` fields for the panel (buildActivityLanes).
    QVariantList m_activity;
    /// session id -> owning peer label ("" = main wire), from grouse_session_owner.
    /// Only NEW ids cost a core call; see invalidatePeerCache().
    mutable QHash<QString, QString> m_peerOwnerCache;
    /// Coalesces the per-tool-item refreshActivity() burst into ONE core getter
    /// (a burst used to cost 20-40ms per item on the GUI thread).
    QTimer *m_activityTimer = nullptr;
    /// False while the activity panel is hidden: refreshActivity() is a no-op.
    bool m_activityVisible = true;
    QVariantList m_contextReport;
    QVariantMap m_contextReportTotal;
    /// Session the cached report belongs to, and whether a request is in flight.
    QString m_contextReportSession;
    bool m_contextReportPending = false;
    /// Bumped per measurement so a stale worker completion cannot clear a
    /// newer request's pending flag (grouse#112).
    quint64 m_contextReportRequest = 0;
    /// A server older than the method never answers; release pending shortly
    /// after the core's 120 s RPC timeout.
    QTimer *m_contextReportWatchdog = nullptr;
    QVariantList m_myDayOpen;
    QVariantList m_myDayDone;
    QVariantList m_myDayHanded;
    QString m_tasksError;
    /// A refresh that dies before `on_tasks` (no wire, evicted session) must not
    /// leave the spinner turning forever; the core also reports the failure, but
    /// only the watchdog guarantees the page stops claiming it is loading.
    QTimer *m_tasksWatchdog = nullptr;
    /// thread label -> session id, MIRRORED from the core on every My Day refresh.
    /// Never written here and never persisted: the map is the server's
    /// (assistant-state `thread_sessions`) so both clients converge on one
    /// conversation per area instead of forking it, and a dead link is dropped by the
    /// CORE when opening it fails (grouse#19) — never by testing it against the
    /// session list, which does not contain thread chats at all.
    QHash<QString, QString> m_threadSessions;
    /// Text from the + box waiting for its issue chat to open (one at a time).
    QString m_pendingIssuePrompt;

    void setMyDayVisible(bool v);
    /// The always-on thread: a normal chat titled "Assistant", newest wins.
    QString assistantSessionId() const;
    QString m_pendingExportPath;            // where to write the next session/export reply
    QString m_itemOldestId;                 // item-window cursor (docs/TRANSCRIPT_MODEL.md)
    bool m_itemHasOlder = false;
    bool m_itemCached = false;
    QList<QVariantMap> m_olderPending;      // older items collected during a loadOlder
    bool m_loadingOlder = false;
    // The core owns the prompt row and carries an attachment COUNT only, so the
    // pixels this client sent wait here keyed by SESSION + prompt text until that
    // row arrives (a queue: two prompts in one chat can share text; two chats can
    // share it too). Not persisted — a reload replays text only, which is why
    // thumbnails vanish on reopen.
    QHash<QString, QList<QVariantList>> m_pendingAttachments;
    QHash<QString, QVariantList> m_attachmentsByRow;   // item id -> its thumbnails

    // Parked server requests. Both queues are FIFO and keyed by the CORE'S
    // request id: a second permission/form must never overwrite the first.
    // The front of each queue is what the declared dialog shows.
    QVariantList m_permissionQueue;
    QVariantList m_formQueue;
    QString m_permToolCallId;
    QString m_permTitle;
    QVariantList m_permOptions;
    bool m_formNotifyPending = false;
    QVariantMap m_roamPinRefusal;

    // Extracted units LAST: their constructors only bind references to the
    // state above, which is fully constructed by then. All QML-visible
    // properties, signals and coreOn* names still live on Manager.
    SettingsStore m_settings;
    TranscriptProjection m_transcript;
    CatalogController m_catalog;
    ChatController m_chat;
};
