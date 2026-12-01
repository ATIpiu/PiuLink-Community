#include "nvaddress.h"
#include <QReadWriteLock>
#include <QVector>
#include <cstdio>
#ifdef RUST_CANDIDATE
#include "piulink_client_host.h"
#endif

// Both builds execute extracted production methods against the same Qt value types.
struct NvComputer {
    mutable QReadWriteLock lock;
    QString uuid, name;
    NvAddress activeAddress, localAddress, remoteAddress, ipv6Address, manualAddress;
    QVector<NvAddress> uniqueAddresses() const;
};

struct ComputerSeeker {
    QString m_ComputerName;
#ifdef RUST_CANDIDATE
    quint8 matchComputer(NvComputer*) const;
#else
    bool matchComputer(NvComputer*) const;
#endif
};

#include "methods.inc"

int main(int argc, char** argv) {
    if (argc != 3) return 2;
    NvComputer pc;
    pc.uuid = "AAAA-BBBB";
    pc.name = QString::fromUtf8(u8"台式机-Ä");
    const NvAddress lan(QStringLiteral("LocalHost"), 47989);
    const NvAddress otherPort(QStringLiteral("LocalHost"), 53419);
    const NvAddress scoped(QStringLiteral("fe80::1%7"), 47989);
    const NvAddress otherScope(QStringLiteral("fe80::1%8"), 47989);
    const NvAddress mapped(QStringLiteral("::ffff:192.0.2.7"), 47989);
    int fixture = QString::fromLatin1(argv[1]).toInt();
    switch (fixture) {
    case 0:
        pc.activeAddress=lan; pc.localAddress=lan; pc.remoteAddress=otherPort;
        pc.ipv6Address=scoped; pc.manualAddress=otherScope;
        break;
    case 1:
        pc.localAddress=scoped; pc.remoteAddress=scoped; pc.ipv6Address=mapped;
        pc.manualAddress=lan;
        break;
    case 2:
        pc.manualAddress=otherPort;
        break;
    case 3:
        pc.activeAddress=NvAddress(QStringLiteral("localhost"),47989);
        pc.localAddress=lan; pc.remoteAddress=otherScope; pc.manualAddress=mapped;
        break;
    default: return 2;
    }
    const auto query = QString::fromUtf8(QByteArray::fromHex(argv[2]));
    const auto addresses = pc.uniqueAddresses();
    for (const auto& address : addresses) std::printf("%s\n", address.toString().toUtf8().constData());
    std::printf("selected=%d\n", ComputerSeeker{query}.matchComputer(&pc) != 0);
    return 0;
}
