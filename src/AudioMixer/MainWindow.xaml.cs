using System.Collections.ObjectModel;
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

    internal static void TintTitleBar(IntPtr hwnd)
    {
        static int Bgr(int rgb) => ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF); // COLORREF is 0x00BBGGRR
        foreach (var (attribute, rgb) in new[] { (35, 0x0D0A1C), (34, 0x2C2550), (36, 0xD6D0EA) }) // caption, border, text
        {
            var value = Bgr(rgb);
            DwmSetWindowAttribute(hwnd, attribute, ref value, sizeof(int));
        }
    }

    Mixer? mixer;   // rebuilt when devices change (Reconnect)
    readonly ObservableCollection<IStrip> strips = []; // Mic, app strips, File
    readonly UiSettings ui = Settings.LoadUi();
    DeviceWatcher? watcher;
    Channel Mic => (Channel)strips[0];
    static readonly string[] DefaultStrips = ["Discord", "Media1", "Media2", "Games"];
    FilePlayer? filePlayer;
    public Soundboard? Soundboard { get; private set; }
    bool reconnecting, filling;
    readonly Tray? tray;
    string? lastRecording;
    bool exiting, toldAboutTray;
    long lastVoice = long.MinValue / 2;
    int ticks;
    readonly VoiceDetector voices = new(); // Discord's sound, for auto-duck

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
            Log.Error("Could not start", ex);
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
        Hotkey.SelfCheck();
        Mixer.SelfCheck();
        SetupCheck.SelfCheck();
        Updater.SelfCheck();
        CustomLayout.SelfCheck();
        lastRecording = Mixer.LatestRecording();
        var saved = Settings.Load();
        Channel.RefreshApps(mixer);
        strips.Add(new Channel(mixer, "Mic", isMic: true) { NoiseRemoval = true }); // defaults before any settings exist
        foreach (var title in ui.Strips ?? [.. DefaultStrips])
            strips.Add(new Channel(mixer, title, app: ui.Strips == null ? title switch { "Discord" => "Discord", "Media1" => "chrome", _ => null } : null));
        strips.Add(filePlayer = new FilePlayer(mixer));
        Soundboard = new Soundboard(mixer, ui.Sounds, ui.SoundVolume, message => tray?.Tell(message)) { Folded = ui.SoundboardFolded };
        Soundboard.PropertyChanged += (_, e) => { if (e.PropertyName == null) FitSoon(); }; // folded or unfolded
        filePlayer.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(FilePlayer.IsRecording)) RecordingChanged(); };
        Restore(saved); // before ItemsSource, so the controls show the restored values
        EffectsCard.DataContext = strips[0]; // the Mic channel
        foreach (var s in strips) s.Hidden = ui.Hidden.Contains(s.Title);
        if (ui.Hidden.Contains(EffectsTitle)) EffectsCard.Visibility = Visibility.Collapsed;
        ShowHiddenCount();
        if (lastRecording != null) _ = filePlayer.OpenRecordingAsync(lastRecording);
        StartDevices();
        Strips.ItemsSource = strips;
        StartWithWindows.IsChecked = Settings.StartWithWindows;
        OutputPicker.SelectionChanged += OutputChanged;
        StreamPicker.SelectionChanged += StreamOutputChanged;

        tray = new Tray(ShowFromTray, Exit);
        ShowMuted();
        Mic.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(Channel.Mute)) ShowMuted(); };
        SyncPresets();

        // Scale: drag the window edge and everything zooms; snaps to the right shape when you let go.
        SourceInitialized += (_, _) =>
        {
            var hwnd = new WindowInteropHelper(this).Handle;
            HwndSource.FromHwnd(hwnd).AddHook((IntPtr _, int msg, IntPtr _, IntPtr _, ref bool _) =>
            {
                if (msg == 0x0232) Dispatcher.BeginInvoke(() => FitWindow(CurrentScale())); // WM_EXITSIZEMOVE: resize finished
                return IntPtr.Zero;
            });
            Hotkey.Attach(this, HotkeyPressed);
            ApplyHotkeys(quiet: true);
        };
        ContentRendered += (_, _) => FitWindow(ui.Scale);
        strips.CollectionChanged += (_, _) => FitSoon();

        Application.Current.SessionEnding += (_, _) => Exit();
        // Also save every few seconds when something changed, so a crash or power cut keeps your settings.
        var autosave = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromSeconds(3) };
        autosave.Tick += (_, _) => Save();
        autosave.Start();
        var meters = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(40) };
        meters.Tick += (_, _) =>
        {
            if (reconnecting || exiting) return;
            if (ticks++ % 50 == 0) // every 2 s
            {
                voices.Check(AppStrips.Any(c => c.Duck));
                mixer!.RefreshOutputs();
                var sessions = Channel.SessionsOf(mixer);
                foreach (var c in AppStrips) c.FollowApp(sessions);
                SyncPresets();
            }
            var now = Environment.TickCount64;
            if (voices.TakePeak() > 0.02f) lastVoice = now; // about -34 dB: a voice, not silence
            var talking = now - lastVoice < 800; // hold: no pumping between words
            foreach (var c in AppStrips) c.UpdateDuck(talking);
            if (!IsVisible) return; // hidden in the tray: nobody is looking at the meters
            foreach (var s in strips)
                if (s is Channel c) c.PollLevel(); else if (s is FilePlayer f) f.PollLevel();
        };
        meters.Start();

        // Check for a new version now and once a day (the mixer can run in the tray for weeks).
        _ = CheckForUpdateAsync();
        var updates = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromHours(24) };
        updates.Tick += (_, _) => _ = CheckForUpdateAsync();
        updates.Start();
        new WindowInteropHelper(this).EnsureHandle(); // started hidden (--tray): the hotkey still needs a window handle
        ui.Layouts ??= [CustomLayout.Starter("TinyMixer", strips.Select(s => s.Title))];
        UseLayout(ui.Layouts.FirstOrDefault(l => l.Name == ui.Layout));
    }

    async Task CheckForUpdateAsync()
    {
        if (updating || await UpdateCheck.NewerReleaseAsync() is not Release release || updating) return;
        newer = release;
        UpdateButton.Content = $"Update available: {release.Tag}";
        UpdateButton.Visibility = Visibility.Visible;
        LayoutButton.Content = "\u25CF Layout \u25BE"; // own layouts: the update waits in this menu
        LayoutButton.ToolTip = $"Update available: {release.Tag}";
    }

    void ExplainExclusive(object sender, RoutedEventArgs e) => MessageBox.Show(
        "Windows did not let the mixer take CABLE Input for itself, so friends may hear your voice twice when you share your whole screen in Discord.\n\n" +
        "To fix it:\n" +
        "1. Press Win + R, type mmsys.cpl, press Enter.\n" +
        "2. Playback tab: double-click CABLE Input.\n" +
        "3. Advanced tab: tick \"Allow applications to take exclusive control of this device\", then OK.\n" +
        "4. Close the mixer from the tray (Exit) and start it again.\n\n" +
        "Sharing a single window instead of the whole screen also avoids it.",
        "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Information);

    static void OpenReleasesPage() => Process.Start(new ProcessStartInfo(UpdateCheck.ReleasesPage) { UseShellExecute = true });

    Release? newer;
    bool updating;

    async void Update(object sender, RoutedEventArgs e)
    {
        if (updating || newer is not Release release) return;
        if (release.ZipUrl == null || !Updater.CanWriteAppFolder())
        {
            MessageBox.Show(this, "The mixer cannot replace its own files here, so please update by hand:\n\n" +
                "1. Download the zip from the page that opens.\n2. Close the mixer from the tray (Exit).\n3. Unzip over the old folder. Your settings stay.",
                "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Information);
            OpenReleasesPage();
            return;
        }
        if (!Dialogs.Confirm(this, "Update", $"Update to {release.Tag}? The mixer restarts, so friends cannot hear you for a few seconds.",
                release.Notes.Replace("**", "").Replace("`", "").Replace("### ", "").Replace("## ", ""), "Update now")) return;
        updating = true;
        try
        {
            var folder = await Updater.DownloadAsync(release, new Progress<int>(p => { if (updating) UpdateButton.Content = $"Downloading {p}%"; }));
            UpdateButton.Content = "Restarting\u2026";
            if (!await Updater.HandOverAsync(folder)) throw new InvalidOperationException("The new version did not start on this PC.");
            Log.Info($"Updating to {release.Tag}");
            Exit();
        }
        catch (Exception ex)
        {
            updating = false;
            UpdateButton.Content = $"Update available: {release.Tag}";
            Log.Error("Update failed", ex);
            MessageBox.Show(this, $"The update did not work. Nothing was changed.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }

    public void ShowFromTray()
    {
        if (mixer == null && !reconnecting) return; // failed to start; shutting down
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
        if (filling || mixer == null || OutputPicker.SelectedValue is not string id || id == mixer.Output.ID) return;
        Settings.Output = id;
        Reconnect("Mixer sound to changed");
    }

    const string StreamChanged = "Stream sound to changed";

    void StreamOutputChanged(object sender, SelectionChangedEventArgs e)
    {
        if (filling || mixer == null || StreamPicker.SelectedValue is not string id || id == (mixer.Stream?.ID ?? "")) return;
        Settings.StreamOutput = id;
        Mixer.AllowStream();
        Reconnect(StreamChanged);
    }

    // Pickers and device watcher for the current mixer. At start, and after every Reconnect.
    void StartDevices()
    {
        var m = mixer!;
        filling = true; // setting the lists must not count as the user picking
        // "Mixer sound to" picker: every real output (not the cables).
        var outputs = new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
            .Where(d => !d.FriendlyName.StartsWith("CABLE")).ToList();
        if (!outputs.Any(d => d.ID == m.Output.ID)) outputs.Insert(0, m.Output);
        OutputPicker.ItemsSource = outputs.Select(d => new KeyValuePair<string, string>(d.ID, d.FriendlyName)).ToList();
        OutputPicker.SelectedValue = m.Output.ID;
        // "Stream sound to": Off, or a spare output nobody listens to (never Discord's cable or where you listen).
        var streamChoices = new List<KeyValuePair<string, string>> { new("", "Off") };
        streamChoices.AddRange(new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
            .Where(d => d.ID != m.Cable.ID && d.ID != m.Output.ID && d.ID != m.Speakers.ID && !d.FriendlyName.StartsWith("CABLE In 16ch"))
            .Select(d => new KeyValuePair<string, string>(d.ID, d.FriendlyName)));
        StreamPicker.ItemsSource = streamChoices;
        StreamPicker.SelectedValue = m.Stream?.ID ?? "";
        filling = false;
        ExclusiveWarning.Visibility = m.CableExclusive ? Visibility.Collapsed : Visibility.Visible;

        // Devices: rebuild when one the mixer uses goes away, or a chosen one comes back.
        watcher = new DeviceWatcher(id =>
            id == m.Speakers.ID || id == m.Output.ID || id == m.Stream?.ID || id == m.Cable.ID ||
            id == Mic.MicId || id == Settings.Output || id == Settings.StreamOutput || id == Mic.WantedMicId,
            m.Speakers.ID, Reconnect);
        m.DeviceLost += ex => { Log.Error("Audio device lost", ex); watcher.Changed("audio device lost"); };
    }

    // Rebuilds all audio in the open window, with a "Reconnecting" cover meanwhile. Keeps every setting.
    async void Reconnect(string why)
    {
        if (reconnecting || exiting) return;
        Log.Info($"Reconnecting audio: {why}");
        if (filePlayer!.IsRecording)
        {
            filePlayer.IsRecording = false; // like clicking Stop: closes the files and loads them
            tray?.Tell("Recording stopped because an audio device changed. What you recorded so far is saved.");
        }
        Save();
        reconnecting = true; // until done: no saving, no hotkey
        BusyText.Text = "Reconnecting audio\u2026";
        Busy.Visibility = Visibility.Visible;
        await Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.Background); // let the cover paint first
        watcher?.Dispose();
        watcher = null;
        Soundboard!.Dispose();
        foreach (var s in strips) s.Dispose(); // stops capture and playback; the strips and their settings stay
        mixer?.Dispose();
        mixer = null;
        while (true)
        {
            try { mixer = new Mixer(); break; }
            catch (CableMissingException) { BusyText.Text = "VB-CABLE is missing. Waiting for it\u2026"; Log.Error("VB-CABLE missing"); }
            catch (AudioDeviceInUseException ex) { BusyText.Text = "Another app is using CABLE Input. Waiting for it\u2026"; Log.Error("Reconnect failed", ex); }
            catch (Exception ex) { BusyText.Text = "Waiting for your audio devices\u2026"; Log.Error("Reconnect failed", ex); }
            await Task.Delay(2000);
            if (exiting) return;
        }
        Channel.RefreshApps(mixer);
        foreach (var s in strips)
            if (s is Channel c) c.Reattach(mixer); else if (s is FilePlayer f) f.Reattach(mixer);
        Soundboard!.Reattach(mixer);
        StartDevices();
        Busy.Visibility = Visibility.Collapsed;
        reconnecting = false;
        FitSoon(); // the stream controls came or went
        Log.Info("Audio reconnected");
        if (mixer.Stream != null || string.IsNullOrEmpty(Settings.StreamOutput)) return;
        if (why == StreamChanged)
        {
            Settings.StreamOutput = ""; // as the picker shows
            MessageBox.Show(this, "That output could not be opened, so Stream sound is Off.\n\nAnother app may be using it, or its driver does not answer. Close the other app or pick a different output.",
                "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        else if (Mixer.StreamGaveUp) tray?.Tell("The stream output keeps failing, so Stream sound is off. Pick an output again to turn it back on.");
    }

    // ---- Scale ----

    // The content's own size at 100%.
    Size NaturalSize()
    {
        var content = (FrameworkElement)Zoom.Children[0];
        // With strips hidden the toolbar wraps, so the window can get narrower than one long toolbar.
        StripRow.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        Toolbar.MaxWidth = ui.Hidden.Count == 0 ? double.PositiveInfinity : Math.Max(460, StripRow.DesiredSize.Width);
        content.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        return content.DesiredSize;
    }

    double CurrentScale()
    {
        var n = NaturalSize();
        return Math.Min(Client.ActualWidth / n.Width, Client.ActualHeight / n.Height);
    }

    bool zooming;
    void Rescale()
    {
        if (layout == null) ZoomScale.ScaleX = ZoomScale.ScaleY = Math.Max(0.1, CurrentScale());
    }

    void FitSoon() => Dispatcher.BeginInvoke(() => FitWindow(ui.Scale), System.Windows.Threading.DispatcherPriority.Loaded);

    // Sizes the window to show everything at this scale, smaller if the screen is too small.
    void FitWindow(double scale)
    {
        if (layout != null || WindowState != WindowState.Normal || !IsLoaded) return;
        var n = NaturalSize();
        var frameW = ActualWidth - Client.ActualWidth; // title bar and borders
        var frameH = ActualHeight - Client.ActualHeight;
        var dpi = System.Windows.Media.VisualTreeHelper.GetDpi(this);
        var screen = System.Windows.Forms.Screen.FromHandle(new WindowInteropHelper(this).Handle).WorkingArea; // the screen it is on, in real pixels
        var area = new Size(screen.Width / dpi.DpiScaleX, screen.Height / dpi.DpiScaleY);
        scale = Math.Clamp(scale, 0.5, 2.5);
        scale = Math.Min(scale, Math.Min((area.Width - frameW) / n.Width, (area.Height - frameH) / n.Height));
        ui.Scale = Math.Round(scale, 3);
        SizeToContent = SizeToContent.Manual;
        Width = n.Width * scale + frameW;
        Height = n.Height * scale + frameH;
        if (!zooming) Client.SizeChanged += (_, _) => Rescale(); // not before now: at start the window sizes to the content at 100%
        zooming = true;
        Rescale();
    }

    // ---- Flexible strips ----

    IEnumerable<Channel> AppStrips => strips.OfType<Channel>().Where(c => !c.IsMic);

    bool TitleTaken(string title, Channel? except = null) =>
        title.Equals("Mic", StringComparison.OrdinalIgnoreCase) || title.Equals(EffectsTitle, StringComparison.OrdinalIgnoreCase) || title.Equals(ToolbarTitle, StringComparison.OrdinalIgnoreCase) || title.Equals(filePlayer!.Title, StringComparison.OrdinalIgnoreCase) ||
        AppStrips.Any(c => c != except && c.Title.Equals(title, StringComparison.OrdinalIgnoreCase));

    void AddStrip(object sender, RoutedEventArgs e)
    {
        var n = 1;
        while (TitleTaken($"App {n}")) n++;
        strips.Insert(strips.Count - 1, new Channel(mixer!, $"App {n}")); // before File
        if (layout != null) Add(CustomLayout.NewStrip($"App {n}"));
        Log.Info($"Strip added: App {n}");
    }

    void MoveStripLeft(object sender, RoutedEventArgs e) => MoveStrip(MenuStrip(sender), -1);
    void MoveStripRight(object sender, RoutedEventArgs e) => MoveStrip(MenuStrip(sender), +1);

    // Settings are saved by name, so a strip keeps them wherever it goes. Mic stays first, File last.
    void MoveStrip(Channel strip, int by)
    {
        var from = strips.IndexOf(strip);
        var to = from + by;
        while (to >= 1 && to <= strips.Count - 2 && strips[to].Hidden) to += by; // past hidden ones, or the click seems to do nothing
        if (to >= 1 && to <= strips.Count - 2) strips.Move(from, to);
    }

    static Channel MenuStrip(object sender) => (Channel)((FrameworkElement)sender).DataContext;

    void RemoveStrip(object sender, RoutedEventArgs e)
    {
        var c = MenuStrip(sender);
        if (MessageBox.Show(this, $"Remove the strip \"{c.Title}\" and its settings?", "BLAKORT's Mixer", MessageBoxButton.OKCancel, MessageBoxImage.Question) != MessageBoxResult.OK) return;
        strips.Remove(c);
        c.Dispose();
        foreach (var l in AllLayouts) l.Pieces.RemoveAll(p => p.Strip == c.Title);
        ForgetSteps(); // they still have the removed strip
        ShowPieces();
        Log.Info($"Strip removed: {c.Title}");
    }

    void RenameStrip(object sender, RoutedEventArgs e)
    {
        if (FindTitleBox(Strips.ItemContainerGenerator.ContainerFromItem(MenuStrip(sender))) is TextBox box) BeginRename(box);
    }

    static TextBox? FindTitleBox(DependencyObject root)
    {
        if (root is TextBox { Name: "TitleBox" } box) return box;
        for (var i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(root); i++)
            if (FindTitleBox(System.Windows.Media.VisualTreeHelper.GetChild(root, i)) is TextBox found) return found;
        return null;
    }

    void TitleDoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (((TextBox)sender).DataContext is Channel { IsMic: false }) BeginRename((TextBox)sender);
    }

    static void BeginRename(TextBox box)
    {
        box.IsReadOnly = false;
        box.Focusable = true;
        box.Focus();
        box.SelectAll();
    }

    void TitleKeyDown(object sender, KeyEventArgs e)
    {
        var box = (TextBox)sender;
        if (e.Key == Key.Enter) Keyboard.ClearFocus();
        else if (e.Key == Key.Escape) { box.Text = ((Channel)box.DataContext).Title; Keyboard.ClearFocus(); }
    }

    void TitleLostFocus(object sender, KeyboardFocusChangedEventArgs e)
    {
        var box = (TextBox)sender;
        if (box.IsReadOnly) return;
        var c = (Channel)box.DataContext;
        var name = box.Text.Trim();
        if (name.Length > 0 && name.Length <= 20 && !TitleTaken(name, c) && name != c.Title)
            SetTitle(c, name);
        box.Text = c.Title; // empty, too long or taken: back to the old name
        box.IsReadOnly = true;
        box.Focusable = false;
    }

    void SetTitle(Channel c, string name)
    {
        Log.Info($"Strip renamed: {c.Title} -> {name}");
        foreach (var p in AllLayouts.SelectMany(l => l.Pieces).Where(p => p.Strip == c.Title)) p.Strip = name;
        ForgetSteps(); // they still have the old name
        c.Title = name;
    }

    // ---- More menu: hotkey, report a problem ----

    void OpenMore(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        HotkeyItem.Header = $"Mute hotkey: {Hotkey.Describe(ui.HotkeyModifiers, ui.HotkeyKey)}\u2026";
        Open(MoreButton.ContextMenu, button); // also from the piece in an own layout
    }

    void ChooseHotkey(object sender, RoutedEventArgs e)
    {
        ClearHotkeys(); // free the current keys, so pressing them again can pick them
        var choice = Hotkey.Ask(this, "Mute hotkey", "mute / unmute your mic", Hotkey.Describe(ui.HotkeyModifiers, ui.HotkeyKey));
        if (choice is var (modifiers, key)) { ui.HotkeyModifiers = modifiers; ui.HotkeyKey = key; }
        ApplyHotkeys(quiet: false);
        Save();
    }

    void ApplyHotkeys(bool quiet)
    {
        ApplyHotkey(Hotkey.MuteId, "Mute hotkey", ui.HotkeyModifiers, ui.HotkeyKey, quiet);
        for (var i = 0; i < ui.Sounds.Count; i++) ApplyHotkey(i + 1, $"Sound {i + 1} hotkey", ui.Sounds[i].Modifiers, ui.Sounds[i].Key, quiet);
    }

    static void ClearHotkeys()
    {
        for (var id = 0; id <= Soundboard.Count; id++) Hotkey.Set(id, ModifierKeys.None, Key.None);
    }

    void ApplyHotkey(int id, string what, ModifierKeys modifiers, Key key, bool quiet)
    {
        var name = Hotkey.Describe(modifiers, key);
        if (Hotkey.Set(id, modifiers, key)) { Log.Info($"{what}: {name}"); return; }
        Log.Error($"{what} {name} is already taken");
        if (quiet) tray?.Tell($"{what} {name} is already used, by another app or another hotkey here. Choose different keys.");
        else MessageBox.Show($"{what}: {name} is already used, by another app or another hotkey here. Choose different keys.", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
    }

    void HotkeyPressed(int id)
    {
        if (reconnecting || exiting) return;
        if (id == Hotkey.MuteId) ToggleMicMute();
        else if (id <= ui.Sounds.Count) Soundboard!.Toggle(ui.Sounds[id - 1]);
    }

    // ---- Soundboard on the Mic strip ----

    static SoundSlot Slot(object sender) => (SoundSlot)((FrameworkElement)sender).DataContext;

    void PlaySound(object sender, RoutedEventArgs e)
    {
        if (Slot(sender).File == null) ChooseSound(sender, e);
        else Soundboard!.Toggle(Slot(sender));
    }

    void OpenSoundMenu(object sender, RoutedEventArgs e)
    {
        var menu = ((Button)sender).ContextMenu;
        menu.PlacementTarget = (Button)sender;
        menu.IsOpen = true;
    }

    void ChooseSound(object sender, RoutedEventArgs e)
    {
        var slot = Slot(sender); // now: the menu it came from forgets its sound once it is closed
        var dialog = new OpenFileDialog { Filter = AudioFiles };
        if (dialog.ShowDialog(this) != true) return;
        Soundboard!.Stop(slot);
        slot.File = dialog.FileName;
        Save();
    }

    void ChooseSoundHotkey(object sender, RoutedEventArgs e)
    {
        var slot = Slot(sender);
        ClearHotkeys();
        if (Hotkey.Ask(this, "Sound hotkey", "play this sound", slot.KeysLabel) is var (modifiers, key)) { slot.Modifiers = modifiers; slot.Key = key; }
        ApplyHotkeys(quiet: false);
        Save();
    }

    void ClearSound(object sender, RoutedEventArgs e)
    {
        var slot = Slot(sender);
        Soundboard!.Stop(slot);
        slot.File = null;
        slot.Modifiers = ModifierKeys.None;
        slot.Key = Key.None;
        ApplyHotkeys(quiet: false);
        Save();
    }

    // ---- Mic presets ----

    MicPreset CurrentPreset()
    {
        var p = new MicPreset { NoiseRemoval = Mic.NoiseRemoval, Denoiser = Mic.Denoiser };
        p.Fx.CopyFrom(Mic.Fx);
        return p;
    }

    // Shows the preset that matches the knobs, or nothing once a knob was moved.
    void SyncPresets()
    {
        if (PresetPicker.IsDropDownOpen) return;
        var match = ui.Presets.FirstOrDefault(p => p.Value.NoiseRemoval == Mic.NoiseRemoval && p.Value.Denoiser == Mic.Denoiser && p.Value.Fx.SameAs(Mic.Fx)).Key;
        filling = true; // not the user picking
        if (PresetPicker.ItemsSource is not List<string> shown || !shown.SequenceEqual(ui.Presets.Keys)) PresetPicker.ItemsSource = ui.Presets.Keys.ToList();
        // Two presets may hold the same values: then keep the one the user picked.
        if (PresetPicker.SelectedItem is not string now || match == null || !ui.Presets[now].Fx.SameAs(Mic.Fx) || ui.Presets[now].Denoiser != Mic.Denoiser || ui.Presets[now].NoiseRemoval != Mic.NoiseRemoval)
            PresetPicker.SelectedItem = match;
        filling = false;
    }

    void PresetPicked(object sender, SelectionChangedEventArgs e)
    {
        if (!filling && PresetPicker.SelectedItem is string name) UsePreset(name);
    }

    void UsePreset(string name)
    {
        var p = ui.Presets[name];
        Mic.NoiseRemoval = p.NoiseRemoval;
        Mic.Denoiser = p.Denoiser;
        Mic.Fx.CopyFrom(p.Fx);
        foreach (var pad in pads) PlacePadDot(pad);
        Log.Info($"Mic preset: {name}");
    }

    void SavePreset(object sender, RoutedEventArgs e)
    {
        var name = Dialogs.AskName(this, "Save mic preset", "Name for these mic effects. An existing name is replaced.", PresetPicker.SelectedItem as string ?? "");
        if (name == null) return;
        ui.Presets[name] = CurrentPreset();
        SyncPresets();
        filling = true;
        PresetPicker.SelectedItem = name;
        filling = false;
        Save();
    }

    void DeletePreset(object sender, RoutedEventArgs e)
    {
        if (PresetPicker.SelectedItem is not string name) return;
        if (MessageBox.Show(this, $"Delete the preset \"{name}\"? The effects stay as they are.", "BLAKORT's Mixer", MessageBoxButton.OKCancel, MessageBoxImage.Question) != MessageBoxResult.OK) return;
        ui.Presets.Remove(name);
        SyncPresets();
        Save();
    }

    void ShowMuted()
    {
        tray?.SetMuted(Mic.Mute);
        Taskbar.Overlay = Mic.Mute ? (System.Windows.Media.ImageSource)FindResource("MutedBadge") : null;
        Taskbar.Description = Mic.Mute ? "Mic muted" : "";
    }

    void CheckSetup(object sender, RoutedEventArgs e) { if (mixer != null) SetupCheck.Show(this, mixer, Mic); }

    void ToggleMicMute()
    {
        Mic.Mute = !Mic.Mute;
        Log.Info(Mic.Mute ? "Mic muted (hotkey)" : "Mic unmuted (hotkey)");
        Hotkey.Beep(Mic.Mute);
    }

    const string IssuesPage = "https://github.com/BLAKORT/BLAKORTs-Mixer/issues/new";

    // Opens a new GitHub issue with the version filled in, and shows log.txt so it can be dragged into the issue.
    void ReportProblem(object sender, RoutedEventArgs e)
    {
        var body = "**What happened?**\n\n\n**What did you expect?**\n\n\n---\n" +
                   $"BLAKORT's Mixer {UpdateCheck.Current.ToString(3)}, Windows {Environment.OSVersion.Version}\n" +
                   "Please drag `log.txt` here (its folder just opened). It lists your audio devices, strip and app names, and errors, which can include file names. Have a look before you post it.";
        Process.Start(new ProcessStartInfo($"{IssuesPage}?body={Uri.EscapeDataString(body)}") { UseShellExecute = true });
        OpenLogFolder(sender, e);
    }

    void OpenLogFolder(object sender, RoutedEventArgs e)
    {
        if (File.Exists(Log.FilePath)) Process.Start("explorer.exe", $"/select,\"{Log.FilePath}\"");
        else Process.Start("explorer.exe", Path.GetDirectoryName(Log.FilePath)!);
    }

    void Exit()
    {
        if (exiting) return;
        Save();
        exiting = true;
        watcher?.Dispose();
        voices.Dispose();
        ClearHotkeys();
        Soundboard?.Dispose();
        foreach (var s in strips) s.Dispose();
        mixer?.Dispose();
        tray?.Dispose();
        Application.Current.Shutdown();
    }

    void Save()
    {
        if (reconnecting || exiting || mixer == null) return;
        try
        {
            KeepPlace();
            ui.SoundVolume = Soundboard!.Volume;
            ui.SoundboardFolded = Soundboard.Folded;
            ui.Strips = [.. AppStrips.Select(c => c.Title)];
            Settings.SaveUiIfChanged(ui);
            Settings.SaveIfChanged(Snapshot());
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { } // never block quitting; next tick retries
    }

    Dictionary<string, StripState> Snapshot()
    {
        var states = new Dictionary<string, StripState>();
        foreach (var strip in strips)
        {
            if (strip is Channel c)
                states[c.Title] = new() { App = c.IsMic ? null : c.AppName, Device = c.IsMic ? c.WantedMicId : null, Volume = c.Volume, Mute = c.Mute, Send = c.Send, Stream = c.Stream, StreamVolume = c.StreamVolume, Duck = c.Duck, DuckLevel = c.DuckLevel, NoiseRemoval = c.NoiseRemoval, Denoiser = c.Denoiser, Fx = c.Fx };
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
                c.LevelChosen = s.Volume != 1 || s.Mute; // 100% may just be the untouched default
                c.Duck = s.Duck;
                c.DuckLevel = s.DuckLevel;
                c.NoiseRemoval = s.NoiseRemoval;
                c.Denoiser = s.Denoiser ?? (s.NoiseStrength is float old ? NoiseFilter.KnobFromOldStrength(old) : NoiseFilter.DefaultKnob);
                c.Fx.CopyFrom(s.Fx);
                c.Send = s.Send && c.CanSend; // the app may not be open yet: FollowApp connects it when it is
                c.StreamVolume = s.StreamVolume;
                c.Stream = s.Stream && !c.IsMic && c.AppName != Channel.None; // also while the stream output is away
            }
            else if (strip is FilePlayer f && states.TryGetValue(f.Title, out var fs))
            {
                f.Volume = fs.Volume;
                f.Mute = fs.Mute;
                f.Send = fs.Send;
                f.StreamVolume = fs.StreamVolume;
                f.Stream = fs.Stream;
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

    void PlacePadDot(Canvas pad)
    {
        var fx = Mic.Fx;
        var dot = PadDot(pad);
        Canvas.SetLeft(dot, (fx.ToneX + 1) / 2 * (pad.Width - dot.Width));
        Canvas.SetTop(dot, (1 - fx.Echo) * (pad.Height - dot.Height));
    }

    readonly HashSet<Canvas> pads = []; // the one on the Mic effects card, and one in an own layout

    void PadLoaded(object sender, RoutedEventArgs e)
    {
        pads.Add((Canvas)sender);
        PlacePadDot((Canvas)sender);
    }

    void PadUnloaded(object sender, RoutedEventArgs e) => pads.Remove((Canvas)sender);

    void PadDown(object sender, MouseButtonEventArgs e)
    {
        var pad = (Canvas)sender;
        if (e.ClickCount == 2)
        {
            var fx = Mic.Fx;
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
        var fx = Mic.Fx;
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

    void RefreshApps(object? sender, EventArgs e) => Channel.RefreshApps(mixer!);
    void RefreshMics(object? sender, EventArgs e) => Mic.RefreshMics();

    // The Record button was clicked, in any layout, or a device change stopped the recording.
    async void RecordingChanged()
    {
        var file = filePlayer!;
        if (!file.IsRecording)
        {
            var folder = mixer!.StopRecording();
            if (folder == null) return;
            lastRecording = folder;
            await file.OpenRecordingAsync(folder); // ready to play on the File strip
            return;
        }
        file.CanRecord = false; // a second click must not stop what has not started yet
        try { await mixer!.StartRecordingAsync(); }
        catch (Exception ex)
        {
            mixer?.StopRecording();
            file.IsRecording = false;
            MessageBox.Show($"Could not start recording.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        finally { file.CanRecord = true; }
    }

    void OpenRecordings(object sender, RoutedEventArgs e)
    {
        var folder = lastRecording ?? Mixer.RecordingsRoot;
        Directory.CreateDirectory(folder);
        Process.Start("explorer.exe", folder);
    }

    const string AudioFiles = "Audio files|*.wav;*.mp3;*.m4a;*.aac;*.wma;*.flac|All files|*.*";

    void OpenFile(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Filter = AudioFiles };
        if (dialog.ShowDialog(this) == true)
            ((FilePlayer)((FrameworkElement)sender).DataContext).Open(dialog.FileName);
    }
}
