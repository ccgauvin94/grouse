# Test suite for grouse-desktop. Built only when BUILD_TESTING is ON (default
# for dev builds; the flatpak manifest passes -DBUILD_TESTING=OFF).
#
# Layout:
#   tst_markdown / tst_messagelistmodel / tst_sessionlistmodel — pure unit tests
#   tst_manager    — thin-client intent mapping: Manager Q_INVOKABLE -> CoreBridge ABI
#   tst_roamlistmodel — roam peer-list model tests
#   tst_myday      — My Day's envelope decode + the due/wake/thread formatters
#   tst_qml        — QtQuickTest run of tests/qml/tst_*.qml (ChartBubble)
#
# Run everything with `ctest --test-dir build` (or `ctest -R <name> --verbose`).

find_package(Qt6 REQUIRED COMPONENTS Test QuickTest)

# The app's core minus main.cpp, compiled once and shared by every C++ test.
# libgrouse_core.so is dlopen'd at runtime (never linked) — see src/corebridge.
add_library(grouse_core STATIC ${GROUSE_CORE_SOURCES})
target_include_directories(grouse_core PUBLIC ${CMAKE_SOURCE_DIR}/src)
target_link_libraries(grouse_core PUBLIC Qt6::Widgets Qt6::DBus Qt6::Network)

foreach(test_name tst_markdown tst_messagelistmodel tst_sessionlistmodel
                  tst_manager tst_roamlistmodel tst_appbridge tst_myday)
    qt_add_executable(${test_name} ${test_name}.cpp)
    target_link_libraries(${test_name} PRIVATE grouse_core Qt6::Test)
    add_test(NAME ${test_name} COMMAND ${test_name})
endforeach()
target_compile_definitions(tst_manager PRIVATE GROUSE_UI_DIR="${CMAKE_CURRENT_SOURCE_DIR}/../ui")

# QML component tests: every tests/qml/tst_*.qml is picked up by the runner.
# QuickTest cannot resolve relative imports against the test file, so the import
# target (ui/ChartBubble.qml) is baked in as an absolute file: URL at configure
# time; the generated test lives in the build dir, keeping machine-specific
# paths out of the repo.
set(CHART_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_chartbubble.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_chartbubble.qml @ONLY)
# RecipesDialog test: same baked-in ui/ import URL (stub Mgr comes from the
# runner's QuickTest Setup context property).
set(RECIPES_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_recipesdialog.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_recipesdialog.qml @ONLY)
# MyDayPage: same baked-in ui/ import URL (the stub Mgr comes from the runner's
# Setup context property, like RecipesDialog).
set(MYDAY_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_mydaypage.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_mydaypage.qml @ONLY)
# AttachmentCard: same baked-in ui/ import URL; it takes its data as properties,
# so no Mgr stub is involved.
set(CARD_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_attachmentcard.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_attachmentcard.qml @ONLY)
# FileCard: the shared-file card. Same baked-in ui/ import URL, same reason, and
# the same property-only interface (no Mgr stub).
configure_file(qml/tst_filecard.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_filecard.qml @ONLY)
# CardBubble: a server card in the chat. Property-only too: the board rows are
# passed in, and Mgr is only touched by the buttons.
configure_file(qml/tst_cardbubble.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_cardbubble.qml @ONLY)
# AssistantBoard: the board pinned above the Assistant chat, over the stub Mgr's rows.
configure_file(qml/tst_assistantboard.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_assistantboard.qml @ONLY)
# CloseItemDialog: closing an item with no typing, chips and an optional note.
configure_file(qml/tst_closeitemdialog.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_closeitemdialog.qml @ONLY)
# ImageCard: the same reference painted as a picture. Property-only interface too;
# the fixed preview box is the part worth pinning (no height derived from the
# decoded image, so the runner can never be left chasing a resize).
configure_file(qml/tst_imagecard.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_imagecard.qml @ONLY)
# ModelPickerDialog: the list-first model sheet (property-only; no Mgr stub).
set(MODELPICKER_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_modelpicker.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_modelpicker.qml @ONLY)
# SlidingIconToggle: the New chat kind's chat/dev icon slider. Property-only
# component; bake in the UI dir so its test can point the two glyph sources at the
# tree's own SVGs.
set(TOGGLE_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_slidingicontoggle.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_slidingicontoggle.qml @ONLY)
# ChatSidePanel: the per-chat side panel's saved section weights and drag math (#106).
set(PANEL_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_chatpanel.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_chatpanel.qml @ONLY)
# Session capability policy: per-target Main/Roam queries and legacy fallback.
set(SESSION_CAPABILITIES_UI_URL "file://${CMAKE_CURRENT_SOURCE_DIR}/../ui")
configure_file(qml/tst_sessioncapabilities.qml.in
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_sessioncapabilities.qml @ONLY)
# Plain QML tests pass through unchanged (no placeholders).
configure_file(qml/tst_combobox.qml
    ${CMAKE_CURRENT_BINARY_DIR}/qml/tst_combobox.qml COPYONLY)

qt_add_executable(tst_qml qml/tst_qml.cpp)
target_link_libraries(tst_qml PRIVATE Qt6::QuickTest Qt6::Test Qt6::Qml)
# QUICK_TEST_SOURCE_DIR tells the runner where the tst_*.qml files live.
target_compile_definitions(tst_qml PRIVATE QUICK_TEST_SOURCE_DIR="${CMAKE_CURRENT_BINARY_DIR}/qml")
# The Grouse design-token singleton is registered by main.cpp from the qrc; the
# QuickTest runner has no qrc, so it registers the same file by URL. Configure-time
# so no machine-specific path lands in a committed file (as with the import URLs).
target_compile_definitions(tst_qml PRIVATE
    GROUSE_THEME_URL="file://${CMAKE_CURRENT_SOURCE_DIR}/../ui/GrouseTheme.qml")
add_test(NAME tst_qml COMMAND tst_qml)
set_tests_properties(tst_qml PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")

# ChatPage's scroll policy over the real ChatPage.qml: a stub Mgr plus the real
# MessageListModel, driven through the same session-switch / paint / prepend
# sequence the controller and core produce. The page is loaded from the source
# tree (implicit sibling imports need the real directory), so the UI dir is
# baked in at configure time — a machine path never lands in a committed file.
qt_add_executable(tst_chatpage tst_chatpage.cpp)
target_link_libraries(tst_chatpage PRIVATE grouse_core Qt6::Test Qt6::Quick Qt6::Qml)
target_compile_definitions(tst_chatpage PRIVATE GROUSE_UI_DIR="${CMAKE_CURRENT_SOURCE_DIR}/../ui")
add_test(NAME tst_chatpage COMMAND tst_chatpage)
set_tests_properties(tst_chatpage PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")
