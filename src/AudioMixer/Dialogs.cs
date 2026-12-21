using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace AudioMixer;

// Small windows built in code, in the main window's colours.
public static class Dialogs
{
    public static Window Create(Window owner, string title, UIElement content)
    {
        var dialog = new Window
        {
            Title = title, Owner = owner.IsVisible ? owner : null, Content = content, SizeToContent = SizeToContent.WidthAndHeight,
            ResizeMode = ResizeMode.NoResize, ShowInTaskbar = false,
            WindowStartupLocation = owner.IsVisible ? WindowStartupLocation.CenterOwner : WindowStartupLocation.CenterScreen,
            Background = owner.Background, Foreground = owner.Foreground, FontFamily = owner.FontFamily,
        };
        dialog.SourceInitialized += (_, _) => MainWindow.TintTitleBar(new System.Windows.Interop.WindowInteropHelper(dialog).Handle);
        return dialog;
    }

    // Asks for a short name. Null when cancelled or empty.
    public static string? AskName(Window owner, string title, string question, string current)
    {
        var box = new TextBox { Text = current, MaxLength = 20, MinWidth = 240, Margin = new Thickness(0, 10, 0, 16) };
        var ok = new Button { Content = "Save", IsDefault = true, Padding = new Thickness(18, 5, 18, 5) };
        var cancel = new Button { Content = "Cancel", IsCancel = true, Padding = new Thickness(18, 5, 18, 5), Margin = new Thickness(8, 0, 0, 0) };
        var dialog = Create(owner, title, new StackPanel
        {
            Margin = new Thickness(24),
            Children = { new TextBlock { Text = question }, box, new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Children = { ok, cancel } } },
        });
        ok.Click += (_, _) => dialog.DialogResult = true;
        dialog.Loaded += (_, _) => { box.Focus(); box.SelectAll(); };
        return dialog.ShowDialog() == true && box.Text.Trim() is { Length: > 0 } name ? name : null;
    }

    // A question with longer text that can scroll (release notes). True = the user clicked accept.
    public static bool Confirm(Window owner, string title, string heading, string text, string accept)
    {
        var ok = new Button { Content = accept, IsDefault = true, Padding = new Thickness(18, 5, 18, 5) };
        var cancel = new Button { Content = "Not now", IsCancel = true, Padding = new Thickness(18, 5, 18, 5), Margin = new Thickness(8, 0, 0, 0) };
        var dialog = Create(owner, title, new StackPanel
        {
            Margin = new Thickness(24), Width = 460,
            Children =
            {
                new TextBlock { Text = heading, FontSize = 15, FontWeight = FontWeights.Bold, TextWrapping = TextWrapping.Wrap },
                new ScrollViewer { MaxHeight = 320, Margin = new Thickness(0, 12, 0, 16), VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                                   Content = new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap } },
                new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Children = { ok, cancel } },
            },
        });
        ok.Click += (_, _) => dialog.DialogResult = true;
        return dialog.ShowDialog() == true;
    }
}
