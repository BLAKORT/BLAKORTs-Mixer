using System.IO;
using System.Media;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;

namespace AudioMixer;

// The mic mute hotkey: works everywhere, also inside a game. Windows' RegisterHotKey, no keyboard hook
// (hooks are what anti-cheat dislikes). The user picks the keys; none until then.
public static partial class Hotkey
{
    const int Id = 1, WM_HOTKEY = 0x0312;
    const uint MOD_NOREPEAT = 0x4000;

    [LibraryImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool RegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint vk);
    [LibraryImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool UnregisterHotKey(IntPtr hwnd, int id);

    static IntPtr window;
    static Action? pressed;

    // Call once the window has a handle.
    public static void Attach(Window owner, Action onPressed)
    {
        window = new WindowInteropHelper(owner).Handle;
        pressed = onPressed;
        HwndSource.FromHwnd(window).AddHook((IntPtr _, int msg, IntPtr wParam, IntPtr _, ref bool handled) =>
        {
            if (msg == WM_HOTKEY && wParam == Id) { pressed?.Invoke(); handled = true; }
            return IntPtr.Zero;
        });
    }

    // False if another app already owns these keys.
    public static bool Set(ModifierKeys modifiers, Key key)
    {
        UnregisterHotKey(window, Id);
        if (key == Key.None) return true;
        return RegisterHotKey(window, Id, (uint)modifiers | MOD_NOREPEAT, (uint)KeyInterop.VirtualKeyFromKey(key));
    }

    public static string Describe(ModifierKeys modifiers, Key key) =>
        key == Key.None ? "none" : string.Join("+", new[] { (ModifierKeys.Control, "Ctrl"), (ModifierKeys.Shift, "Shift"), (ModifierKeys.Alt, "Alt"), (ModifierKeys.Windows, "Win") }
            .Where(m => modifiers.HasFlag(m.Item1)).Select(m => m.Item2).Append(KeyName(key)));

    static string KeyName(Key key) => key switch
    {
        >= Key.D0 and <= Key.D9 => ((char)('0' + key - Key.D0)).ToString(),
        >= Key.NumPad0 and <= Key.NumPad9 => "Num" + (key - Key.NumPad0),
        _ => key.ToString(),
    };

    // A small window: press the keys you want. Esc cancels, Backspace or Delete removes the hotkey.
    // Returns null when cancelled, else the choice (Key.None = no hotkey).
    public static (ModifierKeys, Key)? Ask(Window owner, string current)
    {
        (ModifierKeys, Key)? result = null;
        var text = new TextBlock
        {
            Text = $"Press the keys for mute / unmute mic.\nFor example Ctrl+Alt+M, or F9.\n\nNow: {current}\n\nEsc = cancel, Backspace = no hotkey",
            TextAlignment = TextAlignment.Center, Margin = new Thickness(24), FontSize = 14,
        };
        var dialog = new Window
        {
            Title = "Mute hotkey", Owner = owner, Content = text, SizeToContent = SizeToContent.WidthAndHeight,
            ResizeMode = ResizeMode.NoResize, WindowStartupLocation = WindowStartupLocation.CenterOwner, ShowInTaskbar = false,
            Background = owner.Background, Foreground = owner.Foreground,
        };
        dialog.PreviewKeyDown += (_, e) =>
        {
            var key = e.Key == Key.System ? e.SystemKey : e.Key; // Alt combinations arrive as Key.System
            e.Handled = true;
            if (key == Key.Escape) { dialog.Close(); return; }
            if (key is Key.Back or Key.Delete) { result = (ModifierKeys.None, Key.None); dialog.Close(); return; }
            if (key is Key.LeftCtrl or Key.RightCtrl or Key.LeftShift or Key.RightShift or Key.LeftAlt or Key.RightAlt or Key.LWin or Key.RWin)
                return; // wait for the real key
            var modifiers = Keyboard.Modifiers;
            // A plain letter or digit alone would fire while you type in chat: needs a modifier. F-keys and others may stand alone.
            if (modifiers == ModifierKeys.None && (key is >= Key.A and <= Key.Z or >= Key.D0 and <= Key.D9 or Key.Space or Key.Enter or Key.Tab))
            {
                text.Text = $"{KeyName(key)} alone would fire while you type.\nAdd Ctrl, Alt or Shift, or use an F-key.\n\nNow: {current}\n\nEsc = cancel, Backspace = no hotkey";
                return;
            }
            result = (modifiers, key);
            dialog.Close();
        };
        dialog.ShowDialog();
        return result;
    }

    // Short beep in your headset: high = mic on, low = muted. Built in memory, no sound files.
    public static void Beep(bool muted)
    {
        const int rate = 48000;
        var freq = muted ? 440.0 : 880.0;
        var samples = rate * 12 / 100; // 120 ms
        var wav = new MemoryStream();
        var w = new BinaryWriter(wav);
        w.Write("RIFF"u8); w.Write(36 + samples * 2); w.Write("WAVEfmt "u8); w.Write(16); w.Write((short)1); w.Write((short)1);
        w.Write(rate); w.Write(rate * 2); w.Write((short)2); w.Write((short)16); w.Write("data"u8); w.Write(samples * 2);
        for (var i = 0; i < samples; i++)
        {
            var fade = Math.Min(1, Math.Min(i, samples - i) / (rate * 0.01)); // 10 ms fade in/out: no click
            w.Write((short)(Math.Sin(2 * Math.PI * freq * i / rate) * 6000 * fade));
        }
        wav.Position = 0;
        new SoundPlayer(wav).Play();
    }

    public static void SelfCheck()
    {
        System.Diagnostics.Debug.Assert(Describe(ModifierKeys.Control | ModifierKeys.Alt, Key.M) == "Ctrl+Alt+M");
        System.Diagnostics.Debug.Assert(Describe(ModifierKeys.None, Key.F9) == "F9");
        System.Diagnostics.Debug.Assert(Describe(ModifierKeys.Shift, Key.D5) == "Shift+5");
        System.Diagnostics.Debug.Assert(Describe(ModifierKeys.Control, Key.None) == "none");
    }
}
