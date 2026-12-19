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
        interval: 2000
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
            color: compactRoot.containsMouse ? Qt.rgba(1, 1, 1, 0.08) : "transparent"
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
                    font.pixelSize: 13
                    font.bold: true
                }
                PlasmaComponents.Label {
                    text: root.isStale ? "offline" : "idle"
                    color: Kirigami.Theme.disabledTextColor
                    font.pixelSize: 12
                }
            }

            // Active providers (top 2 side-by-side + optional +N overflow)
            Repeater {
                model: (root.liveData && !root.isStale && root.liveData.active)
                    ? root.liveData.active.slice(0, root.liveData.multi_model_bar ? 2 : 1)
                    : []

                RowLayout {
                    required property var modelData
                    required property int index
                    spacing: 4

                    // Subtle vertical divider between 1st and 2nd active model
                    Rectangle {
                        visible: index > 0
                        Layout.preferredWidth: 1
                        Layout.preferredHeight: 12
                        color: Kirigami.Theme.textColor
                        opacity: 0.25
                        Layout.rightMargin: 2
                    }

                    // Colored brand glyph + bottom-right health dot
                    Item {
                        Layout.preferredWidth: 18
                        Layout.preferredHeight: 18
                        PlasmaComponents.Label {
                            anchors.centerIn: parent
                            text: modelData.glyph || "●"
                            color: (root.liveData && root.liveData.colorful_icons)
                                ? (modelData.accent || Kirigami.Theme.textColor)
                                : Kirigami.Theme.textColor
                            font.pixelSize: 14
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
                        font.pixelSize: 13
                        font.weight: Font.DemiBold
                        font.family: Kirigami.Theme.defaultFont.family
                    }
                }
            }

            // Overflow indicator (+N) if 3+ models are active simultaneously
            PlasmaComponents.Label {
                visible: !!(root.liveData && !root.isStale && root.liveData.multi_model_bar
                    && root.liveData.active && root.liveData.active.length > 2)
                text: root.liveData && root.liveData.active
                    ? "+" + (root.liveData.active.length - 2)
                    : ""
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 11
                font.bold: true
            }
        }
    }

    fullRepresentation: Item {
        Layout.minimumWidth: 370
        Layout.preferredWidth: 390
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

            // Provider rows
            Repeater {
                model: (!root.isStale && root.liveData && root.liveData.providers) ? root.liveData.providers : []

                RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 8

                    Item {
                        Layout.preferredWidth: 18
                        Layout.preferredHeight: 18
                        PlasmaComponents.Label {
                            anchors.centerIn: parent
                            text: modelData.glyph || "●"
                            color: modelData.accent || Kirigami.Theme.textColor
                            font.pixelSize: 14
                            font.bold: true
                        }
                        Rectangle {
                            visible: !!(modelData.active && modelData.health_color)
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

                    PlasmaComponents.Label {
                        text: modelData.name
                        font.weight: modelData.active ? Font.DemiBold : Font.Normal
                        Layout.fillWidth: true
                    }

                    PlasmaComponents.Label {
                        text: {
                            if (modelData.active) {
                                var s = (modelData.tps !== null && modelData.tps !== undefined ? modelData.tps + " t/s" : "–");
                                var e = (modelData.eff !== null && modelData.eff !== undefined ? " · " + modelData.eff + " eff" : "");
                                var p = (modelData.prompt_kps !== null && modelData.prompt_kps !== undefined ? " · " + modelData.prompt_kps + "k/s" : "");
                                return s + e + p;
                            }
                            return modelData.base_7d ? ("idle · " + modelData.base_7d + " 7d") : "idle";
                        }
                        color: modelData.active ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                        font.pixelSize: 12
                    }
                }
            }

            Kirigami.Separator {
                visible: !!(!root.isStale && root.liveData && (root.liveData.burn30_line || root.liveData.block_line || root.liveData.compare_url))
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
                visible: !!(!root.isStale && root.liveData && root.liveData.compare_url)
                Layout.fillWidth: true
                Layout.topMargin: 4
                spacing: 8

                PlasmaComponents.Button {
                    text: "Open Comparison Report"
                    icon.name: "view-statistics"
                    Layout.fillWidth: true
                    onClicked: {
                        if (root.liveData && root.liveData.compare_url) {
                            Qt.openUrlExternally(root.liveData.compare_url);
                            root.expanded = false;
                        }
                    }
                }
            }
        }
    }
}
