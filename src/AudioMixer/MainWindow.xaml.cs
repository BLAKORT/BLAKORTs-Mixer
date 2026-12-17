using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media.Imaging;
using Microsoft.Win32;
using NAudio.CoreAudioApi;

namespace AudioMixer;

public partial class MainWindow : Window
{
    // Windows 11 title bar and border colours (DWM). Ignored on Windows 10, which keeps its own title bar.
    [System.Runtime.InteropServices.LibraryImport("dwmapi.dll")]
    private static partial int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);

    static void TintTitleBar(IntPtr hwnd)
    {
        static int Bgr(int rgb) => ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF); // COLORREF is 0x00BBGGRR
        foreach (var (attribute, rgb) in new[] { (35, 0x0D0A1C), (34, 0x2C2550), (36, 0xD6D0EA) }) // caption, border, text
        {
            var value = Bgr(rgb);
            DwmSetWindowAttribute(hwnd, attribute, ref value, sizeof(int));
        }
    }

    readonly Mixer? mixer;
    readonly List<IDisposable> strips = [];
    readonly FilePlayer? filePlayer;
    readonly Tray? tray;
    string? lastRecording;
    bool exiting, toldAboutTray;

    public MainWindow()
    {
        InitializeComponent();
        SourceInitialized += (_, _) => TintTitleBar(new WindowInteropHelper(this).Handle);
        try { mixer = new Mixer(); }
        catch (CableMissingException)
        {
            var open = MessageBox.Show(
                "BLAKORT's Mixer needs VB-CABLE, a free virtual audio cable. Discord uses it as your microphone.\n\n" +
                "1. Download \"VBCABLE_Driver_Pack\" from the page that opens.\n" +
                "2. Unzip it, right-click VBCABLE_Setup_x64.exe, Run as administrator, Install Driver.\n" +
                "3. Restart Windows, then start BLAKORT's Mixer again.\n\n" +
                "Open the VB-CABLE download page now?",
                "BLAKORT's Mixer: one-time setup", MessageBoxButton.YesNo, MessageBoxImage.Information);
            if (open == MessageBoxResult.Yes) Process.Start(new ProcessStartInfo(CableMissingException.DownloadPage) { UseShellExecute = true });
            Application.Current.Shutdown();
            return;
        }
        catch (Exception ex)
        {
            MessageBox.Show(ex.Message, "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Error);
            Application.Current.Shutdown();
            return;
        }

        NoiseFilter.SelfCheck();
        SoftClip.SelfCheck();
        PeakMeter.SelfCheck();
        MicFx.SelfCheck();
        Cushion.SelfCheck();
        UpdateCheck.SelfCheck();
        Channel.RefreshApps(mixer);
        strips.Add(new Channel(mixer, "Mic", isMic: true) { NoiseRemoval = true }); // defaults before any settings exist
        strips.Add(new Channel(mixer, "Discord", app: "Discord"));
        strips.Add(new Channel(mixer, "Media1", app: "chrome"));
        strips.Add(new Channel(mixer, "Media2"));
        strips.Add(new Channel(mixer, "Games"));
        strips.Add(filePlayer = new FilePlayer(mixer));
        Restore(Settings.Load()); // before ItemsSource, so the controls show the restored values
        EffectsCard.DataContext = strips[0]; // the Mic channel
        Strips.ItemsSource = strips;
        StartWithWindows.IsChecked = Settings.StartWithWindows;
        // "Mixer sound to" picker: every real output (not the cables, not the route output).
        var outputs = new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
            .Where(d => !d.FriendlyName.StartsWith("CABLE")).ToList();
        if (!outputs.Any(d => d.ID == mixer.Output.ID)) outputs.Insert(0, mixer.Output);
        OutputPicker.ItemsSource = outputs.Select(d => new KeyValuePair<string, string>(d.ID, d.FriendlyName)).ToList();
        OutputPicker.SelectedValue = mixer.Output.ID;
        OutputPicker.SelectionChanged += OutputChanged;
        // "Stream sound to": Off, or a spare output nobody listens to (never Discord's cable or where you listen).
        var streamChoices = new List<KeyValuePair<string, string>> { new("", "Off") };
        streamChoices.AddRange(new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
            .Where(d => d.ID != mixer.Cable.ID && d.ID != mixer.Output.ID && d.ID != mixer.Speakers.ID && !d.FriendlyName.StartsWith("CABLE In 16ch"))
            .Select(d => new KeyValuePair<string, string>(d.ID, d.FriendlyName)));
        StreamPicker.ItemsSource = streamChoices;
        StreamPicker.SelectedValue = mixer.Stream?.ID ?? "";
        StreamPicker.SelectionChanged += StreamOutputChanged;

        lastRecording = Mixer.LatestRecording();
        if (lastRecording != null) _ = filePlayer.OpenRecordingAsync(lastRecording);

        tray = new Tray(ShowFromTray, Exit);
        Application.Current.SessionEnding += (_, _) => Exit();
        // Also save every few seconds when something changed, so a crash or power cut keeps your settings.
        var autosave = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromSeconds(3) };
        autosave.Tick += (_, _) => Save();
        autosave.Start();
        var meters = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(40) };
        meters.Tick += (_, _) =>
        {
            if (!IsVisible) return; // hidden in the tray: nobody is looking
            foreach (var s in strips)
                if (s is Channel c) c.PollLevel(); else if (s is FilePlayer f) f.PollLevel();
        };
        meters.Start();

        // Check for a new version now and once a day (the mixer can run in the tray for weeks).
        _ = CheckForUpdateAsync();
        var updates = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromHours(24) };
        updates.Tick += (_, _) => _ = CheckForUpdateAsync();
        updates.Start();
    }

    async Task CheckForUpdateAsync()
    {
        var tag = await UpdateCheck.NewerReleaseAsync();
        if (tag == null) return;
        UpdateButton.Content = $"Update available: {tag}";
        UpdateButton.Visibility = Visibility.Visible;
    }

    void OpenReleasesPage(object sender, RoutedEventArgs e) =>
        Process.Start(new ProcessStartInfo(UpdateCheck.ReleasesPage) { UseShellExecute = true });

    public void ShowFromTray()
    {
        if (mixer == null) return; // failed to start; shutting down
        Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
    }

    // The X button hides to the tray; the mixer keeps running. "Exit" in the tray menu quits.
    protected override void OnClosing(CancelEventArgs e)
    {
        if (exiting) return;
        e.Cancel = true;
        Hide();
        if (!toldAboutTray) tray?.Tell("Still running in the tray. Right-click the icon and choose Exit to quit.");
        toldAboutTray = true;
    }

    // "Mixer sound to" changed: every player opens its device at start, so restart the mixer on the new one.
    void OutputChanged(object sender, SelectionChangedEventArgs e)
    {
        if (OutputPicker.SelectedValue is not string id || id == mixer!.Output.ID) return;
        Settings.Output = id;
        Restart();
    }

    void StreamOutputChanged(object sender, SelectionChangedEventArgs e)
    {
        if (StreamPicker.SelectedValue is not string id || id == (mixer!.Stream?.ID ?? "")) return;
        Settings.StreamOutput = id;
        Restart();
    }

    void Restart()
    {
        Save();
        ((App)Application.Current).ReleaseSingleInstance();
        Process.Start(Environment.ProcessPath!);
        Exit();
    }

    void Exit()
    {
        if (exiting) return;
        exiting = true;
        Save();
        foreach (var s in strips) s.Dispose();
        mixer?.Dispose();
        tray?.Dispose();
        Application.Current.Shutdown();
    }

    void Save()
    {
        try { Settings.SaveIfChanged(Snapshot()); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { } // never block quitting; next tick retries
    }

    Dictionary<string, StripState> Snapshot()
    {
        var states = new Dictionary<string, StripState>();
        foreach (var strip in strips)
        {
            if (strip is Channel c)
                states[c.Title] = new() { App = c.IsMic ? null : c.AppName, Device = c.IsMic ? c.MicId : null, Volume = c.Volume, Mute = c.Mute, Send = c.Send, Stream = c.Stream, StreamVolume = c.StreamVolume, NoiseRemoval = c.NoiseRemoval, NoiseStrength = c.NoiseStrength, Fx = c.Fx };
            else if (strip is FilePlayer f)
                states[f.Title] = new() { Volume = f.Volume, Mute = f.Mute, Send = f.Send, Stream = f.Stream, StreamVolume = f.StreamVolume };
        }
        return states;
    }

    // Strips renamed on 2026-12-16: settings saved under the old names still load.
    static readonly Dictionary<string, string> OldTitles = new() { ["Media1"] = "Chrome", ["Media2"] = "Media", ["Games"] = "Game" };

    void Restore(Dictionary<string, StripState> states)
    {
        foreach (var strip in strips)
        {
            if (strip is Channel c && (states.TryGetValue(c.Title, out var s) || states.TryGetValue(OldTitles.GetValueOrDefault(c.Title, ""), out s)))
            {
                if (!c.IsMic && s.App != null)
                {
                    if (!Channel.Apps.Contains(s.App)) Channel.Apps.Add(s.App);
                    c.AppName = s.App;
                }
                if (c.IsMic) c.MicId = s.Device;
                c.Volume = s.Volume;
                c.Mute = s.Mute;
                c.NoiseRemoval = s.NoiseRemoval;
                c.NoiseStrength = s.NoiseStrength;
                c.Fx.CopyFrom(s.Fx);
                // shortcut: an app that is not running yet comes back unticked; tick it again once the app is open.
                c.Send = s.Send && c.CanSend && (c.IsMic || c.IsAppRunning);
                c.StreamVolume = s.StreamVolume;
                c.Stream = s.Stream && c.CanStream && (c.IsMic || c.IsAppRunning);
            }
            else if (strip is FilePlayer f && states.TryGetValue(f.Title, out var fs))
            {
                f.Volume = fs.Volume;
                f.Mute = fs.Mute;
                f.Send = fs.Send;
                f.StreamVolume = fs.StreamVolume;
                f.Stream = fs.Stream && f.CanStream;
            }
        }
    }

    void ResetSlider(object sender, MouseButtonEventArgs e)
    {
        var slider = (Slider)sender;
        slider.Value = slider.Tag is string d ? double.Parse(d, System.Globalization.CultureInfo.InvariantCulture) : 1; // Tag = own default, else 100%
        e.Handled = true;
    }

    // Tone/echo pad in Mic effects: the dot's x is ToneX (-1..1), its height is Echo (0..1).
    static System.Windows.Shapes.Ellipse PadDot(Canvas pad) => pad.Children.OfType<System.Windows.Shapes.Ellipse>().First();

    static void PlacePadDot(Canvas pad)
    {
        var fx = ((Channel)pad.DataContext).Fx;
        var dot = PadDot(pad);
        Canvas.SetLeft(dot, (fx.ToneX + 1) / 2 * (pad.Width - dot.Width));
        Canvas.SetTop(dot, (1 - fx.Echo) * (pad.Height - dot.Height));
    }

    void PadLoaded(object sender, RoutedEventArgs e) => PlacePadDot((Canvas)sender);

    void PadDown(object sender, MouseButtonEventArgs e)
    {
        var pad = (Canvas)sender;
        if (e.ClickCount == 2)
        {
            var fx = ((Channel)pad.DataContext).Fx;
            fx.ToneX = 0;
            fx.Echo = 0;
            PlacePadDot(pad);
            return;
        }
        pad.CaptureMouse();
        PadMove(sender, e);
    }

    void PadMove(object sender, MouseEventArgs e)
    {
        var pad = (Canvas)sender;
        if (!pad.IsMouseCaptured) return;
        var dot = PadDot(pad);
        var pos = e.GetPosition(pad);
        var fx = ((Channel)pad.DataContext).Fx;
        fx.ToneX = (float)Math.Clamp((pos.X - dot.Width / 2) / (pad.Width - dot.Width) * 2 - 1, -1, 1);
        fx.Echo = (float)Math.Clamp(1 - (pos.Y - dot.Height / 2) / (pad.Height - dot.Height), 0, 1);
        PlacePadDot(pad);
    }

    void PadUp(object sender, MouseButtonEventArgs e) => ((Canvas)sender).ReleaseMouseCapture();

    void StartWithWindowsChanged(object sender, RoutedEventArgs e)
    {
        try { Settings.StartWithWindows = StartWithWindows.IsChecked == true; }
        catch (Exception ex)
        {
            MessageBox.Show($"Could not change Windows startup.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }

    void RefreshApps(object sender, EventArgs e) => Channel.RefreshApps(mixer!);
    void RefreshMics(object sender, EventArgs e) => ((Channel)strips[0]).RefreshMics();

    async void StartRecording(object sender, RoutedEventArgs e)
    {
        try
        {
            await mixer!.StartRecordingAsync();
            ((ToggleButton)sender).Content = "\u25A0 Stop recording";
        }
        catch (Exception ex)
        {
            mixer!.StopRecording();
            ((ToggleButton)sender).IsChecked = false;
            MessageBox.Show($"Could not start recording.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }

    async void StopRecording(object sender, RoutedEventArgs e)
    {
        ((ToggleButton)sender).Content = "\u25CF Record";
        var folder = mixer!.StopRecording();
        if (folder == null) return;
        lastRecording = folder;
        await filePlayer!.OpenRecordingAsync(folder); // ready to play on the File strip
    }

    void OpenRecordings(object sender, RoutedEventArgs e)
    {
        var folder = lastRecording ?? Mixer.RecordingsRoot;
        Directory.CreateDirectory(folder);
        Process.Start("explorer.exe", folder);
    }

    void OpenFile(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Filter = "Audio files|*.wav;*.mp3;*.m4a;*.aac;*.wma;*.flac|All files|*.*" };
        if (dialog.ShowDialog(this) == true)
            ((FilePlayer)((FrameworkElement)sender).DataContext).Open(dialog.FileName);
    }
}
