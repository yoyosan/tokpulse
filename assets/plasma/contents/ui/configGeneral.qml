import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.kde.kcmutils as KCM

KCM.SimpleKCM {
    id: configPage

    property alias cfg_compactFontSize: fontSizeSpin.value
    property alias cfg_maxBarModels: maxModelsSpin.value
    property alias cfg_showIdleLabel: showIdleCheck.checked
    property alias cfg_pollIntervalMs: pollIntervalSpin.value

    Kirigami.FormLayout {
        QQC2.SpinBox {
            id: fontSizeSpin
            Kirigami.FormData.label: "Panel font size (px):"
            from: 10
            to: 20
            stepSize: 1
        }

        QQC2.SpinBox {
            id: maxModelsSpin
            Kirigami.FormData.label: "Max active models in panel:"
            from: 1
            to: 3
            stepSize: 1
        }

        QQC2.CheckBox {
            id: showIdleCheck
            Kirigami.FormData.label: "Idle display:"
            text: "Show \"idle\" label next to icon"
        }

        QQC2.SpinBox {
            id: pollIntervalSpin
            Kirigami.FormData.label: "Refresh interval (ms):"
            from: 1000
            to: 10000
            stepSize: 500
        }

        QQC2.Label {
            Kirigami.FormData.label: "Provider & tray settings:"
            text: "Click Settings in the TokPulse popup (or run `tokpulse settings`) to configure tracked providers, themes, tray visibility, alerts, and pricing."
            wrapMode: Text.WordWrap
            opacity: 0.75
        }
    }
}
