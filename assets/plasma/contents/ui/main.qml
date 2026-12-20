import QtQuick
import QtQuick.Layouts
import org.kde.plasma.plasmoid
import org.kde.plasma.components as PlasmaComponents
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root

    property var liveData: null
    property bool isStale: true

    readonly property string liveJsonUrl: "http://127.0.0.1:47621/live.json"
    readonly property int compactFontSize: Math.max(10, Math.min(20, Math.round(Plasmoid.configuration.compactFontSize || 13)))
    readonly property int maxBarModels: Math.max(1, Math.min(3, Math.round(Plasmoid.configuration.maxBarModels || 2)))
    readonly property bool showIdleLabel: Plasmoid.configuration.showIdleLabel !== false
    readonly property int pollIntervalMs: Math.max(1000, Math.min(10000, Math.round(Plasmoid.configuration.pollIntervalMs || 2000)))

    function refreshLive() {
        var xhr = new XMLHttpRequest();
        xhr.open("GET", liveJsonUrl, true);
        xhr.onreadystatechange = function() {
            if (xhr.readyState === XMLHttpRequest.DONE) {
                if (xhr.status === 200) {
                    try {
                        var parsed = JSON.parse(xhr.responseText);
                        root.liveData = parsed;
                        var nowSec = Math.floor(Date.now() / 1000);
                        root.isStale = !parsed.updated_at || (nowSec - parsed.updated_at > 30);
                    } catch (e) {
                        root.isStale = true;
                    }
                } else {
                    root.isStale = true;
                }
            }
        };
        xhr.send();
    }

    Component.onCompleted: refreshLive()

    Timer {
        interval: root.pollIntervalMs
        running: true
        repeat: true
        onTriggered: root.refreshLive()
    }

    preferredRepresentation: compactRepresentation

    compactRepresentation: MouseArea {
        id: compactRoot
        hoverEnabled: true
        onClicked: root.expanded = !root.expanded

        Layout.minimumWidth: compactRow.implicitWidth + Kirigami.Units.smallSpacing * 3
        Layout.preferredWidth: compactRow.implicitWidth + Kirigami.Units.smallSpacing * 3
        Layout.fillHeight: true

        Rectangle {
            anchors.fill: parent
            anchors.margins: 2
            radius: 6
            color: compactRoot.containsMouse
                ? Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.08)
                : "transparent"
        }

        RowLayout {
            id: compactRow
            anchors.centerIn: parent
            spacing: 7

            // Idle or daemon not running state
            RowLayout {
                visible: !root.liveData || root.isStale || !root.liveData.active || root.liveData.active.length === 0
                spacing: 5
                PlasmaComponents.Label {
                    text: "⚡"
                    color: root.isStale ? Kirigami.Theme.disabledTextColor : "#14b8a6"
                    font.pixelSize: root.compactFontSize
                    font.bold: true
                }
                PlasmaComponents.Label {
                    visible: root.isStale || root.showIdleLabel
                    text: root.isStale ? "offline" : "idle"
                    color: Kirigami.Theme.disabledTextColor
                    font.pixelSize: Math.max(10, root.compactFontSize - 1)
                }
            }

            // Active providers (top N side-by-side + optional +N overflow)
            Repeater {
                model: (root.liveData && !root.isStale && root.liveData.active)
                    ? root.liveData.active.slice(0, root.liveData.multi_model_bar ? root.maxBarModels : 1)
                    : []

                RowLayout {
                    required property var modelData
                    required property int index
                    spacing: 4

                    // Subtle vertical divider between 1st and 2nd active model
                    Rectangle {
                        visible: index > 0
                        Layout.preferredWidth: 1
                        Layout.preferredHeight: Math.max(10, root.compactFontSize - 1)
                        color: Kirigami.Theme.textColor
                        opacity: 0.25
                        Layout.rightMargin: 2
                    }

                    // Colored brand glyph + bottom-right health dot
                    Item {
                        Layout.preferredWidth: root.compactFontSize + 5
                        Layout.preferredHeight: root.compactFontSize + 5
                        PlasmaComponents.Label {
                            anchors.centerIn: parent
                            text: modelData.glyph || "●"
                            color: (root.liveData && root.liveData.colorful_icons)
                                ? (modelData.accent || Kirigami.Theme.textColor)
                                : Kirigami.Theme.textColor
                            font.pixelSize: root.compactFontSize + 1
                            font.bold: true
                        }
                        Rectangle {
                            visible: !!(root.liveData && root.liveData.show_health_badge && modelData.health_color)
                            width: 7
                            height: 7
                            radius: 3.5
                            anchors.right: parent.right
                            anchors.bottom: parent.bottom
                            color: modelData.health_color || "#22c55e"
                            border.width: 1
                            border.color: Kirigami.Theme.backgroundColor
                        }
                    }

                    // Live TPS paired directly beside its own brand glyph
                    PlasmaComponents.Label {
                        text: modelData.tps !== null && modelData.tps !== undefined
                            ? String(modelData.tps)
                            : "–"
                        color: Kirigami.Theme.textColor
                        font.pixelSize: root.compactFontSize
                        font.weight: Font.DemiBold
                        font.family: Kirigami.Theme.defaultFont.family
                    }
                }
            }

            // Overflow indicator (+N) if more models are active than maxBarModels
            PlasmaComponents.Label {
                visible: !!(root.liveData && !root.isStale && root.liveData.multi_model_bar
                    && root.liveData.active && root.liveData.active.length > root.maxBarModels)
                text: root.liveData && root.liveData.active
                    ? "+" + (root.liveData.active.length - root.maxBarModels)
                    : ""
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: Math.max(10, root.compactFontSize - 2)
                font.bold: true
            }
        }
    }

    fullRepresentation: Item {
        Layout.minimumWidth: 380
        Layout.preferredWidth: 420
        Layout.minimumHeight: popupCol.implicitHeight + Kirigami.Units.largeSpacing * 2
        Layout.preferredHeight: popupCol.implicitHeight + Kirigami.Units.largeSpacing * 2

        ColumnLayout {
            id: popupCol
            anchors.fill: parent
            anchors.margins: Kirigami.Units.largeSpacing
            spacing: 8

            // Verdict header
            PlasmaComponents.Label {
                Layout.fillWidth: true
                text: root.isStale
                    ? "⚡ TokPulse daemon not running"
                    : ((root.liveData ? root.liveData.verdict_badge + " " + root.liveData.verdict_headline : "⚡ Idle"))
                font.bold: true
                font.pixelSize: 13
                wrapMode: Text.WordWrap
            }

            PlasmaComponents.Label {
                visible: root.isStale || !!(root.liveData && root.liveData.verdict_detail)
                Layout.fillWidth: true
                text: root.isStale
                    ? "Start the background service: systemctl --user start tokpulse"
                    : (root.liveData ? root.liveData.verdict_detail : "")
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 11
                wrapMode: Text.WordWrap
            }

            Kirigami.Separator {
                visible: !!(!root.isStale && root.liveData && root.liveData.providers && root.liveData.providers.length > 0)
                Layout.fillWidth: true
            }

            // Clickable provider rows (click any provider to open its HTML report)
            Repeater {
                model: (!root.isStale && root.liveData && root.liveData.providers) ? root.liveData.providers : []

                Rectangle {
                    id: provCard
                    required property var modelData
                    Layout.fillWidth: true
                    implicitHeight: provCol.implicitHeight + 10
                    radius: 6
                    color: provMouse.containsMouse
                        ? Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.14)
                        : (modelData.active
                            ? Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
                            : "transparent")

                    MouseArea {
                        id: provMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (provCard.modelData && provCard.modelData.report_url) {
                                Qt.openUrlExternally(provCard.modelData.report_url);
                                root.expanded = false;
                            }
                        }
                    }

                    ColumnLayout {
                        id: provCol
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                        anchors.leftMargin: 6
                        anchors.rightMargin: 6
                        spacing: 3

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8

                            Item {
                                Layout.preferredWidth: 18
                                Layout.preferredHeight: 18
                                PlasmaComponents.Label {
                                    anchors.centerIn: parent
                                    text: provCard.modelData.glyph || "●"
                                    color: (root.liveData && root.liveData.colorful_icons)
                                        ? (provCard.modelData.accent || Kirigami.Theme.textColor)
                                        : Kirigami.Theme.textColor
                                    font.pixelSize: 14
                                    font.bold: true
                                }
                                Rectangle {
                                    visible: !!(root.liveData && root.liveData.show_health_badge && provCard.modelData.active && provCard.modelData.health_color)
                                    width: 7
                                    height: 7
                                    radius: 3.5
                                    anchors.right: parent.right
                                    anchors.bottom: parent.bottom
                                    color: provCard.modelData.health_color || "#22c55e"
                                    border.width: 1
                                    border.color: Kirigami.Theme.backgroundColor
                                }
                            }

                            PlasmaComponents.Label {
                                text: provCard.modelData.name
                                font.weight: provCard.modelData.active ? Font.DemiBold : Font.Normal
                                font.pixelSize: 12
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                            }

                            PlasmaComponents.Label {
                                text: {
                                    if (provCard.modelData.active) {
                                        var s = (provCard.modelData.tps !== null && provCard.modelData.tps !== undefined ? provCard.modelData.tps + " t/s" : "–");
                                        var e = (provCard.modelData.eff !== null && provCard.modelData.eff !== undefined ? " · " + provCard.modelData.eff + " eff" : "");
                                        var p = (provCard.modelData.prompt_kps !== null && provCard.modelData.prompt_kps !== undefined ? " · " + provCard.modelData.prompt_kps + "k/s" : "");
                                        return s + e + p;
                                    }
                                    return provCard.modelData.base_7d ? ("idle · " + provCard.modelData.base_7d + " 7d") : "idle";
                                }
                                color: provCard.modelData.active ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                                font.pixelSize: 12
                            }

                            PlasmaComponents.Label {
                                visible: provMouse.containsMouse
                                text: "↗"
                                color: Kirigami.Theme.disabledTextColor
                                font.pixelSize: 11
                            }
                        }

                        // Secondary 5m telemetry line for active providers (TTFT, cache %, ctx, sessions, slowest tool)
                        PlasmaComponents.Label {
                            visible: !!(provCard.modelData.active && provCard.modelData.meta_line)
                            Layout.fillWidth: true
                            Layout.leftMargin: 26
                            text: provCard.modelData.meta_line || ""
                            color: Kirigami.Theme.disabledTextColor
                            font.pixelSize: 11
                            elide: Text.ElideRight
                        }
                    }
                }
            }

            Kirigami.Separator {
                visible: !!(!root.isStale && root.liveData && (root.liveData.burn30_line || root.liveData.block_line || root.liveData.compare_url || root.liveData.settings_url))
                Layout.fillWidth: true
            }

            // Burn & 5h block summary
            PlasmaComponents.Label {
                visible: !!(!root.isStale && root.liveData && root.liveData.burn30_line)
                Layout.fillWidth: true
                text: root.liveData ? root.liveData.burn30_line : ""
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 11
            }

            PlasmaComponents.Label {
                visible: !!(!root.isStale && root.liveData && root.liveData.block_line)
                Layout.fillWidth: true
                text: root.liveData ? root.liveData.block_line : ""
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 11
                wrapMode: Text.WordWrap
            }

            RowLayout {
                visible: !!(!root.isStale && root.liveData && (root.liveData.compare_url || root.liveData.settings_url))
                Layout.fillWidth: true
                Layout.topMargin: 4
                spacing: 8

                PlasmaComponents.Button {
                    visible: !!(root.liveData && root.liveData.compare_url)
                    text: "Comparison Report"
                    icon.name: "view-statistics"
                    Layout.fillWidth: true
                    onClicked: {
                        if (root.liveData && root.liveData.compare_url) {
                            Qt.openUrlExternally(root.liveData.compare_url);
                            root.expanded = false;
                        }
                    }
                }

                PlasmaComponents.Button {
                    visible: !!(root.liveData && root.liveData.settings_url)
                    text: "Settings"
                    icon.name: "configure"
                    onClicked: {
                        if (root.liveData && root.liveData.settings_url) {
                            Qt.openUrlExternally(root.liveData.settings_url);
                            root.expanded = false;
                        }
                    }
                }
            }

            PlasmaComponents.Label {
                visible: !!(!root.isStale && root.liveData && root.liveData.version)
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignRight
                text: (root.liveData && root.liveData.version) ? ("TokPulse v" + root.liveData.version) : ""
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 10
            }
        }
    }
}
