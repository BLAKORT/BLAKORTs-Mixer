using System.Diagnostics;
using System.Net.Http;
using System.Reflection;
using System.Text.Json;

namespace AudioMixer;

// Asks GitHub for the latest release; the window shows "Update available" when it is newer than this build.
// Sends nothing about the user: a plain request with a generic app name, as GitHub's API requires.
public static class UpdateCheck
{
    const string LatestRelease = "https://api.github.com/repos/BLAKORT/BLAKORTs-Mixer/releases/latest";
    public const string ReleasesPage = "https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest";

    public static Version Current => Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0);

    // The newer version's tag (e.g. "v1.2.0"), or null if up to date, offline or GitHub did not answer.
    public static async Task<string?> NewerReleaseAsync()
    {
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
            http.DefaultRequestHeaders.UserAgent.ParseAdd("BLAKORTs-Mixer");
            using var doc = JsonDocument.Parse(await http.GetStringAsync(LatestRelease));
            var tag = doc.RootElement.GetProperty("tag_name").GetString();
            return IsNewer(tag, Current) ? tag : null;
        }
        catch (Exception ex) when (ex is HttpRequestException or TaskCanceledException or JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return null; // never bother the user about a failed check
        }
    }

    // "v1.2.0" vs the running 1.1.0.0
    public static bool IsNewer(string? tag, Version current) =>
        Version.TryParse(tag?.TrimStart('v', 'V'), out var latest) && latest > new Version(current.Major, current.Minor, Math.Max(current.Build, 0));

    public static void SelfCheck()
    {
        var v = new Version(1, 1, 0, 0);
        Debug.Assert(IsNewer("v1.2.0", v), "UpdateCheck: misses a newer minor version");
        Debug.Assert(IsNewer("v1.1.1", v), "UpdateCheck: misses a newer fix version");
        Debug.Assert(!IsNewer("v1.1.0", v), "UpdateCheck: same version reported as newer");
        Debug.Assert(!IsNewer("v1.0.0", v), "UpdateCheck: older version reported as newer");
        Debug.Assert(!IsNewer("nightly", v) && !IsNewer(null, v), "UpdateCheck: odd tag reported as newer");
    }
}
