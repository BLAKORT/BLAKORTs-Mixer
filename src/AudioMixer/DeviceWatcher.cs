using NAudio.CoreAudioApi;
using System.Windows.Threading;

namespace AudioMixer;

// Restarts the mixer when a device it uses goes away or comes back (headset unplugged, default output changed,
// PC woke from sleep). Every player opens its device once at start, so rebuilding the audio is the clean way back.
// Windows sends several events per change: wait until it is quiet for 1 s, then rebuild once.
public sealed class DeviceWatcher : IDisposable
{
    readonly MMDeviceEnumerator enumerator = new();
    readonly MMDeviceNotificationClient client;
    readonly DispatcherTimer quiet;
    string reason = "";

    // matters(deviceId): is this a device the mixer uses, or one it would use if it came back?
    // speakersId: the default output at start; a different default means app audio moved.
    public DeviceWatcher(Func<string, bool> matters, string speakersId, Action<string> restart)
    {
        quiet = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        quiet.Tick += (_, _) => { quiet.Stop(); restart(reason); };
        client = enumerator.CreateNotificationClient(false);
        client.DefaultDeviceChanged += (_, e) =>
        {
            if (e.Flow == DataFlow.Render && e.Role == Role.Multimedia && e.DeviceId != speakersId) Changed("default output changed");
        };
        client.DeviceStateChanged += (_, e) => { if (matters(e.DeviceId)) Changed($"device {e.NewState}: {e.DeviceId}"); };
        client.DeviceRemoved += (_, e) => { if (matters(e.DeviceId)) Changed($"device removed: {e.DeviceId}"); };
    }

    // Raised on a Windows audio thread: hand over to the window's thread.
    public void Changed(string why) => quiet.Dispatcher.BeginInvoke(() => { reason = why; quiet.Stop(); quiet.Start(); });

    public void Dispose()
    {
        quiet.Stop();
        client.Dispose();
        enumerator.Dispose();
    }
}
