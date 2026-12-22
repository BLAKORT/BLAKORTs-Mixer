using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Shapes;

namespace AudioMixer;

// Hidden strips, and the user's own layouts: every control is a loose piece that can be moved, resized or hidden.
public partial class MainWindow
{
    const string EffectsTitle = "Mic effects", ToolbarTitle = "Top bar"; // owners of pieces that belong to no strip
    CustomLayout? layout; // null = Default, as it comes
    IEnumerable<CustomLayout> AllLayouts => ui.EditedDefault == null ? ui.Layouts! : ui.Layouts!.Append(ui.EditedDefault);

    // ---- Hidden strips (Default layout) ----

    void HideStrip(object sender, RoutedEventArgs e) => SetHidden(((IStrip)((FrameworkElement)sender).DataContext).Title, true);
    void HideEffects(object sender, RoutedEventArgs e) => SetHidden(EffectsTitle, true);

    void SetHidden(string title, bool hide)
    {
        if (title == EffectsTitle) EffectsCard.Visibility = hide ? Visibility.Collapsed : Visibility.Visible;
        else if (strips.FirstOrDefault(s => s.Title == title) is IStrip strip) strip.Hidden = hide;
        ui.Hidden.Remove(title);
        if (hide) ui.Hidden.Add(title);
        ShowHiddenCount();
        TellScreenReaders();
        FitSoon();
    }

    // They keep a list of what is on screen, and would miss strips that were hidden before.
    void TellScreenReaders()
    {
        UpdateLayout();
        System.Windows.Automation.Peers.UIElementAutomationPeer.FromElement(Strips)?.ResetChildrenCache();
        System.Windows.Automation.Peers.UIElementAutomationPeer.FromElement(this)?.ResetChildrenCache();
    }

    void ShowHiddenCount()
    {
        HiddenButton.Content = $"Hidden ({ui.Hidden.Count}) \u25BE";
        HiddenButton.Visibility = ui.Hidden.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    void OpenHidden(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu();
        foreach (var title in ui.Hidden) menu.Items.Add(Item($"Show {title}", () => SetHidden(title, false)));
        if (ui.Hidden.Count > 1) menu.Items.Add(Item("Show all", () => { foreach (var title in ui.Hidden.ToList()) SetHidden(title, false); }));
        Open(menu, sender);
    }

    static MenuItem Item(string text, Action click)
    {
        var item = new MenuItem { Header = new TextBlock { Text = text } }; // TextBlock: an underscore in a name is not a shortcut key
        AutomationProperties.SetName(item, text);
        item.Click += (_, _) => click();
        return item;
    }

    static void Open(ContextMenu menu, object button)
    {
        menu.PlacementTarget = (UIElement)button;
        menu.Placement = PlacementMode.Bottom;
        menu.IsOpen = true;
    }

    // ---- Choosing a layout ----

    void OpenLayouts(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu();
        void Choice(string name, CustomLayout? target)
        {
            var item = Item(name, () => UseLayout(target));
            item.IsChecked = layout == (target ?? ui.EditedDefault);
            menu.Items.Add(item);
        }
        Choice("Default", null);
        foreach (var l in ui.Layouts!) Choice(l.Name, l);
        menu.Items.Add(new Separator());
        menu.Items.Add(Item("+ New layout\u2026", NewLayout));
        if (layout == null) menu.Items.Add(Item("Edit Default", EditDefault));
        else if (layout != ui.EditedDefault)
        {
            menu.Items.Add(Item($"Rename {layout.Name}\u2026", RenameLayout));
            menu.Items.Add(Item($"Delete {layout.Name}\u2026", DeleteLayout));
        }
        if (layout != null && mixer is { CableExclusive: false }) menu.Items.Add(Item("\u26A0 Screen share may double your voice", () => ExplainExclusive(this, new())));
        if (layout != null && newer != null) menu.Items.Add(Item($"Update available: {newer.Tag}", () => Update(this, new())));
        Open(menu, sender);
    }

    string? AskLayoutName(string title, string current)
    {
        var name = Dialogs.AskName(this, title, "Name for this layout.", current);
        if (name == null || name == current) return null;
        if (!name.Equals("Default", StringComparison.OrdinalIgnoreCase) &&
            !ui.Layouts!.Any(l => l.Name != current && l.Name.Equals(name, StringComparison.OrdinalIgnoreCase))) return name;
        MessageBox.Show(this, $"There is already a layout called \"{name}\".", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Information);
        return null;
    }

    void NewLayout()
    {
        if (AskLayoutName("New layout", "") is not string name) return;
        var made = CustomLayout.Starter(name, strips.Select(s => s.Title));
        ui.Layouts!.Add(made);
        UseLayout(made);
        EditLayout.IsChecked = true;
    }

    // What is on screen becomes a layout of its own. Default itself goes back to its original look.
    void SaveLayoutAsNew(object sender, RoutedEventArgs e)
    {
        if (AskLayoutName("Save as new layout", "") is not string name) return;
        KeepPlace();
        var copy = System.Text.Json.JsonSerializer.Deserialize<CustomLayout>(System.Text.Json.JsonSerializer.Serialize(layout))!;
        copy.Name = name;
        ui.Layouts!.Add(copy);
        if (layout == ui.EditedDefault) ui.EditedDefault = null;
        UseLayout(copy);
        Save();
    }

    // ---- Editing Default: it turns into pieces that look the same, and those can be changed ----

    string? untouched; // the pieces as they were made, to notice that nothing was changed

    static string Pack(CustomLayout l) => System.Text.Json.JsonSerializer.Serialize(l.Pieces);

    void EditDefault()
    {
        ui.EditedDefault = DefaultAsPieces();
        untouched = Pack(ui.EditedDefault);
        UseLayout(null);
        EditLayout.IsChecked = true;
    }

    void ResetDefaultClicked(object sender, RoutedEventArgs e)
    {
        if (MessageBox.Show(this, "Put Default back to its original look? Your changes to it are lost. Strips and their settings stay.\n\nTo keep your changes, choose Cancel and then \"Save as new\".",
                "BLAKORT's Mixer", MessageBoxButton.OKCancel, MessageBoxImage.Question) == MessageBoxResult.OK) ResetDefault();
    }

    void ResetDefault()
    {
        KeepPlace();
        if (ui.EditedDefault is CustomLayout old) (ui.X, ui.Y) = (old.Left, old.Top);
        ui.EditedDefault = null;
        UseLayout(null);
        Save();
    }

    CustomLayout DefaultAsPieces()
    {
        KeepPlace();
        const double top = 44, gap = 6;
        var scale = CurrentScale();
        var made = new CustomLayout { Name = "Default", Left = ui.X, Top = ui.Y };
        void Put(string owner, string kind, double x, double y, double w, double h) => made.Pieces.Add(new() { Strip = owner, Kind = kind, Box = new(x, y, w, h) });

        var x = 8.0;
        foreach (var (kind, w) in new[] { ("start", 146.0), ("output", 306), ("streamout", 236), ("addstrip", 100), ("more", 76) })
        {
            Put(ToolbarTitle, kind, x, 4, w, 32);
            x += w + 10;
        }

        double left = 8, bottom = 0;
        void Column(string owner, double width, IEnumerable<string> kinds)
        {
            var card = made.Pieces.Count;
            Put(owner, CustomLayout.Card, left, top, width, 0);
            var y = top + 8;
            foreach (var kind in kinds)
            {
                var h = kind switch { CustomLayout.Title or "soundtitle" => 24, "fader" => 200, "pad" => 120, "file" => 40, "sound1" or "sound2" or "sound3" => 30, _ when IsKnob(kind) => 44, _ => 32 };
                Put(owner, kind, left + 8, y, width - 16, h);
                y += (kind == "file" ? 32 : h) + gap; // as high as an app picker: the faders line up
            }
            bottom = Math.Max(bottom, y + 2);
            left += width + 8;
        }
        if (!ui.Hidden.Contains(EffectsTitle)) Column(EffectsTitle, 214, [CustomLayout.Title, "preset", "pad", "gate", "comp", "clarity", "delay", "noise", "strength"]);
        string[] stream = mixer!.Stream == null ? [] : ["stream", "streamlevel"];
        foreach (var strip in strips.Where(s => !s.Hidden))
            Column(strip.Title, 140, strip switch
            {
                Channel { IsMic: true } => [CustomLayout.Title, "mic", "fader", "mute", "listen", .. Soundboard!.Folded ? (string[])[] : ["soundtitle", "sound1", "sound2", "sound3", "soundvolume"]],
                Channel => [CustomLayout.Title, "app", "fader", "mute", "send", .. stream, "duck", "ducklevel"],
                _ => [CustomLayout.Title, "file", "fader", "mute", "send", .. stream, "record", "play", "choose", "recordings"],
            });
        foreach (var card in made.Pieces.Where(p => p.Kind == CustomLayout.Card)) card.H = bottom - top;
        foreach (var p in made.Pieces) p.Box = new(Math.Round(p.X * scale), Math.Round(p.Y * scale), Math.Round(p.W * scale), Math.Round(p.H * scale));

        // The same window, plus the row with Layout and Edit layout.
        var dpi = VisualTreeHelper.GetDpi(this);
        var screen = System.Windows.Forms.Screen.FromHandle(new WindowInteropHelper(this).Handle).WorkingArea;
        var frame = new Size(ActualWidth - Client.ActualWidth, ActualHeight - Client.ActualHeight);
        made.Width = Math.Min(Math.Max(made.Pieces.Max(p => p.X + p.W) + 8 + frame.Width, 300), screen.Width / dpi.DpiScaleX);
        made.Height = Math.Min(made.Pieces.Max(p => p.Y + p.H) + 48 + frame.Height, screen.Height / dpi.DpiScaleY);
        return made;
    }

    static bool IsKnob(string kind) => kind is "gate" or "comp" or "clarity" or "delay" or "strength" or "streamlevel" or "ducklevel" or "soundvolume";

    void RenameLayout()
    {
        if (AskLayoutName("Rename layout", layout!.Name) is not string name) return;
        layout.Name = ui.Layout = name;
        Save();
    }

    void DeleteLayout()
    {
        var gone = layout!;
        if (MessageBox.Show(this, $"Delete the layout \"{gone.Name}\"? Your strips and their settings stay.", "BLAKORT's Mixer", MessageBoxButton.OKCancel, MessageBoxImage.Question) != MessageBoxResult.OK) return;
        UseLayout(null);
        ui.Layouts!.Remove(gone);
        Save();
    }

    void UseLayout(CustomLayout? next)
    {
        KeepPlace();
        EditLayout.IsChecked = false;
        if (WindowState == WindowState.Maximized) WindowState = WindowState.Normal;
        next ??= ui.EditedDefault; // after the line above: it drops an edited Default that was not changed
        layout = next;
        ForgetSteps();
        ui.Layout = next == ui.EditedDefault ? null : next?.Name;
        Zoom.Visibility = next == null ? Visibility.Visible : Visibility.Collapsed;
        CustomView.Visibility = next == null ? Visibility.Collapsed : Visibility.Visible;
        ShowPieces();
        if (next == null)
        {
            PlaceWindow(ui.X, ui.Y);
            Mic.Fx.CopyFrom(Mic.Fx); // the sliders on the card follow what was changed in the other layout
            foreach (var pad in pads) PlacePadDot(pad);
            TellScreenReaders();
            FitWindow(ui.Scale);
        }
        else
        {
            PlaceWindow(next.Left, next.Top);
            SizeToContent = SizeToContent.Manual;
            Width = next.Width;
            Height = next.Height;
        }
    }

    // ---- Window place and size, per layout ----

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetWindowRect(IntPtr hwnd, out PixelRect rect);
    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    struct PixelRect { public int Left, Top, Right, Bottom; }

    // Remembers where the window is, for the layout in use.
    void KeepPlace()
    {
        if (WindowState != WindowState.Normal || !IsLoaded || !IsVisible || SizeToContent != SizeToContent.Manual) return;
        if (!GetWindowRect(new WindowInteropHelper(this).Handle, out var r)) return;
        if (layout == null)
        {
            ui.Scale = Math.Round(CurrentScale(), 3);
            (ui.X, ui.Y) = (r.Left, r.Top);
            return;
        }
        (layout.Left, layout.Top) = (r.Left, r.Top);
        (layout.Width, layout.Height) = (Math.Round(ActualWidth), Math.Round(ActualHeight));
    }

    // Only if its title bar would still be on a screen: monitors get unplugged.
    void PlaceWindow(int? x, int? y)
    {
        if (x is not int left || y is not int top) return;
        if (!System.Windows.Forms.Screen.AllScreens.Any(s => s.WorkingArea.Contains(left + 60, top + 15))) return;
        SetWindowPos(new WindowInteropHelper(this).Handle, 0, left, top, 0, 0, 0x0001 | 0x0004 | 0x0010); // keep size, order and focus
    }

    // ---- The pieces ----

    // Everything a strip can show in an own layout: kind, name in the + Add menu, normal size.
    static (string Kind, string Label, double W, double H)[] KindsOf(object? strip) => strip switch
    {
        Channel { IsMic: true } => [.. Common, ("mic", "Mic picker", 120, 32), ("listen", "Listen", 92, 28),
            ("soundtitle", "Soundboard title", 120, 22), ("sound1", "Sound 1", 120, 28), ("sound2", "Sound 2", 120, 28), ("sound3", "Sound 3", 120, 28), ("soundvolume", "Soundboard volume", 120, 44)],
        Channel => [.. Common, ("app", "App picker", 120, 32), .. Sends, ("duck", "Auto-duck", 92, 28), ("ducklevel", "Duck level", 120, 44)],
        FilePlayer => [.. Common, .. Sends, ("file", "File name", 120, 40), ("record", "Record", 120, 28), ("play", "Play / Stop", 100, 28),
            ("choose", "Choose file", 100, 28), ("recordings", "See recordings", 120, 28)],
        ToolbarTitle => [("start", "Start with Windows", 140, 28), ("output", "Mixer sound to", 292, 30), ("streamout", "Stream sound to", 224, 30),
            ("addstrip", "+ Add strip", 92, 28), ("more", "More", 72, 28)],
        _ => [(CustomLayout.Card, "Background", 88, 196), (CustomLayout.Title, "Name", 64, 20), ("preset", "Preset", 120, 28), ("pad", "Tone and echo pad", 160, 100),
            ("gate", "Gate", 120, 44), ("comp", "Comp", 120, 44), ("clarity", "Clarity", 120, 44), ("delay", "Delay", 120, 44),
            ("noise", "Noise removal", 120, 28), ("strength", "Noise removal strength", 120, 44)],
    };
    static readonly (string, string, double, double)[] Common =
        [(CustomLayout.Card, "Background", 88, 196), (CustomLayout.Title, "Name", 64, 20), ("fader", "Fader", 80, 132), ("mute", "Mute", 72, 28)];
    static readonly (string, string, double, double)[] Sends =
        [("send", "Send to Mic", 108, 28), ("stream", "Send to Stream", 124, 28), ("streamlevel", "Stream level", 120, 44)];

    object? StripFor(string title) => title is EffectsTitle or ToolbarTitle ? title : strips.FirstOrDefault(s => s.Title == title);

    readonly Dictionary<Piece, Grid> tiles = [];
    bool Editing => EditLayout.IsChecked == true;

    void ShowPieces()
    {
        tiles.Clear();
        Pieces.Children.Clear();
        foreach (var piece in layout?.Pieces ?? []) ShowPiece(piece);
        FitCanvas();
    }

    void ShowPiece(Piece piece)
    {
        if (StripFor(piece.Strip) is not object owner || !KindsOf(owner).Any(k => k.Kind == piece.Kind)) return;
        // The effects panel is no strip of its own: its pieces belong to the mic.
        var tile = new Grid { DataContext = owner is string ? Mic : owner };
        tile.Children.Add(Build(piece));
        if (Editing) tile.Children.Add(Handles(piece));
        Panel.SetZIndex(tile, piece.Kind == CustomLayout.Card ? 0 : 1);
        tiles[piece] = tile;
        Pieces.Children.Add(tile);
        PlacePiece(piece);
    }

    // Puts a piece where its box says. Its text grows and shrinks with it.
    void PlacePiece(Piece piece)
    {
        if (!tiles.TryGetValue(piece, out var tile)) return;
        Canvas.SetLeft(tile, piece.X);
        Canvas.SetTop(tile, piece.Y);
        tile.Width = piece.W;
        tile.Height = piece.H;
        var normal = KindsOf(StripFor(piece.Strip)).First(k => k.Kind == piece.Kind);
        var scale = Math.Min(piece.W / normal.W, piece.H / normal.H);
        if (piece.Kind == "fader") scale = Math.Sqrt(scale); // only its small percent text: calmer
        var size = 14 * Math.Clamp(scale, 0.6, 2.5);
        System.Windows.Documents.TextElement.SetFontSize(tile, size);
        if (tile.Children[0] is Control control) control.FontSize = size; // buttons set their own
    }

    void FitCanvas()
    {
        Pieces.Width = tiles.Count == 0 ? 0 : tiles.Keys.Max(p => p.X + p.W) + 4;
        Pieces.Height = tiles.Count == 0 ? 0 : tiles.Keys.Max(p => p.Y + p.H) + 4;
    }

    FrameworkElement Build(Piece piece)
    {
        var strip = piece.Strip;
        switch (piece.Kind)
        {
            case CustomLayout.Card:
                return new Border { Background = (Brush)FindResource("CardBack"), BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8) };
            case CustomLayout.Title:
                var title = Label(strip, FontWeights.SemiBold);
                if (StripFor(strip) is not Channel { IsMic: false } named) return title;
                title.ToolTip = $"{strip}\nRight-click to rename or remove the strip";
                title.Background = Brushes.Transparent; // the whole piece takes the right-click, not only the letters
                title.VerticalAlignment = VerticalAlignment.Stretch;
                title.ContextMenu = new() { Items = { Item("Rename\u2026", () => RenameInLayout(named)), WithClick("Remove strip", RemoveStrip) } };
                return title;
            case "soundtitle": return Label("Soundboard", FontWeights.SemiBold);
            case "file":
                var file = Label("", FontWeights.Normal);
                file.TextWrapping = TextWrapping.Wrap;
                file.SetBinding(TextBlock.TextProperty, nameof(FilePlayer.FileName));
                file.SetBinding(ToolTipProperty, nameof(FilePlayer.FileList));
                return file;
            // The top bar's pieces work through the real controls of the Default layout.
            case "start":
                var start = Fill(new CheckBox { Content = "Start with Windows" }, "Start with Windows");
                start.SetBinding(ToggleButton.IsCheckedProperty, new Binding(nameof(CheckBox.IsChecked)) { Source = StartWithWindows, Mode = BindingMode.TwoWay });
                return start;
            case "output": return Mirror("Mixer sound to", OutputPicker);
            case "streamout": return Mirror("Stream sound to", StreamPicker);
            case "addstrip": return Push("+ Add strip", AddStrip);
            case "more": return Push("More \u25BE", OpenMore);
            case "fader":
                var fader = new ContentControl { ContentTemplate = (DataTemplate)FindResource("FaderWithMeter"), Focusable = false };
                fader.SetBinding(ContentControl.ContentProperty, new Binding());
                return fader;
            case "pad":
                var pad = new ContentControl { ContentTemplate = (DataTemplate)FindResource("PadPiece"), Focusable = false };
                pad.SetBinding(ContentControl.ContentProperty, new Binding());
                return new Viewbox { Stretch = Stretch.Fill, Child = pad };
            case "mute": return Toggle(new ToggleButton(), "Mute", nameof(Channel.Mute), $"Mute {strip}");
            case "listen": return Toggle(new ToggleButton(), "\U0001F3A7 Listen", nameof(Channel.Listen), "Hear yourself. While on, Discord and the stream do not hear you.");
            case "send": return Toggle(new CheckBox(), "Send to Mic", nameof(Channel.Send), $"{strip}: play into your mic", nameof(Channel.CanSend));
            case "stream": return Toggle(new CheckBox(), "Send to Stream", nameof(Channel.Stream), $"{strip}: play to the stream", nameof(Channel.CanStream));
            case "duck": return Toggle(new CheckBox(), "Auto-duck", nameof(Channel.Duck), $"{strip}: quieter while friends talk in Discord", nameof(Channel.CanDuck));
            case "noise": return Toggle(new CheckBox(), "Noise removal", nameof(Channel.NoiseRemoval), "Noise removal on your mic");
            case "play": return Toggle(new ToggleButton(), "\u25B6 Play / \u25A0 Stop", nameof(FilePlayer.IsPlaying), "Play or stop the file", nameof(FilePlayer.HasFile));
            case "record":
                var record = Toggle(new ToggleButton(), "", nameof(FilePlayer.IsRecording), "Records everything you hear, plus your mic", nameof(FilePlayer.CanRecord));
                record.SetBinding(ContentControl.ContentProperty, nameof(FilePlayer.RecordLabel));
                return record;
            case "streamlevel": return Knob("Stream level {0:P0}", nameof(Channel.StreamVolume), 2, "1", $"{strip}: level on stream only");
            case "ducklevel": return Knob("Duck to {0:P0}", nameof(Channel.DuckLevel), 1, "0.3", $"{strip}: how loud it stays while friends talk");
            case "gate": return Knob("Gate {0:0.#}", "Fx.Gate", 10, "0", "Cuts quiet room noise between words");
            case "comp": return Knob("Comp {0:0.#}", "Fx.Comp", 10, "0", "Evens out loud and quiet speech");
            case "clarity": return Knob("Clarity {0:0.#}", "Fx.Audibility", 10, "0", "Boosts the range where speech is understood");
            case "delay": return Knob("Delay {0:0.#}", "Fx.Delay", 10, "0", "Repeating echo");
            case "strength": return Knob("Strength {0:0.#}", nameof(Channel.Denoiser), 10, "5", "Noise removal strength");
            case "soundvolume":
                var volume = Knob("Sounds {0:P0}", nameof(AudioMixer.Soundboard.Volume), 2, "1", "Soundboard volume");
                volume.DataContext = Soundboard;
                return volume;
            case "sound1" or "sound2" or "sound3":
                var label = new TextBlock { TextTrimming = TextTrimming.CharacterEllipsis };
                label.SetBinding(TextBlock.TextProperty, nameof(SoundSlot.Label));
                var sound = Push(label, PlaySound);
                sound.DataContext = Soundboard!.Slots[piece.Kind[^1] - '1'];
                sound.SetBinding(ToolTipProperty, nameof(SoundSlot.Tip));
                sound.SetBinding(AutomationProperties.NameProperty, nameof(SoundSlot.Label));
                sound.ContextMenu = new() { Items = { WithClick("Choose file\u2026", ChooseSound), WithClick("Hotkey\u2026", ChooseSoundHotkey), WithClick("Clear", ClearSound) } };
                return sound;
            case "choose": return Push("Choose file\u2026", OpenFile);
            case "recordings": return Push("See recordings", OpenRecordings);
            case "preset": return Push("Preset \u25BE", OpenPresets);
            case "app":
                var apps = Picker("", RefreshApps, strip);
                apps.SetBinding(ItemsControl.ItemsSourceProperty, nameof(Channel.AppList));
                apps.SetBinding(Selector.SelectedItemProperty, nameof(Channel.AppName));
                return apps;
            default: // "mic"
                var mics = Picker("Value", RefreshMics, "Microphone");
                mics.SelectedValuePath = "Key";
                mics.SetBinding(ItemsControl.ItemsSourceProperty, nameof(Channel.MicList));
                mics.SetBinding(Selector.SelectedValueProperty, nameof(Channel.MicId));
                return mics;
        }
    }

    static TextBlock Label(string text, FontWeight weight) => new()
    {
        Text = text, ToolTip = text, FontWeight = weight, TextTrimming = TextTrimming.CharacterEllipsis, TextAlignment = TextAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
    };

    static MenuItem WithClick(string text, RoutedEventHandler click)
    {
        var item = new MenuItem { Header = text };
        item.Click += click;
        return item;
    }

    // A second picker that shows and changes the same choice as the one in Default's top bar.
    static DockPanel Mirror(string text, ComboBox real)
    {
        var picker = Picker("Value", (_, _) => { }, text);
        picker.SelectedValuePath = "Key";
        picker.Margin = new(8, 0, 0, 0);
        picker.SetBinding(ItemsControl.ItemsSourceProperty, new Binding(nameof(ItemsControl.ItemsSource)) { Source = real });
        picker.SetBinding(Selector.SelectedValueProperty, new Binding(nameof(Selector.SelectedValue)) { Source = real, Mode = BindingMode.TwoWay });
        return new DockPanel { Children = { new TextBlock { Text = text, FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center }, picker } };
    }

    void RenameInLayout(Channel strip)
    {
        if (Dialogs.AskName(this, "Rename strip", "New name for this strip.", strip.Title) is not string name || name == strip.Title) return;
        if (TitleTaken(name, strip))
        {
            MessageBox.Show(this, $"The name \"{name}\" is already used.", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Information);
            return;
        }
        SetTitle(strip, name);
        ShowPieces();
        Save();
    }

    static readonly Brush Line = new SolidColorBrush(Color.FromRgb(0x2C, 0x25, 0x50));

    // Buttons fill their piece, however small it is.
    static T Fill<T>(T control, string tip) where T : Control
    {
        control.Padding = new(2, 0, 2, 0);
        control.MinHeight = control.MinWidth = 0;
        control.HorizontalAlignment = HorizontalAlignment.Stretch;
        control.VerticalAlignment = VerticalAlignment.Stretch;
        control.ToolTip = tip;
        AutomationProperties.SetName(control, tip);
        return control;
    }

    static ToggleButton Toggle(ToggleButton button, string text, string path, string tip, string? enabled = null)
    {
        button.Content = text;
        button.SetBinding(ToggleButton.IsCheckedProperty, path);
        if (enabled != null) button.SetBinding(IsEnabledProperty, enabled);
        return Fill(button, tip);
    }

    static Button Push(object content, RoutedEventHandler click)
    {
        var button = Fill(new Button { Content = content }, content as string ?? "");
        button.Click += click;
        return button;
    }

    static ComboBox Picker(string path, EventHandler refresh, string name)
    {
        var text = new FrameworkElementFactory(typeof(TextBlock));
        text.SetBinding(TextBlock.TextProperty, new Binding(path));
        text.SetValue(TextBlock.TextTrimmingProperty, TextTrimming.CharacterEllipsis);
        var picker = Fill(new ComboBox { ItemTemplate = new DataTemplate { VisualTree = text } }, name);
        picker.Padding = new(8, 0, 0, 0);
        picker.DropDownOpened += refresh;
        return picker;
    }

    // A slider with its name and value above it. Double-click = reset (the Tag), like every slider in this window.
    static Grid Knob(string format, string path, double max, string reset, string tip)
    {
        var slider = new Slider { Minimum = 0, Maximum = max, SmallChange = max / 20, LargeChange = max / 10, Tag = reset, VerticalAlignment = VerticalAlignment.Center, Margin = new(0, -6, 0, -6) }; // the empty edge around the slider may overlap: else a low piece cuts its dot
        slider.SetBinding(RangeBase.ValueProperty, path);
        AutomationProperties.SetName(slider, tip);
        var label = new TextBlock { HorizontalAlignment = HorizontalAlignment.Center };
        label.SetBinding(TextBlock.TextProperty, new Binding(nameof(Slider.Value)) { Source = slider, StringFormat = format });
        var grid = new Grid { ToolTip = $"{tip}. Double-click to reset.", RowDefinitions = { new() { Height = GridLength.Auto }, new() } };
        Grid.SetRow(slider, 1);
        grid.Children.Add(label);
        grid.Children.Add(slider);
        return grid;
    }

    void OpenPresets(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu();
        foreach (var name in ui.Presets.Keys) menu.Items.Add(Item(name, () => UsePreset(name)));
        if (ui.Presets.Count > 0) menu.Items.Add(new Separator());
        menu.Items.Add(WithClick("Save as preset\u2026", SavePreset));
        if (PresetPicker.SelectedItem is string now) menu.Items.Add(Item($"Delete {now}\u2026", () => DeletePreset(this, new())));
        Open(menu, sender);
    }

    // ---- Editing ----

    void EditLayoutChanged(object sender, RoutedEventArgs e)
    {
        EditLayout.Content = Editing ? "Done" : "Edit layout";
        AddPieces.Visibility = Editing ? Visibility.Visible : Visibility.Collapsed;
        SaveAsNew.Visibility = UndoButton.Visibility = AddPieces.Visibility;
        ResetLayout.Visibility = Editing && layout == ui.EditedDefault ? Visibility.Visible : Visibility.Collapsed;
        ShowPieces();
        if (Editing) return;
        if (layout != null && layout == ui.EditedDefault && Pack(layout) == untouched) ResetDefault(); // nothing changed: stay on the original
        untouched = null;
        Save();
    }

    // ---- Undo: the pieces as they were before each change. Kept until another layout is chosen ----

    readonly Stack<string> steps = [];

    void Remember(string before)
    {
        steps.Push(before);
        UndoButton.IsEnabled = true;
    }

    void ForgetSteps()
    {
        steps.Clear();
        UndoButton.IsEnabled = false;
    }

    void UndoClicked(object sender, RoutedEventArgs e) => Undo();

    void Undo()
    {
        if (!Editing || Mouse.LeftButton == MouseButtonState.Pressed || !steps.TryPop(out var before)) return; // not in the middle of a drag
        layout!.Pieces = System.Text.Json.JsonSerializer.Deserialize<List<Piece>>(before)!;
        UndoButton.IsEnabled = steps.Count > 0;
        ShowPieces();
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        if (Editing && e.Key == Key.Z && Keyboard.Modifiers == ModifierKeys.Control)
        {
            Undo();
            e.Handled = true;
        }
        base.OnPreviewKeyDown(e);
    }

    // Covers a piece while editing: drag = move, lower right corner = resize, x = hide.
    Grid Handles(Piece piece)
    {
        var whole = piece.Kind == CustomLayout.Card;
        var cover = new Grid { Background = Brushes.Transparent, Cursor = Cursors.SizeAll };
        cover.Children.Add(new Rectangle { Stroke = (Brush)FindResource("AccentFillColorDefaultBrush"), StrokeThickness = 1, StrokeDashArray = whole ? null : [3, 2], RadiusX = whole ? 8 : 2, RadiusY = whole ? 8 : 2 });
        var corner = new Polygon { Points = [new(12, 0), new(12, 12), new(0, 12)], Fill = (Brush)FindResource("AccentFillColorDefaultBrush"), Cursor = Cursors.SizeNWSE, HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Bottom };
        var hide = new Border
        {
            Width = 14, Height = 14, CornerRadius = new(7), Background = new SolidColorBrush(Color.FromRgb(0xBE, 0x44, 0x59)), Cursor = Cursors.Hand,
            HorizontalAlignment = whole ? HorizontalAlignment.Right : HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top, // apart, where a name covers its strip
            ToolTip = whole ? "Hide this strip" : "Hide", Child = new TextBlock { Text = "\u2715", FontSize = 9, Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center },
        };
        cover.Children.Add(corner);
        cover.Children.Add(hide);

        hide.MouseLeftButtonDown += (_, e) =>
        {
            e.Handled = true;
            Remember(Pack(layout!));
            layout!.Pieces.RemoveAll(p => p == piece || (whole && p.Strip == piece.Strip));
            ShowPieces();
        };

        Piece[] group = [];
        Rect[] from = [];
        Point start = default;
        var resizing = false;
        var before = "";
        cover.MouseLeftButtonDown += (_, e) =>
        {
            resizing = e.OriginalSource == corner;
            var all = Keyboard.Modifiers != ModifierKeys.Shift && (whole || (piece.Kind == CustomLayout.Title && !resizing));
            group = all ? [piece, .. layout!.Pieces.Where(p => p != piece && p.Strip == piece.Strip)] : [piece];
            from = [.. group.Select(p => p.Box)];
            start = e.GetPosition(Pieces);
            before = Pack(layout!);
            cover.CaptureMouse();
            e.Handled = true;
        };
        cover.MouseMove += (_, e) =>
        {
            if (!cover.IsMouseCaptured) return;
            var by = e.GetPosition(Pieces) - start;
            var to = resizing ? CustomLayout.Resize(from, by) : CustomLayout.Move(from, by);
            for (var i = 0; i < group.Length; i++) { group[i].Box = to[i]; PlacePiece(group[i]); }
            FitCanvas();
        };
        cover.MouseLeftButtonUp += (_, _) => cover.ReleaseMouseCapture();
        cover.LostMouseCapture += (_, _) => { if (Pack(layout!) != before) Remember(before); }; // one drag = one step, a click = none
        return cover;
    }

    void OpenAddPieces(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu();
        foreach (var title in strips.Select(s => s.Title).Append(EffectsTitle).Append(ToolbarTitle))
        {
            var missing = KindsOf(StripFor(title)).Where(k => !layout!.Pieces.Any(p => p.Strip == title && p.Kind == k.Kind)).ToList();
            if (missing.Count == 0) continue;
            var sub = new MenuItem { Header = new TextBlock { Text = title } };
            AutomationProperties.SetName(sub, title);
            if (StripFor(title) is IStrip && !layout!.Pieces.Any(p => p.Strip == title)) sub.Items.Add(Item("Whole strip", () => Add(CustomLayout.Cell(title, 0, 0))));
            foreach (var kind in missing) sub.Items.Add(Item(kind.Label, () => Add([new() { Strip = title, Kind = kind.Kind, W = kind.W, H = kind.H }])));
            menu.Items.Add(sub);
        }
        if (menu.Items.Count == 0) menu.Items.Add(new MenuItem { Header = "Everything is shown", IsEnabled = false });
        Open(menu, sender);
    }

    // Puts new pieces in the first empty place. The first one is the biggest (a strip's background).
    void Add(List<Piece> pieces)
    {
        Remember(Pack(layout!));
        var spot = layout!.FreeSpot(pieces[0].Box.Size, PieceScroll.ViewportWidth);
        foreach (var p in pieces) { p.X += spot.X; p.Y += spot.Y; }
        layout.Pieces.AddRange(pieces);
        foreach (var p in pieces) ShowPiece(p);
        FitCanvas();
        tiles[pieces[0]].BringIntoView();
    }
}

// The row of strips. Screen readers get a plain group: the list a normal ItemsControl
// gives them keeps a strip that was hidden once empty forever.
public sealed class StripList : ItemsControl
{
    protected override System.Windows.Automation.Peers.AutomationPeer OnCreateAutomationPeer() => new System.Windows.Automation.Peers.FrameworkElementAutomationPeer(this);
}
