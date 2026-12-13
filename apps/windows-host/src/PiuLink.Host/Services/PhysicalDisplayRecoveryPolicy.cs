namespace PiuLink.Host.Services;

internal enum PhysicalDisplayAction { Wait, Capture, Restore }

/// <summary>Freeze the complete idle topology during streaming, including exclusive physical targets.</summary>
internal sealed class PhysicalDisplayRecoveryPolicy
{
    private string? _baseline, _candidate;
    private long _candidateSince, _quietSince, _lastAttempt;
    private bool _pending, _quiet, _owned;
    private long _preparingUntil;
    public void BeginPreparation(long expiresAt) { _owned = true; _preparingUntil = expiresAt; _quiet = false; }
    // Aborted is recorded only after the paired owner releases this specific request.
    public static bool CanRestoreReleasedSession(string phase, bool? active, bool retained) =>
        phase == "Aborted" && active == false && !retained;

    // A sole physical output stays attached. An exclusive virtual or multi-output
    // session can leave a monitor black even when CCD reports the original layout.
    public static bool RequiresDesktopRedrive(bool exclusive, bool? targetIsVirtual, int activePathCount) =>
        exclusive && (targetIsVirtual != false || activePathCount != 1);

    public static int GuardianPollMilliseconds(bool? active, string? phase, TimeSpan sinceRelease) =>
        active == true && phase == "Aborted" && sinceRelease >= TimeSpan.Zero &&
        sinceRelease < TimeSpan.FromSeconds(2) ? 150 : 2000;

    public static bool ShouldRestore(bool? active, bool engineAlive, bool hasJournal, bool preparing, bool expired,
        bool wasStreaming = false, TimeSpan? disconnectedFor = null) =>
        hasJournal && active != true && (!engineAlive ||
            (active == false && (!preparing || expired) &&
             (!wasStreaming || disconnectedFor >= TimeSpan.FromSeconds(5))));

    public void CaptureBaseline(string layout)
    {
        if (string.IsNullOrWhiteSpace(layout) || _pending) return;
        _baseline = layout;
        _candidate = layout;
    }

    public PhysicalDisplayAction Observe(bool streaming, bool physicalOnly, string layout, long now)
    {
        if (_owned && !streaming && now < _preparingUntil) return PhysicalDisplayAction.Wait;
        if (_owned && (streaming || !physicalOnly))
        {
            if (_baseline != null) _pending = true;
            _candidate = null;
            if (streaming) { _quiet = false; return PhysicalDisplayAction.Wait; }
        }
        if (_pending)
        {
            if (!_quiet) { _quiet = true; _quietSince = now; _lastAttempt = now; }
            if (physicalOnly && layout == _baseline)
            {
                _pending = false; _quiet = false;
                return PhysicalDisplayAction.Wait;
            }
            // Leave time for Sunshine's own reversion and for monitors to wake up.
            if (now - _lastAttempt < 5000) return PhysicalDisplayAction.Wait;
            _lastAttempt = now;
            return PhysicalDisplayAction.Restore;

        }
        if (!physicalOnly) return PhysicalDisplayAction.Wait;
        if (_candidate != layout) { _candidate = layout; _candidateSince = now; }
        if (now - _candidateSince < 3000) return PhysicalDisplayAction.Wait;
        _baseline = layout;
        return PhysicalDisplayAction.Capture;
    }
}

internal enum SpeakerEndpointState
{
    Active,
    Absent,
    TransientError
}

internal static class SpeakerRestorePolicy
{
    internal static readonly TimeSpan DefaultWaitBudget = TimeSpan.FromSeconds(3);
    internal static readonly TimeSpan DefaultPollInterval = TimeSpan.FromMilliseconds(250);

    internal static bool IsVirtualSpeakerName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        return name.Contains("Steam Streaming Speakers", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("SteamStreamingSpeakers", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("PiuLink", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("VB-Audio", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("Virtual", StringComparison.OrdinalIgnoreCase);
    }

    internal static bool RestoreVirtualSpeakerFallbacks<TRole>(
        IReadOnlyList<TRole> roles,
        Func<TRole, (string? Id, string? Name)> getCurrentDefault,
        Func<string?> findFirstActivePhysicalId,
        Func<string, TRole, bool> setDefaultEndpoint)
        where TRole : notnull
    {
        string? cachedFallback = null;
        var fallbackResolved = false;
        var allOk = true;
        foreach (var role in roles)
        {
            var (currentId, currentName) = getCurrentDefault(role);
            if (!IsVirtualSpeakerName(currentName)) continue;
            if (!fallbackResolved)
            {
                cachedFallback = findFirstActivePhysicalId();
                fallbackResolved = true;
            }
            if (string.IsNullOrWhiteSpace(cachedFallback) ||
                string.Equals(cachedFallback, currentId, StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }
            if (!setDefaultEndpoint(cachedFallback, role))
                allOk = false;
        }
        return allOk;
    }

    internal static string? ResolveMicrophoneRestoreEndpoint(
        string virtualEndpoint,
        string? originalId,
        bool originalActive,
        string? firstActivePhysicalId)
    {
        if (!string.IsNullOrWhiteSpace(originalId) &&
            !string.Equals(originalId, virtualEndpoint, StringComparison.OrdinalIgnoreCase) &&
            originalActive)
        {
            return originalId;
        }

        if (!string.IsNullOrWhiteSpace(firstActivePhysicalId) &&
            !string.Equals(firstActivePhysicalId, virtualEndpoint, StringComparison.OrdinalIgnoreCase))
        {
            return firstActivePhysicalId;
        }

        return null;
    }

    /// <summary>
    /// Restores pre-stream default playback endpoints after physical displays are re-enabled.
    /// Waits up to <paramref name="waitBudget"/> for HDMI/DP audio endpoints to re-enumerate
    /// from Unplugged/NotPresent to Active. Returns false only when an active or transiently
    /// failing endpoint still could not be restored (so the recovery journal retries); permanently
    /// absent endpoints after the retry budget do not block journal cleanup.
    /// </summary>
    internal static bool RestoreRoles<TRole>(
        IReadOnlyDictionary<TRole, string> original,
        Func<TRole, string?> getCurrentDefault,
        Func<string, SpeakerEndpointState> getEndpointState,
        Func<string, TRole, bool> setDefaultEndpoint,
        TimeSpan? waitBudget = null,
        TimeSpan? pollInterval = null,
        Action<TimeSpan>? sleep = null)
        where TRole : notnull
    {
        if (original.Count == 0) return true;
        var budget = waitBudget ?? DefaultWaitBudget;
        var interval = pollInterval ?? DefaultPollInterval;
        if (interval <= TimeSpan.Zero) interval = TimeSpan.FromMilliseconds(1);
        var doSleep = sleep ?? Thread.Sleep;

        var remaining = new Dictionary<TRole, string>(original);
        var retryableFailed = new HashSet<TRole>();
        var elapsed = TimeSpan.Zero;

        while (remaining.Count > 0)
        {
            var resolved = new List<TRole>();
            foreach (var (role, oldId) in remaining)
            {
                var currentId = getCurrentDefault(role);
                if (string.Equals(currentId, oldId, StringComparison.OrdinalIgnoreCase))
                {
                    resolved.Add(role);
                    retryableFailed.Remove(role);
                    continue;
                }

                var state = getEndpointState(oldId);
                if (state == SpeakerEndpointState.Active)
                {
                    if (setDefaultEndpoint(oldId, role))
                    {
                        resolved.Add(role);
                        retryableFailed.Remove(role);
                    }
                    else
                    {
                        retryableFailed.Add(role);
                    }
                }
                else if (state == SpeakerEndpointState.TransientError)
                {
                    retryableFailed.Add(role);
                }
                // SpeakerEndpointState.Absent: wait for HDMI/DP audio endpoint re-enumeration
                // until the wait budget expires, then treat as permanently absent.
            }

            foreach (var role in resolved) remaining.Remove(role);
            if (remaining.Count == 0 || elapsed >= budget) break;

            var step = budget - elapsed < interval ? budget - elapsed : interval;
            doSleep(step);
            elapsed += step;
        }

        return retryableFailed.Count == 0;
    }
}
