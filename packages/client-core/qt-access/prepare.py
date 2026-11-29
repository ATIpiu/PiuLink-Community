"""Add device enrollment commands and single-use launch IDs to the Unix Qt receiver."""
import argparse
import shutil
from pathlib import Path

HERE = Path(__file__).resolve().parent

def insert(path, anchor, replacement):
    data = path.read_bytes()
    eol = "\r\n" if b"\r\n" in data else "\n"
    anchor = anchor.replace("\n", eol).encode()
    replacement = replacement.replace("\n", eol).encode()
    if replacement in data:
        return
    if data.count(anchor) != 1:
        raise ValueError(f"Unrecognized Qt receiver at {path}")
    path.write_bytes(data.replace(anchor, replacement))

def prepare(root):
    app = root / "app"
    dest = app / "device-access"
    dest.mkdir(exist_ok=True)
    for name in ("access.cpp", "nss-signer.cpp", "mac-signer.mm", "PLAppleDeviceKey.m", "PLAppleDeviceKey.h"):
        shutil.copyfile(HERE / name, dest / name)
    anchor = '    QCoreApplication::setApplicationName("Moonlight");'
    insert(app / "main.cpp", anchor, anchor + """
    if (argc > 1 && QByteArray(argv[1]).startsWith("--piulink-access-")) {
        QCoreApplication app(argc, argv);
        extern int piulinkAccessCommand(const QStringList&);
        return piulinkAccessCommand(app.arguments());
    }""")
    anchor = "                                   LiGetLaunchUrlQueryParameters(),"
    insert(app / "backend/nvhttp.cpp", anchor, """                                   (qEnvironmentVariableIsEmpty("PIULINK_DISPLAY_LEASE") ? QString() :
                                    "&piulinkPrepared=" + QString::fromLatin1(QUrl::toPercentEncoding(qEnvironmentVariable("PIULINK_DISPLAY_LEASE"))))+
""" + anchor)
    anchor = 'VERSION = "$$cat(version.txt)"'
    insert(app / "app.pro", anchor, """SOURCES += device-access/access.cpp
macx {
    OBJECTIVE_SOURCES += device-access/mac-signer.mm device-access/PLAppleDeviceKey.m
    QMAKE_OBJECTIVE_CFLAGS += -fobjc-arc
    QMAKE_OBJECTIVE_CXXFLAGS += -fobjc-arc
    LIBS += -framework Security -framework Foundation
} else {
    CONFIG += link_pkgconfig
    PKGCONFIG += nss
    SOURCES += device-access/nss-signer.cpp
}
""" + anchor)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    prepare(parser.parse_args().source)

