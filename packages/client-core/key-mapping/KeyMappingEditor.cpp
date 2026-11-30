#include "KeyMappingEditor.h"

#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QGuiApplication>
#include <QSettings>
#include <QSet>

namespace {
const auto setting = QStringLiteral("piulink/keyboardMappings");

QVariantList catalog()
{
    QVariantList result;
#define PL_KEY(code, label) result.append(QVariantMap{{"code", code}, {"label", QStringLiteral(label)}});
#include "KeyCatalog.inc"
#undef PL_KEY
    return result;
}
}

QVariantList PLKeyMappingEditor::keys() const { return catalog(); }
QVariantList PLKeyMappingEditor::mappings() const { return QSettings().value(setting).toList(); }

bool PLKeyMappingEditor::save(const QVariantList& mappings)
{
    QSet<int> codes;
    for (const auto& key : catalog()) codes.insert(key.toMap().value("code").toInt());
    QSet<int> sources;
    for (const auto& value : mappings) {
        const auto row = value.toMap();
        const int from = row.value("from").toInt();
        const int to = row.value("to").toInt();
        if (from == to || sources.contains(from) || !codes.contains(from) || !codes.contains(to)) return false;
        sources.insert(from);
    }
    QSettings settings;
    settings.setValue(setting, mappings);
    settings.sync();
    return settings.status() == QSettings::NoError;
}

PLKeyMapping plLoadKeyMapping()
{
    PLKeyMapping result{};
    PLKeyMappingEditor settings;
    for (const auto& value : settings.mappings()) {
        const auto row = value.toMap();
        const int from = row.value("from").toInt();
        const int to = row.value("to").toInt();
        if (from > 0 && from < 256 && to > 0 && to < 256) pl_key_mapping_set(&result, from, to);
    }
    return result;
}

int plOpenKeyMappingEditor(QGuiApplication& app)
{
    PLKeyMappingEditor settings;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty("mappingStore", &settings);
    engine.load(QUrl(QStringLiteral("qrc:/piulink/key-mapping/KeyMappingEditor.qml")));
    return engine.rootObjects().isEmpty() ? 1 : app.exec();
}
