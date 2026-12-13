using System.Net;

namespace PiuLink.Host.Linux;

/// <summary>Caps how many concurrent connections a single peer address may hold.</summary>
internal sealed class PeerConnectionLimiter(int perPeer)
{
    private readonly Dictionary<IPAddress, int> _active = new();

    internal static IPAddress Normalize(IPAddress address) =>
        address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;

    internal bool TryAcquire(IPAddress address)
    {
        address = Normalize(address);
        lock (_active)
        {
            _active.TryGetValue(address, out var count);
            if (count >= perPeer) return false;
            _active[address] = count + 1;
            return true;
        }
    }

    internal void Release(IPAddress address)
    {
        address = Normalize(address);
        lock (_active)
        {
            if (!_active.TryGetValue(address, out var count)) return;
            if (count <= 1) _active.Remove(address);
            else _active[address] = count - 1;
        }
    }

    internal int ActiveFor(IPAddress address)
    {
        address = Normalize(address);
        lock (_active) return _active.TryGetValue(address, out var count) ? count : 0;
    }
}
