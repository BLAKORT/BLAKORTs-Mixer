using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using NAudio.CoreAudioApi;
using NAudio.CoreAudioApi.Interfaces;

namespace AudioMixer;

// More > Setup check: is everything ready for friends to hear you? Each line says what is wrong and how to fix it.
public static class SetupCheck
{
    enum State { Good, Bad, Note }

    const string DiscordSteps = "In Discord: User Settings > Voice & Video > Input Device = CABLE Output, Noise Suppression = None.";

    public static void Show(Window owner, Mixer mixer, Channel mic)
    {
        var rows = new StackPanel { Width = 480 };
        var again = new Button { Content = "Check again", Padding = new Thickness(18, 5, 18, 5) };
        var close = new Button { Content = "Close", IsCancel = true, Padding = new Thickness(18, 5, 18, 5), Margin = new Thickness(8, 0, 0, 0) };
        var dialog = Dialogs.Create(owner, "Setup check", new StackPanel
        {
            Margin = new Thickness(24),
            Children = { rows, new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Margin = new Thickness(0, 8, 0, 0), Children = { again, close } } },
        });

        async void Run()
        {
            again.IsEnabled = false;
            rows.Children.Clear();
            Add(rows, mixer.CableExclusive ? State.Good : State.Note, "VB-CABLE is installed",
                mixer.CableExclusive ? null : "Friends may hear you twice when you share your whole screen. Click the warning in the top bar for the fix.");
            Add(rows, mixer.Speakers.FriendlyName.StartsWith("CABLE") ? State.Bad : State.Good, $"Windows plays to {mixer.Speakers.FriendlyName}",
                mixer.Speakers.FriendlyName.StartsWith("CABLE") ? "You hear nothing this way. In Windows Settings > System > Sound, pick your headset or speakers as the output." : null);

            using var devices = new MMDeviceEnumerator();
            var device = devices.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active).FirstOrDefault(d => d.ID == mic.MicId);
            var wait = new TextBlock { Text = "Say something\u2026 listening to your mic for 3 seconds", FontWeight = FontWeights.Bold, Margin = new Thickness(26, 0, 0, 14) };
            rows.Children.Add(wait);
            float peak = 0;
            for (var i = 0; i < 60 && device != null && dialog.IsVisible; i++)
            {
                await Task.Delay(50);
                try { peak = Math.Max(peak, device.AudioMeterInformation.MasterPeakValue); }
                catch (System.Runtime.InteropServices.COMException) { device = null; } // unplugged while checking
            }
            if (!dialog.IsVisible) return;
            rows.Children.Remove(wait);
            if (device == null) Add(rows, State.Bad, "No microphone", "Plug one in, or pick another on the Mic strip.");
            else if (device.FriendlyName.StartsWith("CABLE")) Add(rows, State.Bad, "No real microphone found", "Only CABLE Output is there, which would echo. Plug in a microphone and pick it on the Mic strip.");
            else if (peak < 0.01f) Add(rows, State.Bad, $"No sound from {device.FriendlyName}", "Check the mute switch on the mic, or pick another on the Mic strip. Also Windows Settings > Privacy & security > Microphone must be on.");
            else Add(rows, State.Good, $"Your mic works: {device.FriendlyName}");
            if (mic.Mute) Add(rows, State.Bad, "Mute is on", "Friends do not hear you. Turn off Mute on the Mic strip.");
            if (mic.Listen) Add(rows, State.Bad, "Listen is on", "Friends do not hear you while you listen to yourself. Turn off Listen on the Mic strip.");

            var (state, title, help) = Discord(DiscordInputs(devices));
            Add(rows, state, title, help);
            again.IsEnabled = true;
        }

        again.Click += (_, _) => Run();
        dialog.Loaded += (_, _) => Run();
        dialog.ShowDialog();
    }

    // Names of the inputs Discord is recording from right now. Null = Discord is not running.
    static List<string>? DiscordInputs(MMDeviceEnumerator devices)
    {
        if (Process.GetProcessesByName("Discord").Length == 0) return null;
        var found = new List<string>();
        foreach (var d in devices.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active))
        {
            var sessions = d.AudioSessionManager.Sessions;
            for (var i = 0; i < sessions.Count; i++)
                if (sessions[i].State == AudioSessionState.AudioSessionStateActive && Channel.ProcessName(sessions[i].GetProcessID) == "Discord") found.Add(d.FriendlyName);
        }
        return found;
    }

    static (State, string, string?) Discord(List<string>? inputs) => inputs switch
    {
        null => (State.Note, "Discord is not running", DiscordSteps),
        [] => (State.Note, "Join a voice channel to check Discord's microphone", DiscordSteps),
        _ when inputs.Any(n => n.StartsWith("CABLE Output")) => (State.Good, "Discord listens to CABLE Output", "Also set Discord's Noise Suppression to None, or it cuts music and sounds."),
        _ => (State.Bad, $"Discord listens to {inputs[0]}", $"It skips the mixer. {DiscordSteps}"),
    };

    static void Add(Panel rows, State state, string title, string? help = null)
    {
        var (mark, color) = state switch { State.Good => ("\u2713", "#5FBF8F"), State.Bad => ("\u2717", "#E0607A"), _ => ("i", "#8C9BE0") };
        var text = new StackPanel { Children = { new TextBlock { Text = title, FontWeight = FontWeights.Bold, TextWrapping = TextWrapping.Wrap } } };
        if (help != null) text.Children.Add(new TextBlock { Text = help, TextWrapping = TextWrapping.Wrap, Opacity = 0.8, Margin = new Thickness(0, 2, 0, 0) });
        var row = new DockPanel { Margin = new Thickness(0, 0, 0, 14) };
        row.Children.Add(new TextBlock { Text = mark, Width = 26, FontSize = 15, FontWeight = FontWeights.Bold, Foreground = (Brush)new BrushConverter().ConvertFromString(color)! });
        row.Children.Add(text);
        rows.Children.Add(row);
    }

    public static void SelfCheck()
    {
        Debug.Assert(Discord(null).Item1 == State.Note && Discord([]).Item1 == State.Note, "SetupCheck: no call must not be an error");
        Debug.Assert(Discord(["CABLE Output (VB-Audio Virtual Cable)"]).Item1 == State.Good, "SetupCheck: right input reported as wrong");
        Debug.Assert(Discord(["Microphone (Headset)"]).Item1 == State.Bad, "SetupCheck: wrong input not reported");
    }
}
