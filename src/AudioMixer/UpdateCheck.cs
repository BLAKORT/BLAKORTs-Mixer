using System.Diagnostics;
using System.Net.Http;
using System.Reflection;
using System.Text.Json;

namespace AudioMixer;

// The zip of a release on GitHub, with the size and SHA-256 GitHub reports for it. ZipUrl null = no usable zip: update by hand.
public sealed record Release(string Tag, string Notes, string? ZipUrl, long Size, string Sha256);

// Asks GitHub for the latest release; the window shows "Update available" when it is newer than this build.
// Sends nothing about the user: a plain request with a generic app name, as GitHub's API requires.
public static class UpdateCheck
{
    const string LatestRelease = "https://api.github.com/repos/BLAKORT/BLAKORTs-Mixer/releases/latest";
    public const string ReleasesPage = "https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest";

    public static Version Current => Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0);

    const string ZipName = "BLAKORTs-Mixer-win-x64.zip";
    const string Downloads = "https://github.com/BLAKORT/BLAKORTs-Mixer/releases/download/";

    // The newer release, or null if up to date, offline or GitHub did not answer.
    public static async Task<Release?> NewerReleaseAsync()
    {
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
            http.DefaultRequestHeaders.UserAgent.ParseAdd("BLAKORTs-Mixer");
            using var doc = JsonDocument.Parse(await http.GetStringAsync(LatestRelease));
            var release = Parse(doc.RootElement);
            return IsNewer(release.Tag, Current) ? release : null;
        }
        catch (Exception ex) when (ex is HttpRequestException or TaskCanceledException or JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return null; // never bother the user about a failed check
        }
    }

    static Release Parse(JsonElement json)
    {
        var tag = json.GetProperty("tag_name").GetString() ?? "";
        var notes = json.TryGetProperty("body", out var body) ? body.GetString() ?? "" : "";
        foreach (var a in json.GetProperty("assets").EnumerateArray())
        {
            var url = a.GetProperty("browser_download_url").GetString() ?? "";
            var digest = a.TryGetProperty("digest", out var d) ? d.GetString() ?? "" : "";
            // Only our own zip, and only with a checksum to verify it by.
            if (a.GetProperty("name").GetString() == ZipName && url.StartsWith(Downloads) && digest.StartsWith("sha256:"))
                return new Release(tag, notes, url, a.GetProperty("size").GetInt64(), digest["sha256:".Length..]);
        }
        return new Release(tag, notes, null, 0, "");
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
        static Release From(string url, string digest) => Parse(JsonDocument.Parse(
            $$"""{"tag_name":"v2.0.0","body":"x","assets":[{"name":"{{ZipName}}","size":5,"browser_download_url":"{{url}}","digest":"{{digest}}"}]}""").RootElement);
        Debug.Assert(From(Downloads + "v2.0.0/" + ZipName, "sha256:ab") is { ZipUrl: not null, Size: 5, Sha256: "ab" }, "UpdateCheck: our zip not found");
        Debug.Assert(From("https://example.com/x.zip", "sha256:ab").ZipUrl == null, "UpdateCheck: accepts a zip from elsewhere");
        Debug.Assert(From(Downloads + "v2.0.0/" + ZipName, "").ZipUrl == null, "UpdateCheck: accepts a zip without checksum");
        Debug.Assert(!IsNewer("nightly", v) && !IsNewer(null, v), "UpdateCheck: odd tag reported as newer");
    }
}
