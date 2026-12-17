using System.Drawing;
using System.Windows.Forms;

namespace AudioMixer;

// Tray icon: one left-click or "Open" shows the window, "Exit" quits. WPF has none, so this uses WinForms' NotifyIcon.
public sealed class Tray : IDisposable
{
    readonly NotifyIcon icon;

    public Tray(Action open, Action exit)
    {
        var menu = new ContextMenuStrip();
        menu.Items.Add("Open", null, (_, _) => open());
        menu.Items.Add("Exit", null, (_, _) => exit());
        icon = new NotifyIcon { Icon = Icon, Text = "BLAKORT's Mixer", ContextMenuStrip = menu, Visible = true };
        icon.MouseClick += (_, e) => { if (e.Button == MouseButtons.Left) open(); }; // right-click keeps the menu
    }

    // Red dot on the icon while the mic is muted, so you can see it without opening the window.
    public void SetMuted(bool muted)
    {
        icon.Icon = muted ? MutedIcon : Icon;
        icon.Text = muted ? "BLAKORT's Mixer (mic muted)" : "BLAKORT's Mixer";
    }

    public void Tell(string message) => icon.ShowBalloonTip(3000, "BLAKORT's Mixer", message, ToolTipIcon.Info);

    public void Dispose()
    {
        icon.Visible = false; // otherwise a dead icon stays until the mouse passes over it
        icon.Dispose();
    }

    // The app icon at tray size (16 px at 100% scaling), so it stays sharp instead of a shrunken 32 px picture.
    public static readonly Icon Icon = new(System.Windows.Application.GetResourceStream(new Uri("pack://application:,,,/app.ico")).Stream,
                                           SystemInformation.SmallIconSize);

    static readonly Icon MutedIcon = DrawMuted();

    static Icon DrawMuted()
    {
        using var bmp = Icon.ToBitmap();
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
            var d = bmp.Width * 0.6f; // a big dot: the tray icon is only 16 px
            g.FillEllipse(Brushes.White, bmp.Width - d - 0.5f, bmp.Height - d - 0.5f, d + 1, d + 1);
            g.FillEllipse(new SolidBrush(Color.FromArgb(232, 17, 35)), bmp.Width - d, bmp.Height - d, d, d);
        }
        return System.Drawing.Icon.FromHandle(bmp.GetHicon()); // made once; the handle lives as long as the app
    }
}
