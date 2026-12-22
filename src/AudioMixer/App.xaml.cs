using System.Diagnostics;
using System.Threading;
using System.Windows;

namespace AudioMixer;

public partial class App : Application
{
    const string InstanceName = "AudioMixer-single-instance";
    Mutex? single;

    protected override void OnStartup(StartupEventArgs e)
    {
        Log.Start();
        DispatcherUnhandledException += (_, ex) => Log.Error("Crash", ex.Exception);
        AppDomain.CurrentDomain.UnhandledException += (_, ex) => Log.Error("Crash", ex.ExceptionObject as Exception);
        System.Threading.Tasks.TaskScheduler.UnobservedTaskException += (_, ex) => { Log.Error("Background task failed", ex.Exception); ex.SetObserved(); };
        if (e.Args is ["--apply-update", var target, var oldProcess]) // started by Updater, from the temp folder
        {
            Updater.Apply(target, int.Parse(oldProcess));
            Shutdown();
            return;
        }
        // Only one copy may run: two would both play into VB-Cable and Discord would hear everything twice.
        // A second start (e.g. from the Start menu while it sits in the tray) just shows the running window.
        single = new Mutex(true, InstanceName, out var first);
        var showSignal = new EventWaitHandle(false, EventResetMode.AutoReset, InstanceName + "-show");
        var shown = new EventWaitHandle(false, EventResetMode.AutoReset, InstanceName + "-shown");
        if (!first)
        {
            shown.Reset();
            showSignal.Set();
            if (shown.WaitOne(TimeSpan.FromSeconds(10)) || !ReplaceFrozen(single))
            {
                Shutdown();
                return;
            }
        }

        var window = new MainWindow();
        if (!e.Args.Contains("--tray")) window.ShowFromTray(); // --tray: started by Windows at sign-in
        Updater.ReportStarted();
        _ = Updater.CleanUpAsync();
        new Thread(() => { while (showSignal.WaitOne()) { Dispatcher.Invoke(window.ShowFromTray); shown.Set(); } }) { IsBackground = true }.Start();
    }

    // The running mixer did not answer. Without this, a frozen one would block every new start. False = leave it.
    static bool ReplaceFrozen(Mutex single)
    {
        if (MessageBox.Show("The mixer is already running but does not answer. Close it and start again?", "BLAKORT's Mixer", MessageBoxButton.YesNo, MessageBoxImage.Warning) != MessageBoxResult.Yes) return false;
        Log.Error("The running mixer did not answer: closing it");
        using var me = Process.GetCurrentProcess();
        foreach (var p in Process.GetProcessesByName(me.ProcessName).Where(p => p.Id != me.Id && p.SessionId == me.SessionId))
        {
            try { p.Kill(); } catch (Exception ex) when (ex is InvalidOperationException or System.ComponentModel.Win32Exception) { } // just closed by itself
        }
        try { return single.WaitOne(TimeSpan.FromSeconds(10)); }
        catch (AbandonedMutexException) { return true; } // it is ours now
    }
}
